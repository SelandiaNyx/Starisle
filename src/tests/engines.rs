use super::*;
use crate::{catalog, sharing};
#[test]
fn electron_does_not_share_the_game_or_the_host() {
    let t = Temp::make();
    let d = t.0.join("game");
    fs::create_dir_all(d.join("resources")).unwrap();
    fs::create_dir(d.join("locales")).unwrap();
    for n in [
        "resources/app.asar",
        "Game.exe",
        "ffmpeg.dll",
        "locales/zh.pak",
        "icudtl.dat",
        "chrome_100_percent.pak",
        "save.bin",
    ] {
        fs::write(d.join(n), n).unwrap();
    }
    let mut g = import::candidate(&d.join("Game.exe"), true).unwrap();
    assert_eq!(g.engine, "Electron");
    g.integration.detected = catalog::extract(&t.0, &g).unwrap();
    let plan = sharing::scan(&t.0, &[g]).pop().unwrap().plan.unwrap();
    assert_eq!(plan.files.len(), 4);
    assert!(plan
        .files
        .iter()
        .all(|f| f.component.starts_with("Electron")
            && !f.rel.ends_with("Game.exe")
            && !f.rel.ends_with("app.asar")));
}
#[test]
fn child_runtime_keeps_wrapper_relative_paths_and_restores() {
    let t = Temp::make();
    let inner = t.0.join("game/bin");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("UnityPlayer.dll"), b"unity").unwrap();
    let wrapper = t.0.join("game/Launch.exe");
    fs::write(&wrapper, b"MZ").unwrap();
    let mut g = import::candidate(&wrapper, true).unwrap();
    assert_eq!(g.engine, "Unity");
    g.integration.detected = catalog::extract(&t.0, &g).unwrap();
    let plan = sharing::scan(&t.0, &[g.clone()])
        .pop()
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(plan.files[0].rel, Path::new("bin/UnityPlayer.dll"));
    sharing::reclaim(&t.0, std::slice::from_ref(&g), &g, &plan).unwrap();
    assert_eq!(
        sharing::mounts(&t.0, &g).unwrap()[0].1,
        inner.join("UnityPlayer.dll")
    );
    sharing::restore(&t.0, &g).unwrap();
    assert_eq!(fs::read(inner.join("UnityPlayer.dll")).unwrap(), b"unity");
    fs::create_dir_all(t.0.join("game/alt/js")).unwrap();
    fs::write(t.0.join("game/alt/js/rmmz_core.js"), "text").unwrap();
    assert!(catalog::extract(&t.0, &g).unwrap().is_empty());
}
#[test]
fn distinguish_wolf_and_common_runtime_markers() {
    let t = Temp::make();
    fs::create_dir(t.0.join("Data")).unwrap();
    fs::write(t.0.join("Game.ini"), b"[Game]").unwrap();
    assert_ne!(sample(&t.0).engine, "RPG Maker");
    fs::write(t.0.join("Data/BasicData.wolf"), b"assets").unwrap();
    assert_eq!(sample(&t.0).engine, "WOLF RPG Editor");
    fs::remove_file(t.0.join("Data/BasicData.wolf")).unwrap();
    fs::write(t.0.join("data.win"), b"x").unwrap();
    assert_eq!(sample(&t.0).engine, "GameMaker");
    fs::remove_file(t.0.join("data.win")).unwrap();
    fs::write(t.0.join("other.pck"), b"GDPC").unwrap();
    assert_eq!(sample(&t.0).engine, "Godot");
}

#[test]
fn wrapped_mz_and_rgss_markers_survive_rescan() {
    let t = Temp::make();
    let d = t.0.join("app");
    let child = d.join("local");
    fs::create_dir_all(child.join("js")).unwrap();
    fs::write(child.join("js/rmmz_core.js"), b"// rmmz_core.js v1.8.1").unwrap();
    let game = sample(&d);
    assert_eq!(game.engine, "RPG Maker MZ");
    let pins = catalog::extract(&t.0, &game).unwrap();
    assert_eq!(pins[0].version, "1.8.1");
    fs::write(
        t.0.join("Game.ini"),
        br"[Game]
Library=System\RGSS301.dll",
    )
    .unwrap();
    assert_eq!(sample(&t.0).engine, "RPG Maker");
}
#[test]
fn godot_overlay_cannot_shadow_version_resources() {
    let t = Temp::make();
    let path = t.0.join("Export.exe");
    let mut data = vec![0; 2048];
    data[0..2].copy_from_slice(b"MZ");
    data[60..64].copy_from_slice(&128u32.to_le_bytes());
    data[128..132].copy_from_slice(b"PE\0\0");
    data[134..136].copy_from_slice(&2u16.to_le_bytes());
    data[148..150].copy_from_slice(&240u16.to_le_bytes());
    data[152..154].copy_from_slice(&0x20bu16.to_le_bytes());
    data[280..284].copy_from_slice(&0x3000u32.to_le_bytes());
    for (i, addr, size, ptr) in [
        (392, 0x1000u32, 0x4000000u32, 2048u32),
        (432, 0x3000, 1024, 1024),
    ] {
        data[i + 8..i + 12].copy_from_slice(&1024u32.to_le_bytes());
        data[i + 12..i + 16].copy_from_slice(&addr.to_le_bytes());
        data[i + 16..i + 20].copy_from_slice(&size.to_le_bytes());
        data[i + 20..i + 24].copy_from_slice(&ptr.to_le_bytes());
    }
    for (i, c) in "Godot Engine".encode_utf16().enumerate() {
        data[1800 + i * 2..1802 + i * 2].copy_from_slice(&c.to_le_bytes());
    }
    fs::write(&path, data).unwrap();
    assert_eq!(import::candidate(&path, true).unwrap().engine, "Godot");
}
