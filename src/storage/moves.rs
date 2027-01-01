use super::*;
use gtk::gio::{self, prelude::*};
use std::process::Command;

#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Dir,
    Link(PathBuf),
    File(catalog::Blob, u32),
}
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tree(BTreeMap<PathBuf, Entry>);
pub(super) fn tree(dir: &Path, internal: bool) -> Res<Tree> {
    let mut items = BTreeMap::new();
    walk(dir, &mut |p, m| {
        let rel = p.strip_prefix(dir).map_err(err)?.to_owned();
        let e = if m.is_dir() {
            Entry::Dir
        } else if m.is_file() {
            Entry::File(catalog::pump(p, None)?, m.mode() & 0o777)
        } else if m.is_symlink() {
            let target = fs::read_link(p).map_err(err)?;
            if internal
                && (target.is_absolute() || !p.canonicalize().is_ok_and(|v| v.starts_with(dir)))
            {
                return Err(format!("游戏含外部链接或失效链接 {}", p.display()));
            }
            Entry::Link(target)
        } else {
            return Err(format!(
                "目录中存在特殊文件，请先关闭程序并检查 {}",
                p.display()
            ));
        };
        items.insert(rel, e);
        Ok(())
    })?;
    Ok(Tree(items))
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub(super) fn copy(src: &Path, dst: &Path, internal: bool) -> Res<Tree> {
    if !src.is_absolute()
        || !dst.is_absolute()
        || overlaps(src, dst)
        || dst.try_exists().map_err(err)?
    {
        return Err("目标已存在或与源目录重叠，未覆盖。".into());
    }
    let parent = dst.parent().ok_or("目标无效")?;
    if src.canonicalize().map_err(err)? != src || parent.canonicalize().map_err(err)? != parent {
        return Err("目录包含链接。".into());
    }
    let before = tree(src, internal)?;
    let bytes = before
        .0
        .values()
        .map(|v| match v {
            Entry::File(b, _) => b.size,
            _ => 0,
        })
        .sum::<u64>();
    if volume(parent)?.1 < bytes {
        return Err("目标硬盘可用空间不足。".into());
    }
    let tmp = parent.join(format!(".starisle-copy-{}", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&tmp)
        .map_err(err)?;
    let stage = Stage(tmp);
    let new = stage.0.join("data");
    let result = Command::new("cp")
        .args(["-a", "--reflink=auto", "--"])
        .arg(src)
        .arg(&new)
        .output()
        .map_err(err)?;
    if !result.status.success() {
        return Err(format!(
            "复制失败 {}",
            String::from_utf8_lossy(&result.stderr)
        ));
    }
    if tree(&new, internal)? != before || tree(src, internal)? != before {
        return Err("复制期间文件发生变化或校验失败，保留原目录。".into());
    }
    walk(&new, &mut |p, m| {
        if m.is_file() || m.is_dir() {
            sync(p)
        } else {
            Ok(())
        }
    })?;
    sync(&new)?;
    sharing::rename(&new, dst, libc::RENAME_NOREPLACE)?;
    sync(parent)?;
    Ok(before)
}
pub struct Moved {
    pub game: Game,
    source: PathBuf,
    before: Tree,
}
impl Moved {
    // Only after library.json points to a verified new copy and the user opted in.
    pub fn trash(self) -> Res<()> {
        let dest = managed::bulk::folder(&self.game)?;
        if tree(dest, true)? != self.before || tree(&self.source, true)? != self.before {
            return Err("文件发生变化，原目录仍保留。".into());
        }
        gio::File::for_path(&self.source)
            .trash(gio::Cancellable::NONE)
            .map_err(err)
    }
}
pub fn prepare(base: &Path, db: &Library, id: &str, to: &Root) -> Res<Moved> {
    if !db.config.roots.contains(to) {
        return Err("目标游戏库已更改。".into());
    }
    to.check()?;
    let mut g = db
        .games
        .iter()
        .find(|g| g.id == id)
        .cloned()
        .ok_or("找不到游戏")?;
    let launcher_dir = g.exe.parent().ok_or("目录无效")?.to_owned();
    let old = managed::bulk::folder(&g)?.to_owned();
    let name = old.file_name().ok_or("不能移动磁盘根目录")?;
    let dest = to.path.join(name);
    let all = || {
        db.games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
    };
    if !g.exe.is_file()
        || g.exe.is_symlink()
        || !catalog::safe(&old, g.exe.strip_prefix(&old).map_err(err)?)
        || old.canonicalize().map_err(err)? != old
        || base.starts_with(&old)
        || (old.starts_with(base) && !old.starts_with(base.join("imports")))
        || old == gtk::glib::home_dir()
        || db.config.archive_dir.starts_with(&old)
        || db
            .config
            .game_dir
            .as_ref()
            .is_some_and(|r| r.path.starts_with(&old))
        || [&db.config.proton, &db.config.wine, &db.config.umu]
            .iter()
            .any(|p| Path::new(p).starts_with(&old))
        || db.config.roots.iter().any(|v| v.path.starts_with(&old))
        || all().any(|other| {
            other.id != g.id
                && (other
                    .exe
                    .parent()
                    .is_some_and(|d| overlaps(&old, d) || overlaps(&dest, d))
                    || other
                        .install_dir
                        .as_ref()
                        .is_some_and(|d| overlaps(&old, d) || overlaps(&dest, d))
                    || [&other.proton, &other.wine, &other.umu]
                        .iter()
                        .any(|p| Path::new(p).starts_with(&old))
                    || [&other.prefix, &other.workdir, &other.cover]
                        .into_iter()
                        .chain(other.save_dir.iter())
                        .any(|p| p.starts_with(&old)))
        })
        || overlaps(&db.saves.location(base).dir, &old)
        || dest.try_exists().map_err(err)?
        || overlaps(&old, &dest)
    {
        return Err("源目录不可用、包含其他游戏或与已有目录冲突。请检查路径。".into());
    }
    for root in &db.config.roots {
        if old.starts_with(&root.path) {
            root.check()?
        }
    }
    if sharing::managed(base, &g) {
        sharing::restore(base, &g)?
    }
    let before = copy(&old, &dest, true)?;
    to.check()?;
    repath(&mut g, &old, &dest);
    if !g.exe.is_file() {
        return Err("目标启动文件不可用，原游戏仍然保留。".into());
    }
    g.install_dir = Some(dest);
    g.past_dirs
        .retain(|d| Some(d.as_path()) != g.exe.parent() && d != &launcher_dir);
    g.past_dirs.push(launcher_dir);
    Ok(Moved {
        game: g,
        source: old,
        before,
    })
}
