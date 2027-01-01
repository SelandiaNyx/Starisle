//! The confirmation screen and the final check use the same reference graph.
//! Nothing enters the trash until the complete new library has been saved.
use super::{
    inventory::{self, Choice, Local},
    Family,
};
use crate::{launch, model::*};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
#[cfg(test)]
mod tests;
pub mod usage;

pub const FAMILIES: [Family; 3] = [Family::Proton, Family::Wine, Family::Umu];
type Sessions = HashMap<String, Choice>;

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct History {
    pub first_seen: u64,
    pub last_used: u64,
}
impl History {
    pub fn idle(&self, days: u64, at: u64) -> bool {
        let since = self.last_used.max(self.first_seen);
        since > 0 && at.saturating_sub(since) >= days.saturating_mul(86400)
    }
}
pub fn observe(db: &mut Library, items: &[Local], at: u64) -> bool {
    let n = db.runtime_history.len();
    for item in items {
        if item.path.to_str().is_some() {
            db.runtime_history
                .entry(item.path.clone())
                .or_insert(History {
                    first_seen: at,
                    last_used: 0,
                });
        }
    }
    n != db.runtime_history.len()
}
pub fn record(db: &mut Library, items: &[Local], choice: &Choice, at: u64) {
    for item in items {
        if item.path.to_str().is_some() && item.matches(choice.get(item.family)) {
            let h = db
                .runtime_history
                .entry(item.path.clone())
                .or_insert(History {
                    first_seen: at,
                    last_used: 0,
                });
            h.last_used = at;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub item: Local,
    dir: PathBuf,
    // Protect against an installation replaced after the user saw the preview.
    id: (u64, u64, i64, i64),
    entry_id: (u64, u64),
}
impl Version {
    fn read(root: &Path, item: &Local) -> Res<Self> {
        let kind = item.owned.ok_or("只能卸载星屿管理的版本。")?;
        let dir = kind.folder(root).join(&item.label);
        let expected = root
            .canonicalize()
            .map_err(err)?
            .join("runners")
            .join(kind.name())
            .join(&item.label);
        if kind.family() != item.family
            || dir.parent() != Some(kind.folder(root).as_path())
            || kind.family().setting(&dir) != item.path
            || !kind.valid(&dir)
            || dir.canonicalize().map_err(err)? != expected
        {
            return Err("运行器目录或入口已变化，请刷新本机。".into());
        }
        let m = fs::symlink_metadata(&dir).map_err(err)?;
        let bin = dir.join(item.family.entry()).metadata().map_err(err)?;
        Ok(Self {
            item: item.clone(),
            dir,
            id: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
            entry_id: (bin.dev(), bin.ino()),
        })
    }
    fn contains(&self, path: &Path) -> bool {
        path.is_absolute()
            && (path.starts_with(&self.dir)
                || path.canonicalize().is_ok_and(|p| p.starts_with(&self.dir)))
    }
    pub fn trash(&self, root: &Path) -> Res<()> {
        use gtk::gio::{self, prelude::*};
        crate::storage::data::ensure_active(root)?;
        if Self::read(root, &self.item)? != *self {
            return Err("目录已变化，保留该版本。".into());
        }
        gio::File::for_path(&self.dir)
            .trash(gio::Cancellable::NONE)
            .map_err(err)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impact {
    pub family: Family,
    pub default: bool,
    pub games: Vec<String>,
    pub history: Vec<String>,
    pub last_good: Vec<String>,
    pub targets: Vec<Local>,
    pub needs_target: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub items: Vec<Version>,
    pub groups: Vec<Impact>,
}

fn field(g: &Game, f: Family) -> &str {
    match f {
        Family::Wine => &g.wine,
        Family::Proton => &g.proton,
        Family::Umu => &g.umu,
    }
}
fn set_field(g: &mut Game, f: Family, path: &str) {
    let dest = match f {
        Family::Wine => &mut g.wine,
        Family::Proton => &mut g.proton,
        Family::Umu => &mut g.umu,
    };
    path.clone_into(dest)
}
fn affected(items: &[Version], f: Family, value: &str) -> bool {
    items
        .iter()
        .any(|v| v.item.family == f && v.item.matches(value))
}
fn is_target(items: &[Version], local: &Local) -> bool {
    let bin = if local.family == Family::Proton {
        local.path.join("proton")
    } else {
        local.path.clone()
    };
    local.path.to_str().is_some()
        && launch::executable(&bin)
        && !items
            .iter()
            .any(|v| v.contains(&local.path) || v.contains(&bin))
}

impl Plan {
    pub fn preview(
        root: &Path,
        db: &Library,
        live: &Sessions,
        selected: &HashSet<PathBuf>,
    ) -> Res<Self> {
        crate::storage::data::ensure_active(root)?;
        let local = inventory::discover(root, db);
        let mut items = local
            .iter()
            .filter(|v| selected.contains(&v.path))
            .map(|v| Version::read(root, v))
            .collect::<Res<Vec<_>>>()?;
        if items.len() != selected.len() || items.is_empty() {
            return Err("选择的版本已变化，请刷新本机后重试。".into());
        }
        items.sort_by(|a, b| a.dir.cmp(&b.dir));
        for v in &items {
            if live.values().any(|c| {
                v.item.matches(c.get(v.item.family))
                    || FAMILIES.iter().any(|f| v.contains(Path::new(c.get(*f))))
            }) {
                return Err(format!("{} 正在运行，请先退出使用它的游戏。", v.item.label));
            }
            // Do not trash a runner if the user put a game, prefix or another tool inside it.
            let conflict = |p: &Path| v.contains(p);
            if db.config.roots.iter().any(|r| conflict(&r.path))
                || conflict(&db.config.archive_dir)
                || db
                    .config
                    .game_dir
                    .as_ref()
                    .is_some_and(|r| conflict(&r.path))
                || conflict(&db.saves.location(root).dir)
                || FAMILIES
                    .iter()
                    .any(|f| *f != v.item.family && conflict(Path::new(f.configured(&db.config))))
                || db
                    .games
                    .iter()
                    .flat_map(|g| std::iter::once(g).chain(&g.previous))
                    .any(|g| {
                        [&g.exe, &g.prefix, &g.workdir, &g.cover]
                            .into_iter()
                            .chain(g.save_dir.iter())
                            .any(|p| conflict(p))
                            || FAMILIES.iter().any(|f| {
                                *f != v.item.family
                                    && (conflict(Path::new(field(g, *f)))
                                        || g.last_good
                                            .as_ref()
                                            .is_some_and(|c| conflict(Path::new(c.get(*f)))))
                            })
                    })
            {
                return Err(format!(
                    "{} 安装目录中有游戏数据或其他运行器引用，无法安全卸载。",
                    v.item.label
                ));
            }
        }
        let defaults = Choice::defaults(&db.config);
        let mut groups = vec![];
        for f in FAMILIES {
            if !items.iter().any(|v| v.item.family == f) {
                continue;
            }
            let hit = |s: &str| affected(&items, f, s);
            let default = hit(defaults.get(f)) || hit(f.configured(&db.config));
            let mut impact = Impact {
                family: f,
                default,
                games: vec![],
                history: vec![],
                last_good: vec![],
                targets: vec![],
                needs_target: default,
            };
            for g in &db.games {
                for (index, version) in std::iter::once(g).chain(&g.previous).enumerate() {
                    let label = version.display_title();
                    if hit(field(version, f)) || hit(Choice::for_game(version, &defaults).get(f)) {
                        impact.needs_target = true;
                        if index == 0 {
                            impact.games.push(label.clone())
                        } else {
                            impact.history.push(label.clone())
                        }
                    }
                    if version.last_good.as_ref().is_some_and(|c| hit(c.get(f))) {
                        impact.last_good.push(label)
                    }
                }
            }
            if impact.needs_target {
                impact.targets = local
                    .iter()
                    .filter(|t| t.family == f && is_target(&items, t))
                    .cloned()
                    .collect();
                impact.targets.sort_by(|a, b| a.path.cmp(&b.path));
            }
            groups.push(impact)
        }
        Ok(Self { items, groups })
    }
    pub fn commit(
        &self,
        root: &Path,
        db: &Library,
        live: &Sessions,
        targets: &HashMap<Family, PathBuf>,
    ) -> Res<Library> {
        let selected = self.items.iter().map(|v| v.item.path.clone()).collect();
        if Self::preview(root, db, live, &selected)? != *self {
            return Err("版本或游戏引用发生变化，请重新查看卸载清单。".into());
        }
        let mut next = db.clone();
        for impact in &self.groups {
            let f = impact.family;
            let path = if impact.needs_target {
                targets
                    .get(&f)
                    .filter(|p| {
                        impact
                            .targets
                            .iter()
                            .any(|t| t.path == **p && is_target(&self.items, t))
                    })
                    .and_then(|p| p.to_str())
                    .ok_or_else(|| format!("请选择可用的 {} 替代版本。", f.title()))?
            } else {
                ""
            };
            if impact.default {
                f.set(&mut next.config, path.to_owned())
            }
            for g in &mut next.games {
                update_game(g, f, path, &self.items);
                for old in &mut g.previous {
                    update_game(old, f, path, &self.items)
                }
            }
        }
        // All old versions must be unreferenced before the first directory moves.
        for version in &self.items {
            if version.item.removable_dir(root, &next, live)? != version.dir {
                return Err("卸载路径已变更。".into());
            }
        }
        next.save(root)?;
        Ok(next)
    }
}
fn update_game(g: &mut Game, f: Family, path: &str, items: &[Version]) {
    if affected(items, f, field(g, f)) {
        set_field(g, f, path)
    }
    if g.last_good
        .as_ref()
        .is_some_and(|c| affected(items, f, c.get(f)))
    {
        // A replacement has not proved that it can start this game.
        g.last_good = None
    }
}
