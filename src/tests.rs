mod automatic;
mod encrypted;
mod inner;
mod nested;
mod uninstall;
use crate::{import, launch, model::*, services::*};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
struct Temp(PathBuf);
impl Temp {
    fn make() -> Self {
        let path = std::env::temp_dir().join(format!("starisle-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn sample(dir: &Path) -> Game {
    let p = dir.join("simple game.sh");
    fs::write(&p, "#!/bin/bash\nprintf '%s\\n' \"$PWD\" \"$1\" \"$2\"\n").unwrap();
    import::candidate(&p, true).unwrap()
}
#[test]
fn database_roundtrip() {
    let Temp(ref dir) = Temp::make();
    let mut l = Library::default();
    let mut a = sample(dir);
    a.runner = Runner::Proton;
    a.proton = "UMU-Proton".into();
    a.favorite = true;
    l.games.push(a);
    l.games.push(Game::create(
        dir.join("B"),
        "B".into(),
        "".into(),
        Runner::Wine,
    ));
    l.save(dir).unwrap();
    let loaded = Library::load(dir).unwrap();
    assert_eq!(loaded.games[0].proton, "UMU-Proton");
    assert_eq!(loaded.games[1].runner, Runner::Wine);
    assert!(loaded.games[0].favorite && !loaded.games[1].favorite);
    fs::write(dir.join("library.json"), "not valid").unwrap();
    assert!(Library::load(dir).is_err());
    assert_eq!(
        fs::read_to_string(dir.join("library.json")).unwrap(),
        "not valid"
    );
}
#[test]
fn remove_only_forgets_entry() {
    let Temp(ref dir) = Temp::make();
    let mut db = Library::default();
    let game = sample(dir);
    db.games.push(game.clone());
    db.save(dir).unwrap();
    db.games.clear();
    db.save(dir).unwrap();
    assert!(Library::load(dir).unwrap().games.is_empty() && game.exe.exists());
}
#[test]
fn directory_and_engine_detection() {
    let Temp(ref dir) = Temp::make();
    fs::create_dir_all(dir.join("月亮/www/js")).unwrap();
    fs::create_dir_all(dir.join("A_整理的游戏名/Tools")).unwrap();
    for f in [
        "月亮/www/js/rmmz_core.js",
        "月亮/Game.exe",
        "unins000.exe",
        "Player.exe",
        "A_整理的游戏名/other.exe",
        "A_整理的游戏名/UnityPlayer.dll",
        "A_整理的游戏名/UnityCrashHandler64.exe",
        "A_整理的游戏名/Tools/patch.exe",
    ] {
        fs::write(dir.join(f), []).unwrap();
    }
    std::os::unix::fs::symlink(dir, dir.join("loop")).unwrap();
    let found = import::inspect(dir, dir, &[]).unwrap().groups;
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].title(), "A_整理的游戏名");
    assert_eq!(found[0].choose(None).unwrap().engine, "Unity");
    assert_eq!(found[1].title(), "月亮");
    let game = found[1].choose(None).unwrap();
    assert_eq!(game.engine, "RPG Maker MZ");
    assert!(import::inspect(&game.exe, dir, &[(game.exe.clone(), None)]).is_err())
}
#[test]
fn native_args_and_cwd() {
    let Temp(ref dir) = Temp::make();
    let mut g = sample(dir);
    g.args = "\"two words\" '$(invalid)'".into();
    let (mut child, _) = launch::start(&g, &Config::default(), dir, &Local, &Local).unwrap();
    assert!(child.wait().unwrap().success());
    let data = fs::read_to_string(launch::log_path(dir, &g)).unwrap();
    assert_eq!(data, format!("{}\ntwo words\n$(invalid)\n", dir.display()))
}
#[test]
fn runner_and_prefix_selection() {
    let Temp(ref dir) = Temp::make();
    let mut g = sample(dir);
    g.wine = "/bin/echo".into();
    g.umu = "/bin/echo".into();
    g.proton = "MyProton".into();
    let mut prefixes = vec![];
    for runner in [Runner::Wine, Runner::Proton] {
        g.runner = runner;
        let view = Local.prepare(&g, &Local.resolve(&g).unwrap()).unwrap();
        let c = launch::command(&g, &Config::default(), dir, &view).unwrap();
        let env = |k: &str| {
            c.get_envs()
                .find(|(n, _)| *n == k)
                .and_then(|(_, v)| v)
                .map(|s| s.to_string_lossy().into_owned())
        };
        assert_eq!(c.get_args().next(), Some(g.exe.as_os_str()));
        let px = env("WINEPREFIX").unwrap();
        assert!(px.contains(&g.id));
        prefixes.push(px);
        if runner == Runner::Proton {
            assert_eq!(env("PROTONPATH").unwrap(), "MyProton")
        }
    }
    assert_ne!(prefixes[0], prefixes[1]);
}
#[test]
fn no_side_effects_for_missing_tools_or_entries() {
    let Temp(ref dir) = Temp::make();
    let mut g = sample(dir);
    g.wine = dir.join("missing").display().to_string();
    g.runner = Runner::Wine;
    assert!(launch::start(&g, &Config::default(), dir, &Local, &Local).is_err());
    assert!(!dir.join("prefixes").exists());
    g.integration.storage_manifest = Some("future".into());
    assert!(Local.prepare(&g, &Local.resolve(&g).unwrap()).is_err());
}
#[test]
fn zip_and_sevenzip_import_cancel_and_keep() {
    let Temp(ref dir) = Temp::make();
    let file = dir.join("Game.exe");
    fs::write(&file, b"MZ").unwrap();
    for ext in ["zip", "7z"] {
        let pack = dir.join(format!("test.{ext}"));
        assert!(Command::new("bsdtar")
            .current_dir(dir)
            .args(["-acf"])
            .arg(&pack)
            .arg("Game.exe")
            .status()
            .unwrap()
            .success());
        let base = dir.join("imports");
        let pending = import::inspect(&pack, &base, &[]).unwrap();
        let path = pending.groups[0].choices[0].exe.clone();
        assert!(path.exists());
        drop(pending);
        assert!(!path.exists() && pack.exists() && file.exists());
        let mut yes = import::inspect(&pack, &base, &[]).unwrap();
        yes.stage.as_mut().unwrap().keep();
        let path = yes.groups[0].choices[0].exe.clone();
        drop(yes);
        assert_eq!(fs::read(path).unwrap(), b"MZ");
    }
}
#[test]
fn rejected_symlink_never_writes_outside_import() {
    let Temp(ref dir) = Temp::make();
    let pack = dir.join("link.zip");
    std::os::unix::fs::symlink("../other", dir.join("Game.exe")).unwrap();
    assert!(Command::new("bsdtar")
        .current_dir(dir)
        .arg("-acf")
        .arg(&pack)
        .arg("Game.exe")
        .status()
        .unwrap()
        .success());
    assert!(import::inspect(&pack, &dir.join("dest"), &[]).is_err());
    assert!(!dir.join("dest").exists());
}

use crate::{
    catalog::{self, Vault},
    display::{Display, Mode},
};

fn mv(base: &Path, sub: &str, version: &str) -> Game {
    let dir = base.join(sub);
    fs::create_dir_all(dir.join("www/js")).unwrap();
    fs::write(
        dir.join("www/js/rpg_core.js"),
        format!("Utils.RPGMAKER_VERSION = '{version}';"),
    )
    .unwrap();
    fs::write(dir.join("www/js/rpg_scenes.js"), b"common").unwrap();
    fs::write(dir.join("www/js/plugins.js"), b"personal").unwrap();
    fs::write(
        dir.join("package.json"),
        r#"{"main":"www/index.html","window":{"width":816,"height":624}}"#,
    )
    .unwrap();
    let mut g = sample(&dir);
    fs::write(
        &g.exe,
        "#!/bin/sh\ncat www/js/rpg_core.js\necho\ncat package.json\n",
    )
    .unwrap();
    g.integration.detected = catalog::extract(base, &g).unwrap();
    g.integration.scanned = true;
    g
}
#[test]
fn versioned_components_are_isolated_and_reversible() {
    let Temp(ref dir) = Temp::make();
    let mut a = mv(dir, "first", "1.5.0");
    let mut b = mv(dir, "second", "1.6.2");
    assert_eq!(a.integration.detected[0].version, "1.5.0");
    assert_eq!(b.integration.detected[0].version, "1.6.2");
    assert_eq!(
        fs::read_dir(catalog::root(dir).join("objects"))
            .unwrap()
            .count(),
        3
    );
    assert_eq!(catalog::list(dir).len(), 2);
    a.integration.components = b.integration.detected.clone();
    b.integration.components = a.integration.detected.clone();
    a.display = Display {
        mode: Mode::Windowed,
        resolution: Some([1280, 720]),
    };
    b.display = Display {
        mode: Mode::Borderless,
        resolution: None,
    };
    let vault = Vault(dir.clone());
    assert_eq!(vault.resolve(&a).unwrap().paths.len(), 2);
    let start = |g: &Game| launch::start(g, &Config::default(), dir, &vault, &Local).unwrap();
    let (mut ca, la) = start(&a);
    let (mut cb, lb) = start(&b);
    assert!(ca.wait().unwrap().success() && cb.wait().unwrap().success());
    let log = |g: &Game| fs::read_to_string(launch::log_path(dir, g)).unwrap();
    assert!(
        log(&a).contains("1.6.2")
            && log(&a).contains("1280")
            && log(&a).contains("\"fullscreen\":false")
    );
    assert!(
        log(&b).contains("1.5.0")
            && log(&b).contains("\"frame\":false")
            && log(&b).contains("\"fullscreen\":true")
    );
    assert_eq!(fs::read_dir(dir.join("sessions")).unwrap().count(), 2);
    drop((la, lb));
    assert_eq!(fs::read_dir(dir.join("sessions")).unwrap().count(), 0);
    a.integration.components.clear();
    a.display = Display::default();
    assert!(start(&a).0.wait().unwrap().success());
    assert!(log(&a).contains("1.5.0") && log(&a).contains("816"));
    assert!(fs::read_to_string(dir.join("second/www/js/rpg_core.js"))
        .unwrap()
        .contains("1.6.2"));
}
#[test]
fn unity_versions_layout_and_integrity() {
    let Temp(ref dir) = Temp::make();
    let exe = dir.join("Sky.exe");
    fs::write(&exe, b"MZ").unwrap();
    fs::create_dir_all(dir.join("Sky_Data")).unwrap();
    fs::write(
        dir.join("Sky_Data/globalgamemanagers"),
        b"\0\0\x13\x002021.3.16f1\0",
    )
    .unwrap();
    fs::write(dir.join("GameAssembly.dll"), b"private").unwrap();
    let dll = dir.join("UnityPlayer.dll");
    fs::write(&dll, b"runtime").unwrap();
    let mut g = import::candidate(&exe, true).unwrap();
    g.integration.detected = catalog::extract(dir, &g).unwrap();
    g.integration.components = g.integration.detected.clone();
    let pin = &g.integration.components[0];
    assert_eq!(pin.version, "2021.3.16f1");
    let m = catalog::verify(dir, &pin.manifest_id).unwrap();
    assert_eq!(m.files.len(), 1);
    assert!(m.files.contains_key("UnityPlayer.dll"));
    let mut other = m.clone();
    other.platform = "Linux".into();
    assert!(!m.compatible(&other));
    other = m.clone();
    other.files.clear();
    assert!(!m.compatible(&other));
    let vault = Vault(dir.clone());
    let path = vault.resolve(&g).unwrap().paths[0].0.clone();
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"corrupt").unwrap();
    assert!(vault.resolve(&g).is_err());
    assert_eq!(fs::read(&dll).unwrap(), b"runtime");
    catalog::extract(dir, &g).unwrap();
    vault.resolve(&g).unwrap();
    fs::write(&dll, b"modified build").unwrap();
    assert_ne!(
        catalog::extract(dir, &g).unwrap()[0].manifest_id,
        pin.manifest_id
    );
    assert_eq!(catalog::list(dir).len(), 2);
    g.display = Display {
        mode: Mode::Borderless,
        resolution: Some([1600, 900]),
    };
    let mut cmd = Command::new("demo");
    crate::display::args(&g, &mut cmd);
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        [
            "-screen-fullscreen",
            "1",
            "-window-mode",
            "borderless",
            "-screen-width",
            "1600",
            "-screen-height",
            "900"
        ]
    );
}
#[test]
fn mz_rgss_and_unknown_versions() {
    let Temp(ref dir) = Temp::make();
    fs::create_dir_all(dir.join("js")).unwrap();
    let core = dir.join("js/rmmz_core.js");
    fs::write(&core, b"// rmmz_core.js v1.8.1").unwrap();
    let g = sample(dir);
    assert_eq!(catalog::extract(dir, &g).unwrap()[0].version, "1.8.1");
    fs::write(&core, b"// modified").unwrap();
    assert_eq!(catalog::extract(dir, &g).unwrap()[0].version, "未标版本");
    fs::create_dir(dir.join("System")).unwrap();
    fs::write(dir.join("Game.ini"), br"Library=System\RGSS301.dll").unwrap();
    fs::write(dir.join("System/RGSS301.dll"), b"sample").unwrap();
    fs::write(dir.join("System/RGSS300.dll"), b"wrong").unwrap();
    let items = catalog::extract(dir, &g).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].name, "RGSS3");
    assert_eq!(items[1].version, "RGSS301");
}

#[test]
fn upgrade_keeps_previous_game_and_settings() {
    let Temp(ref root) = Temp::make();
    let path = root.join("library.json");
    let prior=br#"{"version":1,"games":[{"id":"c173620c-8072-4c27-ade5-52a0d62148ad","exe":"/mnt/game.exe","runner":"Proton","proton":"GE-Proton","seconds":28}]}"#;
    fs::write(&path, prior).unwrap();
    let mut lib = Library::load(root).unwrap();
    assert!(!lib.games[0].integration.scanned && !lib.games[0].display.custom());
    lib.games[0].display = Display {
        mode: Mode::Fullscreen,
        resolution: Some([1920, 1080]),
    };
    lib.save(root).unwrap();
    let saved = Library::load(root).unwrap();
    let g = &saved.games[0];
    assert_eq!(saved.version, 2);
    assert_eq!(g.runner, Runner::Proton);
    assert_eq!(g.proton, "GE-Proton");
    assert_eq!(g.seconds, 28);
    assert_eq!(g.display.resolution, Some([1920, 1080]));
    assert_eq!(fs::read(root.join("library.v1.json")).unwrap(), prior);
}

// Tiny PE fixture, one resource section with an embedded PNG. No executable code.
fn icon_host() -> Vec<u8> {
    let png = include_bytes!("../assets/starisle.png");
    let mut pe = vec![0; 512 + 96];
    let mut set =
        |offset: usize, val: u32| pe[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
    set(0, 0x5a4d);
    set(60, 64);
    set(64, 0x4550);
    set(68, 0x0001_014c);
    set(84, 224);
    set(88, 0x10b);
    set(88 + 96 + 16, 0x1000);
    set(312 + 12, 0x1000);
    set(312 + 16, 96 + png.len() as u32);
    set(312 + 20, 512);
    for (start, id, child) in [
        (512, 3, 0x8000_0018),
        (536, 1, 0x8000_0030),
        (560, 1033, 72),
    ] {
        set(start + 12, 0x10000);
        set(start + 16, id);
        set(start + 20, child);
    }
    set(584, 0x1060);
    set(588, png.len() as u32);
    pe.extend_from_slice(png);
    pe
}

#[test]
fn executable_icon_precedes_sidecar_and_nw_packed_game_is_skipped() {
    let Temp(ref root) = Temp::make();
    let dir = root.join("demo");
    fs::create_dir(&dir).unwrap();
    let exe = dir.join("Game.exe");
    let mut host = icon_host();
    host.resize(1024 * 1024 - 9, 0);
    host.extend_from_slice(b"0.12.3\0%nwver");
    fs::write(&exe, &host).unwrap();
    fs::write(dir.join("icon.png"), include_bytes!("../assets/thumb2.png")).unwrap();
    fs::write(dir.join("package.json"), b"{}").unwrap();
    fs::write(dir.join("nw.pak"), b"resources").unwrap();
    let g = import::candidate(&exe, true).unwrap();
    let pins = catalog::extract(root, &g).unwrap();
    assert_eq!(
        fs::read(catalog::icon_path(root, &g)).unwrap(),
        include_bytes!("../assets/starisle.png").as_slice()
    );
    assert_eq!(pins[0].version, "0.12.3");
    assert_eq!(pins[0].arch, "x86");
    assert!(catalog::verify(root, &pins[0].manifest_id)
        .unwrap()
        .files
        .contains_key("@player"));
    host.extend_from_slice(b"PK\x05\x06");
    fs::write(&exe, &host).unwrap();
    let pinned = catalog::extract(root, &g).unwrap();
    assert!(!catalog::verify(root, &pinned[0].manifest_id)
        .unwrap()
        .files
        .contains_key("@player"));
    assert_eq!(fs::read(&exe).unwrap(), host);
}

use crate::sharing;
#[test]
fn game_move_materializes_shared_objects_before_copy() {
    use crate::storage::{moves, Root};
    let Temp(ref root) = Temp::make();
    let base = root.join("data");
    fs::create_dir(&base).unwrap();
    let src = root.join("old/game");
    let dst = root.join("disk");
    fs::create_dir(&dst).unwrap();
    let g = mv(&base, src.to_str().unwrap(), "1.6.2");
    let mut db = Library {
        games: vec![g.clone()],
        ..Library::default()
    };
    let to = Root::add(&dst, &base, &db).unwrap();
    db.config.roots.push(to.clone());
    let path = "www/js/rpg_core.js";
    let original = fs::read(src.join(path)).unwrap();
    let plan = sharing::scan(&base, &db.games).remove(0).plan.unwrap();
    sharing::reclaim(&base, &db.games, &g, &plan).unwrap();
    assert!(fs::read(src.join(path)).unwrap().is_empty());
    let moved = moves::prepare(&base, &db, &g.id, &to).unwrap();
    assert_eq!(fs::read(src.join(path)).unwrap(), original);
    assert_eq!(fs::read(dst.join("game").join(path)).unwrap(), original);
    assert!(!sharing::managed(&base, &moved.game));
}
#[test]
fn shared_files_survive_reload_and_restore_metadata() {
    let Temp(ref root) = Temp::make();
    let g = mv(root, "game", "1.5.0");
    let db = vec![g.clone()];
    let plan = sharing::scan(root, &db).remove(0).plan.unwrap();
    assert_eq!(plan.files.len(), 2);
    let path = g.exe.parent().unwrap().join("www/js/rpg_core.js");
    let old = fs::metadata(&path).unwrap();
    let bytes = fs::read(&path).unwrap();
    sharing::reclaim(root, &db, &g, &plan).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    let vault = Vault(root.clone());
    assert_eq!(vault.resolve(&g).unwrap().paths.len(), 2);
    let (mut game, _) = launch::start(&g, &Config::default(), root, &vault, &Local).unwrap();
    assert!(game.wait().unwrap().success());
    assert!(fs::read_to_string(launch::log_path(root, &g))
        .unwrap()
        .contains("1.5.0"));
    assert_eq!(
        catalog::extract(root, &g).unwrap()[0].manifest_id,
        g.integration.detected[0].manifest_id
    );
    let mut switched = g.clone();
    switched.integration.components = mv(root, "other", "1.6.2").integration.detected;
    let (mut game, _) = launch::start(&switched, &Config::default(), root, &vault, &Local).unwrap();
    assert!(game.wait().unwrap().success());
    assert!(fs::read_to_string(launch::log_path(root, &g))
        .unwrap()
        .contains("1.6.2"));
    sharing::restore(root, &switched).unwrap();
    assert!(!sharing::managed(root, &g));
    assert_eq!(fs::read(&path).unwrap(), bytes);
    let new = fs::metadata(path).unwrap();
    assert_eq!(new.modified().unwrap(), old.modified().unwrap());
    assert_eq!(new.permissions(), old.permissions());
}
#[test]
fn old_scan_or_changed_file_blocks_reclaim_and_restore() {
    let Temp(ref root) = Temp::make();
    let g = mv(root, "game", "1.5.0");
    let db = vec![g.clone()];
    let plan = sharing::scan(root, &db).remove(0).plan.unwrap();
    let path = g.exe.parent().unwrap().join("www/js/rpg_core.js");
    let original = fs::read(&path).unwrap();
    fs::write(&path, b"patched").unwrap();
    assert!(sharing::reclaim(root, &db, &g, &plan).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"patched");
    fs::write(&path, &original).unwrap();
    let plan = sharing::scan(root, &db).remove(0).plan.unwrap();
    sharing::reclaim(root, &db, &g, &plan).unwrap();
    fs::remove_file(&path).unwrap();
    fs::write(&path, b"updated").unwrap();
    assert!(sharing::restore(root, &g).is_err());
    assert!(sharing::mounts(root, &g).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"updated");
    fs::remove_file(&path).unwrap();
    sharing::restore(root, &g).unwrap();
    assert_eq!(fs::read(path).unwrap(), original);
}
#[test]
fn shared_scan_rejects_links_and_damaged_objects() {
    let Temp(ref root) = Temp::make();
    let g = mv(root, "game", "1.5.0");
    let db = vec![g.clone()];
    let plan = sharing::scan(root, &db).remove(0).plan.unwrap();
    let path = g.exe.parent().unwrap().join(&plan.files[0].rel);
    let obj = catalog::root(root)
        .join("objects")
        .join(&plan.files[1].blob.hash);
    fs::hard_link(&path, root.join("linked")).unwrap();
    fs::remove_file(&obj).unwrap();
    fs::write(&obj, b"bad").unwrap();
    assert!(sharing::reclaim(root, &db, &g, &plan).is_err());
    assert!(sharing::scan(root, &db)[0]
        .plan
        .as_ref()
        .unwrap()
        .files
        .is_empty());
    assert!(path.exists());
}

#[test]
fn mixed_directory_previews_without_extracting_and_deduplicates() {
    let Temp(ref root) = Temp::make();
    let dir = root.join("source");
    let pack = root.join("zip-contents");
    let base = root.join("dest");
    fs::create_dir_all(dir.join("local")).unwrap();
    fs::write(dir.join("local/play.exe"), b"MZ").unwrap();
    fs::write(dir.join("local/player.sh"), b"#!/bin/sh").unwrap();
    for name in ["a", "b"] {
        let game = pack.join(name);
        fs::create_dir_all(game.join("www/js")).unwrap();
        fs::write(game.join("Game.exe"), b"MZ").unwrap();
        fs::write(game.join("uninstall.exe"), b"MZ").unwrap();
        fs::write(game.join("www/js/rpg_core.js"), b"// rpg_core.js v1.6.2").unwrap();
    }
    for ext in ["zip", "7z"] {
        let path = dir.join(format!("games.{ext}"));
        assert!(Command::new("bsdtar")
            .current_dir(&pack)
            .arg("-acf")
            .arg(path)
            .args(["a", "b"])
            .status()
            .unwrap()
            .success())
    }
    fs::write(dir.join("broken.zip"), b"broken").unwrap();
    let preview = import::inspect(&dir, &base, &[]).unwrap();
    assert!(preview.batch && preview.stage.is_none() && !base.exists());
    assert_eq!(preview.groups.len(), 3);
    assert_eq!(preview.errors.len(), 1);
    assert!(preview
        .groups
        .iter()
        .all(|g| g.multiple() && g.choices.len() == 2 && g.choose(None).is_err()));
    let zip = preview
        .groups
        .iter()
        .find(|g| g.source.ends_with("games.zip"))
        .unwrap();
    let archive = zip.choose(Some(1)).unwrap();
    assert_eq!(archive.title, "games");
    assert_eq!(archive.engine, "RPG Maker MV");
    assert_eq!(zip.label(&archive), "b/Game.exe");
    let local = preview.groups.iter().find(|g| !g.packed()).unwrap();
    let native = local.choose(Some(1)).unwrap();
    assert_eq!(native.runner, Runner::Native);
    assert_eq!(local.choose(Some(0)).unwrap().runner, Runner::Proton);
    let mut expanded = import::expand(vec![native, archive], &base);
    assert!(expanded.errors.is_empty());
    assert_eq!(expanded.games.len(), 2);
    assert_eq!(expanded.stages.len(), 1);
    expanded.stages[0].keep();
    let existing: Vec<_> = expanded
        .games
        .iter()
        .map(|g| (g.exe.clone(), g.origin.clone()))
        .collect();
    assert!(existing.iter().all(|(p, _)| p.is_file()));
    let again = import::inspect(&dir, &base, &existing).unwrap();
    assert_eq!(again.groups.len(), 1);
    assert!(again.groups[0].source.ends_with("games.7z"));
    assert!(import::inspect(&dir.join("games.zip"), &base, &existing).is_err());
    assert!(import::inspect(&dir.join("local/play.exe"), &base, &existing).is_err());
    assert!(dir.join("games.zip").exists() && dir.join("games.7z").exists());
}

#[test]
#[ignore]
fn readonly_report() {
    let root = PathBuf::from(std::env::var_os("STARISLE_READONLY_REPORT").unwrap());
    let db: Library =
        serde_json::from_slice(&fs::read(root.join("library.json")).unwrap()).unwrap();
    if std::env::var_os("STARISLE_CHECK_SHARING").is_some() {
        let mut counts = std::collections::BTreeMap::new();
        for g in db
            .games
            .iter()
            .filter(|g| g.integration.detected.is_empty())
        {
            *counts
                .entry(import::engines::location(&g.exe).0)
                .or_insert(0) += 1;
        }
        println!("engine counts {counts:?}");
        let usage = crate::storage::ComponentSpace::read(&root, &db);
        println!("storage totals {:?} {:?}", usage.games, usage.store);
        if std::env::var_os("STARISLE_ENGINES_ONLY").is_some() {
            return;
        }
        if let Ok(engine) = std::env::var("STARISLE_DEEP_READONLY") {
            let mut filtered = db.clone();
            filtered
                .games
                .retain(|g| import::engines::location(&g.exe).0 == engine);
            let plan =
                crate::storage::dedup::analyze(&filtered, true, &Default::default()).unwrap();
            println!(
                "deep {} games, {} whole, {} partial, {} shared, {} skipped",
                filtered.games.len(),
                plan.bytes() - plan.blocks(),
                plan.blocks(),
                plan.shared,
                plan.skipped
            );
            return;
        }
        let plan = crate::storage::dedup::scan(&db).unwrap();
        println!(
            "full matches {} games, {} pairs, {} bytes, {} shared, {} skipped",
            plan.by_game().len(),
            plan.pairs.len(),
            plan.bytes(),
            plan.shared,
            plan.skipped
        );
    }
    let report = sharing::scan(&root, &db.games);
    for row in report {
        let p = row.plan.unwrap();
        println!(
            "{}: {} files, {} bytes, {} skipped, shared={}",
            row.game.engine,
            p.files.len(),
            p.size(),
            p.skipped,
            row.shared
        );
    }
}

#[test]
fn direct_launchers_take_priority_and_require_explicit_choice() {
    let Temp(ref root) = Temp::make();
    let dir = root.join("28games");
    let base = root.join("dest");
    let title = "整理名 [中文] v2.1";
    let folder = dir.join(title);
    for rel in [
        "a_one/Other.exe",
        "z_no_game/Tools/utility.exe",
        "z_no_game/inner.zip",
        "root_helper.exe",
    ] {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"MZ").unwrap();
    }
    fs::create_dir_all(folder.join("bin")).unwrap();
    for name in [
        "JP.EXE",
        "中文特供版.exe",
        "UpdateHelper.exe",
        "bin/Ignore.exe",
        "archive.zip",
    ] {
        fs::write(folder.join(name), b"MZ").unwrap()
    }
    let preview = import::inspect(&dir, &base, &[]).unwrap();
    assert_eq!(preview.groups.len(), 2);
    assert!(preview.errors.is_empty() && !base.exists());
    let first = &preview.groups[0];
    assert_eq!(first.title(), title);
    assert!(first.multiple());
    assert_eq!(first.choices.len(), 3);
    assert!(first.choose(None).is_err());
    assert!(first.choose(Some(3)).is_err());
    let idx = first
        .choices
        .iter()
        .position(|g| first.label(g) == "中文特供版.exe")
        .unwrap();
    let cn = first.choose(Some(idx)).unwrap();
    assert_eq!(cn.exe, folder.join("中文特供版.exe"));
    assert_eq!(cn.title, title);
    let jp = import::candidate(&folder.join("JP.EXE"), true).unwrap();
    assert!(cn.same(&jp));
    assert_eq!(jp.title, title);
    let again = import::inspect(&dir, &base, &[(cn.exe, None)]).unwrap();
    assert_eq!(again.groups.len(), 1);
    assert_eq!(again.groups[0].choose(None).unwrap().title, "a_one");
}
#[test]
fn standalone_and_batch_pack_have_same_title_and_choices() {
    let Temp(ref root) = Temp::make();
    let base = root.join("target");
    let inputs = root.join("inputs");
    fs::create_dir_all(inputs.join("tools")).unwrap();
    let dir = root.join("games");
    fs::create_dir(&dir).unwrap();
    for name in ["Original.exe", "中文.exe", "tools/Game.exe"] {
        fs::write(inputs.join(name), b"MZ").unwrap()
    }
    let pack = dir.join("我的整理名.v1.2.zip");
    assert!(Command::new("bsdtar")
        .current_dir(&inputs)
        .arg("-acf")
        .arg(&pack)
        .args(["Original.exe", "中文.exe", "tools"])
        .status()
        .unwrap()
        .success());
    let pending = import::inspect(&dir, &base, &[]).unwrap();
    assert_eq!(pending.groups.len(), 1);
    assert!(pending.stage.is_none() && !base.exists());
    let single = import::inspect(&pack, &base, &[]).unwrap();
    for item in [&pending, &single] {
        let g = &item.groups[0];
        assert_eq!(g.title(), "我的整理名.v1.2");
        assert_eq!(g.choices.len(), 2);
        assert_eq!(g.label(&g.choose(Some(1)).unwrap()), "中文.exe");
        assert!(g.choose(None).is_err());
    }
    let g = &single.groups[0];
    assert!(g.choices[0].exe.is_file() && g.choices[0].same(&g.choices[1]));
}

use crate::upgrade::{self, Choices, Identity, Migration};
fn win_game(base: &Path, name: &str) -> Game {
    let folder = base.join(name);
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("Game.exe"), b"MZ").unwrap();
    import::candidate(&folder.join("Game.exe"), false).unwrap()
}
#[test]
fn identify_versions_without_matching_every_game_exe() {
    let Temp(ref root) = Temp::make();
    let a = win_game(root, "北风 0.9.3测试版");
    let mut b = win_game(root, "北风 V1.0.0 正式版");
    let c = win_game(root, "东风 V1.0.0");
    let old = Identity::read(&a);
    let new = Identity::read(&b);
    assert_eq!(old.label(), "V0.9.3");
    assert_eq!(new.label(), "V1.0.0");
    assert!(new.matches(&old));
    assert!(!Identity::read(&c).matches(&old));
    assert!(old.warning(&new).contains("更早"));
    for g in [&b, &c] {
        let p = g.exe.parent().unwrap().join("www/data");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("System.json"), r#"{"gameTitle":"远航"}"#).unwrap()
    }
    assert!(Identity::read(&b).matches(&Identity::read(&c)));
    b.origin = Some((root.join("北风 V2.5.0.zip"), "Game.exe".into()));
    assert_eq!(Identity::read(&b).label(), "V2.5.0");
    let p = b.exe.parent().unwrap();
    assert!(!import::scan(p, root, &[], true).unwrap().batch);
    assert!(import::scan(p, root, &[], false).is_err());
    assert!(import::scan(p, root, &[(b.exe.clone(), None)], true).is_err());
}
#[test]
fn upgrade_copies_only_chosen_files_and_always_keeps_stats() {
    let Temp(ref root) = Temp::make();
    let mut old = win_game(root, "Demo 0.9.3");
    let new = win_game(root, "Demo 1.0.0");
    old.tags = vec!["冒险".into()];
    old.collections = vec!["周末游戏".into()];
    old.seconds = 320;
    old.last_play = 321;
    old.sessions = 3;
    old.favorite = true;
    old.runner = Runner::Wine;
    old.args = "--old".into();
    old.display.mode = Mode::Fullscreen;
    let d = old.exe.parent().unwrap();
    let n = new.exe.parent().unwrap();
    fs::create_dir_all(d.join("www/save")).unwrap();
    for name in [
        "www/save/file1.rpgsave",
        "www/save/config.rpgsave",
        "www/save/file2.rpgsave",
        "Game.ini",
        "lib.dll",
        "Save01.rvdata2",
    ] {
        fs::write(d.join(name), b"old").unwrap()
    }
    let files = upgrade::files(&old, &new).unwrap();
    assert_eq!(files.len(), 4);
    assert_eq!(files.iter().filter(|f| f.config).count(), 1);
    let mut m = Migration::default();
    let choices = Choices {
        keep_title: false,
        launcher: true,
        prefix: true,
        local: files
            .into_iter()
            .filter(|f| f.path.ends_with("file1.rpgsave"))
            .collect(),
    };
    m.copy(root, &old, &new, &choices.local).unwrap();
    m.commit();
    drop(m);
    assert_eq!(fs::read(n.join("www/save/file1.rpgsave")).unwrap(), b"old");
    assert!(
        !n.join("www/save/config.rpgsave").exists() && !n.join("www/save/file2.rpgsave").exists()
    );
    let keep = upgrade::replace(root, old.clone(), new.clone(), &choices);
    assert_eq!(keep.runner, Runner::Wine);
    assert_eq!(keep.args, "--old");
    assert_eq!(keep.display.mode, Mode::Fullscreen);
    assert_eq!(launch::prefix(root, &keep), launch::prefix(root, &old));
    let clean = upgrade::replace(root, old.clone(), new, &Choices::default());
    assert_eq!(clean.tags, old.tags);
    assert_eq!(clean.collections, old.collections);
    assert_eq!(clean.runner, Runner::Proton);
    assert!(clean.args.is_empty());
    assert_eq!(clean.display.mode, Mode::Default);
    assert!(
        clean.favorite && clean.seconds == 320 && clean.last_play == 321 && clean.sessions == 3
    );
    assert_ne!(launch::prefix(root, &old), launch::prefix(root, &clean));
}
#[test]
fn failed_or_uncommitted_update_reverts_and_skips_links() {
    let Temp(ref root) = Temp::make();
    let a = win_game(root, "a");
    let b = win_game(root, "b");
    let from = a.exe.parent().unwrap();
    let to = b.exe.parent().unwrap();
    fs::write(from.join("file.sav"), b"progress").unwrap();
    fs::write(from.join("settings.ini"), b"original").unwrap();
    fs::write(to.join("settings.ini"), b"new").unwrap();
    let files = upgrade::files(&a, &b).unwrap();
    assert!(files.iter().any(|f| f.conflict));
    {
        let mut m = Migration::default();
        m.copy(root, &a, &b, &files).unwrap();
        assert_eq!(fs::read(to.join("settings.ini")).unwrap(), b"original");
        assert!(to.join("file.sav").is_file())
    }
    assert_eq!(fs::read(to.join("settings.ini")).unwrap(), b"new");
    assert_eq!(
        fs::read(root.join("migrations").join(&b.id).join("settings.ini")).unwrap(),
        b"new"
    );
    assert!(!to.join("file.sav").exists());
    fs::create_dir(from.join("save")).unwrap();
    fs::write(from.join("save/game.sav"), b"test").unwrap();
    std::os::unix::fs::symlink(root, to.join("save")).unwrap();
    let list = upgrade::files(&a, &b).unwrap();
    let mut m = Migration::default();
    assert!(m.copy(root, &a, &b, &list).is_err());
    drop(m);
    assert!(!root.join("game.sav").exists());
    assert!(!to.join("file.sav").exists());
}
#[test]
fn update_shared_game_reload_switch_back_and_restore() {
    let Temp(ref root) = Temp::make();
    let old = mv(root, "beta", "1.5.1");
    let new = mv(root, "release", "1.6.2");
    let games = vec![old.clone()];
    let plan = sharing::scan(root, &games).remove(0).plan.unwrap();
    sharing::reclaim(root, &games, &old, &plan).unwrap();
    let id = old.id.clone();
    let current = upgrade::replace(root, old, new, &Choices::default());
    assert!(!sharing::managed(root, &current) && sharing::managed(root, &current.previous[0]));
    let db = Library {
        version: 4,
        games: vec![current],
        ..Default::default()
    };
    db.save(root).unwrap();
    let mut db = Library::load(root).unwrap();
    db.enable_sharing(root).unwrap();
    assert_eq!(db.version, 4);
    let current = &mut db.games[0];
    current.seconds = 789;
    upgrade::switch(current, 0).unwrap();
    assert_eq!(current.id, id);
    assert_eq!(current.seconds, 789);
    let vault = Vault(root.clone());
    let (mut child, _) = launch::start(current, &Config::default(), root, &vault, &Local).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(fs::read_to_string(launch::log_path(root, current))
        .unwrap()
        .contains("1.5.1"));
    sharing::restore(root, current).unwrap();
    upgrade::switch(current, 0).unwrap();
    assert_eq!(current.previous.len(), 1);
    assert!(current.previous[0].previous.is_empty())
}

#[test]
#[ignore = "Read only, requires STARISLE_READONLY_REPORT. Print only aggregate counts."]
fn readonly_versions() {
    let root = PathBuf::from(std::env::var_os("STARISLE_READONLY_REPORT").unwrap());
    let games: Library =
        serde_json::from_slice(&fs::read(root.join("library.json")).unwrap()).unwrap();
    let mut counts = std::collections::BTreeMap::new();
    let mut conflicts = 0;
    for mut g in games.games {
        g.detect_version();
        let hinted = crate::game_version::title_parts(&g.title).1;
        let key = match &g.game_version {
            Some(v) => {
                if hinted.is_some_and(|n| !n.eq_ignore_ascii_case(&v.value)) {
                    conflicts += 1
                }
                if v.source.starts_with("Unity") {
                    if v.source.ends_with("unity3d") {
                        "Unity packed"
                    } else {
                        "Unity loose"
                    }
                } else if v.source.contains("System.json") || v.source.contains("package.json") {
                    "RPG/config"
                } else if v.source.contains(".exe") {
                    "exe"
                } else {
                    "other"
                }
            }
            None if hinted.is_some() => "name only",
            None => "unknown",
        };
        *counts.entry(key).or_insert(0) += 1;
    }
    println!("Version sources {counts:?}, conflicts {conflicts}");
}

#[test]
fn file_version_beats_folder_without_renaming_or_duplicating() {
    let Temp(ref root) = Temp::make();
    let named = win_game(root, "龙与地下城 [V1.2.1]");
    let d = named.exe.parent().unwrap();
    fs::write(d.join("version.txt"), "\u{feff}Version: 1.3\r\n").unwrap();
    let g = import::candidate(&named.exe, true).unwrap();
    assert_eq!(g.title, "龙与地下城 [V1.2.1]");
    assert_eq!(g.display_title(), "龙与地下城 V1.3");
    assert!(g.version_note().contains("V1.2.1"));
    assert_eq!(Identity::read(&g).label(), "V1.3");
    assert_eq!(Identity::read(&g).source(), "version.txt");
    for (title, expected) in [
        ("龙与地下城", "龙与地下城 V1.3"),
        ("龙与地下城 ver.1.3", "龙与地下城 V1.3"),
        ("龙与地下城V1.3", "龙与地下城 V1.3"),
        ("龙与地下城（V1.2） 中文版", "龙与地下城 中文版 V1.3"),
        ("龙与地下城 2", "龙与地下城 2 V1.3"),
        ("Dragon 2.v1.3", "Dragon 2 V1.3"),
    ] {
        let mut alias = g.clone();
        alias.title = title.into();
        assert_eq!(alias.display_title(), expected)
    }
    assert!(named.exe.is_file());
}
#[test]
fn metadata_update_and_rollback_keep_each_original_version() {
    let Temp(ref root) = Temp::make();
    let mut releases = vec![];
    for (folder, version) in [("a", "1.2.1"), ("b", "1.3"), ("c", "1.10"), ("d", "1.9")] {
        let p = root.join(folder);
        let g = win_game(&p, "龙与地下城");
        let dir = g.exe.parent().unwrap();
        fs::create_dir_all(dir.join("www/data")).unwrap();
        fs::write(
            dir.join("www/data/System.json"),
            format!(r#"{{"gameTitle":"Demo Ver.{version}","versionId":8810422}}"#),
        )
        .unwrap();
        releases.push(
            import::scan(dir, root, &[], true).unwrap().groups[0]
                .choose(None)
                .unwrap(),
        )
    }
    let new = Identity::read(&releases[2]);
    assert!(new.warning(&Identity::read(&releases[3])).contains("较新"));
    let a = Identity::read(&releases[0]);
    let b = Identity::read(&releases[1]);
    assert!(b.matches(&a) && b.warning(&a).contains("较新"));
    let mut g = upgrade::replace(
        root,
        releases.remove(0),
        releases.remove(0),
        &Choices::default(),
    );
    assert_eq!(g.display_title(), "龙与地下城 V1.3");
    assert_eq!(g.title, "龙与地下城");
    upgrade::switch(&mut g, 0).unwrap();
    assert_eq!(g.display_title(), "龙与地下城 V1.2.1");
    let lib = Library {
        games: vec![g],
        version: 4,
        ..Default::default()
    };
    lib.save(root).unwrap();
    let read = Library::load(root).unwrap();
    assert_eq!(read.games[0].previous[0].display_title(), "龙与地下城 V1.3")
}
#[test]
fn skipped_engine_versions_and_version_id_keep_name_intact() {
    let Temp(ref root) = Temp::make();
    let mut g = mv(root, "原名 V2.01", "1.6.2");
    let d = g.exe.parent().unwrap().to_path_buf();
    fs::create_dir_all(d.join("www/data")).unwrap();
    fs::write(
        d.join("www/data/System.json"),
        br#"{"gameTitle":"Custom","versionId":7890998}"#,
    )
    .unwrap();
    fs::write(
        d.join("version.txt"),
        b"Unity 2022.3.61f1\nRPG Maker MV 1.6.2",
    )
    .unwrap();
    fs::write(root.join("outside"), b"1.2.3").unwrap();
    std::os::unix::fs::symlink(root.join("outside"), d.join("Version.txt")).unwrap();
    g.detect_version();
    assert!(g.game_version.is_none());
    assert_eq!(g.display_title(), "原名 V2.01");
    fs::write(
        d.join("package.json"),
        br#"{"name":"sample","version":"1.06"}"#,
    )
    .unwrap();
    g.detect_version();
    assert_eq!(g.display_title(), "原名 V1.06");
    fs::write(
        d.join("www/data/System.json"),
        br#"{"gameVersion":"V1.07","versionId":90125}"#,
    )
    .unwrap();
    g.detect_version();
    assert_eq!(g.display_title(), "原名 V1.07");
}
#[test]
fn packed_version_detected_after_extract_and_batch_keeps_archive_name() {
    let Temp(ref root) = Temp::make();
    let dir = root.join("source");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("Game.exe"), b"MZ").unwrap();
    fs::write(dir.join("Game.ini"), "[Game]\nVersion=1.03\n").unwrap();
    let folder = root.join("archives");
    fs::create_dir(&folder).unwrap();
    let archive = folder.join("整洁的标题.zip");
    assert!(Command::new("bsdtar")
        .current_dir(&dir)
        .arg("-acf")
        .arg(&archive)
        .args(["Game.exe", "Game.ini"])
        .status()
        .unwrap()
        .success());
    let dest = root.join("dest");
    let pending = import::scan(&archive, &dest, &[], true).unwrap();
    assert_eq!(
        pending.groups[0].choices[0].display_title(),
        "整洁的标题 V1.03"
    );
    let batch = import::scan(&folder, &dest, &[], false).unwrap();
    let expanded = import::expand(vec![batch.groups[0].choose(None).unwrap()], &dest);
    assert_eq!(expanded.games[0].display_title(), "整洁的标题 V1.03")
}

#[test]
fn pe_product_version_is_distinct_from_engine_and_library_versions() {
    let Temp(ref root) = Temp::make();
    let mut g = win_game(root, "Demo");
    let install = |name: &str, release: &str| {
        let mut pe = icon_host();
        pe.truncate(608);
        let info =
            format!("ProductName\0{name}\0ProductVersion\0{release}\0FileVersion\x009.8.7\0")
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>();
        pe[528..532].copy_from_slice(&16u32.to_le_bytes());
        pe[328..332].copy_from_slice(&(96 + info.len() as u32).to_le_bytes());
        pe[588..592].copy_from_slice(&(info.len() as u32).to_le_bytes());
        pe.extend(info);
        fs::write(root.join("Demo/Game.exe"), pe).unwrap()
    };
    install("Demo", "1.2.1");
    g.detect_version();
    assert_eq!(g.display_title(), "Demo V1.2.1");
    install("NW.js", "0.85.0");
    g.detect_version();
    assert_eq!(g.display_title(), "Demo");
    install("Demo", "2022.3.62.7762112");
    g.engine = "Unity".into();
    g.detect_version();
    assert_eq!(g.display_title(), "Demo");
}

#[test]
fn bulk_preview_sizes_shared_files_without_restoring_until_confirmed() {
    use crate::storage::managed::{self, bulk::Preview};
    let t = Temp::make();
    let base = t.0.join("data");
    let dest = t.0.join("dest");
    fs::create_dir(&base).unwrap();
    fs::create_dir(&dest).unwrap();
    let src = t.0.join("existing");
    let g = mv(&base, src.to_str().unwrap(), "1.6.2");
    let mut db = Library {
        games: vec![g.clone()],
        ..Default::default()
    };
    let root = managed::select(&dest, &base, &db).unwrap().unwrap();
    let before = Preview::scan(&base, &db, root.clone())
        .unwrap()
        .ready
        .remove(0)
        .bytes;
    let path = "www/js/rpg_core.js";
    let data = fs::read(src.join(path)).unwrap();
    let reclaim = sharing::scan(&base, &db.games).remove(0).plan.unwrap();
    sharing::reclaim(&base, &db.games, &g, &reclaim).unwrap();
    let item = Preview::scan(&base, &db, root).unwrap().ready.remove(0);
    assert!(item.shared);
    assert_eq!(item.bytes, before);
    assert!(fs::read(src.join(path)).unwrap().is_empty());
    let job = item.prepare(&base, &db).unwrap();
    drop(job.save(&base, &mut db).unwrap());
    assert!(!sharing::managed(&base, &db.games[0]));
    assert_eq!(fs::read(src.join(path)).unwrap(), data);
    assert_eq!(fs::read(dest.join("existing").join(path)).unwrap(), data);
}
mod engines;
