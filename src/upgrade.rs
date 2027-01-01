//! A library update changes the active edition, preserving the previous install
//! and its sharing journal under its original id.
use crate::{catalog, launch, model::*};
use std::{
    fs,
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

fn dir(g: &Game) -> &Path {
    g.exe.parent().unwrap_or(Path::new(""))
}
fn read_metadata(d: &Path, p: &Path) -> Option<String> {
    if !catalog::safe(d, p) {
        return None;
    }
    let mut text = String::new();
    fs::File::open(d.join(p))
        .ok()?
        .take(1024 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}
pub(crate) fn internal_title(g: &Game) -> Option<String> {
    let d = dir(g);
    for p in ["www/data/System.json", "data/System.json"] {
        let title = read_metadata(d, Path::new(p))
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|json| json["gameTitle"].as_str().map(str::to_owned));
        if title.is_some() {
            return title;
        }
    }
    let base = g.exe.file_stem()?.to_str()?;
    let text = read_metadata(d, &PathBuf::from(format!("{base}_Data/app.info")))?;
    Some(text.lines().nth(1)?.trim().to_owned())
}
fn split_title(title: &str) -> (String, Option<String>) {
    let (base, number) = crate::game_version::title_parts(title);
    let mut key = base
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>();
    for label in [
        "测试版",
        "正式版",
        "试玩版",
        "体验版",
        "beta",
        "alpha",
        "demo",
        "release",
        "正式",
        "测试",
    ] {
        if let Some(s) = key.strip_suffix(label) {
            key = s.to_string();
            break;
        }
    }
    (key, number)
}
pub(crate) fn useful(s: &str) -> bool {
    !matches!(
        s,
        "" | "game"
            | "games"
            | "游戏"
            | "启动游戏"
            | "启动"
            | "play"
            | "setup"
            | "nw"
            | "main"
            | "launcher"
            | "start"
            | "update"
            | "windows"
            | "win64"
            | "linux"
            | "rpg"
            | "新游戏"
            | "newproject"
            | "project1"
            | "default"
    )
}
pub struct Identity {
    names: Vec<String>,
    exe: String,
    version: Option<String>,
    source: Option<String>,
}
impl Identity {
    pub fn read(g: &Game) -> Self {
        let mut names = vec![];
        let mut version = g.game_version.as_ref().map(|v| v.value.clone());
        let source = g.game_version.as_ref().map(|v| v.source.clone());
        let origin = g
            .origin
            .as_ref()
            .filter(|_| g.package_member.is_none())
            .and_then(|(p, _)| p.file_stem()?.to_str());
        let folder = g
            .install_dir
            .as_deref()
            .unwrap_or_else(|| dir(g))
            .file_name()
            .and_then(|p| p.to_str())
            .filter(|s| Uuid::parse_str(s).is_err());
        for title in [
            origin,
            folder,
            Some(&g.title[..]),
            internal_title(g).as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let (k, v) = split_title(title);
            if useful(&k) && !names.contains(&k) {
                names.push(k)
            }
            if version.is_none() {
                version = v
            }
        }
        let (exe, v) = split_title(g.exe.file_stem().and_then(|s| s.to_str()).unwrap_or(""));
        if version.is_none() {
            version = v
        }
        Self {
            names,
            exe,
            version,
            source,
        }
    }
    pub fn matches(&self, other: &Self) -> bool {
        self.names.iter().any(|s| other.names.contains(s))
            || (useful(&self.exe) && self.exe == other.exe)
    }
    pub fn label(&self) -> String {
        self.version
            .as_ref()
            .map(|v| format!("V{v}"))
            .unwrap_or_else(|| "版本未知".into())
    }
    pub fn source(&self) -> &str {
        self.source.as_deref().unwrap_or(if self.version.is_some() {
            "名称推测"
        } else {
            "无可用版本信息"
        })
    }
    pub fn warning(&self, old: &Self) -> &'static str {
        use crate::game_version::numeric_parts;
        let (Some(a), Some(b)) = (&self.version, &old.version) else {
            return "未能比较版本，请核对来源。";
        };
        if numeric_parts(a) <= numeric_parts(b) {
            "所选版本可能相同或更早，请确认是否继续。"
        } else if self.source.is_none() || old.source.is_none() {
            "含推测版本，请核对游戏和目录。"
        } else {
            "所选文件的版本较新。"
        }
    }
}
#[derive(Clone, Debug)]
pub struct LocalFile {
    pub path: PathBuf,
    pub config: bool,
    pub conflict: bool,
}
pub(crate) fn classify(p: &Path) -> Option<bool> {
    let name = p.file_name()?.to_str()?.to_lowercase();
    let ext = p
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_lowercase();
    let stem = p.file_stem()?.to_str()?.to_lowercase();
    if matches!(
        stem.as_str(),
        "config"
            | "settings"
            | "preferences"
            | "options"
            | "user"
            | "userprefs"
            | "gameusersettings"
            | "persistent"
            | "systemsettings"
    ) && matches!(
        ext.as_str(),
        "ini"
            | "json"
            | "toml"
            | "cfg"
            | "dat"
            | "xml"
            | "sav"
            | "rpgsave"
            | "rmmzsave"
            | "rvdata"
            | "rvdata2"
            | "rxdata"
            | ""
    ) {
        return Some(true);
    }
    if matches!(
        ext.as_str(),
        "sav" | "save" | "rpgsave" | "rmmzsave" | "sol"
    ) || (stem.starts_with("save")
        && matches!(
            ext.as_str(),
            "dat" | "json" | "rvdata" | "rvdata2" | "rxdata" | "bin"
        ))
        || (p.components().count() > 1
            && matches!(
                ext.as_str(),
                "dat"
                    | "json"
                    | "bin"
                    | "rvdata"
                    | "rvdata2"
                    | "rxdata"
                    | "png"
                    | "bak"
                    | "rks"
                    | "slot"
            ))
        || name == "persistent.bak"
    {
        return Some(false);
    }
    None
}
fn collect(base: &Path, rel: &Path, dest: &Path, list: &mut Vec<LocalFile>) -> Res<()> {
    let folder = base.join(rel);
    if folder.is_symlink() {
        return Err(format!("跳过符号链接前请检查存档目录 {}", folder.display()));
    }
    for item in fs::read_dir(&folder).map_err(err)? {
        let item = item.map_err(err)?;
        let ty = item.file_type().map_err(err)?;
        let p = rel.join(item.file_name());
        let name = p.to_string_lossy().to_ascii_lowercase();
        if ty.is_dir()
            && (matches!(
                name.as_str(),
                "www"
                    | "game"
                    | "save"
                    | "saves"
                    | "savedata"
                    | "www/save"
                    | "www/saves"
                    | "game/saves"
                    | "saved"
                    | "saved/savegames"
            ) || (rel.components().count() < 5
                && matches!(name.split('/').next(), Some("save" | "saves" | "savedata"))))
        {
            collect(base, &p, dest, list)?;
        } else if ty.is_file() && !matches!(rel.to_str(), Some("www" | "game" | "saved")) {
            if let Some(config) = classify(&p) {
                if list.len() >= 2000 {
                    return Err("存档条目超过 2000 个，请手动迁移。".into());
                }
                list.push(LocalFile {
                    conflict: dest.join(&p).try_exists().map_err(err)?,
                    path: p,
                    config,
                });
            }
        }
    }
    Ok(())
}
pub fn files(old: &Game, new: &Game) -> Res<Vec<LocalFile>> {
    let mut list = vec![];
    collect(dir(old), Path::new(""), dir(new), &mut list)?;
    list.sort_by_cached_key(|f| (f.config, f.path.clone()));
    Ok(list)
}
#[derive(Default, Clone)]
pub struct Choices {
    pub keep_title: bool,
    pub launcher: bool,
    pub prefix: bool,
    pub local: Vec<LocalFile>,
}

fn carry_stats(old: &Game, new: &mut Game) {
    new.last_play = old.last_play;
    new.seconds = old.seconds;
    new.sessions = old.sessions;
    new.favorite = old.favorite;
    new.tags.clone_from(&old.tags);
    new.collections.clone_from(&old.collections);
}
pub fn switch(current: &mut Game, index: usize) -> Res<()> {
    if current.previous.get(index).is_none_or(|g| !g.exe.is_file()) {
        return Err("找不到该版本的启动文件，请检查硬盘挂载。".into());
    }
    let mut target = current.previous.remove(index);
    carry_stats(current, &mut target);
    target.previous = std::mem::take(&mut current.previous);
    let last = std::mem::replace(current, target);
    current.previous.insert(0, last);
    Ok(())
}
pub fn replace(root: &Path, mut old: Game, mut new: Game, choices: &Choices) -> Game {
    // Change only the library title. The incoming version and its source
    // metadata always belong to the new files.
    if choices.keep_title {
        new.title.clone_from(&old.title);
    }
    let incoming = std::mem::take(&mut new.collections);
    carry_stats(&old, &mut new);
    for name in incoming {
        if !new.collections.contains(&name) {
            new.collections.push(name);
        }
    }
    if choices.launcher {
        if (new.runner == Runner::Native) == (old.runner == Runner::Native) {
            new.runner = old.runner
        }
        new.wine = old.wine.clone();
        new.proton = old.proton.clone();
        new.umu = old.umu.clone();
        new.auto_keep = old.auto_keep;
        new.display = old.display.clone();
        new.args = old.args.clone();
        new.cover = old.cover.clone();
        new.workdir = if let Ok(rel) = old.workdir.strip_prefix(dir(&old)) {
            dir(&new).join(rel)
        } else {
            old.workdir.clone()
        };
        if !new.workdir.is_dir() {
            new.workdir.clear()
        }
    }
    if choices.prefix && new.runner != Runner::Native && old.runner != Runner::Native {
        new.runner = old.runner;
        new.prefix = launch::prefix(root, &old)
    }
    new.integration = Default::default();
    new.previous = std::mem::take(&mut old.previous);
    new.previous.insert(0, old);
    new
}

// Uncommitted migrations roll back on I/O errors or a failed library save.
// A same-name target is backed up outside both game trees before replacement.
#[derive(Default)]
pub struct Migration {
    undo: Vec<(PathBuf, Option<PathBuf>)>,
    created_dirs: Vec<PathBuf>,
    committed: bool,
}
impl Migration {
    pub fn commit(&mut self) {
        self.committed = true
    }
    pub fn copy(&mut self, root: &Path, old: &Game, new: &Game, files: &[LocalFile]) -> Res<()> {
        if files.is_empty() {
            return Ok(());
        }
        let src = dir(old).canonicalize().map_err(err)?;
        let dst = dir(new).canonicalize().map_err(err)?;
        if src.starts_with(&dst) || dst.starts_with(&src) {
            return Err("新旧游戏必须放在相互独立的目录中。".into());
        }
        let backup = root.join("migrations").join(&new.id);
        for f in files {
            let rel = &f.path;
            if !catalog::safe(&src, rel) || classify(rel) != Some(f.config) {
                return Err(format!("源文件发生变化，已停止迁移 {}", rel.display()));
            }
            let mut parent = dst.clone();
            for part in rel.parent().ok_or("无效存档路径")?.components() {
                let Component::Normal(name) = part else {
                    return Err("无效存档目录".into());
                };
                parent.push(name);
                if !parent.try_exists().map_err(err)? {
                    fs::create_dir(&parent).map_err(err)?;
                    self.created_dirs.push(parent.clone())
                }
                if parent.is_symlink() || !parent.is_dir() {
                    return Err("存档目标包含链接或特殊文件。".into());
                }
            }
            let target = dst.join(rel);
            if target.try_exists().map_err(err)? != f.conflict || target.is_symlink() {
                return Err(format!("目标已改变，请重新检查 {}", target.display()));
            }
            let prior = if f.conflict {
                let meta = target.symlink_metadata().map_err(err)?;
                if !meta.is_file() || meta.nlink() != 1 || meta.mode() & 0o111 != 0 {
                    return Err("无法替换链接或可执行文件。".into());
                }
                let path = backup.join(rel);
                fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
                copy_new(&target, &path)?;
                Some(path)
            } else {
                None
            };
            if prior.is_some() {
                let tmp = parent.join(format!(".starisle-{}", Uuid::new_v4()));
                copy_new(&src.join(rel), &tmp)?;
                if let Err(e) = fs::rename(&tmp, &target) {
                    let _ = fs::remove_file(tmp);
                    return Err(err(e));
                }
            } else {
                copy_new(&src.join(rel), &target)?;
            }
            self.undo.push((target, prior));
        }
        Ok(())
    }
}
fn copy_new(from: &Path, to: &Path) -> Res<()> {
    let mut input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(from)
        .map_err(err)?;
    if !input.metadata().map_err(err)?.is_file() {
        return Err("仅能迁移普通文件。".into());
    }
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(err)?;
    if let Err(e) = std::io::copy(&mut input, &mut out)
        .and_then(|_| out.flush())
        .and_then(|_| out.sync_all())
    {
        let _ = fs::remove_file(to);
        return Err(err(e));
    }
    Ok(())
}
impl Drop for Migration {
    fn drop(&mut self) {
        if !self.committed {
            for (target, backup) in self.undo.iter().rev() {
                if let Some(backup) = backup {
                    let tmp = target.with_file_name(format!(".restore-{}", Uuid::new_v4()));
                    if copy_new(backup, &tmp).is_ok() {
                        let _ = fs::rename(tmp, target);
                    }
                } else {
                    let _ = fs::remove_file(target);
                }
            }
            for folder in self.created_dirs.iter().rev() {
                let _ = fs::remove_dir(folder);
            }
        }
    }
}
