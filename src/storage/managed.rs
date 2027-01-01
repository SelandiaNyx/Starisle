//! Import to a user-selected game disk. A scanned source is a one-use,
//! in-memory capability. Only a successful library write permits cleanup.
use super::*;
use crate::archive::Staging;
use std::sync::Arc;
pub mod bulk;
pub mod uninstall;

pub fn select(path: &Path, base: &Path, db: &Library) -> Res<Option<Root>> {
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    if db.config.game_dir.as_ref().is_some_and(|r| r.path == path) {
        return Ok(db.config.game_dir.clone());
    }
    if !path.is_absolute() || !path.is_dir() {
        return Err("请选择已挂载硬盘上的现有游戏存放目录。".into());
    }
    let p = path.canonicalize().map_err(err)?;
    if p.parent().is_none()
        || p.to_str().is_none()
        || p == gtk::glib::home_dir()
        || overlaps(&p, base)
        || overlaps(&p, &db.saves.location(base).dir)
        || db
            .games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
            .any(|g| {
                g.exe.parent().is_some_and(|dir| p.starts_with(dir))
                    || g.install_dir.as_ref().is_some_and(|d| p.starts_with(d))
            })
    {
        return Err("请选择独立的游戏总目录，避开启动器数据、存档备份和单款游戏目录。".into());
    }
    db.config.check_game_disk(&p)?;
    let target = Root::bind(p, false)?;
    if db
        .config
        .roots
        .iter()
        .any(|r| r.id == target.id && r.path != target.path)
    {
        return Err("存放目录的硬盘标记与另一游戏库重复。".into());
    }
    Ok(Some(target))
}

// ctime also changes when the original mtime is restored after a write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    device: u64,
    inode: u64,
    mode: u32,
    size: u64,
    changed: (i64, i64),
    modified: (i64, i64),
}
impl From<&fs::Metadata> for Stamp {
    fn from(m: &fs::Metadata) -> Self {
        Self {
            device: m.dev(),
            inode: m.ino(),
            mode: m.mode(),
            size: m.len(),
            changed: (m.ctime(), m.ctime_nsec()),
            modified: (m.mtime(), m.mtime_nsec()),
        }
    }
}
pub(crate) fn stamp(path: &Path) -> Res<Stamp> {
    path.symlink_metadata()
        .map(|m| Stamp::from(&m))
        .map_err(err)
}

// st_dev alone cannot detect a bind mount of another directory on the
// same filesystem. Never recursively clean a tree containing one.
fn check_mounts(dir: &Path) -> Res<()> {
    let encoded = dir
        .to_str()
        .ok_or("目录编码无效。")?
        .replace('\\', r"\134")
        .replace(' ', r"\040")
        .replace('\n', r"\012")
        .replace('\t', r"\011");
    let mounts = fs::read("/proc/self/mountinfo").map_err(err)?;
    let prefix = encoded.as_bytes();
    if mounts
        .split(|&b| b == b'\n')
        .filter_map(|line| line.split(|&b| b == b' ').nth(4))
        .any(|p| p == prefix || p.strip_prefix(prefix).is_some_and(|s| s.starts_with(b"/")))
    {
        return Err("游戏目录包含挂载点，请单独处理。".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot(BTreeMap<PathBuf, Stamp>);
impl Snapshot {
    fn read(dir: &Path, flush: bool) -> Res<Self> {
        check_mounts(dir)?;
        let mut entries = BTreeMap::new();
        walk(dir, &mut |path, m| {
            if !m.is_file() && !m.is_dir() && !m.is_symlink() {
                return Err("游戏内含特殊文件。".into());
            }
            if flush && !m.is_symlink() {
                sync(path)?;
            }
            entries.insert(
                path.strip_prefix(dir).map_err(err)?.to_owned(),
                Stamp::from(m),
            );
            Ok(())
        })?;
        if flush {
            sync(dir)?;
        }
        Ok(Self(entries))
    }
}
#[derive(Debug, Clone)]
pub struct Source {
    pub path: PathBuf,
    target: Root,
    original: Stamp,
    unpacked: Option<Arc<Snapshot>>,
    preserve: bool,
}
impl Source {
    pub fn target(&self) -> &Root {
        &self.target
    }
    pub fn in_place(&self) -> bool {
        self.path.starts_with(&self.target.path)
    }
    pub fn capture(path: &Path, target: Option<&Root>) -> Res<Option<Self>> {
        let Some(target) = target else {
            return Ok(None);
        };
        let m = path.symlink_metadata().map_err(err)?;
        if !(m.is_dir() || m.is_file()) || path.canonicalize().map_err(err)? != path {
            return Err("自动移动不接受链接，请直接选择实际游戏目录或压缩包。".into());
        }
        Ok(Some(Self {
            path: path.to_owned(),
            target: target.clone(),
            original: Stamp::from(&m),
            unpacked: None,
            preserve: false,
        }))
    }
    pub(crate) fn check(&self) -> Res<()> {
        if self.path.canonicalize().ok().as_ref() != Some(&self.path)
            || stamp(&self.path).ok() != Some(self.original)
        {
            return Err(format!("来源已更改，请重新导入 {}", self.path.display()));
        }
        Ok(())
    }
    pub fn retarget(&mut self, path: &Path, target: &Root) -> Res<()> {
        if self.unpacked.is_some() || path != self.path {
            return Err("请在解压前更改存放目录。".into());
        }
        self.check()?;
        self.target = target.clone();
        Ok(())
    }
    pub(crate) fn preserve(&mut self) {
        self.preserve = true;
    }
    pub fn before_extract(&self, file: &Path) -> Res<()> {
        self.check()?;
        self.target.check()?;
        if self.path != file {
            return Err("来源压缩包已更改。".into());
        }
        Ok(())
    }
    pub fn extracted(&mut self, stage: &Staging) -> Res<()> {
        self.check()?;
        self.target.check()?;
        if stage.path.parent() != Some(&self.target.path) || !stage.current() {
            return Err("临时解压目录已改变。".into());
        }
        self.unpacked = Some(Arc::new(Snapshot::read(&stage.path, true)?));
        Ok(())
    }
}
fn system_dir(p: &Path) -> bool {
    use gtk::glib::{self, UserDirectory::*};
    let home = glib::home_dir();
    home.starts_with(p)
        || p.parent().is_none_or(|parent| parent.parent().is_none())
        || [
            Desktop,
            Documents,
            Downloads,
            Music,
            Pictures,
            PublicShare,
            Templates,
            Videos,
        ]
        .into_iter()
        .filter_map(glib::user_special_dir)
        .any(|d| d.starts_with(p))
        || [
            "Downloads",
            "Documents",
            "Desktop",
            "下载",
            "文档",
            "桌面",
            ".local",
            ".config",
            ".cache",
        ]
        .into_iter()
        .any(|s| home.join(s) == p)
        || [
            "/usr",
            "/etc",
            "/boot",
            "/proc",
            "/sys",
            "/dev",
            "/var/lib",
            "/run/user",
        ]
        .into_iter()
        .any(|s| p.starts_with(s))
}

fn validate_source(base: &Path, db: &Library, src: &Source, moving: Option<&str>) -> Res<()> {
    let p = &src.path;
    db.config.check_game_disk(p)?;
    let cfg = &db.config;
    let uses = |s: &str| Path::new(s).starts_with(p);
    let imported = base.join("imports");
    let legacy = moving.is_some() && p.starts_with(&imported) && p != &imported;
    let reserved = (overlaps(base, p) && !legacy)
        || cfg.game_dir.as_ref().is_some_and(|r| r.path.starts_with(p))
        || overlaps(&db.saves.location(base).dir, p)
        || std::env::current_exe().is_ok_and(|exe| exe.starts_with(p))
        || cfg.archive_dir.starts_with(p)
        || cfg.roots.iter().any(|r| r.path.starts_with(p))
        || [&cfg.wine, &cfg.umu, &cfg.proton].iter().any(|s| uses(s))
        || db
            .games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
            .filter(|g| Some(g.id.as_str()) != moving)
            .any(|g| {
                g.exe.parent().is_some_and(|dir| overlaps(dir, p))
                    || g.install_dir.as_ref().is_some_and(|dir| overlaps(dir, p))
                    || [&g.cover, &g.workdir, &g.prefix]
                        .into_iter()
                        .chain(g.save_dir.iter())
                        .any(|v| !v.as_os_str().is_empty() && overlaps(v, p))
                    || [&g.wine, &g.umu, &g.proton].iter().any(|s| uses(s))
            });
    if reserved
        || src.target.path.starts_with(p)
        || (src.unpacked.is_none()
            && (system_dir(p)
                || [
                    MARK,
                    ".starisle-data",
                    ".starisle-location.json",
                    ".starisle-volume",
                    ".git",
                ]
                .iter()
                .any(|s| p.join(s).exists())
                || p.parent()
                    .and_then(|d| d.metadata().ok())
                    .is_none_or(|m| m.dev() != src.original.device)))
    {
        return Err(format!(
            "不能移动系统目录、游戏总目录或其他游戏正在使用的位置。请为游戏建立独立文件夹。\n{}",
            p.display()
        ));
    }
    Ok(())
}

fn vacant(target: &Path, source: &Source, preferred: Option<&str>) -> Res<PathBuf> {
    let name = if source.unpacked.is_some() {
        source.path.file_stem()
    } else {
        source.path.file_name()
    }
    .and_then(|v| v.to_str())
    .ok_or("来源路径无效")?;
    let name = preferred
        .filter(|n| Path::new(n).file_name() == Some(std::ffi::OsStr::new(n)))
        .unwrap_or(name);
    let name = if name.starts_with('.') || name.is_empty() {
        "游戏"
    } else {
        name
    };
    for i in 1..=10000 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" ({i})")
        };
        let mut keep = name.len().min(255 - suffix.len());
        while !name.is_char_boundary(keep) {
            keep -= 1;
        }
        let dest = target.join(format!("{}{suffix}", &name[..keep]));
        match dest.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(dest),
            Err(e) => return Err(err(e)),
            Ok(_) => {}
        }
    }
    Err("同名目录过多，请调整名称。".into())
}

// The destination is private until the library save. A failed import only
// drops directories created by this operation, never the scanned sources.
struct Removal {
    source: Source,
    original: Option<Snapshot>,
    dest: PathBuf,
    installed: Snapshot,
}
#[derive(Default)]
pub struct Placement {
    staged: Vec<Staging>,
    removals: Vec<Removal>,
}

impl Placement {
    pub fn prepare(
        base: &Path,
        db: &Library,
        items: &mut [Game],
        staged: Vec<Staging>,
    ) -> Res<Self> {
        let mut plan = Self {
            staged,
            removals: Vec::new(),
        };
        // A per-game override must not place another installation inside a
        // folder that this same batch will subsequently remove.
        let moving = items
            .iter()
            .filter_map(|g| g.incoming.as_ref())
            .filter(|s| s.unpacked.is_none() && !s.in_place())
            .map(|s| s.path.as_path())
            .collect::<HashSet<_>>();
        if items
            .iter()
            .filter_map(|g| g.incoming.as_ref())
            .any(|s| s.target.path.ancestors().any(|p| moving.contains(p)))
        {
            return Err("存放目录位于本批将移动的游戏中，请改选独立目录。".into());
        }
        let mut packages = BTreeMap::<PathBuf, Vec<&mut Game>>::new();
        for game in items {
            if let Some((file, _)) = &game.origin {
                packages.entry(file.clone()).or_default().push(game);
                continue;
            }
            let Some(src) = game.incoming.take() else {
                if db.config.game_dir.is_some() {
                    return Err("游戏存放目录已更改，请重新扫描。".into());
                }
                continue;
            };
            src.target.check()?;
            db.config.check_game_disk(&src.target.path)?;
            src.check()?;
            validate_source(base, db, &src, None)?;
            if src.unpacked.is_some()
                || bulk::folder(game)? != src.path
                || !catalog::safe(&src.path, game.exe.strip_prefix(&src.path).map_err(err)?)
            {
                return Err("请重新选择要移动的游戏目录。".into());
            }
            if !src.in_place() {
                let dest = vacant(&src.target.path, &src, None)?;
                plan.copy_folder(game, src, dest)?;
            }
        }
        for (_, games) in packages {
            plan.place_package(base, db, games)?;
        }
        for job in &plan.removals {
            job.source.target.check()?;
        }
        Ok(plan)
    }
    fn place_package(&mut self, base: &Path, db: &Library, mut games: Vec<&mut Game>) -> Res<()> {
        let complete = import::check_package(games.iter().map(|g| &**g))?;
        let stage = self
            .staged
            .iter_mut()
            .find(|s| games[0].exe.starts_with(&s.path))
            .ok_or("找不到原解压目录。")?;
        if !stage.current()
            || games.iter().any(|g| {
                let rel = &g.origin.as_ref().unwrap().1;
                stage.path.join(rel) != g.exe || !catalog::safe(&stage.path, rel)
            })
        {
            return Err("解压结果已变化，请重新导入。".into());
        }
        let old = stage.path.clone();
        if let Some(src) = games[0].incoming.take() {
            src.target.check()?;
            db.config.check_game_disk(&src.target.path)?;
            src.check()?;
            validate_source(base, db, &src, None)?;
            let before = src.unpacked.as_ref().ok_or("压缩包未校验。")?;
            if stage.path.parent() != Some(&src.target.path)
                || Snapshot::read(&stage.path, false)? != **before
            {
                return Err("解压结果已变化，请重新导入。".into());
            }
            let dest = vacant(&src.target.path, &src, None)?;
            sharing::rename(&old, &dest, libc::RENAME_NOREPLACE)?;
            stage.path = dest.clone();
            sync(&src.target.path)?;
            src.check()?;
            if complete && !src.preserve {
                self.removals.push(Removal {
                    installed: (**before).clone(),
                    source: src,
                    original: None,
                    dest,
                });
            }
        } else if db.config.game_dir.is_some() {
            return Err("游戏存放目录已更改，请重新扫描。".into());
        }
        for g in games {
            if old != stage.path {
                repath(g, &old, &stage.path);
                g.origin = None;
                g.incoming = None;
            }
            g.install_dir = Some(
                g.package_member
                    .as_ref()
                    .map_or_else(|| stage.path.clone(), |(dir, _)| stage.path.join(dir)),
            );
            if !g.exe.is_file() {
                return Err("未找到解压后的启动文件。".into());
            }
        }
        Ok(())
    }
    fn copy_folder(&mut self, game: &mut Game, src: Source, dest: PathBuf) -> Res<()> {
        let original = Snapshot::read(&src.path, false)?;
        moves::copy(&src.path, &dest, true)?;
        self.staged.push(Staging::track(dest.clone())?);
        repath(game, &src.path, &dest);
        src.target.check()?;
        src.check()?;
        if !game.exe.is_file() {
            return Err("目标启动文件不可用。".into());
        }
        self.removals.push(Removal {
            installed: Snapshot::read(&dest, false)?,
            source: src,
            original: Some(original),
            dest,
        });
        Ok(())
    }

    // The update dialog can migrate saves into the new copy. Only those
    // entries and their parent directories may have changed since verification.
    pub fn migrated(&mut self, game: &Game, files: &[crate::upgrade::LocalFile]) -> Res<()> {
        if files.is_empty() {
            return Ok(());
        }
        let Some(job) = self
            .removals
            .iter_mut()
            .find(|r| game.exe.starts_with(&r.dest))
        else {
            return Ok(());
        };
        let mut allowed = HashSet::new();
        let prefix = game
            .exe
            .parent()
            .unwrap()
            .strip_prefix(&job.dest)
            .map_err(err)?;
        for f in files {
            let path = prefix.join(&f.path);
            allowed.extend(path.ancestors().map(Path::to_owned));
        }
        let next = Snapshot::read(&job.dest, true)?;
        if job
            .installed
            .0
            .keys()
            .chain(next.0.keys())
            .any(|p| !allowed.contains(p) && next.0.get(p) != job.installed.0.get(p))
        {
            return Err("迁移存档时发现其他文件发生变化。".into());
        }
        job.installed = next;
        Ok(())
    }
    pub fn commit(mut self) -> Cleanup {
        for s in &mut self.staged {
            s.keep();
        }
        Cleanup(self.removals)
    }
}
pub struct Cleanup(Vec<Removal>);
impl Cleanup {
    pub fn run(self) -> Vec<String> {
        self.0
            .into_iter()
            .filter_map(|job| {
                job.remove()
                    .err()
                    .map(|e| format!("{} · {e}", job.source.path.display()))
            })
            .collect()
    }
}

impl Removal {
    fn remove(&self) -> Res<()> {
        self.source.target.check()?;
        let src = &self.source.path;
        self.source.check()?;
        if self.dest.canonicalize().ok().as_ref() != Some(&self.dest)
            || Snapshot::read(&self.dest, false)? != self.installed
        {
            return Err("目标发生变化，未清理来源。".into());
        }
        erase_verified(
            src,
            self.source.original,
            self.original.as_ref(),
            &HashSet::new(),
        )
    }
}

// The reviewed tree is isolated on its own disk. Kept paths and unexpected
// new files never get swept up by a recursive remove.
fn erase_verified(
    src: &Path,
    original: Stamp,
    contents: Option<&Snapshot>,
    keep: &HashSet<PathBuf>,
) -> Res<()> {
    let parent = src.parent().ok_or("来源无效")?;
    let private = parent.join(format!(".starisle-clean-{}", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&private)
        .map_err(err)?;
    let isolated = private.join("source");
    let result = (|| {
        if src.canonicalize().map_err(err)? != src || stamp(src)? != original {
            return Err("来源已替换，未删除。".into());
        }
        sharing::rename(src, &isolated, libc::RENAME_NOREPLACE)?;
        let mut actual = stamp(&isolated)?;
        actual.changed = original.changed;
        if actual != original {
            return Err("来源已替换，未删除。".into());
        }
        let Some(before) = contents else {
            return fs::remove_file(&isolated).map_err(err);
        };
        if Snapshot::read(&isolated, false)? != *before {
            return Err("原目录内容发生变化，未删除。".into());
        }
        // Only unlink verified entries, deepest first. An unexpected addition
        // will prevent removal of its parent instead of being swept up.
        let mut unlinked = HashSet::new();
        for (rel, was) in before.0.iter().rev() {
            if keep.contains(rel) {
                continue;
            }
            let path = isolated.join(rel);
            if was.mode & libc::S_IFMT == libc::S_IFDIR {
                fs::remove_dir(path).map_err(err)?;
            } else {
                let mut current = stamp(&path)?;
                // Unlinking one hard link changes the ctime of the others.
                if !unlinked.insert((was.device, was.inode)) {
                    current.changed = was.changed;
                }
                if current != *was {
                    return Err("原文件已更改，停止清理。".into());
                }
                fs::remove_file(path).map_err(err)?;
            }
        }
        if keep.is_empty() {
            fs::remove_dir(&isolated).map_err(err)?;
        }
        Ok(())
    })();
    if isolated.symlink_metadata().is_ok() {
        if let Err(e) = sharing::rename(&isolated, src, libc::RENAME_NOREPLACE) {
            return Err(format!(
                "清理中断，剩余文件位于 {} · {e}",
                isolated.display()
            ));
        }
    }
    let _ = fs::remove_dir(&private);
    result
}
