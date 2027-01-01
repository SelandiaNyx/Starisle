use crate::{
    archive::{self, Staging},
    launch::executable,
    model::*,
    storage::{managed::Source, Root},
};
use std::{
    collections::HashSet,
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
            name(&game.exe)
        }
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
    pub groups: Vec<Group>,
    pub stage: Option<Staging>,
    pub passwords: archive::Passwords,
    pub skipped: usize,
    pub errors: Vec<String>,
    pub batch: bool,
}
impl Pending {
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
    detect(p, |file| file.is_file() || file.is_dir())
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
    if exists(d.join("Game.ini")) || exists(d.join("RGSS")) {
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

// A game directory contributes only its immediate executables. Engine probes
// can still read known metadata paths such as www/js/rpg_core.js.
pub(crate) fn local_choices(folder: &Path) -> Res<Vec<Game>> {
    let mut found = vec![];
    for item in fs::read_dir(folder).map_err(err)? {
        let item = item.map_err(err)?;
        if !item.file_type().map_err(err)?.is_file() {
            continue;
        }
        let exe = item.path();
        if exe.to_str().is_none() || name(&exe).starts_with('.') || is_pack(&exe) {
            continue;
        }
        if let Some(g) = candidate(&exe, false) {
            found.push(g)
        }
    }
    Ok(found)
}
fn packed_games(file: &Path, passwords: &mut archive::Passwords) -> Res<Vec<Game>> {
    let entries = passwords.entries(file)?;
    let mut seen = HashSet::new();
    for (path, _) in &entries {
        seen.insert(path.clone());
        if let Some(first) = path.iter().next() {
            seen.insert(PathBuf::from(first));
        }
        if let Some(parent) = path.parent() {
            seen.insert(parent.to_owned());
        }
    }
    let mut root = vec![];
    let mut wrapped = vec![];
    for (path, exec) in entries {
        let depth = path.components().count();
        if !(1..=2).contains(&depth)
            || path
                .iter()
                .any(|part| part.to_string_lossy().starts_with('.'))
        {
            continue;
        }
        if depth == 2 {
            let parent = name(path.parent().unwrap()).to_ascii_lowercase();
            if parent.ends_with("_data")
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
                ]
                .contains(&parent.as_str())
            {
                continue;
            }
        }
        let Some(r) = named_kind(&path, false)
            .or_else(|| (exec && ext(&path).is_empty()).then_some(Runner::Native))
        else {
            continue;
        };
        let mut g = Game::create(
            file.join(&path),
            stem(file),
            detect(&path, |p| seen.contains(&p)),
            r,
        );
        g.origin = Some((file.to_owned(), path));
        if depth == 1 {
            root.push(g)
        } else {
            wrapped.push(g)
        }
    }
    // A wrapper folder is common in distributed games. Do not mix its helpers
    // into the choices when the archive already has a root launcher.
    Ok(if root.is_empty() { wrapped } else { root })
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
        if !choices.is_empty() {
            if known.contains(p.as_path()) {
                return Err("这个游戏目录已入库。更新时请选解压到另一个目录的新版。".into());
            }
            pending.batch = false;
            pending.add(p, choices, incoming);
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
                local_choices(&source)
            } else {
                packed_games(&source, &mut pending.passwords)
            };
            if pending.passwords.cancelled {
                return Err("已取消导入。".into());
            }
            match result {
                Ok(choices) => {
                    count += choices.len();
                    if count > 5000 {
                        return Err("启动文件超过 5000 个，请分批扫描。".into());
                    }
                    pending.add(source, choices, incoming)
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
        let mut choices = packed_games(&p, &mut pending.passwords)?;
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
    if pending.groups.is_empty() {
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
            "没有找到可用的启动程序，请检查压缩包的根目录或外层文件夹。"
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
pub fn expand_with(items: Vec<Game>, base: &Path, mut passwords: archive::Passwords) -> Expanded {
    let mut result = Expanded {
        games: vec![],
        stages: vec![],
        errors: vec![],
    };
    let mut packs = std::collections::BTreeMap::<PathBuf, Game>::new();
    for game in items {
        if let Some((file, _)) = &game.origin {
            if packs.contains_key(file) {
                result
                    .errors
                    .push(format!("{} · 已选择其他启动程序", name(file)));
                continue;
            }
            packs.insert(file.clone(), game);
        } else {
            result.games.push(game)
        }
    }
    for (file, mut g) in packs {
        let stage = match extract_package(&mut passwords, &file, base, &mut g.incoming) {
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

        let rel = &g.origin.as_ref().unwrap().1;
        if !crate::catalog::safe(&stage.path, rel) {
            result
                .errors
                .push(format!("{} · 启动文件变化，请重新扫描", g.title));
            continue;
        }
        g.exe = stage.path.join(rel);
        g.engine = engine(&g.exe);
        g.detect_version();
        result.games.push(g);
        result.stages.push(stage);
    }
    result
}
