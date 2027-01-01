//! The per-game journal is published and synced before the first exchange.
//! Original objects never become writable through the game's directory.
pub mod automatic;
use crate::{
    catalog::{self, Blob},
    model::*,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::CString,
    fs::{self, File, FileTimes, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Item {
    pub rel: PathBuf,
    pub blob: Blob,
    pub component: String,
    inode: u64,
    mode: u32,
    modified: (i64, i64),
    marker: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Plan {
    pub id: String,
    exe: PathBuf,
    pub files: Vec<Item>,
    pub skipped: usize,
}
impl Plan {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.blob.size).sum()
    }
    fn path(&self, i: &Item) -> PathBuf {
        self.exe.parent().unwrap().join(&i.rel)
    }
    fn scratch(&self, i: &Item) -> PathBuf {
        self.path(i)
            .with_file_name(format!(".starisle-{}-{}", self.id, i.marker))
    }
}
#[derive(Clone)]
pub struct Report {
    pub game: Game,
    pub shared: bool,
    pub plan: Res<Plan>,
}
pub(crate) fn journal(base: &Path, g: &Game) -> PathBuf {
    base.join("shares").join(format!("{}.json", g.id))
}
pub fn managed(base: &Path, g: &Game) -> bool {
    journal(base, g).try_exists().unwrap_or(true)
}
fn object(base: &Path, b: &Blob) -> Res<PathBuf> {
    let root = catalog::root(base);
    let rel = Path::new("objects").join(&b.hash);
    if b.hash.len() != 64
        || !b.hash.bytes().all(|x| x.is_ascii_hexdigit())
        || !catalog::safe(&root, &rel)
    {
        return Err("仓库文件缺失，请检查公共仓库。".into());
    }
    let path = root.join(rel);
    catalog::check_blob(&path, b)?;
    Ok(path)
}
fn eligible(path: &Path, b: &Blob) -> Res<fs::Metadata> {
    let m = fs::symlink_metadata(path).map_err(err)?;
    let name = CString::new(path.as_os_str().as_bytes()).map_err(err)?;
    // Preserve hard links, files with extra metadata, foreign ownership and special mode bits.
    if !m.is_file()
        || m.nlink() != 1
        || m.len() == 0
        || m.mode() & 0o7000 != 0
        || m.uid() != unsafe { libc::geteuid() }
        || m.gid() != unsafe { libc::getegid() }
        || unsafe { libc::llistxattr(name.as_ptr(), std::ptr::null_mut(), 0) } != 0
    {
        return Err("不符合回收条件".into());
    }
    catalog::check_blob(path, b)?;
    Ok(m)
}
fn dir(g: &Game) -> Res<&Path> {
    let d = g
        .exe
        .parent()
        .filter(|d| d.is_absolute())
        .ok_or("游戏路径无效")?;
    if !d.is_dir() || d.canonicalize().map_err(err)? != d {
        return Err("硬盘离线或路径包含链接".into());
    }
    Ok(d)
}
fn inspect(base: &Path, g: &Game, games: &[Game]) -> Res<Plan> {
    let d = dir(g)?;
    if !g.exe.is_file() || g.exe.is_symlink() {
        return Err("启动程序不可用".into());
    }
    if games
        .iter()
        .any(|v| v.id != g.id && v.exe.parent() == Some(d))
    {
        return Err("多个启动项共用这个目录，已跳过".into());
    }
    if g.integration.storage_manifest.is_some() {
        return Err("已有其他存储清单".into());
    }
    let mut seen = HashSet::new();
    let mut plan = Plan {
        id: g.id.clone(),
        exe: g.exe.clone(),
        files: vec![],
        skipped: 0,
    };
    for c in &g.integration.detected {
        let m =
            catalog::manifest(base, &c.manifest_id).map_err(|_| "清单校验失败，请重新扫描组件")?;
        if m.name != c.name || m.version != c.version {
            return Err("游戏组件清单有变化".into());
        }
        for (slot, blob) in m.files {
            let rel = if slot == "@player" && m.name == "NW.js" {
                PathBuf::from(g.exe.file_name().ok_or("启动程序路径无效")?)
            } else {
                PathBuf::from(slot)
            };
            if !seen.insert(rel.clone()) {
                continue;
            }
            let path = d.join(&rel);
            if !catalog::safe(d, &rel)
                || path.starts_with(base.join("components"))
                || games
                    .iter()
                    .any(|other| other.id != g.id && other.exe == path)
            {
                plan.skipped += 1;
                continue;
            }
            let Ok(meta) = eligible(&path, &blob) else {
                plan.skipped += 1;
                continue;
            };
            if object(base, &blob).is_err() {
                plan.skipped += 1;
                continue;
            }
            plan.files.push(Item {
                rel,
                blob,
                component: format!("{} {}", c.name, c.version),
                inode: meta.ino(),
                mode: meta.mode() & 0o777,
                modified: (meta.mtime(), meta.mtime_nsec()),
                marker: 0,
            });
        }
    }
    Ok(plan)
}
pub fn scan(base: &Path, games: &[Game]) -> Vec<Report> {
    games
        .iter()
        .map(|g| {
            let shared = managed(base, g);
            let plan = if shared {
                load(base, g).and_then(|plan| {
                    checked_mounts(base, &plan)?;
                    Ok(plan)
                })
            } else {
                inspect(base, g, games)
            };
            Report {
                game: g.clone(),
                plan,
                shared,
            }
        })
        .collect()
}
fn sync_dir(d: &Path) -> Res<()> {
    File::open(d).and_then(|f| f.sync_all()).map_err(err)
}
fn publish(base: &Path, g: &Game, p: &Plan) -> Res<()> {
    let to = journal(base, g);
    let d = to.parent().unwrap();
    fs::create_dir_all(d).map_err(err)?;
    sync_dir(base)?;
    let bytes = serde_json::to_vec(p).map_err(err)?;
    let tmp = d.join(format!(".{}.tmp", Uuid::new_v4()));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(err)?;
    let result = (|| {
        writeln!(f, "{}", catalog::fingerprint(&bytes)).map_err(err)?;
        f.write_all(&bytes)
            .and_then(|_| f.sync_all())
            .map_err(err)?;
        rename(&tmp, &to, libc::RENAME_NOREPLACE)?;
        sync_dir(d)
    })();
    let _ = fs::remove_file(tmp);
    result
}
pub(crate) fn load(base: &Path, g: &Game) -> Res<Plan> {
    let path = journal(base, g);
    if path.is_symlink() {
        return Err("恢复清单路径不安全".into());
    }
    let raw = fs::read_to_string(path).map_err(err)?;
    let (hash, data) = raw.split_once('\n').ok_or("恢复清单不完整")?;
    if catalog::fingerprint(data.as_bytes()) != hash {
        return Err("恢复清单校验失败".into());
    }
    let plan: Plan = serde_json::from_str(data).map_err(err)?;
    if plan.id != g.id || plan.exe != g.exe || plan.files.is_empty() {
        return Err("恢复清单与游戏不匹配".into());
    }
    let root = dir(g)?;
    for f in &plan.files {
        if f.marker == 0
            || f.blob.size == 0
            || f.mode > 0o777
            || f.rel
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || plan
                .path(f)
                .parent()
                .and_then(|p| p.canonicalize().ok())
                .as_deref()
                != plan.path(f).parent()
            || !plan.path(f).starts_with(root)
        {
            return Err("恢复路径已变化，请检查原磁盘。".into());
        }
    }
    Ok(plan)
}
fn marker(path: &Path, f: &Item) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        m.is_file()
            && m.nlink() == 1
            && m.len() == 0
            && m.ino() == f.marker
            && m.mode() & 0o222 == 0
    })
}
fn checked_mounts(base: &Path, p: &Plan) -> Res<Vec<(PathBuf, PathBuf)>> {
    let mut paths = vec![];
    for f in &p.files {
        let dest = p.path(f);
        let src = object(base, &f.blob)
            .map_err(|_| format!("仓库文件损坏或缺失 · {}", f.rel.display()))?;
        if marker(&dest, f) {
            paths.push((src, dest));
        } else if catalog::check_blob(&dest, &f.blob).is_err() {
            return Err(format!("文件已变化，未覆盖 · {}", f.rel.display()));
        }
    }
    Ok(paths)
}
pub fn mounts(base: &Path, g: &Game) -> Res<Vec<(PathBuf, PathBuf)>> {
    if managed(base, g) {
        checked_mounts(base, &load(base, g)?)
    } else {
        Ok(vec![])
    }
}
pub(crate) fn rename(a: &Path, b: &Path, flags: u32) -> Res<()> {
    let a = CString::new(a.as_os_str().as_bytes()).map_err(err)?;
    let b = CString::new(b.as_os_str().as_bytes()).map_err(err)?;
    // Paths live through the syscall. Exchange never creates a missing-name interval.
    if unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            flags,
        )
    } != 0
    {
        return Err(err(std::io::Error::last_os_error()));
    }
    Ok(())
}
fn unchanged(path: &Path, f: &Item) -> bool {
    eligible(path, &f.blob).is_ok_and(|m| {
        m.ino() == f.inode
            && m.mode() & 0o777 == f.mode
            && (m.mtime(), m.mtime_nsec()) == f.modified
    })
}
fn preflight(base: &Path, p: &Plan) -> Res<()> {
    let mut cmd = Command::new(crate::launch::find("bwrap").ok_or("回收前需安装 bubblewrap")?);
    cmd.args(["--dev-bind", "/", "/"]);
    for f in &p.files {
        cmd.arg("--ro-bind")
            .arg(object(base, &f.blob)?)
            .arg(p.path(f));
    }
    let status = cmd.args(["--", "/usr/bin/true"]).status().map_err(err)?;
    if !status.success() {
        return Err("只读挂载预检失败，已取消回收。".into());
    }
    Ok(())
}
pub fn reclaim(base: &Path, db: &[Game], g: &Game, approved: &Plan) -> Res<()> {
    if managed(base, g)
        || approved.files.is_empty()
        || !db.iter().any(|v| v.id == g.id && v.exe == g.exe)
    {
        return Err("游戏状态变化，请重新扫描".into());
    }
    let mut p = inspect(base, g, db)?;
    if &p != approved {
        return Err("文件已变化，请重新扫描并确认。".into());
    }
    preflight(base, &p)?;
    // The repository can be on a different disk from this game.
    sync_dir(&catalog::root(base).join("objects"))?;
    sync_dir(&catalog::root(base).join("manifests"))?;
    sync_dir(&catalog::root(base))?;
    let mut made = vec![];
    let prep = (|| {
        for f in &mut p.files {
            let d = g.exe.parent().unwrap().join(&f.rel);
            let tmp = d.with_file_name(format!(".starisle-{}", Uuid::new_v4()));
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o400 | (f.mode & 0o111))
                .open(&tmp)
                .map_err(err)?;
            made.push(tmp.clone());
            f.marker = file.metadata().map_err(err)?.ino();
            file.sync_all().map_err(err)?;
            let stage = d.with_file_name(format!(".starisle-{}-{}", g.id, f.marker));
            rename(&tmp, &stage, libc::RENAME_NOREPLACE)?;
            *made.last_mut().unwrap() = stage;
            sync_dir(d.parent().unwrap())?;
        }
        publish(base, g, &p)
    })();
    if let Err(e) = prep {
        for path in made {
            let _ = fs::remove_file(path);
        }
        return Err(e);
    }
    let apply = (|| -> Res<()> {
        for f in &p.files {
            let path = p.path(f);
            let scratch = p.scratch(f);
            let d = path.parent().unwrap();
            if !marker(&scratch, f) || !unchanged(&path, f) {
                return Err("原文件发生变化".into());
            }
            rename(&scratch, &path, libc::RENAME_EXCHANGE)?;
            if !unchanged(&scratch, f) || !marker(&path, f) {
                let _ = rename(&scratch, &path, libc::RENAME_EXCHANGE);
                return Err("交换期间文件发生变化".into());
            }
            sync_dir(d)?;
        }
        // Drop originals only after all replacement paths and objects are verified.
        if checked_mounts(base, &p)?.len() != p.files.len() {
            return Err("挂载检查失败".into());
        }
        preflight(base, &p)?;
        for f in &p.files {
            let scratch = p.scratch(f);
            if !unchanged(&scratch, f) {
                return Err("原文件发生变化".into());
            }
            fs::remove_file(&scratch).map_err(err)?;
            sync_dir(scratch.parent().unwrap())?;
        }
        Ok(())
    })();
    if let Err(e) = apply {
        return match restore(base, g) {
            Ok(()) => Err(format!("回收已撤销 · {e}")),
            Err(other) => Err(format!("回收中断，已保留恢复清单 · {e} · {other}")),
        };
    }
    Ok(())
}
fn filetime((secs, nanos): (i64, i64)) -> Res<SystemTime> {
    let raw = secs as i128 * 1_000_000_000 + nanos as i128;
    let d = Duration::from_nanos(raw.unsigned_abs().try_into().map_err(err)?);
    if raw < 0 {
        UNIX_EPOCH.checked_sub(d)
    } else {
        UNIX_EPOCH.checked_add(d)
    }
    .ok_or_else(|| "修改时间无效".into())
}
pub fn restore(base: &Path, g: &Game) -> Res<()> {
    let p = load(base, g)?;
    // Detect conflicts first. Never replace an update, a save, or a link.
    for f in &p.files {
        let dest = p.path(f);
        let scratch = p.scratch(f);
        if fs::symlink_metadata(&dest).is_ok()
            && !marker(&dest, f)
            && catalog::check_blob(&dest, &f.blob).is_err()
        {
            return Err(format!("原路径已有其他内容，未覆盖 · {}", f.rel.display()));
        }
        if scratch.try_exists().map_err(err)? && !marker(&scratch, f) && !unchanged(&scratch, f) {
            return Err(format!("暂存文件已变化，已保留 · {}", f.rel.display()));
        }
        if !unchanged(&scratch, f) && catalog::check_blob(&dest, &f.blob).is_err() {
            object(base, &f.blob)?;
        }
    }
    for f in &p.files {
        let dest = p.path(f);
        let scratch = p.scratch(f);
        let d = dest.parent().unwrap();
        if marker(&dest, f) || !dest.try_exists().map_err(err)? {
            let tmp = if unchanged(&scratch, f) {
                scratch.clone()
            } else {
                let tmp = d.join(format!(".restore-{}", Uuid::new_v4()));
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)
                    .map_err(err)?;
                let copy = (|| -> Res<()> {
                    let mut src = File::open(object(base, &f.blob)?).map_err(err)?;
                    std::io::copy(&mut src, &mut file).map_err(err)?;
                    file.set_permissions(fs::Permissions::from_mode(f.mode))
                        .map_err(err)?;
                    file.set_times(FileTimes::new().set_modified(filetime(f.modified)?))
                        .map_err(err)?;
                    file.sync_all().map_err(err)?;
                    catalog::check_blob(&tmp, &f.blob)
                })();
                if let Err(e) = copy {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                tmp
            };
            if dest.try_exists().map_err(err)? {
                rename(&tmp, &dest, libc::RENAME_EXCHANGE)?;
                if !marker(&tmp, f) {
                    let _ = rename(&tmp, &dest, libc::RENAME_EXCHANGE);
                    return Err("目标文件冲突，恢复中止".into());
                }
                fs::remove_file(tmp).map_err(err)?;
            } else {
                rename(&tmp, &dest, libc::RENAME_NOREPLACE)?;
            }
        }
        catalog::check_blob(&dest, &f.blob)?;
        if marker(&scratch, f) {
            fs::remove_file(scratch).map_err(err)?;
        }
        sync_dir(d)?;
    }
    let record = journal(base, g);
    fs::remove_file(&record).map_err(err)?;
    sync_dir(record.parent().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interruption_between_exchanges_is_recoverable() {
        let root = std::env::temp_dir().join(format!("starisle-crash-test-{}", Uuid::new_v4()));
        let d = root.join("sample");
        fs::create_dir_all(d.join("js")).unwrap();
        let exe = d.join("Game.exe");
        fs::write(&exe, b"MZ").unwrap();
        let mut g = crate::import::candidate(&exe, true).unwrap();
        for file in ["rpg_core.js", "rpg_objects.js"] {
            fs::write(d.join("js").join(file), file.as_bytes()).unwrap()
        }
        g.integration.detected = catalog::extract(&root, &g).unwrap();
        let mut p = inspect(&root, &g, std::slice::from_ref(&g)).unwrap();
        assert_eq!(p.files.len(), 2);
        for idx in 0..p.files.len() {
            let tmp = d.join(format!("tmp{idx}"));
            let f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o400)
                .open(&tmp)
                .unwrap();
            p.files[idx].marker = f.metadata().unwrap().ino();
            fs::rename(&tmp, p.scratch(&p.files[idx])).unwrap()
        }
        publish(&root, &g, &p).unwrap();
        let first = &p.files[0];
        rename(&p.scratch(first), &p.path(first), libc::RENAME_EXCHANGE).unwrap();
        assert_eq!(mounts(&root, &g).unwrap().len(), 1);
        restore(&root, &g).unwrap();
        for item in &p.files {
            assert!(!p.scratch(item).exists());
            assert!(unchanged(&p.path(item), item));
        }
        assert!(!managed(&root, &g));
        fs::remove_dir_all(root).unwrap();
    }
}
