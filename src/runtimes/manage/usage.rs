//! Measure allocated blocks once per inode. Never follow a nested symlink.
use super::*;
use std::process::Command;

#[derive(Clone, Copy)]
pub struct Size {
    pub bytes: u64,
    pub entry_only: bool,
}
impl Local {
    pub(crate) fn bundle_root(&self) -> Option<&Path> {
        if self.family == Family::Proton {
            return Some(&self.path);
        }
        if self.owned.is_some() || matches!(self.source, "Lutris" | "Heroic") {
            let parent = self.path.parent()?;
            return if self.family == Family::Wine {
                parent.parent()
            } else {
                Some(parent)
            };
        }
        None
    }
    pub fn measure(&self) -> Res<Size> {
        let mut total = Total::default();
        if let Some(root) = self.bundle_root() {
            let path = root.canonicalize().map_err(err)?;
            if path.parent().is_none() || path == gtk::glib::home_dir() || path == Path::new("/usr")
            {
                return Err("运行器路径范围过大".into());
            }
            total.tree(&path)?;
        } else if self.source == "系统"
            && self.path.starts_with("/usr/bin")
            && package_size(&self.path, &mut total).is_ok()
        {
            // The system package may span /usr/bin, /usr/lib and /usr/share.
        } else {
            let m = self.path.metadata().map_err(err)?;
            return Ok(Size {
                bytes: m.blocks().saturating_mul(512),
                entry_only: true,
            });
        }
        Ok(Size {
            bytes: total.bytes,
            entry_only: false,
        })
    }
}
#[derive(Default)]
struct Total {
    seen: HashSet<(u64, u64)>,
    bytes: u64,
}
impl Total {
    fn add(&mut self, m: &fs::Metadata) {
        if self.seen.insert((m.dev(), m.ino())) {
            self.bytes = self.bytes.saturating_add(m.blocks().saturating_mul(512))
        }
    }
    fn tree(&mut self, path: &Path) -> Res<()> {
        let dev = path.metadata().map_err(err)?.dev();
        let mut dirs = vec![path.to_owned()];
        while let Some(dir) = dirs.pop() {
            let m = dir.symlink_metadata().map_err(err)?;
            if !m.is_dir() || m.dev() != dev {
                return Err("目录变化或存在嵌套挂载。".into());
            }
            if self.seen.contains(&(dev, m.ino())) {
                continue;
            }
            self.add(&m);
            for e in fs::read_dir(dir).map_err(err)? {
                let p = e.map_err(err)?.path();
                let m = p.symlink_metadata().map_err(err)?;
                if m.is_dir() {
                    dirs.push(p)
                } else {
                    self.add(&m)
                }
            }
        }
        Ok(())
    }
}
fn package_size(path: &Path, total: &mut Total) -> Res<()> {
    let owner = Command::new("/usr/bin/pacman")
        .arg("-Qqo")
        .arg(path)
        .output()
        .map_err(err)?;
    if !owner.status.success() {
        return Err("无软件包记录".into());
    }
    let name = String::from_utf8(owner.stdout).map_err(err)?;
    let list = Command::new("/usr/bin/pacman")
        .args(["-Qlq", "--", name.trim()])
        .output()
        .map_err(err)?;
    if !list.status.success() {
        return Err("无法统计软件包".into());
    }
    for p in String::from_utf8(list.stdout)
        .map_err(err)?
        .lines()
        .filter(|p| p.starts_with('/') && !p.ends_with('/'))
    {
        let m = fs::symlink_metadata(p).map_err(err)?;
        if !m.is_dir() {
            total.add(&m)
        }
    }
    if total.seen.is_empty() {
        return Err("空软件包".into());
    }
    Ok(())
}
