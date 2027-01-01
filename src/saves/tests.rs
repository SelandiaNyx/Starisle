use super::*;
use std::os::unix::fs::symlink;
struct Lab {
    tree: Temp,
    root: PathBuf,
    game: Game,
    dir: PathBuf,
    settings: Settings,
}
impl Lab {
    fn new() -> Self {
        let tree = Temp(std::env::temp_dir().join(format!("starisle-saves-{}", Uuid::new_v4())));
        let root = tree.0.join("launcher");
        fs::create_dir_all(&root).unwrap();
        let dir = tree.0.join("Dragon");
        fs::create_dir(&dir).unwrap();
        let game = Game::create(
            dir.join("Game.exe"),
            "Dragon".into(),
            "RPG Maker MV".into(),
            Runner::Proton,
        );
        fs::write(&game.exe, b"fixture").unwrap();
        Self {
            tree,
            root,
            game,
            dir,
            settings: Default::default(),
        }
    }
    fn slot(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
    fn backup(&self, reason: Reason) -> Res<Option<Record>> {
        backup(&self.root, &self.game, &self.settings, reason)
    }
    fn restore(&self, r: &Record) -> Res<String> {
        restore(&self.root, &self.game, &self.settings, &r.key)
    }
    fn report(&self) -> Report {
        inspect(&self.root, &self.game, &self.settings)
    }
}
#[test]
fn detects_rpg_maker_and_excludes_assets() {
    let l = Lab::new();
    for name in [
        "Save01.rvdata2",
        "Save02.rxdata",
        "save03.rvdata",
        "www/Save/global.rpgsave",
        "Save/file1.rmmzsave",
        "game/saves/persistent",
        "Saved/SaveGames/slot.sav",
    ] {
        l.slot(name, b"S");
    }
    for name in [
        "www/data/items.json",
        "config.ini",
        "Game_Data/level2",
        "save/ignore.dll",
        "www/js/file.js",
        "Data/Map001.rvdata2",
    ] {
        l.slot(name, b"N");
    }
    assert_eq!(l.report().count, 7);
    let r = l.backup(Reason::Manual).unwrap().unwrap();
    assert_eq!((r.count, r.bytes), (7, 7));
}
#[test]
fn unity_and_unreal_respect_prefix_and_product() {
    let mut l = Lab::new();
    l.game.engine = "Unity".into();
    l.slot("Game_Data/app.info", b"Studio\nDragon HD\n");
    for runner in [Runner::Wine, Runner::Proton] {
        l.game.runner = runner;
        let profile = crate::launch::prefix(&l.root, &l.game).join(if runner == Runner::Proton {
            "pfx/drive_c/users/steamuser"
        } else {
            "drive_c/users/test"
        });
        for name in [
            "AppData/LocalLow/Studio/Dragon HD/Slot0.dat",
            "AppData/Local/Dragon/Saved/SaveGames/Game.sav",
            "AppData/LocalLow/Studio/Other/slot.sav",
            "AppData/Local/Other/Saved/SaveGames/User.sav",
        ] {
            let p = profile.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, b"slot").unwrap()
        }
        let r = l.report();
        assert_eq!(r.count, 2);
        assert!(r.dirs.iter().all(|p| p.starts_with(&profile)));
    }
    l.slot("Game_Data/app.info", b"../Studio\nDragon HD\n");
    assert_eq!(l.report().count, 1);
}
#[test]
fn unchanged_auto_skips_and_manual_keeps_both() {
    let l = Lab::new();
    assert!(l.backup(Reason::Exit).unwrap().is_none());
    let a = l.slot("www/save/file1.rpgsave", b"A");
    let first = l.backup(Reason::Timed).unwrap().unwrap();
    assert!(l.backup(Reason::Exit).unwrap().is_none());
    let second = l.backup(Reason::Manual).unwrap().unwrap();
    assert_ne!(first.key, second.key);
    fs::write(a, b"B").unwrap();
    let third = l.backup(Reason::Exit).unwrap().unwrap();
    assert_eq!(l.report().history[0].key, third.key);
    fs::write(stored(&third.path, 0), b"X").unwrap();
    assert!(l.backup(Reason::Timed).unwrap().is_some());
    assert_eq!(l.report().history.len(), 4);
}
#[test]
fn restore_protects_current_files_while_preserving_extra_slots() {
    let l = Lab::new();
    let a = l.slot("save/profile/slot1.dat", b"old");
    let b = l.slot("save/file2.rmmzsave", b"two");
    let first = l.backup(Reason::Manual).unwrap().unwrap();
    fs::write(&a, b"new").unwrap();
    fs::remove_file(&b).unwrap();
    let c = l.slot("save/profile/slot3.dat", b"extra");
    l.restore(&first).unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"old");
    assert_eq!(fs::read(&b).unwrap(), b"two");
    assert_eq!(fs::read(c).unwrap(), b"extra");
    let before = &l.report().history[0];
    assert_eq!(before.reason, Reason::BeforeRestore);
    l.restore(before).unwrap();
    assert_eq!(fs::read(&a).unwrap(), b"new");
    fs::remove_dir_all(l.dir.join("save")).unwrap();
    l.restore(&first).unwrap();
    assert_eq!(fs::read(b).unwrap(), b"two");
}
#[test]
fn reject_corruption_wrong_game_and_link_targets() {
    let l = Lab::new();
    let src = l.slot("saves/one.sav", b"v1");
    let second = l.slot("saves/two.sav", b"v1");
    let first = l.backup(Reason::Manual).unwrap().unwrap();
    let other = Lab::new();
    assert!(other.restore(&first).is_err());
    fs::write(&src, b"v2").unwrap();
    fs::write(stored(&first.path, 1), b"XX").unwrap();
    assert!(l.restore(&first).is_err());
    fs::write(stored(&first.path, 1), b"v1").unwrap();
    fs::remove_file(&second).unwrap();
    symlink(&src, &second).unwrap();
    assert!(l.restore(&first).is_err());
    assert_eq!(fs::read(&src).unwrap(), b"v2");
    fs::remove_file(&second).unwrap();
    fs::write(first.path.join("manifest.json"), b"{}").unwrap();
    assert!(l.restore(&first).is_err());
    assert_eq!(fs::read(src).unwrap(), b"v2");
    fs::write(
        index(&l.root, &l.game).join(format!("{}.json", first.key)),
        b"{}",
    )
    .unwrap();
    assert_eq!(l.report().damaged, 1);
    assert!(l.report().history.is_empty());
    assert!(restore(&l.root, &l.game, &l.settings, "../../bad").is_err());
}
#[test]
fn external_location_survives_restart_and_rejects_missing_or_replaced_mount() {
    let mut l = Lab::new();
    let src = l.slot("save/one.sav", b"a");
    let disk = l.tree.0.join("mount");
    fs::create_dir(&disk).unwrap();
    let local = l.backup(Reason::Manual).unwrap().unwrap();
    let mut db = Library {
        games: vec![l.game.clone()],
        ..Default::default()
    };
    db.saves.location = Some(Location::select(&disk, &l.root, &db.games).unwrap());
    db.save(&l.root).unwrap();
    l.settings = Library::load(&l.root).unwrap().saves;
    let external = l.backup(Reason::Exit).unwrap().unwrap();
    assert!(external.path.starts_with(&disk));
    assert_eq!(l.report().history.len(), 2);
    let unplugged = l.tree.0.join("unmounted");
    fs::rename(&disk, &unplugged).unwrap();
    fs::create_dir(&disk).unwrap();
    fs::write(&src, b"b").unwrap();
    assert!(l.backup(Reason::Manual).is_err());
    assert!(l.restore(&local).is_err());
    assert_eq!(fs::read(&src).unwrap(), b"b");
    assert_eq!(fs::read_dir(&disk).unwrap().count(), 0);
    assert_eq!(l.report().history.len(), 2);
    let _new_disk = Location::select(&disk, &l.root, &db.games).unwrap();
    assert!(l.backup(Reason::Manual).is_err());
    fs::remove_dir_all(&disk).unwrap();
    fs::rename(&unplugged, &disk).unwrap();
    l.settings = Settings::default();
    l.restore(&external).unwrap();
    assert_eq!(fs::read(src).unwrap(), b"a");
}
#[test]
fn custom_directory_overrides_auto_and_blocks_recursive_backups() {
    let mut l = Lab::new();
    l.slot("save/one.sav", b"ignore");
    l.slot("custom/nested/A.unknown", b"only");
    l.game.save_dir = Some(l.dir.join("custom"));
    assert_eq!(l.report().count, 1);
    assert_eq!(l.report().bytes, 4);
    assert!(Location::select(&l.dir, &l.root, std::slice::from_ref(&l.game)).is_err());
    let old = l.backup(Reason::Manual).unwrap().unwrap();
    l.game.save_dir = None;
    assert!(l.restore(&old).is_err());
    l.game.save_dir = Some(l.root.join("save-backups"));
    assert!(l.backup(Reason::Manual).is_err());
}
#[test]
fn support_other_filesystems() {
    let mut l = Lab::new();
    let dest = Temp(Path::new("/dev/shm").join(format!("starisle-{}", Uuid::new_v4())));
    if fs::create_dir(&dest.0).is_err() {
        return;
    }
    l.settings.location =
        Some(Location::select(&dest.0, &l.root, std::slice::from_ref(&l.game)).unwrap());
    let a = l.slot("save/1.sav", b"old");
    let r = l.backup(Reason::Manual).unwrap().unwrap();
    fs::write(&a, b"new").unwrap();
    l.restore(&r).unwrap();
    assert!(r.path.starts_with(&dest.0));
    assert_eq!(fs::read(a).unwrap(), b"old");
}
#[test]
fn missing_app_info_requires_a_unique_product() {
    let mut l = Lab::new();
    l.game.engine = "Unity".into();
    let prefix =
        crate::launch::prefix(&l.root, &l.game).join("drive_c/users/steamuser/AppData/LocalLow");
    for studio in ["One", "Two"] {
        let p = prefix.join(studio).join("Dragon");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("Profile.dat"), b"saved").unwrap();
        assert_eq!(l.report().count, usize::from(studio == "One"));
    }
}

#[test]
fn limit_only_counts_timed_and_exit_snapshots() {
    let mut l = Lab::new();
    l.settings.auto_keep = 2;
    let p = l.slot("save/a.sav", b"A");
    let oldest = l.backup(Reason::Exit).unwrap().unwrap();
    let manual = l.backup(Reason::Manual).unwrap().unwrap();
    fs::write(&p, b"B").unwrap();
    let before = l.backup(Reason::BeforeRestore).unwrap().unwrap();
    fs::write(&p, b"C").unwrap();
    let second = l.backup(Reason::Timed).unwrap().unwrap();
    fs::write(&p, b"D").unwrap();
    let third = l.backup(Reason::Exit).unwrap().unwrap();
    assert_eq!(l.report().history.len(), 4);
    assert!(!oldest.path.exists());
    for kept in [&manual, &before, &second, &third] {
        assert!(kept.path.is_dir())
    }
    l.game.auto_keep = Some(1);
    assert!(l.backup(Reason::Exit).unwrap().is_none());
    assert!(!second.path.exists());
    assert!(manual.path.exists() && before.path.exists() && third.path.exists());
    l.game.auto_keep = Some(0);
    fs::write(&p, b"E").unwrap();
    l.backup(Reason::Timed).unwrap();
    assert_eq!(l.report().history.len(), 4);
    assert_eq!(fs::read(p).unwrap(), b"E");
}
#[test]
fn retention_legacy_defaults_and_overrides_roundtrip() {
    let l = Lab::new();
    let root = &l.root;
    let mut db = Library {
        games: vec![l.game.clone()],
        ..Default::default()
    };
    assert_eq!(db.saves.auto_keep, 10);
    assert_eq!(
        serde_json::from_str::<Library>(r#"{"version":3}"#)
            .unwrap()
            .saves
            .auto_keep,
        0
    );
    let mut v = serde_json::to_value(&db).unwrap();
    v["saves"].as_object_mut().unwrap().remove("auto_keep");
    assert_eq!(
        serde_json::from_value::<Library>(v)
            .unwrap()
            .saves
            .auto_keep,
        0
    );
    db.games[0].auto_keep = Some(16);
    db.saves.auto_keep = 4;
    db.save(root).unwrap();
    let reloaded = Library::load(root).unwrap();
    assert_eq!(reloaded.saves.limit(&reloaded.games[0]), 16);
    assert_eq!(reloaded.saves.limit(&l.game), 4);
}
#[test]
fn deletion_only_affects_explicit_records_and_checks_layout() {
    let l = Lab::new();
    let p = l.slot("save/a.sav", b"current");
    let manual = l.backup(Reason::Manual).unwrap().unwrap();
    let safety = l.backup(Reason::BeforeRestore).unwrap().unwrap();
    let keep = l.backup(Reason::Manual).unwrap().unwrap();
    fs::write(safety.path.join("extra"), b"not managed").unwrap();
    let keys = [manual.key.clone(), safety.key.clone()];
    assert!(delete_selected(&l.root, &l.game, &keys).is_err());
    assert!(manual.path.exists());
    fs::remove_file(safety.path.join("extra")).unwrap();
    assert!(delete_selected(&l.root, &l.game, &["../outside".into()]).is_err());
    assert_eq!(delete_selected(&l.root, &l.game, &keys).unwrap(), 2);
    assert_eq!(l.report().history.len(), 1);
    assert!(!manual.path.exists() && !safety.path.exists() && keep.path.exists());
    assert_eq!(fs::read(p).unwrap(), b"current");
}
#[test]
fn failed_or_offline_backup_never_prunes_good_snapshots() {
    let mut l = Lab::new();
    let disk = l.tree.0.join("disk");
    fs::create_dir(&disk).unwrap();
    let loc = Location::select(&disk, &l.root, &[]).unwrap();
    l.settings.location = Some(loc.clone());
    let p = l.slot("save/a.sav", b"A");
    let first = l.backup(Reason::Timed).unwrap().unwrap();
    l.settings.auto_keep = 1;
    fs::rename(&disk, l.tree.0.join("unplugged")).unwrap();
    fs::write(&p, b"B").unwrap();
    assert!(l.backup(Reason::Exit).is_err());
    assert_eq!(l.report().history.len(), 1);
    l.settings.location = None;
    assert!(l.backup(Reason::Timed).is_err());
    assert_eq!(l.report().history.len(), 2);
    fs::rename(l.tree.0.join("unplugged"), &disk).unwrap();
    let latest = &l.report().history[0];
    let data = stored(&latest.path, 0);
    fs::write(&data, b"X").unwrap();
    assert!(prune(&l.root, &l.game, &l.settings, None).is_err());
    assert!(first.path.is_dir());
    fs::write(&data, b"B").unwrap();
    assert!(prune(&l.root, &l.game, &l.settings, Some(&[])).is_err());
    assert!(l.backup(Reason::Exit).unwrap().is_none());
    assert!(!first.path.exists());
    assert_eq!(l.report().history.len(), 1);
}
#[test]
fn interrupted_cleanup_requires_matching_manifest() {
    let l = Lab::new();
    l.slot("save/a.sav", b"A");
    l.slot("save/b.sav", b"B");
    let r = l.backup(Reason::Manual).unwrap().unwrap();
    let (s, manifest) = load(&l.root, &l.game, &r.key).unwrap();
    let stage = r.path.with_file_name(format!(".deleting-{}", s.id));
    fs::rename(&r.path, &stage).unwrap();
    fs::remove_file(stored(&stage, 0)).unwrap();
    let keys = [r.key];
    let file = stage.join("manifest.json");
    fs::write(&file, b"wrong").unwrap();
    assert!(delete_selected(&l.root, &l.game, &keys).is_err());
    assert!(stored(&stage, 1).exists());
    fs::write(file, manifest).unwrap();
    assert_eq!(delete_selected(&l.root, &l.game, &keys).unwrap(), 1);
    assert!(!stage.exists());
    assert!(l.report().history.is_empty());
}
