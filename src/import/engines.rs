//! Fingerprint a runtime without executing the launcher or reading game archives.
use super::*;
use std::os::unix::fs::FileExt;
pub(crate) const REVISION: u8 = 1;

fn family(data: &str) -> &'static str {
    let s = data.to_ascii_lowercase();
    for (marker, engine) in [
        ("wolf rpg editor", "WOLF RPG Editor"),
        ("pixel game maker", "Pixel Game Maker"),
        ("godot engine", "Godot"),
        ("godot", "Godot"),
        ("yoyogames", "GameMaker"),
        ("gamemaker", "GameMaker"),
        ("clickteam", "Clickteam Fusion"),
        ("livemaker", "LiveMaker"),
        ("nscripter", "NScripter"),
        ("kirikiri", "KiriKiri"),
    ] {
        if s.contains(marker) {
            return engine;
        }
    }
    ""
}

fn signature(p: &Path) -> &'static str {
    if p.is_symlink() || !p.is_file() {
        return "";
    }
    if let Some(r) = crate::pe::Resources::read(p) {
        let label = family(&r.product_strings());
        if !label.is_empty() {
            return label;
        }
    }
    let Ok(f) = fs::File::open(p) else { return "" };
    let Ok(m) = f.metadata() else { return "" };
    let mut buf = vec![0; (1 << 20).min(m.len() as usize)];
    for offset in [0, m.len().saturating_sub(buf.len() as u64)] {
        if f.read_exact_at(&mut buf, offset).is_ok() {
            let label = family(&String::from_utf8_lossy(&buf));
            if !label.is_empty() {
                return label;
            }
        }
        if m.len() <= buf.len() as u64 {
            break;
        }
    }
    ""
}

// Some distributions have a language/DRM launcher next to one real game.
// Never guess between two child games, follow links or walk up from an exe.
pub(crate) fn location(exe: &Path) -> (String, PathBuf) {
    let Some(root) = exe.parent() else {
        return Default::default();
    };
    let at = |p: &Path| detect(p, |q| q.exists() && !q.is_symlink());
    let primary = at(exe);
    if !primary.is_empty() {
        return (primary, root.into());
    }
    let mut found = None;
    if let Ok(entries) = fs::read_dir(root) {
        for (i, e) in entries.flatten().enumerate() {
            if i == 1024 {
                found = None;
                break;
            }
            if !e.file_type().is_ok_and(|t| t.is_dir())
                || e.file_name().to_str().is_none_or(|v| v.starts_with('.'))
            {
                continue;
            }
            let path = e.path();
            let kind = at(&path.join(exe.file_name().unwrap_or_default()));
            if matches!(
                kind.as_str(),
                "Unity" | "RPG Maker MV" | "RPG Maker MZ" | "Electron" | "NW.js"
            ) {
                if found.is_some() {
                    return (String::new(), root.into());
                }
                found = Some((kind, path))
            }
        }
    }
    if let Some(pair) = found {
        return pair;
    }
    let ini = root.join("Game.ini");
    if ini.is_file() && !ini.is_symlink() {
        let mut bytes = Vec::new();
        if fs::File::open(ini)
            .and_then(|f| f.take(65536).read_to_end(&mut bytes))
            .is_ok()
            && String::from_utf8_lossy(&bytes)
                .to_ascii_lowercase()
                .lines()
                .any(|s| {
                    s.trim_start().starts_with("library")
                        && s.contains("rgss")
                        && s.contains(".dll")
                })
        {
            return ("RPG Maker".into(), root.into());
        }
    }
    let kind = signature(exe);
    if !kind.is_empty() {
        return (kind.into(), root.into());
    }
    if let Ok(entries) = fs::read_dir(root) {
        for f in entries.take(512).flatten() {
            if !f.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let name = f.file_name().to_string_lossy().to_ascii_lowercase();
            if name.ends_with(".pck") {
                let mut magic = [0; 4];
                if fs::File::open(f.path())
                    .and_then(|mut f| f.read_exact(&mut magic))
                    .is_ok()
                    && magic == *b"GDPC"
                {
                    return ("Godot".into(), root.into());
                }
            }
            if name.starts_with("rgss") && name.ends_with(".dll")
                || name.ends_with(".rgss3a")
                || name.ends_with(".rgss2a")
                || name.ends_with(".rgssad")
            {
                return ("RPG Maker".into(), root.into());
            }
        }
    }
    (String::new(), root.into())
}
