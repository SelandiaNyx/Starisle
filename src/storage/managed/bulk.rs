//! A reviewed, per-installation move. Copy and verify on a worker, persist
//! one library change, then and only then release the corresponding source.
use super::*;

#[derive(Clone)]
pub struct Candidate {
    id: String,
    exe: PathBuf,
    launcher: Stamp,
    source: Source,
    pub name: String,
    pub history: bool,
    pub bytes: u64,
    pub shared: bool,
}
pub struct Preview {
    pub target: Root,
    pub free: u64,
    pub ready: Vec<Candidate>,
    pub skipped: Vec<String>,
    pub already: usize,
}

// Pre-1.4 archive imports used a unique, launcher-created outer directory.
// Never walk up from a loose executable based on a display name or origin URL.
fn legacy_name(dir: &Path) -> Option<&str> {
    let (stem, suffix) = dir.file_name()?.to_str()?.rsplit_once('-')?;
    (suffix.len() == 32 && Uuid::parse_str(suffix).is_ok() && !stem.is_empty()).then_some(stem)
}
pub(crate) fn folder(g: &Game) -> Res<&Path> {
    let dir = g.exe.parent().ok_or("启动路径无效")?;
    if let Some(root) = g.install_dir.as_deref() {
        if root.is_absolute()
            && g.exe.strip_prefix(root).is_ok_and(|rel| {
                (1..=import::WRAPPED_DEPTH).contains(&rel.components().count())
                    && rel
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
            })
        {
            return Ok(root);
        }
        return Err("安装目录与启动路径不一致，请先检查游戏设置。".into());
    }
    if let Some(parent) = dir
        .parent()
        .filter(|p| g.origin.is_some() && legacy_name(p).is_some())
    {
        return Ok(parent);
    }
    Ok(dir)
}
fn find<'a>(db: &'a Library, id: &str) -> Res<&'a Game> {
    db.games
        .iter()
        .flat_map(|g| std::iter::once(g).chain(&g.previous))
        .find(|g| g.id == id)
        .ok_or_else(|| "库中版本已变化，请重新扫描。".into())
}
fn measure(dir: &Path) -> Res<u64> {
    check_mounts(dir)?;
    let mut bytes = 0u64;
    walk(dir, &mut |p, m| {
        if m.is_file() {
            bytes = bytes.saturating_add(m.len());
        } else if m.is_symlink() {
            if fs::read_link(p).map_err(err)?.is_absolute()
                || !p.canonicalize().is_ok_and(|v| v.starts_with(dir))
            {
                return Err(format!("含外部链接或失效链接 {}", p.display()));
            }
        } else if !m.is_dir() {
            return Err(format!("含特殊文件 {}", p.display()));
        }
        Ok(())
    })?;
    Ok(bytes)
}
impl Preview {
    pub fn scan(base: &Path, db: &Library, target: Root) -> Res<Self> {
        target.check()?;
        db.config.check_game_disk(&target.path)?;
        let free = volume(&target.path)?.1;
        let mut plan = Self {
            target,
            free,
            ready: vec![],
            skipped: vec![],
            already: 0,
        };
        for current in &db.games {
            for g in std::iter::once(current).chain(&current.previous) {
                if g.exe.starts_with(&plan.target.path) {
                    plan.already += 1;
                    continue;
                }
                let history = g.id != current.id;
                let result = (|| -> Res<Candidate> {
                    let dir = folder(g)?;
                    db.config.check_game_disk(dir)?;
                    let source =
                        Source::capture(dir, Some(&plan.target))?.ok_or("无法确认来源。")?;
                    if !g.exe.is_file()
                        || g.exe.is_symlink()
                        || g.exe.canonicalize().map_err(err)? != g.exe
                    {
                        return Err("启动程序不可用或路径包含链接。".into());
                    }
                    validate_source(base, db, &source, Some(&g.id))?;
                    let mut bytes = measure(dir)?;
                    let shared = sharing::managed(base, g);
                    if shared {
                        let mut restore = 0u64;
                        for (src, _) in sharing::mounts(base, g)? {
                            restore = restore.saturating_add(src.metadata().map_err(err)?.len());
                        }
                        if volume(dir)?.1 < restore {
                            return Err("原盘可用空间不足，无法先恢复共享文件。".into());
                        }
                        bytes = bytes.saturating_add(restore);
                    }
                    source.check()?;
                    Ok(Candidate {
                        id: g.id.clone(),
                        exe: g.exe.clone(),
                        launcher: stamp(&g.exe)?,
                        source,
                        name: g.display_title(),
                        history,
                        bytes,
                        shared,
                    })
                })();
                match result {
                    Ok(c) => plan.ready.push(c),
                    Err(e) => plan.skipped.push(format!(
                        "{} · {} · {e}",
                        g.display_title(),
                        g.exe.display()
                    )),
                }
            }
        }
        plan.target.check()?;
        plan.ready.sort_by_key(|c| c.history);
        Ok(plan)
    }
}

impl Candidate {
    pub fn from(&self) -> &Path {
        &self.source.path
    }
    pub fn prepare(self, base: &Path, db: &Library) -> Res<Prepared> {
        let mut src = self.source;
        src.target.check()?;
        db.config.check_game_disk(&src.target.path)?;
        src.check()?;
        let original = find(db, &self.id)?;
        if original.exe != self.exe
            || folder(original)? != src.path
            || stamp(&self.exe)? != self.launcher
            || sharing::managed(base, original) != self.shared
        {
            return Err("游戏或共享状态已改变，请重新扫描。".into());
        }
        validate_source(base, db, &src, Some(&self.id))?;
        if volume(&src.target.path)?.1 < self.bytes {
            return Err("目标硬盘可用空间不足。".into());
        }
        let preferred = if original.origin.is_some() {
            legacy_name(&src.path)
        } else {
            None
        };
        let dest = vacant(&src.target.path, &src, preferred)?;
        check_mounts(&src.path)?;
        if self.shared {
            sharing::restore(base, original)?;
            // Restoring placeholders legitimately changes the directory ctime.
            let after = stamp(&src.path)?;
            if (after.device, after.inode) != (src.original.device, src.original.inode) {
                return Err("恢复共享文件期间源目录发生变化。".into());
            }
            src.original = after;
        }
        let mut placement = Placement::default();
        let mut game = original.clone();
        placement.copy_folder(&mut game, src, dest.clone())?;
        let old = self.exe.parent().ok_or("无效源目录")?.to_owned();
        let new = game.exe.parent().ok_or("无效目标目录")?;
        game.past_dirs.retain(|p| p != new && p != &old);
        game.past_dirs.push(old);
        game.install_dir = Some(dest);
        Ok(Prepared {
            game,
            old_exe: self.exe,
            placement,
        })
    }
}
pub struct Prepared {
    game: Game,
    old_exe: PathBuf,
    placement: Placement,
}
impl Prepared {
    pub fn save(self, base: &Path, db: &mut Library) -> Res<Cleanup> {
        let mut next = db.clone();
        let game = next
            .games
            .iter_mut()
            .find_map(|g| {
                if g.id == self.game.id {
                    Some(g)
                } else {
                    g.previous.iter_mut().find(|v| v.id == self.game.id)
                }
            })
            .ok_or("条目已变化，未切换游戏库。")?;
        if game.exe != self.old_exe || !self.game.exe.is_file() {
            return Err("迁移路径已改变，未切换游戏库。".into());
        }
        let job = &self.placement.removals[0];
        job.source.target.check()?;
        job.source.check()?;
        // Preserve other changes and already migrated historical editions.
        repath(game, &job.source.path, &job.dest);
        game.install_dir = self.game.install_dir;
        game.past_dirs = self.game.past_dirs;
        next.save(base)?;
        *db = next;
        Ok(self.placement.commit())
    }
}
