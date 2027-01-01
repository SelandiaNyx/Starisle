//! Snapshot bytes live on the chosen disk. Keep a second, trusted manifest
//! beside library.json so an unplugged or edited backup cannot redirect writes.
use crate::{
    catalog::{self, Blob},
    model::*,
};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;
mod detect;
mod restore;
mod retention;
pub use restore::restore;
pub use retention::{delete_selected, excess, prune};
#[cfg(test)]
mod tests;

#[derive(Clone, Default, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Schedule {
    #[default]
    Exit,
    Timed,
    Manual,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub location: Option<Location>,
    pub schedule: Schedule,
    // A 0.7 installation keeps all history until the user chooses a cap.
    #[serde(default)]
    pub auto_keep: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            location: None,
            schedule: Schedule::Exit,
            auto_keep: 10,
        }
    }
}
impl Settings {
    pub fn legacy() -> Self {
        Self {
            auto_keep: 0,
            ..Self::default()
        }
    }
    pub fn limit(&self, g: &Game) -> u16 {
        g.auto_keep.unwrap_or(self.auto_keep)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub dir: PathBuf,
    token: Option<Uuid>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum Reason {
    Manual,
    Exit,
    Timed,
    BeforeRestore,
}
impl Reason {
    pub fn automatic(self) -> bool {
        matches!(self, Self::Exit | Self::Timed)
    }
    pub fn title(self) -> &'static str {
        match self {
            Self::Manual => "手动备份",
            Self::Exit => "退出时备份",
            Self::Timed => "定时备份",
            Self::BeforeRestore => "恢复前备份",
        }
    }
}
#[derive(Clone, Debug)]
pub struct Source {
    pub dir: PathBuf,
    base: PathBuf,
    loose: bool,
    files: Vec<PathBuf>,
}
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct SavedFile {
    dir: PathBuf,
    base: PathBuf,
    relative: PathBuf,
    blob: Blob,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Snapshot {
    game_id: String,
    game_title: String,
    exe: PathBuf,
    custom: Option<PathBuf>,
    id: Uuid,
    created: u64,
    reason: Reason,
    location: Location,
    files: Vec<SavedFile>,
}
#[derive(Clone, Debug)]
pub struct Record {
    pub key: String,
    pub title: String,
    pub created: u64,
    pub reason: Reason,
    pub count: usize,
    pub bytes: u64,
    pub path: PathBuf,
    pub targets: Vec<PathBuf>,
}
#[derive(Default, Clone)]
pub struct Report {
    pub dirs: Vec<PathBuf>,
    pub count: usize,
    pub bytes: u64,
    pub history: Vec<Record>,
    pub error: Option<String>,
    pub damaged: usize,
}
fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn regular(path: &Path) -> Res<File> {
    let f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("{}  ·  {e}", path.display()))?;
    if !f.metadata().map_err(err)?.is_file() {
        return Err("仅支持普通存档文件。".into());
    }
    Ok(f)
}
fn write_new(path: &Path, bytes: &[u8]) -> Res<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(path)
        .map_err(err)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(err)
}
fn mkdir(dir: &Path) -> Res<()> {
    if !dir.try_exists().map_err(err)? {
        fs::DirBuilder::new().mode(0o700).create(dir).map_err(err)?
    }
    if !dir.is_dir() || dir.is_symlink() {
        return Err(format!("目录不可用或存在链接 {}", dir.display()));
    }
    Ok(())
}
fn sync(dir: &Path) -> Res<()> {
    let f = File::open(dir).map_err(err)?;
    match f.sync_all() {
        Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => Ok(()),
        r => r.map_err(err),
    }
}
fn normal(rel: &Path) -> bool {
    !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)))
}
impl Settings {
    pub fn location(&self, root: &Path) -> Location {
        self.location.clone().unwrap_or_else(|| Location {
            dir: root.join("save-backups"),
            token: None,
        })
    }
}
impl Location {
    // A per-volume marker prevents an offline mount from silently receiving
    // new backups on the system drive, even if its empty mount point remains.
    pub fn select(parent: &Path, root: &Path, games: &[Game]) -> Res<Self> {
        if !parent.is_absolute() || !parent.is_dir() {
            return Err("请选择已挂载硬盘上的现有文件夹。".into());
        }
        let parent = parent.canonicalize().map_err(err)?;
        let dir = if parent.ends_with("Starisle-Saves") {
            parent
        } else {
            parent.join("Starisle-Saves")
        };
        if dir.to_str().is_none()
            || root.starts_with(&dir)
            || dir.starts_with(root.join("prefixes"))
            || dir.starts_with(root.join("save-index"))
        {
            return Err("请选择独立的备份位置。".into());
        }
        for game in games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
        {
            for p in game
                .exe
                .parent()
                .into_iter()
                .chain(game.save_dir.as_deref())
            {
                let p = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
                if dir.starts_with(&p) || p.starts_with(&dir) {
                    return Err("备份位置不能与游戏或存档目录重叠。".into());
                }
            }
        }
        mkdir(&dir)?;
        let marker = dir.join(".starisle-volume");
        if !marker.try_exists().map_err(err)? {
            write_new(&marker, Uuid::new_v4().to_string().as_bytes())?;
            sync(&dir)?
        }
        let token = Self::marker(&dir)?;
        let probe = dir.join(format!(".test-{}", Uuid::new_v4()));
        write_new(&probe, b"")?;
        fs::remove_file(probe).map_err(err)?;
        Ok(Self {
            dir,
            token: Some(token),
        })
    }
    fn marker(dir: &Path) -> Res<Uuid> {
        let mut s = String::new();
        regular(&dir.join(".starisle-volume"))?
            .take(80)
            .read_to_string(&mut s)
            .map_err(err)?;
        Uuid::parse_str(&s).map_err(err)
    }
    pub fn check(&self) -> Res<()> {
        if !self.dir.is_absolute() || self.dir.is_symlink() {
            return Err("备份位置不能使用链接或相对路径。".into());
        }
        if let Some(token) = self.token {
            if self.dir.canonicalize().ok().as_ref() != Some(&self.dir)
                || Self::marker(&self.dir).ok() != Some(token)
            {
                return Err("备份硬盘未连接或位置标记不匹配，请重新挂载或更换位置。".into());
            }
        } else if self.dir.try_exists().map_err(err)? && !self.dir.is_dir() {
            return Err("默认备份位置不可用。".into());
        }
        Ok(())
    }
    pub fn open(&self) -> Res<()> {
        self.check()?;
        if self.token.is_none() {
            mkdir(&self.dir)?
        }
        Ok(())
    }
}
impl Snapshot {
    fn dir(&self) -> PathBuf {
        self.location
            .dir
            .join(&self.game_id)
            .join(self.id.to_string())
    }
    fn record(&self, key: String) -> Record {
        let mut targets = Vec::new();
        for f in &self.files {
            if targets.last() != Some(&f.dir) {
                targets.push(f.dir.clone())
            }
        }
        Record {
            key,
            title: self.game_title.clone(),
            created: self.created,
            reason: self.reason,
            count: self.files.len(),
            bytes: self.files.iter().map(|f| f.blob.size).sum(),
            path: self.dir(),
            targets,
        }
    }
    fn verify(&self, manifest: &[u8]) -> Res<()> {
        self.location.check()?;
        let base = self.dir();
        if base.is_symlink()
            || base.parent().is_none_or(Path::is_symlink)
            || base.join("files").is_symlink()
        {
            return Err("备份目录含有链接。".into());
        }
        let mut external = vec![];
        regular(&base.join("manifest.json"))?
            .take(manifest.len() as u64 + 1)
            .read_to_end(&mut external)
            .map_err(err)?;
        if external != manifest {
            return Err("备份清单不匹配，已停止操作。".into());
        }
        for (n, f) in self.files.iter().enumerate() {
            catalog::check_blob(&stored(&base, n), &f.blob)
                .map_err(|e| format!("备份文件 {} 校验失败，{e}", f.relative.display()))?
        }
        Ok(())
    }
}
fn stored(base: &Path, n: usize) -> PathBuf {
    base.join("files").join(format!("{n:05}.save"))
}
fn index(root: &Path, game: &Game) -> PathBuf {
    root.join("save-index").join(&game.id)
}
fn load(root: &Path, game: &Game, key: &str) -> Res<(Snapshot, Vec<u8>)> {
    if key.len() != 64 || !key.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err("无效的备份编号。".into());
    }
    let mut data = vec![];
    regular(&index(root, game).join(format!("{key}.json")))?
        .take(32 * 1024 * 1024)
        .read_to_end(&mut data)
        .map_err(err)?;
    if catalog::fingerprint(&data) != key {
        return Err("本地备份索引校验失败。".into());
    }
    let mut s: Snapshot = serde_json::from_slice(&data).map_err(err)?;
    if s.game_id != game.id
        || s.files.is_empty()
        || s.files.iter().any(|f| {
            !f.dir.is_absolute()
                || !f.base.is_absolute()
                || !f.dir.starts_with(&f.base)
                || !normal(&f.relative)
        })
    {
        return Err("备份记录与当前游戏不匹配。".into());
    }
    // Verify the original bytes first. A launcher-managed move only changes
    // the active restore destinations, never the on-disk history.
    let relocate = |path: &mut PathBuf| {
        crate::storage::data::relocate(root, path);
        if let Some(current) = game.exe.parent() {
            for old in game.past_dirs.iter().rev() {
                if path.starts_with(old) {
                    crate::storage::rebase(path, old, current);
                    break;
                }
            }
        }
    };
    relocate(&mut s.exe);
    if let Some(p) = s.custom.as_mut() {
        relocate(p)
    }
    for f in &mut s.files {
        relocate(&mut f.dir);
        relocate(&mut f.base);
    }
    crate::storage::data::relocate(root, &mut s.location.dir);
    Ok((s, data))
}
fn records(root: &Path, g: &Game) -> Res<(Vec<Record>, usize)> {
    let folder = index(root, g);
    let mut rows = vec![];
    let mut bad = 0;
    if folder.try_exists().map_err(err)? {
        for item in fs::read_dir(folder).map_err(err)? {
            let file = item.map_err(err)?.path();
            if file.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let key = file
                .file_stem()
                .and_then(|k| k.to_str())
                .unwrap_or_default();
            match load(root, g, key) {
                Ok((s, _)) => rows.push(s.record(key.to_owned())),
                Err(_) => bad += 1,
            }
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.created));
    Ok((rows, bad))
}
fn sources(root: &Path, g: &Game, settings: &Settings) -> Res<Vec<Source>> {
    let sources = detect::detect(root, g)?;
    let store = settings.location(root).dir;
    for s in &sources {
        if store.starts_with(&s.dir)
            || s.dir.starts_with(&store)
            || s.dir.starts_with(root.join("save-index"))
            || s.dir
                .components()
                .any(|c| c.as_os_str() == "Starisle-Saves")
        {
            return Err("存档目录与备份仓库重叠，请更换位置。".into());
        }
    }
    Ok(sources)
}
pub fn inspect(root: &Path, g: &Game, settings: &Settings) -> Report {
    let mut report = Report::default();
    match records(root, g) {
        Ok((history, damaged)) => {
            report.history = history;
            report.damaged = damaged
        }
        Err(e) => report.error = Some(e),
    }
    match sources(root, g, settings) {
        Ok(all) => {
            for src in all {
                report.count += src.files.len();
                report.bytes += src
                    .files
                    .iter()
                    .filter_map(|r| fs::symlink_metadata(src.dir.join(r)).ok())
                    .map(|m| m.len())
                    .sum::<u64>();
                report.dirs.push(src.dir)
            }
        }
        Err(e) => report.error = Some(e),
    }
    report
}
fn stream(src: &Path, to: Option<&Path>) -> Res<Blob> {
    let mut input = regular(src)?;
    let before = input.metadata().map_err(err)?;
    let mut out = to
        .map(|p| {
            fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(p)
        })
        .transpose()
        .map_err(err)?;
    let mut hasher = Blake2s256::new();
    let mut buf = vec![0; 128 * 1024];
    let mut size = 0;
    loop {
        let n = input.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > before.len() {
            return Err("存档正在写入，请稍后重试。".into());
        }
        hasher.update(&buf[..n]);
        if let Some(f) = &mut out {
            f.write_all(&buf[..n]).map_err(err)?
        }
    }
    if let Some(f) = out {
        f.sync_all().map_err(err)?
    }
    let after = fs::symlink_metadata(src).map_err(err)?;
    if !after.is_file()
        || size != before.len()
        || size != after.len()
        || before.ino() != after.ino()
        || before.modified().ok() != after.modified().ok()
    {
        return Err("复制期间存档有变化，请稍后重试。".into());
    }
    Ok(Blob {
        size,
        hash: format!("{:x}", hasher.finalize()),
    })
}
fn capture(sources: &[Source]) -> Res<Vec<SavedFile>> {
    let mut files = vec![];
    for s in sources {
        for r in &s.files {
            if !catalog::safe(&s.dir, r) {
                return Err("存档目录已变化，请重新扫描。".into());
            }
            let blob = stream(&s.dir.join(r), None)?;
            files.push(SavedFile {
                dir: s.dir.clone(),
                base: s.base.clone(),
                relative: r.clone(),
                blob,
            })
        }
    }
    Ok(files)
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn backup(
    root: &Path,
    game: &Game,
    settings: &Settings,
    reason: Reason,
) -> Res<Option<Record>> {
    let files = capture(&sources(root, game, settings)?)?;
    if files.is_empty() {
        return Ok(None);
    }
    let saved = save(root, game, settings, reason, files)?;
    // Retry deferred cleanup on unchanged, verified snapshots too.
    if reason.automatic() && settings.limit(game) > 0 {
        prune(root, game, settings, None)
            .map_err(|e| format!("当前存档已有备份，历史清理未完成。{e}"))?;
    }
    Ok(saved)
}
fn save(
    root: &Path,
    game: &Game,
    settings: &Settings,
    reason: Reason,
    files: Vec<SavedFile>,
) -> Res<Option<Record>> {
    Uuid::parse_str(&game.id).map_err(err)?;
    let location = settings.location(root);
    location.open()?;
    let (history, _) = records(root, game)?;
    if reason.automatic() {
        if let Some(last) = history.first() {
            let (old, bytes) = load(root, game, &last.key)?;
            if old.location == location && old.files == files && old.verify(&bytes).is_ok() {
                return Ok(None);
            }
        }
    }
    let created = millis().max(history.first().map_or(0, |r| r.created.saturating_add(1)));
    let s = Snapshot {
        game_id: game.id.clone(),
        game_title: game.display_title(),
        exe: game.exe.clone(),
        custom: game.save_dir.clone(),
        id: Uuid::new_v4(),
        created,
        reason,
        location,
        files,
    };
    let folder = s.location.dir.join(&game.id);
    mkdir(&folder)?;
    let stage = folder.join(format!(".writing-{}", s.id));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(err)?;
    let temp = Temp(stage);
    mkdir(&temp.0.join("files"))?;
    for (i, f) in s.files.iter().enumerate() {
        let p = stored(&temp.0, i);
        if !catalog::safe(&f.dir, &f.relative)
            || stream(&f.dir.join(&f.relative), Some(&p))? != f.blob
        {
            return Err("存档内容已更改，本次备份未提交。".into());
        }
        catalog::check_blob(&p, &f.blob)?;
    }
    // Recheck the set as well as every digest. A new slot or a later
    // write to an earlier file invalidates the whole in-progress snapshot.
    if capture(&sources(root, game, settings)?)? != s.files {
        return Err("备份期间存档已变化，请等游戏保存完成后重试。".into());
    }
    let data = serde_json::to_vec_pretty(&s).map_err(err)?;
    if data.len() >= 32 * 1024 * 1024 {
        return Err("存档清单过大，请指定更小的存档目录。".into());
    }
    let key = catalog::fingerprint(&data);
    write_new(&temp.0.join("manifest.json"), &data)?;
    sync(&temp.0.join("files"))?;
    sync(&temp.0)?;
    mkdir(&root.join("save-index"))?;
    let local = index(root, game);
    mkdir(&local)?;
    let pending = local.join(format!(".{}.tmp", s.id));
    write_new(&pending, &data)?;
    let done = (|| {
        s.location.check()?;
        fs::rename(&temp.0, s.dir()).map_err(err)?;
        sync(&folder)?;
        fs::rename(&pending, local.join(format!("{key}.json"))).map_err(err)?;
        sync(&local)
    })();
    if let Err(e) = done {
        let _ = fs::remove_file(&pending);
        return Err(e);
    }
    Ok(Some(s.record(key)))
}

// A custom save location overrides normal backup discovery. During uninstall
// also protect any saves that remain in the original installation.
pub(crate) fn removal_sources(
    root: &Path,
    g: &Game,
    settings: &Settings,
) -> Res<Vec<(PathBuf, Vec<PathBuf>)>> {
    let mut detected = sources(root, g, settings)?;
    if g.save_dir.is_some() {
        let mut original = g.clone();
        original.save_dir = None;
        detected.extend(sources(root, &original, settings)?);
    }
    Ok(detected
        .into_iter()
        .map(|s| {
            let files = s.files.into_iter().map(|rel| s.dir.join(rel)).collect();
            (s.dir, files)
        })
        .collect())
}

pub(crate) fn removal_history(root: &Path, g: &Game) -> Res<Vec<Record>> {
    let (items, damaged) = records(root, g)?;
    if damaged > 0 {
        return Err("有损坏的备份记录，请先在存档管理中心核对。".into());
    }
    let keys = items.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
    retention::check_selected(root, g, &keys)?;
    Ok(items)
}
