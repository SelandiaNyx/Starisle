//! Local game roots and storage operations. Scans do not change files.
use crate::{catalog, import, model::*, sharing};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::CString,
    fs::{self, File},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};
use uuid::Uuid;
pub mod clean;
pub mod data;
pub mod dedup;
pub mod managed;
pub mod moves;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Root {
    pub path: PathBuf,
    pub id: Uuid,
    pub watch: bool,
}
const MARK: &str = ".starisle-library";
fn write_new(p: &Path, bytes: &[u8]) -> Res<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(p)
        .map_err(err)?;
    f.write_all(bytes).and_then(|_| f.sync_all()).map_err(err)
}
fn marker(path: &Path) -> Res<Uuid> {
    if !path
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 80)
    {
        return Err("找不到有效的硬盘标记。".into());
    }
    Uuid::parse_str(fs::read_to_string(path).map_err(err)?.trim()).map_err(err)
}
fn sync(p: &Path) -> Res<()> {
    File::open(p).and_then(|f| f.sync_all()).map_err(err)
}
fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
impl Config {
    pub fn check_game_disk(&self, path: &Path) -> Res<()> {
        if let Some(target) = &self.game_dir {
            if path.starts_with(&target.path) {
                target.check()?;
            }
        }
        for r in &self.roots {
            if path.starts_with(&r.path) {
                r.check()?;
            }
        }
        Ok(())
    }
}
impl Root {
    pub fn add(path: &Path, base: &Path, db: &Library) -> Res<Self> {
        let p = path.canonicalize().map_err(err)?;
        if !p.is_dir()
            || p.parent().is_none()
            || p.to_str().is_none()
            || overlaps(base, &p)
            || db.config.roots.iter().any(|v| overlaps(&v.path, &p))
            || p.starts_with(db.saves.location(base).dir)
            || db
                .games
                .iter()
                .flat_map(|g| std::iter::once(g).chain(&g.previous))
                .any(|g| g.exe.parent().is_some_and(|d| p.starts_with(d)))
        {
            return Err("请选择独立的游戏总目录，请勿与其他游戏库或星屿数据目录重叠。".into());
        }
        let root = Self::bind(p, true)?;
        if db.config.roots.iter().any(|r| r.id == root.id) {
            return Err("此游戏库已经登记。".into());
        }
        Ok(root)
    }
    fn bind(p: PathBuf, watch: bool) -> Res<Self> {
        let mark = p.join(MARK);
        let id = if mark.try_exists().map_err(err)? {
            marker(&mark)?
        } else {
            let id = Uuid::new_v4();
            write_new(&mark, id.to_string().as_bytes())?;
            sync(&p)?;
            id
        };
        Ok(Self { path: p, id, watch })
    }
    pub fn check(&self) -> Res<()> {
        if self.path.canonicalize().ok().as_ref() != Some(&self.path)
            || marker(&self.path.join(MARK)).ok() != Some(self.id)
        {
            return Err("硬盘离线或游戏库标记不匹配，请挂载到原位置。".into());
        }
        Ok(())
    }
    pub fn inspect(&self, db: &Library) -> Res<Info> {
        self.check()?;
        let (total, free) = volume(&self.path)?;
        let mut new = vec![];
        if self.watch {
            let known: HashSet<&Path> = db
                .games
                .iter()
                .flat_map(|g| std::iter::once(g).chain(&g.previous))
                .flat_map(|g| {
                    [
                        g.exe.parent(),
                        g.install_dir.as_deref(),
                        g.origin.as_ref().map(|(p, _)| p.as_path()),
                    ]
                    .into_iter()
                    .flatten()
                    .chain(g.past_dirs.iter().map(PathBuf::as_path))
                })
                .collect();
            for e in fs::read_dir(&self.path).map_err(err)? {
                let e = e.map_err(err)?;
                let path = e.path();
                if e.file_name().as_bytes().starts_with(b".") || known.contains(path.as_path()) {
                    continue;
                }
                let ty = e.file_type().map_err(err)?;
                if (ty.is_dir()
                    && import::local_choices(&path)
                        .is_ok_and(|v| v.iter().any(|g| !import::known_game(g, &path, &known))))
                    || (ty.is_file() && import::is_pack(&path))
                {
                    new.push(path)
                }
            }
            new.sort();
        }
        Ok(Info { total, free, new })
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub total: u64,
    pub free: u64,
    pub new: Vec<PathBuf>,
}
pub fn volume(p: &Path) -> Res<(u64, u64)> {
    let name = CString::new(p.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: name lives through statvfs; the result is read only on success.
    let mut v = std::mem::MaybeUninit::uninit();
    if unsafe { libc::statvfs(name.as_ptr(), v.as_mut_ptr()) } != 0 {
        return Err(err(std::io::Error::last_os_error()));
    }
    let v = unsafe { v.assume_init() };
    Ok((
        v.f_blocks.saturating_mul(v.f_frsize),
        v.f_bavail.saturating_mul(v.f_frsize),
    ))
}
// Observed change in free space, one reading per filesystem. This is
// separate from the verified logical bytes, especially on compressed media.
pub struct Meter(Option<BTreeMap<u64, (PathBuf, u64)>>);
impl Meter {
    fn settled_free(path: &Path) -> Option<u64> {
        use std::os::fd::AsRawFd;
        // Btrfs can defer releasing extents until the containing filesystem
        // commits its transaction. Only sample when a write has been approved.
        let fd = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
            .open(path)
            .ok()?;
        // SAFETY: the descriptor is live through syncfs, which takes no pointer.
        if unsafe { libc::syncfs(fd.as_raw_fd()) } != 0 {
            return None;
        }
        Some(volume(path).ok()?.1)
    }
    pub fn start<'a>(paths: impl Iterator<Item = &'a Path>) -> Self {
        let mut disks = BTreeMap::new();
        for path in paths {
            let Some(dev) = path.metadata().ok().map(|m| m.dev()) else {
                return Self(None);
            };
            if let std::collections::btree_map::Entry::Vacant(slot) = disks.entry(dev) {
                let Some(free) = Self::settled_free(path) else {
                    return Self(None);
                };
                slot.insert((path.to_owned(), free));
            }
        }
        Self((!disks.is_empty()).then_some(disks))
    }
    pub fn change(self) -> Option<i64> {
        let mut delta = 0i128;
        for (dev, (path, free)) in self.0? {
            if path.metadata().ok()?.dev() != dev {
                return None;
            }
            delta += Self::settled_free(&path)? as i128 - free as i128;
        }
        delta.try_into().ok()
    }
}
fn walk(dir: &Path, visit: &mut impl FnMut(&Path, &fs::Metadata) -> Res<()>) -> Res<()> {
    let dev = fs::symlink_metadata(dir).map_err(err)?.dev();
    let mut stack = vec![dir.to_owned()];
    while let Some(d) = stack.pop() {
        let m = d.symlink_metadata().map_err(err)?;
        if !m.is_dir() || m.dev() != dev {
            return Err("目录含链接或嵌套挂载，请单独处理。".into());
        }
        for entry in fs::read_dir(&d).map_err(err)? {
            let p = entry.map_err(err)?.path();
            let m = p.symlink_metadata().map_err(err)?;
            if m.dev() != dev {
                return Err("目录包含嵌套的挂载。".into());
            }
            if m.is_dir() {
                stack.push(p.clone())
            }
            visit(&p, &m)?;
        }
    }
    Ok(())
}
#[derive(Default, Clone, Copy)]
pub struct ComponentSpace {
    pub store: Option<u64>,
    pub games: Option<u64>,
}
impl ComponentSpace {
    pub fn read(base: &Path, db: &Library) -> Self {
        fn sum(dir: &Path) -> Option<u64> {
            let mut n = 0u64;
            walk(dir, &mut |_, m| {
                if m.is_file() {
                    n = n.saturating_add(m.len())
                }
                Ok(())
            })
            .ok()?;
            Some(n)
        }
        let objects = catalog::root(base).join("objects");
        let store = if matches!(objects.try_exists(), Ok(false)) {
            Some(0)
        } else {
            sum(&objects)
        };
        let mut roots = HashSet::new();
        let games = db.games.iter().try_fold(0u64, |total, g| {
            let dir = managed::bulk::folder(g).ok()?;
            if dir.parent().is_none()
                || dir == gtk::glib::home_dir()
                || dir.canonicalize().ok()? != dir
            {
                return None;
            }
            db.config.check_game_disk(dir).ok()?;
            if !roots.insert(dir) {
                return Some(total);
            }
            if roots.iter().any(|r| *r != dir && overlaps(r, dir)) {
                return None;
            }
            total.checked_add(sum(dir)?)
        });
        Self { store, games }
    }
    pub fn net(&self, reclaimed: u64) -> Option<i64> {
        (reclaimed as i128 - self.store? as i128).try_into().ok()
    }
}
#[derive(Default, Clone)]
pub struct Usage {
    pub games: BTreeMap<String, Res<u64>>,
    pub stores: Vec<(String, Res<u64>)>,
}
pub fn measure(base: &Path, db: &Library) -> Usage {
    let bytes = |d: &Path| -> Res<u64> {
        let mut size = 0;
        walk(d, &mut |_, m| {
            if m.is_file() {
                size += m.len()
            }
            Ok(())
        })?;
        Ok(size)
    };
    let mut usage = Usage::default();
    for g in &db.games {
        usage.games.insert(
            g.id.clone(),
            db.config
                .check_game_disk(&g.exe)
                .and_then(|_| managed::bulk::folder(g).and_then(bytes)),
        );
    }
    for (folder, name) in [
        ("components", "组件仓库"),
        ("runners", "运行器与缓存"),
        ("prefixes", "运行前缀"),
        ("save-backups", "默认存档备份"),
        ("logs", "启动日志"),
    ] {
        let p = base.join(folder);
        let count = if matches!(p.try_exists(), Ok(false)) {
            Ok(0)
        } else {
            bytes(&p)
        };
        usage.stores.push((name.to_string(), count))
    }
    if let Some(loc) = &db.saves.location {
        usage.stores.push((
            "当前外部备份".into(),
            loc.check().and_then(|_| bytes(&loc.dir)),
        ))
    }
    usage
}
pub fn rebase(p: &mut PathBuf, old: &Path, new: &Path) {
    if let Ok(rel) = p.strip_prefix(old) {
        *p = if rel.as_os_str().is_empty() {
            new.to_owned()
        } else {
            new.join(rel)
        }
    }
}
fn rebase_text(s: &mut String, old: &Path, new: &Path) {
    if let Ok(rel) = Path::new(s).strip_prefix(old) {
        *s = new.join(rel).to_string_lossy().into_owned()
    }
}
fn repath(g: &mut Game, old: &Path, new: &Path) {
    for p in [&mut g.exe, &mut g.cover, &mut g.workdir, &mut g.prefix]
        .into_iter()
        .chain(g.save_dir.iter_mut())
    {
        rebase(p, old, new)
    }
    for s in [&mut g.wine, &mut g.proton, &mut g.umu] {
        rebase_text(s, old, new)
    }
    if let Some(dir) = &mut g.install_dir {
        rebase(dir, old, new);
        if !g.exe.starts_with(&*dir) {
            g.install_dir = None;
        }
    }
    if let Some((src, _)) = &mut g.origin {
        rebase(src, old, new)
    }
    if let Some(choice) = &mut g.last_good {
        for s in [&mut choice.wine, &mut choice.proton, &mut choice.umu] {
            rebase_text(s, old, new)
        }
    }
}
