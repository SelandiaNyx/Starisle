//! Search only game-owned paths. Never walk a whole prefix or a home directory.
use super::*;
use crate::{launch, upgrade};
use std::collections::BTreeSet;

fn component(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 240
        && !s.contains(['/', '\\', '\0', ':'])
        && !matches!(s, "." | "..")
}
fn candidate(names: &mut BTreeSet<String>, value: &str) {
    let name = value.trim();
    if component(name)
        && upgrade::useful(&name.to_lowercase())
        && !matches!(
            name.to_lowercase().as_str(),
            "www"
                | "data"
                | "system"
                | "saved"
                | "config"
                | "settings"
                | "renpy"
                | "unity"
                | "unity3d"
                | "temp"
                | "defaultcompany"
                | "default company"
                | "documents"
                | "microsoft"
                | "windows"
                | "local"
                | "steam"
                | "common"
                | "public"
                | "my games"
                | "users"
        )
    {
        names.insert(name.to_owned());
    }
}
fn children(parent: &Path, keys: &[&str]) -> Vec<PathBuf> {
    if parent.is_symlink() {
        return vec![];
    }
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            keys.iter()
                .any(|key| e.file_name().to_string_lossy().eq_ignore_ascii_case(key))
                && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|e| e.path())
        .collect()
}
fn folder_list(base: &Path, dirs: &mut Vec<PathBuf>) {
    dirs.extend(children(
        base,
        &["save", "saves", "savedata", "savegames", "save_data"],
    ));
    for saved in children(base, &["saved"]) {
        dirs.extend(children(&saved, &["savegames"]))
    }
}
fn unity_names(base: &Path, stem: &str) -> Option<(String, String)> {
    let rel = PathBuf::from(format!("{stem}_Data/app.info"));
    if !catalog::safe(base, &rel) {
        return None;
    }
    let mut text = String::new();
    fs::File::open(base.join(rel))
        .ok()?
        .take(4096)
        .read_to_string(&mut text)
        .ok()?;
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let (a, b) = (lines.next()?.trim(), lines.next()?.trim());
    (component(a) && component(b)).then(|| (a.into(), b.into()))
}
fn special_files(
    dir: &Path,
    loose: bool,
    rel: &Path,
    depth: usize,
    list: &mut Vec<PathBuf>,
) -> Res<()> {
    if depth > 12 {
        return Err(format!(
            "存档子目录过深，请指定更小的目录 {}",
            dir.display()
        ));
    }
    for e in fs::read_dir(dir.join(rel)).map_err(err)? {
        let e = e.map_err(err)?;
        if e.file_name().as_encoded_bytes().starts_with(b".") {
            continue;
        }
        let ty = e.file_type().map_err(err)?;
        let p = rel.join(e.file_name());
        if ty.is_dir() && !loose {
            special_files(dir, loose, &p, depth + 1, list)?;
        } else if ty.is_file() {
            if loose && upgrade::classify(&p) != Some(false) {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(
                ext.as_str(),
                "exe"
                    | "dll"
                    | "so"
                    | "sh"
                    | "bat"
                    | "cmd"
                    | "msi"
                    | "desktop"
                    | "appimage"
                    | "com"
                    | "lnk"
                    | "js"
                    | "py"
                    | "vbs"
                    | "ps1"
                    | "rpy"
                    | "rpyc"
                    | "pck"
                    | "pak"
                    | "assets"
                    | "zip"
                    | "7z"
                    | "rar"
                    | "log"
                    | "tmp"
                    | "lock"
            ) {
                continue;
            }
            if p.to_str().is_none() {
                return Err("存档文件名不是有效 UTF-8，未进行不完整备份。".into());
            }
            if list.len() >= 10000 {
                return Err("存档文件超过一万个，请指定更小的目录。".into());
            }
            list.push(p)
        }
    }
    Ok(())
}
fn collect(dir: &Path, base: &Path, loose: bool, out: &mut Vec<Source>) -> Res<()> {
    if dir.is_symlink() || !dir.is_dir() {
        return Ok(());
    }
    let path = dir.canonicalize().map_err(err)?;
    if path != dir
        || !path.starts_with(base)
        || out
            .iter()
            .any(|s| s.dir == path || (!s.loose && path.starts_with(&s.dir)))
    {
        return Ok(());
    }
    let mut files = Vec::new();
    special_files(dir, loose, Path::new(""), 0, &mut files)?;
    if !files.is_empty() || !loose {
        files.sort();
        out.push(Source {
            dir: path,
            base: base.to_owned(),
            loose,
            files,
        })
    }
    Ok(())
}
fn profiles(root: &Path, g: &Game) -> Vec<PathBuf> {
    let mut profiles = vec![];
    if g.runner != Runner::Native {
        let p = launch::prefix(root, g);
        for base in [p.join("drive_c/users"), p.join("pfx/drive_c/users")] {
            if !base.is_dir() || base.is_symlink() {
                continue;
            }
            if let Ok(items) = fs::read_dir(&base) {
                for e in items.flatten() {
                    if !e.file_type().is_ok_and(|t| t.is_dir())
                        || matches!(
                            e.file_name().to_string_lossy().to_lowercase().as_str(),
                            "public" | "default" | "all users" | "default user"
                        )
                    {
                        continue;
                    }
                    if let Ok(dir) = e.path().canonicalize() {
                        if p.canonicalize().is_ok_and(|parent| dir.starts_with(parent)) {
                            profiles.push(dir)
                        }
                    }
                }
            }
        }
    }
    profiles
}
pub(super) fn detect(root: &Path, g: &Game) -> Res<Vec<Source>> {
    let mut out = vec![];
    if let Some(path) = &g.save_dir {
        if !path.is_absolute() || !path.is_dir() || path.is_symlink() {
            return Err("自定义存档目录不可用，请检查硬盘或重新选择。".into());
        }
        let p = path.canonicalize().map_err(err)?;
        if p.parent().is_none()
            || p == gtk::glib::home_dir()
            || root.starts_with(&p)
            || g.exe.starts_with(&p)
            || p.starts_with(root.join("save-backups"))
            || p.starts_with(root.join("save-index"))
        {
            return Err("请只选择该游戏的存档子目录。".into());
        }
        collect(&p, &p, false, &mut out)?;
        return Ok(out);
    }
    let base = g
        .exe
        .parent()
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or("游戏目录不可用，请检查硬盘挂载。")?
        .canonicalize()
        .map_err(err)?;
    if base.parent().is_none() || base == gtk::glib::home_dir() {
        return Err("请为此游戏单独选择存档目录。".into());
    }
    let stem = g.exe.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let mut names = BTreeSet::new();
    for name in [
        g.title.as_str(),
        &crate::game_version::title_parts(&g.title).0,
        stem,
        base.file_name().and_then(|n| n.to_str()).unwrap_or(""),
        upgrade::internal_title(g).as_deref().unwrap_or(""),
    ] {
        candidate(&mut names, name)
    }
    let unity = unity_names(&base, stem);
    if let Some((_, product)) = &unity {
        candidate(&mut names, product)
    }
    let mut dirs = vec![];
    folder_list(&base, &mut dirs);
    for outer in children(&base, &["www", "game"]) {
        dirs.extend(children(&outer, &["save", "saves"]));
    }
    for entry in fs::read_dir(&base)
        .map_err(err)?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
    {
        let d = entry.path();
        if d.join("Saved/SaveGames").is_dir() {
            dirs.push(d.join("Saved/SaveGames"))
        }
    }
    collect(&base, &base, true, &mut out)?;
    dirs.sort();
    dirs.dedup();
    for d in dirs {
        collect(&d, &base, false, &mut out)?
    }
    let mut homes = profiles(root, g);
    homes.sort();
    homes.dedup();
    if g.runner == Runner::Native {
        homes.push(gtk::glib::home_dir())
    }
    for user in homes {
        let mut exact = vec![];
        let mut containers = vec![];
        if g.runner == Runner::Native {
            if let Some((a, b)) = &unity {
                exact.push(gtk::glib::user_config_dir().join("unity3d").join(a).join(b))
            }
            for n in &names {
                containers.push(gtk::glib::user_data_dir().join(n));
                containers.push(gtk::glib::user_config_dir().join(n));
                exact.push(user.join(".renpy").join(n))
            }
        } else {
            if let Some((a, b)) = &unity {
                exact.push(user.join("AppData/LocalLow").join(a).join(b))
            }
            for n in &names {
                for place in ["AppData/Local", "AppData/Roaming", "Documents/My Games"] {
                    containers.push(user.join(place).join(n))
                }
                exact.push(user.join("Saved Games").join(n));
                exact.push(user.join("AppData/Roaming/RenPy").join(n));
            }
        }
        // Some Windows builds omit app.info. Only consider an exact,
        // unambiguous product folder under the Unity company directory.
        if unity.is_none()
            && g.engine.eq_ignore_ascii_case("Unity")
            && !base.join(format!("{stem}_Data/app.info")).exists()
        {
            let parent = if g.runner == Runner::Native {
                gtk::glib::user_config_dir().join("unity3d")
            } else {
                user.join("AppData/LocalLow")
            };
            let mut products = Vec::new();
            for company in fs::read_dir(&parent)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            {
                for name in &names {
                    let p = company.path().join(name);
                    if p.is_dir() && !p.is_symlink() {
                        products.push(p)
                    }
                }
            }
            if products.len() == 1 {
                exact.extend(products)
            }
        }
        let mut subdirs = vec![];
        for d in containers.into_iter().filter(|p| p.is_dir()) {
            collect(&d, &user, true, &mut out)?;
            folder_list(&d, &mut subdirs)
        }
        exact.extend(subdirs);
        exact.sort();
        exact.dedup();
        for p in exact {
            collect(&p, &user, false, &mut out)?
        }
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    Ok(out)
}
