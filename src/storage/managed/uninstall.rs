//! One reviewed removal. A deleted installation needs no mounted components.
//! Retained installations must be independently usable before losing their IDs.
use super::*;
use crate::{launch, saves};
use std::collections::BTreeSet;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub files: bool,
    pub history: bool,
    pub prefixes: bool,
    pub saves: bool,
    pub backups: bool,
}

#[derive(PartialEq, Eq)]
struct Tree {
    path: PathBuf,
    original: Stamp,
    snapshot: Snapshot,
    keep: HashSet<PathBuf>,
    journal: Option<(PathBuf, Stamp)>,
}
#[derive(PartialEq, Eq)]
pub struct Line {
    pub title: String,
    pub details: Vec<String>,
    pub bytes: u64,
}
#[derive(Default, PartialEq, Eq)]
pub struct Plan {
    ids: HashSet<String>,
    options: Options,
    signature: String,
    trees: Vec<Tree>,
    loose: BTreeMap<PathBuf, Stamp>,
    backups: Vec<(String, Vec<String>)>,
    stores: BTreeSet<PathBuf>,
    restore: Vec<(String, Stamp)>,
    pub lines: Vec<Line>,
    pub bytes: u64,
    pub restoring: u64,
}
pub struct Cleanup {
    plan: Plan,
    games: Vec<Game>,
    config: Config,
    meter: Meter,
}
pub struct Outcome {
    pub warnings: Vec<String>,
    pub change: Option<i64>,
}
fn signature(db: &Library) -> Res<String> {
    Ok(catalog::fingerprint(&serde_json::to_vec(db).map_err(err)?))
}
fn versions(db: &Library) -> impl Iterator<Item = &Game> {
    db.games
        .iter()
        .flat_map(|g| std::iter::once(g).chain(&g.previous))
}
fn points_inside(path: &Path, dir: &Path) -> bool {
    path.is_absolute()
        && (path.starts_with(dir) || path.canonicalize().is_ok_and(|p| p.starts_with(dir)))
}
fn used(path: &Path, dir: &Path) -> bool {
    path.is_absolute()
        && (points_inside(path, dir)
            || dir.starts_with(path)
            || path.canonicalize().is_ok_and(|p| dir.starts_with(p)))
}
fn references(base: &Path, g: &Game, path: &Path) -> bool {
    let prefix = launch::prefix(base, g);
    [&g.exe, &g.cover, &g.workdir, &prefix]
        .into_iter()
        .chain(g.install_dir.iter())
        .chain(g.save_dir.iter())
        .any(|p| used(p, path))
        || g.exe.parent().is_some_and(|p| used(p, path))
        || [&g.wine, &g.umu, &g.proton]
            .iter()
            .any(|s| points_inside(Path::new(s), path))
}
fn validate_dir(base: &Path, db: &Library, path: &Path, prefix: bool) -> Res<()> {
    db.config.check_game_disk(path)?;
    let cfg = &db.config;
    let imports = base.join("imports");
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || path.canonicalize().map_err(err)? != path
        || !path.is_dir()
        || system_dir(path)
        || [
            ".ssh",
            ".gnupg",
            ".local/bin",
            ".local/share",
            ".steam",
            ".wine",
            ".cargo",
            ".rustup",
        ]
        .iter()
        .any(|s| gtk::glib::home_dir().join(s).starts_with(path))
        || cfg
            .roots
            .iter()
            .chain(cfg.game_dir.iter())
            .any(|d| points_inside(&d.path, path))
        || points_inside(&cfg.archive_dir, path)
        || overlaps(&db.saves.location(base).dir, path)
        || std::env::current_exe().is_ok_and(|p| p.starts_with(path))
        || [&cfg.wine, &cfg.proton, &cfg.umu]
            .iter()
            .any(|s| points_inside(Path::new(s), path))
        || (!prefix && overlaps(base, path) && !(path.starts_with(&imports) && path != imports))
        || versions(db).any(|g| {
            g.origin
                .as_ref()
                .is_some_and(|(archive, _)| points_inside(archive, path))
        })
    {
        return Err(format!(
            "请使用独立游戏目录，不能删除系统、游戏总目录、来源压缩包或受保护的位置。\n{}",
            path.display()
        ));
    }
    Ok(())
}

fn private_prefix(base: &Path, p: &Path, scope: &HashSet<&str>) -> bool {
    let Ok(rel) = p.strip_prefix(base.join("prefixes")) else {
        return false;
    };
    let mut it = rel.iter().map(|v| v.to_str().unwrap_or_default());
    it.next().is_some_and(|id| scope.contains(id))
        && matches!(it.next(), Some("wine" | "proton"))
        && it.next().is_none()
}
fn save_path(rel: &Path, prefix: bool) -> bool {
    if prefix && (rel.starts_with("drive_c/users") || rel.starts_with("pfx/drive_c/users")) {
        return true;
    }
    rel.iter().any(|s| {
        matches!(
            s.to_string_lossy().to_ascii_lowercase().as_str(),
            "save" | "saves" | "savedata" | "save_data" | "savegames" | "savegame" | "存档"
        )
    }) || rel
        .file_name()
        .is_some_and(|s| crate::upgrade::classify(Path::new(s)) == Some(false))
}
fn writable(dir: &Path) -> Res<()> {
    let name = CString::new(dir.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: name lives through access(), and this check does not write to disk.
    if unsafe { libc::access(name.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err(format!(
            "没有目录写入权限，请检查挂载和权限。\n{}",
            dir.display()
        ));
    }
    Ok(())
}

impl Tree {
    fn review(
        path: &Path,
        prefix: bool,
        protect: bool,
        custom: Option<&Path>,
        line: &mut Line,
    ) -> Res<Self> {
        let custom = custom.map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()));
        let original = stamp(path)?;
        let snapshot = Snapshot::read(path, false)?;
        let mut keep = HashSet::new();
        let mut bytes = 0;
        for rel in snapshot.0.keys() {
            if rel.file_name().is_some_and(|s| {
                matches!(
                    s.to_str(),
                    Some(
                        MARK | ".starisle-data"
                            | ".starisle-location.json"
                            | ".starisle-volume"
                            | ".git"
                            | "Starisle-Saves"
                    )
                )
            }) {
                return Err(format!(
                    "目录内有其他仓库或硬盘标记，已停止。\n{}",
                    path.join(rel).display()
                ));
            }
            let p = path.join(rel);
            if protect
                && (save_path(rel, prefix) || custom.as_ref().is_some_and(|d| p.starts_with(d)))
            {
                keep.extend(
                    rel.ancestors()
                        .filter(|r| !r.as_os_str().is_empty())
                        .map(Path::to_path_buf),
                );
            } else {
                bytes += dedup::exclusive_bytes(&p, &fs::symlink_metadata(&p).map_err(err)?);
            }
        }
        if !keep.is_empty() {
            line.details.push(
                if prefix {
                    "保留前缀中的用户目录和可识别存档"
                } else {
                    "保留原位置的存档目录和可识别存档"
                }
                .into(),
            );
        }
        // Fail before forgetting a game if its parent cannot be renamed
        // or any of the reviewed entries cannot be unlinked.
        let mut checked = HashSet::new();
        for dir in std::iter::once(path.parent().unwrap().to_owned()).chain(
            snapshot
                .0
                .keys()
                .filter(|rel| !keep.contains(*rel))
                .filter_map(|rel| rel.parent().map(|d| path.join(d))),
        ) {
            if checked.insert(dir.clone()) {
                writable(&dir)?;
            }
        }
        line.bytes += bytes;
        Ok(Self {
            path: path.to_owned(),
            original,
            snapshot,
            keep,
            journal: None,
        })
    }
    fn remove(&self, config: &Config) -> Res<()> {
        config.check_game_disk(&self.path)?;
        if let Some((journal, expected)) = &self.journal {
            if journal.canonicalize().map_err(err)? != *journal || stamp(journal)? != *expected {
                return Err("共享清单已改变，未删除游戏目录。".into());
            }
        }
        erase_verified(&self.path, self.original, Some(&self.snapshot), &self.keep)?;
        // A share journal belongs to this installation. Never unlink blobs
        // or manifests from the common component repository here.
        if let Some((journal, expected)) = &self.journal {
            if journal.canonicalize().map_err(err)? != *journal || stamp(journal)? != *expected {
                return Err("共享清单发生变化，已保留。".into());
            }
            fs::remove_file(journal).map_err(err)?;
            sync(journal.parent().unwrap())?;
        }
        Ok(())
    }
}

impl Plan {
    pub fn destructive(&self) -> bool {
        !self.trees.is_empty() || !self.loose.is_empty() || !self.backups.is_empty()
    }
    pub fn scan(base: &Path, db: &Library, ids: HashSet<String>, options: Options) -> Res<Self> {
        data::ensure_active(base)?;
        if base.canonicalize().map_err(err)? != base {
            return Err("数据目录含链接，请使用实际路径。".into());
        }
        if !options.files && options != Options::default() {
            return Err("请确认是否删除游戏文件。".into());
        }
        if ids.is_empty() || db.games.iter().filter(|g| ids.contains(&g.id)).count() != ids.len() {
            return Err("游戏选择发生变化，请重新选择。".into());
        }
        let mut known = HashSet::new();
        if versions(db).any(|g| Uuid::parse_str(&g.id).is_err() || !known.insert(&g.id)) {
            return Err("游戏编号无效或重复。".into());
        }
        let scope = db
            .games
            .iter()
            .filter(|g| ids.contains(&g.id))
            .flat_map(|g| {
                std::iter::once(g).chain(
                    g.previous
                        .iter()
                        .filter(|_| options.history && options.files),
                )
            })
            .map(|g| g.id.as_str())
            .collect::<HashSet<_>>();
        let mut plan = Self {
            options,
            ids,
            signature: signature(db)?,
            ..Default::default()
        };
        for current in &db.games {
            if !plan.ids.contains(&current.id) {
                continue;
            }
            for g in std::iter::once(current).chain(&current.previous) {
                let mut line = Line {
                    title: if g.id == current.id {
                        g.display_title()
                    } else {
                        format!("历史版本 · {}", g.display_title())
                    },
                    bytes: 0,
                    details: vec![],
                };
                plan.review(base, db, g, &scope, &mut line)
                    .map_err(|e| format!("{} · {e}", line.title))?;
                plan.bytes += line.bytes;
                plan.lines.push(line);
            }
        }
        Ok(plan)
    }
    fn review(
        &mut self,
        base: &Path,
        db: &Library,
        g: &Game,
        scope: &HashSet<&str>,
        line: &mut Line,
    ) -> Res<()> {
        let selected = scope.contains(g.id.as_str());
        let opts = self.options;
        let deleting = selected && opts.files;
        let journal = sharing::journal(base, g);
        let shared = sharing::managed(base, g);
        if journal.is_symlink() || journal.parent().is_some_and(Path::is_symlink) {
            return Err("共享清单路径包含链接。".into());
        }
        if shared {
            db.config.check_game_disk(&g.exe)?;
            writable(journal.parent().unwrap())?;
            if deleting {
                sharing::load(base, g)?;
                line.details
                    .push("直接移除共享占位文件和本版本清单，保留公共仓库".into());
            } else {
                let bytes = sharing::mounts(base, g)?
                    .iter()
                    .try_fold(0u64, |n, (p, _)| p.metadata().map(|m| n + m.len()))
                    .map_err(err)?;
                self.restoring += bytes;
                self.restore.push((g.id.clone(), stamp(&journal)?));
                line.details.push("移出前自动恢复本版本的共享原件".into());
            }
        }
        if deleting {
            let path = bulk::folder(g)?;
            validate_dir(base, db, path, false)?;
            if g.integration.storage_manifest.is_some()
                || !g.exe.is_file()
                || g.exe.canonicalize().map_err(err)? != g.exe
            {
                return Err("启动文件不可用、含链接或存储格式不支持。".into());
            }
            if let Some(other) = versions(db).find(|v| v.id != g.id && references(base, v, path)) {
                return Err(format!(
                    "目录与「{}」重叠或被它使用，不能直接删除。\n{}",
                    other.title,
                    path.display()
                ));
            }
            if used(&launch::prefix(base, g), path) {
                return Err("安装目录与运行前缀重叠，请先分开存放。".into());
            }
            line.details
                .insert(0, format!("删除游戏目录    {}", path.display()));
            let mut tree = Tree::review(path, false, !opts.saves, g.save_dir.as_deref(), line)?;
            if tree.keep.contains(g.exe.strip_prefix(path).map_err(err)?) {
                return Err("启动程序位于受保护的存档目录中。".into());
            }
            if shared {
                tree.journal = Some((journal.clone(), stamp(&journal)?));
            }
            if opts.saves {
                line.details.push("包含游戏目录内的全部存档".into());
            }
            self.trees.push(tree);
        } else {
            line.details
                .insert(0, format!("保留游戏文件    {}", g.exe.display()));
        }
        if !selected || !opts.files {
            return Ok(());
        }
        let prefix = launch::prefix(base, g);
        let shared_prefix = |path: &Path| {
            versions(db).any(|v| !scope.contains(v.id.as_str()) && references(base, v, path))
        };
        if opts.prefixes {
            let owner = base.join("prefixes").join(&g.id);
            let mut dirs = BTreeSet::from([owner.join("wine"), owner.join("proton")]);
            if g.runner != Runner::Native || !g.prefix.as_os_str().is_empty() {
                dirs.insert(prefix.clone());
            }
            for p in dirs {
                if !private_prefix(base, &p, scope) || shared_prefix(&p) {
                    if p == prefix || p.exists() {
                        line.details
                            .push(format!("保留共用或自定义前缀    {}", p.display()));
                    }
                    continue;
                }
                if !p.try_exists().map_err(err)? || self.trees.iter().any(|t| t.path == p) {
                    continue;
                }
                validate_dir(base, db, &p, true)?;
                if versions(db).any(|v| points_inside(&v.exe, &p)) {
                    return Err("前缀包含已入库游戏，不能删除。".into());
                }
                line.details
                    .push(format!("删除独占前缀    {}", p.display()));
                self.trees.push(Tree::review(
                    &p,
                    true,
                    !opts.saves,
                    g.save_dir.as_deref(),
                    line,
                )?);
            }
        }
        if opts.saves {
            let game_dir = bulk::folder(g)?;
            for (dir, files) in saves::removal_sources(base, g, &db.saves)? {
                if files.is_empty() {
                    continue;
                }
                let explicit = g.save_dir.as_ref() == Some(&dir);
                let in_prefix = dir.starts_with(&prefix);
                let in_game = dir.starts_with(game_dir);
                if (!in_game && !in_prefix && !explicit)
                    || (in_prefix
                        && (!private_prefix(base, &prefix, scope) || shared_prefix(&prefix)))
                    || (!in_game && !in_prefix && (overlaps(base, &dir) || system_dir(&dir)))
                    || versions(db).any(|v| v.id != g.id && references(base, v, &dir))
                {
                    line.details
                        .push(format!("保留共用或归属不明的存档    {}", dir.display()));
                    continue;
                }
                db.config.check_game_disk(&dir)?;
                let mut count = 0;
                let mut skipped = 0;
                let external = !in_game && !in_prefix;
                for p in files {
                    if self.trees.iter().any(|t| p.starts_with(&t.path))
                        || self.loose.contains_key(&p)
                    {
                        continue;
                    }
                    // A user-chosen save directory can be a mixed folder.
                    // An external directory itself is never a deletion target.
                    if external
                        && p.file_name().is_none_or(|name| {
                            crate::upgrade::classify(Path::new(name)) != Some(false)
                        })
                    {
                        skipped += 1;
                        continue;
                    }
                    if p.canonicalize().map_err(err)? != p
                        || p == g.exe
                        || p.starts_with(catalog::root(base))
                        || p.starts_with(base.join("shares"))
                    {
                        return Err("存档位置不安全，请检查设置。".into());
                    }
                    let meta = p.symlink_metadata().map_err(err)?;
                    if !meta.is_file() || meta.nlink() != 1 {
                        return Err("存档文件包含链接，已停止。".into());
                    }
                    writable(p.parent().unwrap())?;
                    if external {
                        line.details
                            .push(format!("删除外部存档    {}", p.display()));
                    }
                    line.bytes += dedup::exclusive_bytes(&p, &meta);
                    self.loose.insert(p, Stamp::from(&meta));
                    count += 1;
                }
                if skipped > 0 {
                    line.details.push(format!(
                        "保留 {skipped} 个无法确认类型的外部文件    {}",
                        dir.display()
                    ));
                }
                if count != 0 && !external {
                    line.details.push(format!(
                        "删除 {count} 个已识别的存档文件    {}",
                        dir.display()
                    ));
                }
            }
        }
        if opts.backups {
            let records = saves::removal_history(base, g)?;
            if !records.is_empty() {
                let mut keys = vec![];
                let mut stores = BTreeSet::new();
                for r in records {
                    line.bytes += r.bytes;
                    stores.insert(r.path.parent().unwrap().to_owned());
                    keys.push(r.key);
                }
                line.details
                    .push(format!("删除 {} 份备份（含手动备份）", keys.len()));
                line.details
                    .extend(stores.iter().map(|p| p.display().to_string()));
                self.stores.extend(stores);
                self.backups.push((g.id.clone(), keys));
            }
        }
        Ok(())
    }

    // Rebuild against durable state. All destructive work is deferred until
    // the UI has committed exactly the reviewed library change.
    pub fn prepare(self, base: &Path) -> Res<Cleanup> {
        let db = Library::load(base)?;
        if self != Self::scan(base, &db, self.ids.clone(), self.options)? {
            return Err("游戏库、文件或备份发生变化，请重新核对清单。".into());
        }
        let games: Vec<_> = db
            .games
            .iter()
            .filter(|g| self.ids.contains(&g.id))
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
            .cloned()
            .collect();
        let dirs = self
            .trees
            .iter()
            .filter_map(|t| t.path.parent())
            .chain(self.loose.keys().filter_map(|p| p.parent()))
            .chain(self.stores.iter().map(PathBuf::as_path))
            .chain(
                games
                    .iter()
                    .filter(|g| self.restore.iter().any(|(id, _)| id == &g.id))
                    .filter_map(|g| g.exe.parent()),
            );
        let meter = Meter::start(dirs);
        for (id, _) in &self.restore {
            let game = games
                .iter()
                .find(|g| &g.id == id)
                .ok_or("找不到待恢复的游戏。")?;
            sharing::restore(base, game)
                .map_err(|e| format!("{} · 恢复原件失败，保留游戏库条目。{e}", game.title))?;
        }
        Ok(Cleanup {
            plan: self,
            games,
            config: db.config,
            meter,
        })
    }
}
impl Cleanup {
    pub fn commit(&self, base: &Path, db: &mut Library) -> Res<()> {
        if signature(db)? != self.plan.signature
            || signature(&Library::load(base)?)? != self.plan.signature
        {
            return Err("游戏库已变化，未移出游戏。".into());
        }
        let mut next = db.clone();
        next.games.retain(|g| !self.plan.ids.contains(&g.id));
        next.save(base)?;
        *db = next;
        Ok(())
    }
    pub fn run(self, base: &Path) -> Res<Outcome> {
        let db = Library::load(base)?;
        if versions(&db).any(|v| self.games.iter().any(|g| g.id == v.id)) {
            return Err("游戏仍在库中，未执行文件删除。".into());
        }
        let mut warnings = vec![];
        for tree in &self.plan.trees {
            if versions(&db).any(|g| references(base, g, &tree.path)) {
                warnings.push(format!("有其他游戏引用，保留 {}", tree.path.display()));
                continue;
            }
            if let Err(e) = tree.remove(&self.config) {
                warnings.push(format!("{} · {e}", tree.path.display()));
            }
        }
        if !warnings.is_empty() && (!self.plan.loose.is_empty() || !self.plan.backups.is_empty()) {
            warnings.push("目录清理未完成，已保留其余独立存档和备份。".into());
            return Ok(Outcome {
                warnings,
                change: self.meter.change(),
            });
        }
        for (p, expected) in self.plan.loose {
            let remove = || -> Res<()> {
                self.config.check_game_disk(&p)?;
                if versions(&db).any(|g| references(base, g, &p)) {
                    return Err("文件仍被引用".into());
                }
                erase_verified(&p, expected, None, &HashSet::new())
            };
            if let Err(e) = remove() {
                warnings.push(format!("{} · {e}", p.display()));
            }
        }
        if !warnings.is_empty() && !self.plan.backups.is_empty() {
            warnings.push("存档清理未完成，已保留备份。".into());
            return Ok(Outcome {
                warnings,
                change: self.meter.change(),
            });
        }
        for (id, keys) in self.plan.backups {
            let game = self
                .games
                .iter()
                .find(|g| g.id == id)
                .ok_or("没有对应的备份条目")?;
            if let Err(e) = saves::delete_selected(base, game, &keys) {
                warnings.push(format!("{} · 备份清理未完成，{e}", game.title));
            }
        }
        Ok(Outcome {
            warnings,
            change: self.meter.change(),
        })
    }
}
