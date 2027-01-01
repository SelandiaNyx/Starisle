//! Game release metadata is separate from both the user title and engine pins.
//! Read only bounded files. No game process, script or DLL is executed.
mod unity;
use crate::{catalog, model::Game, pe};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::LazyLock,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Version {
    pub value: String,
    pub source: String,
}
impl Version {
    fn from_value(s: &str, source: impl Into<String>) -> Option<Self> {
        Some(Self {
            value: parse_value(s)?,
            source: source.into(),
        })
    }
}
const NUMBER: &str = r"[0-9]{1,9}(?:\.[0-9]{1,9}){1,3}(?:[-_.]?(?:alpha|beta|rc|demo|a|b|r|hotfix|patch)[.-]?[0-9]{0,5}|[a-e])?(?:\+[a-z0-9.-]{1,16})?";
const PREFIX: &str = r"(?:version|ver\.?|v|版本号?|版本|游戏版本)\s*[:：=_-]?\s*";
static VALUE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)^(?:{PREFIX})?(?P<pre>alpha|beta|rc)?\s*(?P<n>{NUMBER})$"
    ))
    .unwrap()
});
static TAG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(?P<mark>{PREFIX})?(?P<pre>alpha|beta|rc)?\s*(?P<n>{NUMBER})"
    ))
    .unwrap()
});

fn parse_value(s: &str) -> Option<String> {
    let s = s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{feff}' | '"' | '\''));
    if s.len() > 64 {
        return None;
    }
    let fields = VALUE.captures(s)?;
    let v = fields.name("n")?.as_str();
    if v == "0.0.0.0" {
        return None;
    }
    Some(if let Some(pre) = fields.name("pre") {
        format!("{v}-{}", pre.as_str().to_lowercase())
    } else {
        v.to_string()
    })
}
/// Return the unmodified name minus one release tag, preserving other labels,
/// e.g. language, edition and a sequel number. Bare integers are never tags.
pub fn title_parts(s: &str) -> (String, Option<String>) {
    let mut best = None;
    for m in TAG.captures_iter(s) {
        let found = m.get(0).unwrap();
        let left = &s[..found.start()];
        let right = &s[found.end()..];
        let marked = m.name("mark").is_some() || m.name("pre").is_some();
        if right.starts_with(|ch: char| ch.is_ascii_alphanumeric())
            || right.starts_with('.') && right.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        {
            continue;
        }
        if !marked
            && !found.as_str().starts_with(char::is_whitespace)
            && left.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '.')
        {
            continue;
        }
        if !marked && best.as_ref().is_some_and(|(explicit, _, _)| *explicit) {
            continue;
        }
        let Some(value) = parse_value(found.as_str()) else {
            continue;
        };
        let mut before = left.trim_end();
        let mut after = right.trim_start();
        for (open, close) in [
            ('(', ')'),
            ('（', '）'),
            ('[', ']'),
            ('【', '】'),
            ('{', '}'),
        ] {
            if let (Some(l), Some(r)) = (before.strip_suffix(open), after.strip_prefix(close)) {
                before = l.trim_end();
                after = r.trim_start();
                break;
            }
        }
        let before = before.trim_end_matches(['-', '_', '.', ' ']);
        let after = after.trim_start_matches(['-', '_', ' ']);
        let base = match (before.is_empty(), after.is_empty()) {
            (true, _) => after.to_string(),
            (_, true) => before.to_string(),
            _ => format!("{before} {after}"),
        };
        best = Some((marked, base, value));
    }
    best.map(|(_, name, v)| (name, Some(v)))
        .unwrap_or_else(|| (s.to_string(), None))
}
pub fn numeric_parts(value: &str) -> Vec<u32> {
    let core = value
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .next()
        .unwrap_or("");
    let mut nums: Vec<u32> = core.split('.').filter_map(|s| s.parse().ok()).collect();
    while nums.len() > 1 && nums.last() == Some(&0) {
        nums.pop();
    }
    nums
}
pub(super) fn metadata_file(dir: &Path, rel: &str) -> Option<File> {
    if !catalog::safe(dir, Path::new(rel)) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir.join(rel))
        .ok()?;
    file.metadata().ok()?.is_file().then_some(file)
}
fn read_text(dir: &Path, rel: &str) -> Option<String> {
    let file = metadata_file(dir, rel)?;
    let max = if rel.ends_with("System.json") {
        2 * 1024 * 1024
    } else {
        128 * 1024
    };
    if file.metadata().ok()?.len() > max {
        return None;
    }
    let mut text = String::new();
    file.take(max).read_to_string(&mut text).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_owned())
}
fn from_title(title: &str, source: String) -> Option<Version> {
    let (_, value) = title_parts(title);
    Some(Version {
        value: value?,
        source,
    })
}
fn manifest(dir: &Path, rel: &str) -> Option<Version> {
    let data: serde_json::Value = serde_json::from_str(&read_text(dir, rel)?).ok()?;
    for key in [
        "gameVersion",
        "game_version",
        "GameVersion",
        "releaseVersion",
        "productVersion",
        "bundleVersion",
    ] {
        if let Some(v) = data[key]
            .as_str()
            .and_then(|s| Version::from_value(s, format!("{rel} · {key}")))
        {
            return Some(v);
        }
    }
    // RPG Maker's versionId is a save compatibility identifier. Do not
    // treat this integer (or the version of NW.js) as a release number.
    for key in ["/gameTitle", "/window/title", "/title"] {
        if let Some(v) = data
            .pointer(key)
            .and_then(|t| t.as_str())
            .and_then(|s| from_title(s, format!("{rel} · 游戏标题")))
        {
            return Some(v);
        }
    }
    Version::from_value(data["version"].as_str()?, format!("{rel} · version"))
}
fn settings(dir: &Path, rel: &str) -> Option<Version> {
    let mut fallback = None;
    for line in read_text(dir, rel)?.lines().take(4096) {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let val = val.split([';', '#']).next()?.trim();
        match key.as_str() {
            "version"
            | "gameversion"
            | "game_version"
            | "projectversion"
            | "config/version"
            | "define config.version"
            | "productversion" => {
                if let Some(v) = Version::from_value(val, format!("{rel} · {key}")) {
                    return Some(v);
                }
            }
            "title" | "gametitle" => fallback = from_title(val, format!("{rel} · 游戏标题")),
            _ => {}
        }
    }
    fallback
}
pub fn detect(g: &Game) -> Option<Version> {
    let dir = g.exe.parent()?;
    if !g.exe.is_file() {
        return None;
    }
    for rel in [
        "game_version.txt",
        "GameVersion.txt",
        "version.txt",
        "Version.txt",
        "VERSION",
        "version",
        "版本.txt",
        "www/version.txt",
    ] {
        if let Some(v) = read_text(dir, rel).and_then(|s| Version::from_value(&s, rel)) {
            return Some(v);
        }
    }
    for rel in [
        "version.json",
        "Version.json",
        "game.json",
        "www/data/System.json",
        "data/System.json",
        "www/package.json",
        "package.json",
    ] {
        if let Some(v) = manifest(dir, rel) {
            return Some(v);
        }
    }
    static HTML_TITLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)<title[^>]*>([^<>]{1,256})</title>").unwrap());
    for rel in ["www/index.html", "index.html"] {
        if let Some(text) = read_text(dir, rel) {
            if let Some(v) = HTML_TITLE
                .captures(&text)
                .and_then(|c| from_title(&c[1], format!("{rel} · 游戏标题")))
            {
                return Some(v);
            }
        }
    }
    for rel in [
        "Game.ini",
        "game.ini",
        "version.ini",
        "Config/DefaultGame.ini",
        "game/options.rpy",
        "project.godot",
    ] {
        if let Some(v) = settings(dir, rel) {
            return Some(v);
        }
    }
    if g.engine == "Unity" {
        let stem = g.exe.file_stem()?.to_str()?;
        if let Some((value, file)) = unity::read(dir, stem) {
            return Some(Version {
                value,
                source: format!("Unity PlayerSettings · {file}"),
            });
        }
    }
    // Generic launchers and framework binaries have their own release streams.
    if g.engine.starts_with("RPG Maker")
        || matches!(g.engine.as_str(), "Ren’Py" | "Godot")
        || ["nw.dll", "nw.pak", "nw_100_percent.pak", "lib/libnw.so"]
            .iter()
            .any(|p| dir.join(p).is_file())
        || dir.join("resources/app.asar").is_file()
        || g.exe.is_symlink()
    {
        return None;
    }
    let exe = g.exe.file_name()?.to_str()?;
    if !exe.to_ascii_lowercase().ends_with(".exe") {
        return None;
    }
    let (version, key) = pe::Resources::read(&g.exe)?.product_release()?;
    if version == "1.0.0.0" {
        return None;
    }
    if g.engine == "Unity"
        && (version.starts_with("20") || version.starts_with("6000.") || key == "FileVersion")
    {
        return None;
    }
    Version::from_value(&version, format!("{exe} · {key}"))
}
impl Game {
    pub fn detect_version(&mut self) {
        self.game_version = detect(self)
    }
    pub fn display_parts(&self) -> (String, Option<String>) {
        let Some(v) = &self.game_version else {
            return (self.title.clone(), None);
        };
        let (base, _) = title_parts(&self.title);
        (base, Some(format!("V{}", v.value)))
    }
    pub fn display_title(&self) -> String {
        let (base, tag) = self.display_parts();
        match tag {
            Some(tag) if base.is_empty() => tag,
            Some(tag) => format!("{base} {tag}"),
            None => base,
        }
    }
    pub fn version_note(&self) -> String {
        let (_, hint) = title_parts(&self.title);
        match &self.game_version {
            Some(v) => {
                let mut s = format!("V{}  ·  {}", v.value, v.source);
                if let Some(name) = hint.filter(|x| !x.eq_ignore_ascii_case(&v.value)) {
                    s.push_str(&format!("  ·  名称标注 V{name}，显示文件版本"))
                }
                s
            }
            None => match hint {
                Some(n) => format!("名称标注 V{n}  ·  游戏文件未提供可识别的版本"),
                None => "未识别到游戏版本，保留原名称".to_string(),
            },
        }
    }
}
