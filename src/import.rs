pub(crate) mod engines;
pub mod inner;
use crate::{
    archive::{self, Staging},
    launch::executable,
    model::*,
    storage::{managed::Source, Root},
};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};
/// The source path, not the executable or display name, identifies a game.
pub struct Group {
    pub source: PathBuf,
    pub choices: Vec<Game>,
}
impl Group {
    pub fn set_destination(&self, game: &mut Game, target: &Root) -> Res<()> {
        if !self.choices.iter().any(|g| g.id == game.id) || !game.exe.starts_with(&self.source) {
            return Err("来源与当前游戏不符，请重新扫描。".into());
        }
        target.check()?;
        if let Some(scanned) = &mut game.incoming {
            scanned.retarget(&self.source, target)?;
        } else {
            game.incoming = Source::capture(&self.source, Some(target))?;
        }
        Ok(())
    }
    pub fn multiple(&self) -> bool {
        self.choices.len() > 1
    }
    pub fn packed(&self) -> bool {
        self.choices[0].origin.is_some()
    }
    pub fn title(&self) -> &str {
        &self.choices[0].title
    }
    pub fn label(&self, game: &Game) -> String {
        if let Some((_, rel)) = &game.origin {
            rel.to_string_lossy().into_owned()
        } else {
            game.exe
                .strip_prefix(&self.source)
                .unwrap_or(&game.exe)
                .to_string_lossy()
                .into_owned()
        }
    }
    // Ignore common wrapper directories. Several binaries in the same directory
    // remain alternatives, even after splitting the surrounding collection.
    pub fn branches(&self) -> BTreeMap<PathBuf, Vec<usize>> {
        let mut groups = BTreeMap::<PathBuf, Vec<usize>>::new();
        if !self.multiple() {
            return groups;
        }
        let dirs = self
            .choices
            .iter()
            .filter_map(|g| {
                let rel = match &g.origin {
                    Some((_, path)) => path.as_path(),
                    None => g.exe.strip_prefix(&self.source).ok()?,
                };
                rel.parent()
            })
            .collect::<Vec<_>>();
        if dirs.len() != self.choices.len() {
            return groups;
        }
        let Some(common) = dirs[0]
            .ancestors()
            .find(|p| dirs.iter().all(|dir| dir.starts_with(p)))
        else {
            return groups;
        };
        for (i, dir) in dirs.into_iter().enumerate() {
            let Some(child) = dir.strip_prefix(common).unwrap().iter().next() else {
                return BTreeMap::new();
            };
            groups.entry(common.join(child)).or_default().push(i);
        }
        groups
    }
    pub fn choose(&self, index: Option<usize>) -> Res<Game> {
        let index = if self.multiple() { index } else { Some(0) };
        index
            .and_then(|i| self.choices.get(i))
            .cloned()
            .ok_or_else(|| format!("请为「{}」选择启动文件，或取消勾选。", self.title()))
    }
}
#[derive(Default)]
pub struct Pending {
    pub auto_share: bool,
    pub groups: Vec<Group>,
    pub stage: Option<Staging>,
    pub bundles: Vec<inner::Bundle>,
    pub prepared: inner::Ready,
    pub passwords: archive::Passwords,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub batch: bool,
}
impl Pending {
    pub fn split(&mut self, selected: &HashSet<usize>) -> Res<()> {
        if selected.is_empty() {
            return Ok(());
        }
        let mut expanded = Vec::new();
        for (i, group) in self.groups.iter().enumerate() {
            if !selected.contains(&i) {
                continue;
            }
            if self.prepared.contains_key(&group.source) {
                return Err("每个内层包只能选择一个启动程序。".into());
            }
            let branches = group.branches();
            let count = branches.len();
            if count < 2 {
                return Err("该来源没有可拆分的游戏目录。".into());
            }
            let packed = group.packed();
            let incoming = group.choices[0].incoming.as_ref();
            if let Some(src) = incoming {
                src.check()?;
            }
            for (dir, indices) in branches {
                let source = if packed {
                    group.source.clone()
                } else {
                    group.source.join(&dir)
                };
                let child = if packed {
                    incoming.cloned()
                } else {
                    Source::capture(&source, incoming.map(Source::target))?
                };
                let mut choices = Vec::new();
                for index in indices {
                    let mut g = group.choices[index].clone();
                    g.collections.push(group.title().to_owned());
                    g.title = name(&dir);
                    if packed {
                        g.package_member = Some((dir.clone(), count));
                    } else {
                        g.install_dir = Some(source.clone());
                    }
                    g.incoming = child.clone();
                    choices.push(g);
                }
                expanded.push(Group { source, choices });
            }
        }
        self.groups = std::mem::take(&mut self.groups)
            .into_iter()
            .enumerate()
            .filter_map(|(i, g)| (!selected.contains(&i)).then_some(g))
            .chain(expanded)
            .collect();
        self.groups
            .sort_by_cached_key(|g| (!g.multiple(), g.title().to_lowercase(), g.source.clone()));
        self.batch = true;
        Ok(())
    }
    // A partial import may leave already registered siblings in the source
    // tree. Never re-offer their common parent as a movable installation.
    fn add_folder(
        &mut self,
        source: PathBuf,
        choices: Vec<Game>,
        incoming: Option<Source>,
        known: &HashSet<&Path>,
    ) -> Res<usize> {
        if !choices.iter().any(|g| known_game(g, &source, known)) {
            self.add(source, choices, incoming);
            return Ok(0);
        }
        let mut pending = Pending::default();
        pending.add(source.clone(), choices, incoming);
        if !pending.groups[0].branches().is_empty() {
            pending.split(&[0].into())?;
        }
        let before = pending.groups.len();
        pending
            .groups
            .retain(|group| !group.choices.iter().any(|g| known_game(g, &source, known)));
        let skipped = before - pending.groups.len();
        self.skipped += skipped;
        self.batch = true;
        self.groups.extend(pending.groups);
        Ok(skipped)
    }
    fn add(&mut self, source: PathBuf, mut choices: Vec<Game>, incoming: Option<Source>) {
        if choices.is_empty() {
            self.skipped += 1;
            return;
        }
        for g in &mut choices {
            g.incoming = incoming.clone();
        }
        choices.sort_by_cached_key(|g| g.exe.to_string_lossy().to_lowercase());
        choices.dedup_by(|a, b| a.exe == b.exe);
        self.groups.push(Group { source, choices });
    }
}
fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn stem(p: &Path) -> String {
    p.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
fn ext(p: &Path) -> String {
    p.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
fn named_kind(p: &Path, manual: bool) -> Option<Runner> {
    let file = name(p).to_ascii_lowercase();
    if !manual
        && !file.contains("update")
        && !file.contains("更新")
        && [
            "crashhandler",
            "crashreport",
            "unins",
            "uninstall",
            "vcredist",
            "vc_redist",
            "setup.",
            "dxsetup",
            "dotnetfx",
            "redist.",
            "helper.",
            "unitybugreport",
            "install.",
            "config.",
            "notification_helper",
            "createdump",
            "wineboot",
        ]
        .iter()
        .any(|s| file.contains(s))
    {
        return None;
    }
    match ext(p).as_str() {
        "exe" => return Some(Runner::Proton),
        "sh" | "appimage" | "x86_64" | "x86" | "run" => return Some(Runner::Native),
        _ => {}
    }
    None
}
fn kind(p: &Path, manual: bool) -> Option<Runner> {
    if let Some(r) = named_kind(p, manual) {
        return Some(r);
    }
    if !manual && ["exe", "sh", "run", "appimage", "x86", "x86_64"].contains(&ext(p).as_str()) {
        return None;
    }
    if manual || executable(p) {
        let mut b = [0; 4];
        let _ = fs::File::open(p).and_then(|mut f| f.read_exact(&mut b));
        if &b[..2] == b"MZ" {
            return Some(Runner::Proton);
        }
        if manual || &b == b"\x7fELF" || &b[..2] == b"#!" {
            return Some(Runner::Native);
        }
    }
    None
}
fn engine(p: &Path) -> String {
    engines::location(p).0
}
fn detect(p: &Path, exists: impl Fn(PathBuf) -> bool) -> String {
    let d = p.parent().unwrap();
    if exists(d.join("UnityPlayer.dll"))
        || exists(d.join("UnityPlayer.so"))
        || exists(d.join(format!("{}_Data", stem(p))))
    {
        return "Unity".into();
    }
    for folder in ["js", "www/js"] {
        for (script, label) in [
            ("rpg_core.js", "RPG Maker MV"),
            ("rmmz_core.js", "RPG Maker MZ"),
        ] {
            if exists(d.join(folder).join(script)) {
                return label.into();
            }
        }
    }
    if [
        "Data/BasicData.wolf",
        "Data/BasicData",
        "Data.wolf",
        "Data/Game.dat",
        "Data/MapData.wolf",
    ]
    .iter()
    .any(|k| exists(d.join(k)))
    {
        return "WOLF RPG Editor".into();
    }
    if exists(d.join("resources/app.asar"))
        && (exists(d.join("icudtl.dat")) || exists(d.join("resources.pak")))
    {
        return "Electron".into();
    }
    if exists(d.join("nw.dll")) || exists(d.join("lib/libnw.so")) {
        return "NW.js".into();
    }
    if exists(d.join("data.win")) || exists(d.join("game.unx")) {
        return "GameMaker".into();
    }
    if [
        "RGSS",
        "System/RGSS301.dll",
        "System/RGSS300.dll",
        "RGSS102E.dll",
        "Data/Scripts.rxdata",
        "Data/Scripts.rvdata",
        "Data/Scripts.rvdata2",
        "Game.rgssad",
        "Game.rgss2a",
        "Game.rgss3a",
    ]
    .iter()
    .any(|k| exists(d.join(k)))
    {
        return "RPG Maker".into();
    }
    if exists(d.join("Engine")) || exists(d.join("Content/Paks")) || name(p).contains("-Shipping.")
    {
        return "Unreal Engine".into();
    }
    if exists(d.join("renpy")) {
        return "Ren’Py".into();
    }
    if exists(p.with_extension("pck")) {
        return "Godot".into();
    }
    String::new()
}
pub fn candidate(p: &Path, manual: bool) -> Option<Game> {
    let r = kind(p, manual)?;
    Some(make(p, r, engine(p)))
}
fn make(p: &Path, r: Runner, engine: String) -> Game {
    let title = p
        .parent()
        .map(name)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem(p));
    let mut g = Game::create(p.to_owned(), title, engine, r);
    g.detect_version();
    g
}
pub(crate) fn is_pack(path: &Path) -> bool {
    matches!(ext(path).as_str(), "zip" | "7z" | "rar")
}

const DEPTH: usize = 3;
pub const WRAPPED_DEPTH: usize = DEPTH + 1;
fn ignored_dir(part: &std::ffi::OsStr) -> bool {
    let dir = part.to_string_lossy().to_ascii_lowercase();
    dir.starts_with('.')
        || dir.ends_with("_data")
        || [
            "__macosx",
            "engine",
            "plugins",
            "lib",
            "lib64",
            "redist",
            "_commonredist",
            "node_modules",
            "monobleedingedge",
            "locales",
            "renpy",
            "drive_c",
            "tools",
            "directx",
            "vcredist",
        ]
        .contains(&dir.as_str())
}

// Search independent branches, stopping at the first launcher in each.
pub(crate) fn local_choices(folder: &Path) -> Res<Vec<Game>> {
    let mut found = Vec::new();
    let mut todo = vec![(folder.to_owned(), 1)];
    let mut visited = 0;
    while let Some((dir, level)) = todo.pop() {
        let mut children = Vec::new();
        let start = found.len();
        for item in fs::read_dir(&dir).map_err(err)? {
            visited += 1;
            if visited > 200_000 {
                return Err("目录条目过多，请选择更具体的游戏目录。".into());
            }
            let item = item.map_err(err)?;
            let ty = item.file_type().map_err(err)?;
            let file = item.file_name();
            if file.to_str().is_none_or(|s| s.starts_with('.')) {
                continue;
            }
            if ty.is_dir() && level < DEPTH && !ignored_dir(&file) {
                children.push((item.path(), level + 1));
            } else if ty.is_file() && !is_pack(&item.path()) {
                if let Some(mut g) = candidate(&item.path(), false) {
                    if level > 1 {
                        g.title = name(folder);
                        g.install_dir = Some(folder.to_owned());
                    }
                    found.push(g);
                    if found.len() > 5000 {
                        return Err("启动文件超过 5000 个，请分批扫描。".into());
                    }
                }
            }
        }
        if start == found.len() {
            todo.extend(children);
        }
    }
    Ok(found)
}

fn packed_games(file: &Path, entries: &[(PathBuf, bool)]) -> Res<Vec<Game>> {
    // A distribution may put everything under one outer wrapper. Only use
    // the extra level when the ordinary search would return no launcher.
    let wrapped = entries
        .first()
        .and_then(|(p, _)| p.iter().next())
        .is_some_and(|top| {
            entries
                .iter()
                .all(|(p, _)| p.starts_with(top) && p != Path::new(top))
        });
    let limit = if wrapped { WRAPPED_DEPTH } else { DEPTH };
    let mut regular = false;
    let mut seen = HashSet::new();
    let mut launchers = Vec::new();
    let mut dirs = HashSet::new();
    for (path, exec) in entries {
        // Engine probes never address paths deeper than www/js/... below the launcher.
        let depth = path.components().count();
        if depth <= limit + 2 {
            seen.extend(path.ancestors().take_while(|p| !p.as_os_str().is_empty()));
        }
        let Some(dir) = path.parent() else { continue };
        // Keep raw asset names during extraction. A launcher must also be
        // representable in library.json, just as for local folder imports.
        if path.to_str().is_none()
            || depth > limit
            || name(path).starts_with('.')
            || dir.iter().any(ignored_dir)
        {
            continue;
        }
        if let Some(r) = named_kind(path, false)
            .or_else(|| (*exec && ext(path).is_empty()).then_some(Runner::Native))
        {
            dirs.insert(dir);
            regular |= depth <= DEPTH;
            launchers.push((path, r, depth));
        }
    }
    let mut games = Vec::new();
    for (path, r, depth) in launchers {
        if (regular && depth > DEPTH) || path.ancestors().skip(2).any(|p| dirs.contains(p)) {
            continue;
        }
        let mut g = Game::create(
            file.join(path),
            stem(file),
            detect(path, |p| seen.contains(p.as_path())),
            r,
        );
        g.origin = Some((file.to_owned(), path.to_owned()));
        games.push(g);
        if games.len() > 5000 {
            return Err("压缩包内的启动文件超过 5000 个。".into());
        }
    }
    Ok(games)
}

#[cfg(test)]
pub fn inspect(
    path: &Path,
    base: &Path,
    existing: &[(PathBuf, Option<(PathBuf, PathBuf)>)],
) -> Res<Pending> {
    scan(path, base, existing, false)
}
#[cfg(test)]
pub fn scan(
    path: &Path,
    base: &Path,
    existing: &[(PathBuf, Option<(PathBuf, PathBuf)>)],
    allow_game_dir: bool,
) -> Res<Pending> {
    scan_with(
        path,
        base,
        existing,
        allow_game_dir,
        archive::Passwords::default(),
        None,
    )
}
fn extract_package(
    passwords: &mut archive::Passwords,
    file: &Path,
    base: &Path,
    incoming: &mut Option<Source>,
) -> Res<Staging> {
    let base = if let Some(source) = incoming.as_ref() {
        let path = &source.target().path;
        source.before_extract(file)?;
        path.as_path()
    } else {
        base
    };
    let stage = passwords.extract(file, base, incoming.is_some())?;
    if let Some(source) = incoming {
        source.extracted(&stage)?;
    }
    Ok(stage)
}
pub(crate) fn known_game(g: &Game, source: &Path, known: &HashSet<&Path>) -> bool {
    g.exe
        .ancestors()
        .skip(1)
        .take_while(|d| d.starts_with(source))
        .any(|d| known.contains(d))
}
pub fn scan_with(
    path: &Path,
    base: &Path,
    existing: &[(PathBuf, Option<(PathBuf, PathBuf)>)],
    allow_game_dir: bool,
    passwords: archive::Passwords,
    target: Option<&Root>,
) -> Res<Pending> {
    if let Some(root) = target {
        root.check()?;
        if base != root.path || path.is_symlink() {
            return Err("启用自动移动时，请直接选择实际的游戏目录、程序或压缩包。".into());
        }
    }
    let p = path.canonicalize().map_err(err)?;
    if p.to_str().is_none() {
        return Err("路径需要使用 UTF-8 编码。".into());
    }
    let mut pending = Pending {
        batch: p.is_dir(),
        passwords,
        ..Pending::default()
    };
    let known: HashSet<&Path> = existing
        .iter()
        .filter_map(|(exe, _)| exe.parent())
        .collect();
    let archived: HashSet<&Path> = existing
        .iter()
        .filter_map(|(_, o)| o.as_ref().map(|(file, _)| file.as_path()))
        .collect();
    let mut duplicate = 0;
    if allow_game_dir && pending.batch {
        let incoming = Source::capture(&p, target)?;
        let choices = local_choices(&p)?;
        let direct = choices.iter().any(|g| g.exe.parent() == Some(&p));
        let mixed = !direct
            && fs::read_dir(&p).map_err(err)?.flatten().any(|e| {
                e.file_type().is_ok_and(|t| t.is_file())
                    && is_pack(&e.path())
                    && !name(&e.path()).starts_with('.')
            });
        if !mixed {
            if choices.is_empty() {
                return Err(
                    "目录前三层没有找到启动程序。可直接选择启动文件，或用批量导入扫描各个子目录。"
                        .into(),
                );
            }
            pending.batch = false;
            pending.add_folder(p, choices, incoming, &known)?;
            if pending.groups.is_empty() {
                return Err("这个游戏目录已入库。更新时请选解压到另一个目录的新版。".into());
            }
            return Ok(pending);
        }
    }
    if pending.batch {
        let mut count = 0;
        let mut sources = fs::read_dir(&p).map_err(err)?.collect::<Vec<_>>();
        sources.sort_by_key(|entry| entry.as_ref().ok().map(|f| f.file_name()));
        for item in sources {
            let Ok(item) = item else {
                pending.skipped += 1;
                continue;
            };
            let source = item.path();
            let Ok(ty) = item.file_type() else {
                pending.skipped += 1;
                continue;
            };
            if name(&source).starts_with('.') || source.to_str().is_none() {
                continue;
            }
            if !(ty.is_dir() || ty.is_file() && is_pack(&source)) {
                continue;
            }
            if known.contains(source.as_path()) || archived.contains(source.as_path()) {
                pending.skipped += 1;
                duplicate += 1;
                continue;
            }
            let incoming = match Source::capture(&source, target) {
                Ok(v) => v,
                Err(e) => {
                    pending.errors.push(format!("{} · {e}", name(&source)));
                    pending.skipped += 1;
                    continue;
                }
            };
            let result = if ty.is_dir() {
                local_choices(&source).map(Some)
            } else {
                pending.inspect_package(&source, &incoming)
            };
            if pending.passwords.cancelled {
                return Err("已取消导入。".into());
            }
            match result {
                Ok(None) => continue,
                Ok(Some(choices)) => {
                    count += choices.len();
                    if count > 5000 {
                        return Err("启动文件超过 5000 个，请分批扫描。".into());
                    }
                    if ty.is_dir() {
                        duplicate += pending.add_folder(source, choices, incoming, &known)?;
                    } else {
                        pending.add(source, choices, incoming);
                    }
                }
                Err(e) => {
                    pending.skipped += 1;
                    pending.errors.push(format!("{} · {e}", name(&source)))
                }
            }
        }
        pending
            .groups
            .sort_by_cached_key(|g| (!g.multiple(), g.title().to_lowercase(), g.source.clone()));
    } else if is_pack(&p) {
        if !allow_game_dir && archived.contains(p.as_path()) {
            return Err("这个压缩包已经在游戏库中。".into());
        }
        let mut incoming = Source::capture(&p, target)?;
        let Some(mut choices) = pending.inspect_package(&p, &incoming)? else {
            return Ok(pending);
        };
        if !choices.is_empty() {
            let stage = extract_package(&mut pending.passwords, &p, base, &mut incoming)?;
            for g in &mut choices {
                let rel = &g.origin.as_ref().unwrap().1;
                if !crate::catalog::safe(&stage.path, rel) {
                    return Err("压缩包内容发生变化，请重新扫描。".into());
                }
                g.exe = stage.path.join(rel);
                g.engine = engine(&g.exe);
                g.detect_version();
            }
            pending.stage = Some(stage);
            pending.add(p, choices, incoming);
        }
    } else if p.is_file() {
        let dir = p.parent().ok_or("无效启动路径")?;
        if known.contains(dir) {
            return Err("该目录已经入库，请在游戏设置中切换启动文件。".into());
        }
        pending.add(
            dir.to_owned(),
            vec![candidate(&p, true).ok_or("无法识别启动程序")?],
            Source::capture(dir, target)?,
        );
    }
    if pending.groups.is_empty() && pending.bundles.is_empty() {
        if let Some(first) = pending.errors.first() {
            return Err(format!(
                "没有可导入的游戏，{} 项读取失败。\n{first}",
                pending.errors.len()
            ));
        }
        if duplicate > 0 {
            return Err(format!(
                "没有新游戏，已跳过 {duplicate} 个已入库的目录或压缩包。"
            ));
        }
        return Err(if pending.batch {
            "请选择包含多个游戏文件夹或压缩包的上级目录。单个游戏可用「选择启动文件」导入。"
        } else {
            "压缩包内没有找到可用的启动程序。请解压后手动选择启动文件。"
        }
        .into());
    }
    Ok(pending)
}

pub struct Expanded {
    pub games: Vec<Game>,
    pub stages: Vec<Staging>,
    pub errors: Vec<String>,
}
// Called only for directory imports after the user selects the games to keep.
#[cfg(test)]
pub fn expand(items: Vec<Game>, base: &Path) -> Expanded {
    expand_with(items, base, archive::Passwords::default())
}
#[cfg(test)]
pub fn expand_with(items: Vec<Game>, base: &Path, passwords: archive::Passwords) -> Expanded {
    expand_ready(items, base, passwords, inner::Ready::default())
}
pub fn expand_ready(
    items: Vec<Game>,
    base: &Path,
    mut passwords: archive::Passwords,
    mut prepared: inner::Ready,
) -> Expanded {
    let mut result = Expanded {
        games: vec![],
        stages: vec![],
        errors: vec![],
    };
    let mut packs = BTreeMap::<PathBuf, Vec<Game>>::new();
    for game in items {
        if let Some((file, _)) = &game.origin {
            packs.entry(file.clone()).or_default().push(game);
        } else {
            result.games.push(game)
        }
    }
    for (file, mut games) in packs {
        if let Err(e) = check_package(games.iter()) {
            result.errors.push(format!("{} · {e}", name(&file)));
            continue;
        }
        let mut incoming = games[0].incoming.clone();
        let extracted = match prepared.remove(&file) {
            Some(bundle) => bundle.expand(
                &mut passwords,
                base,
                &mut games,
                &mut incoming,
                &mut result.errors,
            ),
            None => extract_package(&mut passwords, &file, base, &mut incoming),
        };
        let stage = match extracted {
            Err(_) if passwords.cancelled => {
                return Expanded {
                    games: vec![],
                    stages: vec![],
                    errors: vec!["已取消导入。".into()],
                };
            }
            Ok(s) => s,
            Err(e) => {
                result.errors.push(format!("{} · {e}", name(&file)));
                continue;
            }
        };
        if games
            .iter()
            .any(|g| !crate::catalog::safe(&stage.path, &g.origin.as_ref().unwrap().1))
        {
            result
                .errors
                .push(format!("{} · 启动文件变化，请重新扫描", name(&file)));
            continue;
        }
        for g in &mut games {
            g.exe = stage.path.join(&g.origin.as_ref().unwrap().1);
            g.engine = engine(&g.exe);
            g.detect_version();
            g.incoming = incoming.clone();
        }
        result.games.extend(games);
        result.stages.push(stage);
    }
    result
}

// All members of a single extraction must have disjoint sibling roots and
// the same destination. Only a complete selection may release the archive.
pub(crate) fn check_package<'a>(games: impl Iterator<Item = &'a Game> + Clone) -> Res<bool> {
    let first = games.clone().next().ok_or("未选择游戏")?;
    let total = first.package_member.as_ref().map_or(1, |(_, n)| *n);
    let mut roots = HashSet::new();
    for game in games {
        let (file, rel) = game.origin.as_ref().ok_or("压缩包来源无效。")?;
        if game.incoming.as_ref().map(Source::target) != first.incoming.as_ref().map(Source::target)
            || game.incoming.as_ref().is_some_and(|src| src.path != *file)
        {
            return Err("同一压缩包请使用同一个存放目录。".into());
        }
        let member = match (&game.package_member, &first.package_member) {
            (None, None) => Path::new(""),
            (Some((dir, n)), Some((base, _)))
                if *n == total
                    && total >= 1
                    && dir.parent() == base.parent()
                    && !dir.as_os_str().is_empty()
                    && rel.starts_with(dir)
                    && rel != dir =>
            {
                dir.as_path()
            }
            _ => return Err("合集目录与启动文件不一致。".into()),
        };
        if !roots.insert(member) || roots.len() > total {
            return Err("同一目录只能选择一个启动程序。".into());
        }
    }
    Ok(roots.len() == total)
}
