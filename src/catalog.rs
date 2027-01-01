//! Local immutable component manifests. Only named engine files enter the store.
use crate::{model::*, pe, services::*};
use blake2::{Blake2s256, Digest};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub struct Blob {
    pub hash: String,
    pub size: u64,
}
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Manifest {
    pub name: String,
    pub version: String,
    pub platform: String,
    pub arch: String,
    pub files: BTreeMap<String, Blob>,
}
impl Manifest {
    pub fn pin(&self, id: String) -> ComponentPin {
        ComponentPin {
            name: self.name.clone(),
            version: self.version.clone(),
            platform: self.platform.clone(),
            arch: self.arch.clone(),
            manifest_id: id,
        }
    }
    pub fn compatible(&self, other: &Self) -> bool {
        (self.name != "Electron" && !self.name.ends_with(" · 运行库") || self.files == other.files)
            && self.name == other.name
            && self.platform == other.platform
            && self.arch == other.arch
            && self.files.keys().eq(other.files.keys())
    }
}
pub type Catalog = Vec<(ComponentPin, Manifest)>;
pub fn root(base: &Path) -> PathBuf {
    base.join("components")
}
fn valid(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|x| x.is_ascii_hexdigit())
}
pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Blake2s256::digest(bytes))
}
fn atomic(dest: &Path, data: &[u8]) -> Res<()> {
    let dir = dest.parent().ok_or("无效的仓库路径")?;
    fs::create_dir_all(dir).map_err(err)?;
    let tmp = dir.join(Uuid::new_v4().to_string());
    let result = (|| {
        let mut f = File::create_new(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(err)
}
pub(crate) fn pump(p: &Path, mut target: Option<&mut File>) -> Res<Blob> {
    let mut src = File::open(p).map_err(|e| format!("{} · {e}", p.display()))?;
    let mut b = vec![0; 128 * 1024];
    let mut size = 0;
    let mut h = Blake2s256::new();
    loop {
        let n = src.read(&mut b).map_err(err)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&b[..n]);
        if let Some(ref mut f) = target {
            f.write_all(&b[..n]).map_err(err)?
        }
    }
    Ok(Blob {
        hash: format!("{:x}", h.finalize()),
        size,
    })
}
fn put(dir: &Path, p: &Path) -> Res<Blob> {
    // Re-scans verify existing objects without writing another temporary copy.
    let blob = pump(p, None)?;
    let obj = dir.join(&blob.hash);
    if !obj.is_symlink() && obj.is_file() && pump(&obj, None)?.hash == blob.hash {
        return Ok(blob);
    }
    let tmp = dir.join(format!(".{}.part", Uuid::new_v4()));
    let task = (|| {
        let mut f = File::create_new(&tmp).map_err(err)?;
        if pump(p, Some(&mut f))?.hash != blob.hash {
            return Err("复制过程中源文件发生变化，请重试".into());
        }
        f.sync_all().map_err(err)?;
        f.set_permissions(fs::Permissions::from_mode(0o500))
            .map_err(err)?;
        if pump(&tmp, None)?.hash != blob.hash {
            return Err("仓库写入校验失败".into());
        }
        fs::rename(&tmp, obj).map_err(err)?;
        Ok(blob)
    })();
    let _ = fs::remove_file(tmp);
    task
}
pub(crate) fn manifest(base: &Path, id: &str) -> Res<Manifest> {
    if !valid(id) {
        return Err("无效清单标识".into());
    }
    let data = fs::read(root(base).join("manifests").join(format!("{id}.json"))).map_err(err)?;
    if fingerprint(&data) != id {
        return Err("组件清单已损坏".into());
    }
    serde_json::from_slice(&data).map_err(err)
}
pub fn list(base: &Path) -> Catalog {
    let mut items = vec![];
    if let Ok(it) = fs::read_dir(root(base).join("manifests")) {
        for e in it.flatten() {
            let p = e.path();
            let Some(id) = p.file_stem().and_then(|v| v.to_str()) else {
                continue;
            };
            if let Ok(m) = manifest(base, id) {
                items.push((m.pin(id.to_string()), m))
            }
        }
    }
    items.sort_by_key(|(p, _)| (p.name.clone(), p.version.clone(), p.manifest_id.clone()));
    items
}
pub fn check_blob(p: &Path, b: &Blob) -> Res<()> {
    if !valid(&b.hash)
        || p.is_symlink()
        || !p.is_file()
        || fs::metadata(p).map_err(err)?.len() != b.size
        || pump(p, None)?.hash != b.hash
    {
        return Err("文件缺失或内容校验未通过".into());
    }
    Ok(())
}
pub fn verify(base: &Path, id: &str) -> Res<Manifest> {
    let m = manifest(base, id)?;
    for (path, b) in &m.files {
        if !valid(&b.hash) {
            return Err("无效内容标识".into());
        }
        let saved = pump(&root(base).join("objects").join(&b.hash), None)?;
        if saved.hash != b.hash || saved.size != b.size {
            return Err(format!("组件文件校验失败 · {path}"));
        }
    }
    Ok(m)
}
fn sample(path: &Path, limit: u64) -> Vec<u8> {
    let mut v = Vec::new();
    if path.is_symlink() || !path.is_file() {
        return v;
    }
    if let Ok(f) = File::open(path) {
        let _ = f.take(limit).read_to_end(&mut v);
    }
    v
}
fn semver(s: &str) -> Option<String> {
    let t = s.trim_matches(|c: char| !c.is_ascii_digit());
    let parts: Vec<_> = t.split('.').collect();
    ((3..=4).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() < 6 && p.bytes().all(|x| x.is_ascii_digit())))
    .then(|| t.into())
}
fn core_version(p: &Path) -> Option<String> {
    let b = sample(p, 1024 * 1024);
    let t = String::from_utf8_lossy(&b);
    t.lines()
        .find_map(|line| {
            let (_, v) = line.split_once("RPGMAKER_VERSION")?;
            let (_, v) = v.split_once('=')?;
            semver(v.split(';').next()?)
        })
        .or_else(|| {
            t.lines()
                .take(8)
                .find_map(|s| semver(s.split_once(".js v")?.1))
        })
}
fn unity_version(bytes: &[u8]) -> Option<String> {
    for s in bytes
        .split(|c| !c.is_ascii_alphanumeric() && *c != b'.')
        .filter(|s| (7..=26).contains(&s.len()))
    {
        let s = std::str::from_utf8(s).ok()?;
        if let Some((base, rev)) = s.split_once(['a', 'b', 'f', 'p']) {
            if base.starts_with(|c: char| c.is_ascii_digit())
                && base.split('.').count() == 3
                && base
                    .split('.')
                    .all(|v| !v.is_empty() && v.parse::<u32>().is_ok())
                && rev.parse::<u32>().is_ok()
            {
                return Some(s.to_owned());
            }
        }
    }
    None
}
fn pever(path: &Path) -> Option<String> {
    pe::Resources::read(path)?.version()
}
// Embedded NW.js version strings can be far inside the host binary.
// Carry the last 128 bytes between chunks so a split marker is still found.
fn nw_marker(path: &Path) -> Option<String> {
    let mut data = vec![0; 1024 * 1024 + 128];
    let mut keep = 0;
    let mut file = File::open(path).ok()?.take(192 * 1024 * 1024);
    loop {
        let n = file.read(&mut data[keep..]).ok()?;
        if n == 0 {
            return None;
        }
        let b = &data[..keep + n];
        for marker in [b"%nwver".as_slice(), b"nwjs-version", b"nw.js/"] {
            for (pos, _) in b
                .windows(marker.len())
                .enumerate()
                .filter(|(_, v)| *v == marker)
            {
                let near = &b[pos.saturating_sub(36)..(pos + marker.len() + 35).min(b.len())];
                if let Some(v) = near
                    .split(|c| !c.is_ascii_digit() && *c != b'.')
                    .filter_map(|s| std::str::from_utf8(s).ok())
                    .find_map(|s| semver(s).filter(|v| v.starts_with("0.")))
                {
                    return Some(v);
                }
            }
        }
        let end = b.len();
        keep = end.min(128);
        data.copy_within(end - keep..end, 0);
    }
}
fn nw_version(exe: &Path, d: &Path) -> Option<String> {
    for p in [d.join("nw.dll"), exe.to_owned(), d.join("lib/libnw.so")] {
        if !p.is_file() || p.is_symlink() {
            continue;
        }
        if let Some(v) = pever(&p)
            .filter(|s| s.starts_with("0."))
            .or_else(|| nw_marker(&p))
        {
            return Some(v);
        }
    }
    None
}
pub(crate) fn safe(d: &Path, rel: &Path) -> bool {
    let mut p = d.to_path_buf();
    for part in rel.components() {
        if !matches!(part, Component::Normal(_)) {
            return false;
        }
        p.push(part);
        if p.is_symlink() {
            return false;
        }
    }
    p.is_file()
}
fn collect(d: &Path, folder: &str, allow: &[&str], out: &mut Vec<String>) {
    if d.join(folder).is_symlink() {
        return;
    }
    let Ok(it) = fs::read_dir(d.join(folder)) else {
        return;
    };
    for file in it.flatten() {
        let Ok(t) = file.file_type() else { continue };
        let rel = format!("{folder}/{}", file.file_name().to_string_lossy());
        if t.is_dir() && rel.matches('/').count() < 6 {
            collect(d, &rel, allow, out)
        } else if t.is_file() && allow.iter().any(|a| rel.to_lowercase().ends_with(a)) {
            out.push(rel)
        }
    }
}
pub fn icon_path(base: &Path, g: &Game) -> PathBuf {
    base.join("icons").join(format!("{}.png", g.id))
}
fn read_icon(base: &Path, g: &Game, d: &Path) {
    let dst = icon_path(base, g);
    if let Some(png) = pe::Resources::read(&g.exe).and_then(|r| r.icon()) {
        if atomic(&dst, &png).is_ok() {
            return;
        }
    }
    let stem = g.exe.file_stem().unwrap_or_default().to_string_lossy();
    for rel in [
        format!("{stem}.png"),
        format!("{stem}_Data/Resources/UnityPlayer.png"),
        "www/icon/icon.png".into(),
        "icon/icon.png".into(),
        "icon.png".into(),
        ".DirIcon".into(),
    ] {
        if safe(d, Path::new(&rel)) {
            let data = sample(&d.join(&rel), 8 * 1024 * 1024);
            if data.starts_with(b"\x89PNG") && atomic(&dst, &data).is_ok() {
                return;
            }
        }
    }
    let _ = fs::remove_file(dst);
}
pub fn index(base: &Path, game: &mut Game) -> Res<()> {
    let (kind, dir) = crate::import::engines::location(&game.exe);
    if !kind.is_empty() || game.engine == "RPG Maker" {
        game.engine = kind
    }
    let pins = extract_at(base, game, &dir)?;
    game.integration.detected = pins;
    game.integration.probe_revision = crate::import::engines::REVISION;
    game.integration.scanned = true;
    Ok(())
}
#[cfg(test)]
pub fn extract(base: &Path, g: &Game) -> Res<Vec<ComponentPin>> {
    let (kind, dir) = crate::import::engines::location(&g.exe);
    let mut game = g.clone();
    if !kind.is_empty() {
        game.engine = kind
    }
    extract_at(base, &game, &dir)
}
pub(crate) fn extract_at(base: &Path, g: &Game, d: &Path) -> Res<Vec<ComponentPin>> {
    if crate::sharing::managed(base, g) {
        return Ok(g.integration.detected.clone());
    }
    if !g.exe.is_file() {
        return Err("启动文件离线".into());
    }
    let root_dir = g.exe.parent().ok_or("无效程序路径")?;
    let prefix = d.strip_prefix(root_dir).map_err(err)?;
    if prefix.components().count() > 1 || d.is_symlink() || d.canonicalize().map_err(err)? != d {
        return Err("组件目录不可用或包含链接。".into());
    }
    read_icon(base, g, d);
    let mut detected = vec![];
    let obj = root(base).join("objects");
    fs::create_dir_all(&obj).map_err(err)?;
    let arch = pe::arch(&g.exe);
    let platform = if g
        .exe
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
    {
        "Windows"
    } else {
        "Linux"
    };
    let mut add = |name: &str, version: Option<String>, files: Vec<String>| -> Res<()> {
        let mut set = BTreeMap::new();
        for rel in files {
            let rel = prefix.join(rel);
            if !safe(root_dir, &rel) {
                continue;
            }
            let path = root_dir.join(&rel);
            let slot = if path == g.exe {
                "@player".into()
            } else {
                rel.to_str().ok_or("组件路径无法保存")?.to_owned()
            };
            set.insert(slot, put(&obj, &path)?);
        }
        if set.is_empty() {
            return Ok(());
        }
        let m = Manifest {
            name: name.into(),
            version: version.unwrap_or_else(|| "未标版本".into()),
            platform: platform.into(),
            arch: arch.clone(),
            files: set,
        };
        let bytes = serde_json::to_vec_pretty(&m).map_err(err)?;
        let id = fingerprint(&bytes);
        atomic(
            &root(base).join("manifests").join(format!("{id}.json")),
            &bytes,
        )?;
        detected.push(m.pin(id));
        Ok(())
    };
    let stem = g.exe.file_stem().unwrap_or_default().to_string_lossy();
    let mut data = d.join(format!("{stem}_Data"));
    if !data.is_dir() && g.engine == "Unity" {
        let mut dirs = fs::read_dir(d).map_err(err)?.flatten().filter(|e| {
            e.file_type().is_ok_and(|t| t.is_dir())
                && e.file_name().to_string_lossy().ends_with("_Data")
        });
        if let Some(entry) = dirs.next() {
            if dirs.next().is_none() {
                data = entry.path();
            }
        }
    }
    if g.engine == "Unity"
        || d.join("UnityPlayer.dll").is_file()
        || d.join("UnityPlayer.so").is_file()
    {
        let player = if platform == "Windows" {
            "UnityPlayer.dll"
        } else {
            "UnityPlayer.so"
        };
        let version = [
            "globalgamemanagers",
            "data.unity3d",
            "mainData",
            "resources.assets",
        ]
        .iter()
        .find_map(|f| unity_version(&sample(&data.join(f), 65536)))
        .or_else(|| pever(&d.join(player)))
        .or_else(|| pever(&g.exe).and_then(|v| unity_version(v.as_bytes())));
        let mut libs = vec![
            player.into(),
            "UnityCrashHandler64.exe".into(),
            "UnityCrashHandler32.exe".into(),
            "UnityCrashHandler64".into(),
        ];
        collect(
            d,
            "MonoBleedingEdge",
            &[".dll", ".so", ".config", ".xml"],
            &mut libs,
        );
        add("Unity Player", version, libs)?;
    }
    for (prefix, engine) in [("rpg", "RPG Maker MV"), ("rmmz", "RPG Maker MZ")] {
        for dir in ["www/js", "js"] {
            let core = d.join(format!("{dir}/{prefix}_core.js"));
            if !core.is_file() {
                continue;
            }
            let version = core_version(&core);
            let names = [
                "core", "managers", "objects", "scenes", "sprites", "windows",
            ]
            .iter()
            .map(|s| format!("{dir}/{prefix}_{s}.js"))
            .collect();
            add(engine, version, names)?;
            break;
        }
    }
    if g.engine == "Electron" && safe(d, Path::new("resources/app.asar")) {
        let mut libs = vec![];
        collect(d, "locales", &[".pak"], &mut libs);
        for file in [
            "chrome_100_percent.pak",
            "chrome_200_percent.pak",
            "resources.pak",
            "icudtl.dat",
            "snapshot_blob.bin",
            "v8_context_snapshot.bin",
            "natives_blob.bin",
            "ffmpeg.dll",
            "libGLESv2.dll",
            "libEGL.dll",
            "d3dcompiler_47.dll",
            "vk_swiftshader.dll",
            "vulkan-1.dll",
            "chrome_elf.dll",
            "libffmpeg.so",
            "libGLESv2.so",
            "libEGL.so",
        ] {
            libs.push(file.to_owned());
        }
        // Custom Electron hosts usually expose the game's version. Only label
        // the framework with a version from a runtime DLL.
        let v = pever(&d.join("chrome_elf.dll"));
        add("Electron", v, libs)?;
    }
    if (g.engine.starts_with("RPG Maker") || g.engine == "NW.js" || d.join("package.json").exists())
        && ["nw.pak", "nw.dll", "lib/libnw.so", "nw_100_percent.pak"]
            .iter()
            .any(|n| d.join(n).is_file())
    {
        let version = nw_version(if d == root_dir { &g.exe } else { d }, d);
        let mut libs: Vec<String> = [
            "nw.dll",
            "node.dll",
            "nw.pak",
            "nw_100_percent.pak",
            "nw_200_percent.pak",
            "chrome_100_percent.pak",
            "chrome_200_percent.pak",
            "resources.pak",
            "snapshot_blob.bin",
            "v8_context_snapshot.bin",
            "natives_blob.bin",
            "icudtl.dat",
            "ffmpeg.dll",
            "ffmpegsumo.dll",
            "libGLESv2.dll",
            "libEGL.dll",
            "d3dcompiler_47.dll",
            "pdf.dll",
            "lib/libnw.so",
            "lib/libffmpeg.so",
            "lib/libnode.so",
            "lib/libEGL.so",
            "lib/libGLESv2.so",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        collect(d, "locales", &[".pak"], &mut libs);
        // A stand-alone NW host is part of the runtime. Don't ingest packed games.
        if root_dir == d
            && d.join("package.json").is_file()
            && version.is_some()
            && arch != "unknown"
            && !packed(&g.exe)
        {
            libs.push(g.exe.file_name().unwrap().to_string_lossy().into_owned())
        }
        add("NW.js", version, libs)?;
    }
    if matches!(
        g.engine.as_str(),
        "WOLF RPG Editor"
            | "GameMaker"
            | "Pixel Game Maker"
            | "Godot"
            | "LiveMaker"
            | "Clickteam Fusion"
            | "Ren’Py"
            | "KiriKiri"
            | "NScripter"
            | "Unreal Engine"
    ) {
        let names = [
            "d3dx9_43.dll",
            "d3dx9_42.dll",
            "libvorbis.dll",
            "libvorbisfile.dll",
            "libogg.dll",
            "SDL2.dll",
            "SDL2_image.dll",
            "SDL2_mixer.dll",
            "OpenAL32.dll",
            "vcruntime140.dll",
            "msvcp140.dll",
            "msvcr100.dll",
            "msvcp100.dll",
            "d3dcompiler_47.dll",
            "libGLESv2.dll",
            "libEGL.dll",
            "fmod.dll",
            "bass.dll",
        ];
        let libs = names.into_iter().map(String::from).collect();
        add(&format!("{} · 运行库", g.engine), None, libs)?;
    }
    if d.join("Game.ini").exists() || g.engine.starts_with("RPG Maker") {
        let ini = String::from_utf8_lossy(&sample(&d.join("Game.ini"), 65536)).to_ascii_lowercase();
        for sub in ["", "System"] {
            if let Ok(it) = fs::read_dir(d.join(sub)) {
                for e in it.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    let l = n.to_ascii_lowercase();
                    if l.starts_with("rgss")
                        && l.ends_with(".dll")
                        && (!ini.contains("rgss") || ini.contains(&l))
                    {
                        let rel = if sub.is_empty() {
                            n.clone()
                        } else {
                            format!("{sub}/{n}")
                        };
                        let series = match l.as_bytes().get(4) {
                            Some(b'3') => "RGSS3",
                            Some(b'2') => "RGSS2",
                            _ => "RGSS",
                        };
                        add(
                            series,
                            pever(&e.path()).or_else(|| Some(n[..n.len() - 4].into())),
                            vec![rel],
                        )?;
                    }
                }
            }
        }
    }
    Ok(detected)
}
fn packed(path: &Path) -> bool {
    use std::io::{Seek, SeekFrom};
    let Ok(mut f) = File::open(path) else {
        return true;
    };
    if let Ok(m) = f.metadata() {
        let _ = f.seek(SeekFrom::Start(m.len().saturating_sub(66000)));
    }
    let mut tail = vec![];
    f.read_to_end(&mut tail).is_err() || tail.windows(4).any(|s| s == b"PK\x05\x06")
}

pub struct Vault(pub PathBuf);
impl ComponentProvider for Vault {
    fn resolve(&self, g: &Game) -> Res<Resolved> {
        let mut paths = crate::sharing::mounts(&self.0, g)?;
        let dir = g.exe.parent().ok_or("找不到游戏目录")?;
        for p in &g.integration.components {
            let orig = g
                .integration
                .detected
                .iter()
                .find(|a| a.name == p.name)
                .ok_or("此游戏的组件信息已变化，请重新选择版本")?;
            let local = manifest(&self.0, &orig.manifest_id)?;
            let wanted = verify(&self.0, &p.manifest_id)?;
            if !local.compatible(&wanted)
                || wanted.name != p.name
                || wanted.version != p.version
                || wanted.platform != p.platform
                || wanted.arch != p.arch
            {
                return Err("组件类型、位数或文件布局不匹配".into());
            }
            for (rel, b) in &wanted.files {
                let rel = if rel == "@player" {
                    Path::new(g.exe.file_name().ok_or("主程序无效")?)
                } else {
                    Path::new(rel)
                };
                if !safe(dir, rel) {
                    return Err(format!("原始文件缺失或路径不安全 · {}", rel.display()));
                }
                paths.retain(|(_, dest)| dest != &dir.join(rel));
                paths.push((root(&self.0).join("objects").join(&b.hash), dir.join(rel)));
            }
        }
        Ok(Resolved { paths })
    }
}
