//! Explicit, single-import authorization. Nothing is queued on disk.
//! The library and component manifests must be durable before reclaim starts.
use super::*;
use crate::storage::{dedup, managed::bulk::folder, Meter};

#[derive(Default)]
pub struct Batch {
    indexed: Vec<Game>,
    pub warnings: Vec<String>,
}
fn safe_target(base: &Path, db: &Library, g: &Game) -> Res<()> {
    db.config.check_game_disk(&g.exe)?;
    let path = folder(g)?;
    if !g.exe.is_file()
        || g.exe.canonicalize().map_err(err)? != g.exe
        || managed(base, g)
        || path.parent().is_none()
        || path == gtk::glib::home_dir()
        || base.starts_with(path)
    {
        return Err("位置不可用或已由其他共享清单管理。".into());
    }
    for other in db
        .games
        .iter()
        .flat_map(|v| std::iter::once(v).chain(&v.previous))
    {
        if other.id == g.id {
            continue;
        }
        if let Some(other) = folder(other).ok().or_else(|| other.exe.parent()) {
            if other.starts_with(path) || path.starts_with(other) {
                return Err("与其他游戏或历史版本的目录重叠，未自动处理。".into());
            }
        }
    }
    Ok(())
}
pub fn prepare(base: &Path, db: &Library, ids: &HashSet<String>) -> Batch {
    let mut batch = Batch::default();
    for g in db.games.iter().filter(|g| ids.contains(&g.id)) {
        let mut game = g.clone();
        match safe_target(base, db, g).and_then(|_| catalog::index(base, &mut game)) {
            Ok(()) => batch.indexed.push(game),
            Err(e) => batch.warnings.push(format!("{} · {e}", g.title)),
        }
    }
    batch
}
impl Batch {
    pub fn empty(&self) -> bool {
        self.indexed.is_empty()
    }
    // Only save refreshed engine data, never a stale copy of the library.
    pub fn register(&self, db: &mut Library) {
        for item in &self.indexed {
            if let Some(game) = db.games.iter_mut().find(|g| current(g, item)) {
                game.engine.clone_from(&item.engine);
                game.integration
                    .detected
                    .clone_from(&item.integration.detected);
                game.integration.probe_revision = item.integration.probe_revision;
                game.integration.scanned = true;
            }
        }
    }
}
fn current(g: &Game, item: &Game) -> bool {
    g.id == item.id && g.exe == item.exe && g.install_dir == item.install_dir
}
#[derive(Default)]
pub struct Summary {
    pub components: usize,
    pub change: Option<i64>,
    pub duplicates: Option<dedup::Outcome>,
    pub warnings: Vec<String>,
}
pub fn run(base: &Path, batch: Batch) -> Res<Summary> {
    // Re-read committed state rather than relying on the temporary import.
    let db = Library::load(base)?;
    if db.version < 3 {
        return Err("游戏库尚未启用共享，原件保留。".into());
    }
    let mut out = Summary {
        warnings: batch.warnings,
        ..Default::default()
    };
    let mut targets = HashSet::new();
    let meter = Meter::start(batch.indexed.iter().filter_map(|g| g.exe.parent()));
    for item in batch.indexed {
        let result = (|| -> Res<()> {
            let g = db
                .games
                .iter()
                .find(|g| current(g, &item))
                .ok_or("游戏目录已改变")?;
            safe_target(base, &db, g)?;
            if !g.integration.scanned
                || !g
                    .integration
                    .detected
                    .iter()
                    .map(|p| &p.manifest_id)
                    .eq(item.integration.detected.iter().map(|p| &p.manifest_id))
            {
                return Err("组件信息已改变，未处理".into());
            }
            let plan = inspect(base, g, &db.games)?;
            if !plan.files.is_empty() {
                reclaim(base, &db.games, g, &plan)?;
                out.components += 1;
            }
            if plan.skipped > 0 {
                out.warnings.push(format!(
                    "{} · {} 个组件文件未通过检查，已跳过。",
                    g.title, plan.skipped
                ))
            }
            targets.insert(g.id.clone());
            Ok(())
        })();
        if let Err(e) = result {
            out.warnings.push(format!("{} · {e}", item.title))
        }
    }
    if out.components > 0 {
        out.change = meter.change()
    }
    if !targets.is_empty() {
        let pr = dedup::Progress::default();
        let result = dedup::imported(&db, &targets, &pr).and_then(|plan| {
            plan.validate_library(&db)?;
            if !plan.pairs.is_empty() {
                let result = dedup::run(&plan, &pr);
                if result.failed > 0 {
                    out.warnings.push(result.message())
                }
                out.duplicates = Some(result);
            }
            Ok(())
        });
        if let Err(e) = result {
            out.warnings.push(format!("整文件去重未完成 · {e}"))
        }
    }
    Ok(out)
}
