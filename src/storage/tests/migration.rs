use super::*;
use crate::archive::Passwords;
use managed::{bulk::Preview, Placement};

fn target(base: &Path, db: &Library, path: &Path) -> Root {
    managed::select(path, base, db).unwrap().unwrap()
}
fn archive(t: &Lab, dir: &str) -> PathBuf {
    let source = t.folder("archive");
    t.game("archive/inside");
    fs::write(source.join("readme.txt"), b"outside wrapper").unwrap();
    let pack = t.folder(dir).join("custom.zip");
    let tool = crate::launch::find("7zz")
        .or_else(|| crate::launch::find("7z"))
        .unwrap();
    assert!(std::process::Command::new(tool)
        .current_dir(source)
        .arg("a")
        .arg(&pack)
        .arg(".")
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
    pack
}
#[test]
fn explicit_target_works_when_default_is_offline_and_does_not_replace_it() {
    let t = Lab::new();
    let base = t.folder("data");
    let mut db = Library::default();
    let default = target(&base, &db, &t.folder("default"));
    db.config.game_dir = Some(default.clone());
    fs::rename(&default.path, t.0.join("offline")).unwrap();
    let custom = target(&base, &db, &t.folder("custom"));
    let pack = archive(&t, "downloads");
    let scan = import::scan_with(
        &pack,
        &custom.path,
        &[],
        true,
        Passwords::default(),
        Some(&custom),
    )
    .unwrap();
    let mut games = vec![scan.groups[0].choose(None).unwrap()];
    let plan = Placement::prepare(&base, &db, &mut games, vec![scan.stage.unwrap()]).unwrap();
    db.games = games;
    db.save(&base).unwrap();
    assert!(plan.commit().run().is_empty());
    assert!(!pack.exists() && !default.path.exists());
    let loaded = Library::load(&base).unwrap();
    assert_eq!(loaded.config.game_dir, Some(default));
    assert_eq!(
        loaded.games[0].exe,
        custom.path.join("custom/inside/Game.exe")
    );
    assert!(loaded.games[0].exe.is_file());
}
#[test]
fn per_game_locations_route_archives_before_expanding_and_keep_the_default() {
    for configured in [true, false] {
        let t = Lab::new();
        let mut db = Library::default();
        let base = t.folder("data");
        let default = t.folder("default");
        if configured {
            db.config.game_dir = Some(target(&base, &db, &default));
        }
        let dir = t.folder("batch");
        let a = t.game("batch/A");
        let b = t.game("batch/B");
        let pack = archive(&t, "batch");
        let other = target(&base, &db, &t.folder("secondary"));
        let archive_dir = db.config.archives(&base);
        let p = import::scan_with(
            &dir,
            &archive_dir,
            &[],
            false,
            Passwords::default(),
            db.config.game_dir.as_ref(),
        )
        .unwrap();
        let items = p
            .groups
            .iter()
            .map(|group| {
                let mut game = group.choose(None).unwrap();
                if group.title() != "A" {
                    group.set_destination(&mut game, &other).unwrap();
                }
                game
            })
            .collect();
        let mut expanded = import::expand_with(items, &archive_dir, p.passwords);
        assert!(expanded.errors.is_empty());
        assert!(expanded.stages[0].path.starts_with(&other.path));
        let plan = Placement::prepare(&base, &db, &mut expanded.games, expanded.stages).unwrap();
        db.games = expanded.games;
        db.save(&base).unwrap();
        assert!(plan.commit().run().is_empty());
        assert_eq!(a.exe.exists(), !configured);
        assert_eq!(default.join("A/Game.exe").exists(), configured);
        assert!(other.path.join("B/Game.exe").is_file());
        assert!(other.path.join("custom/readme.txt").is_file());
        assert!(!b.exe.exists() && !pack.exists());
        assert_eq!(
            Library::load(&base).unwrap().config.game_dir,
            db.config.game_dir
        );
    }
}
#[test]
fn overrides_cannot_hide_one_destination_inside_another_moving_source() {
    let t = Lab::new();
    let mut db = Library::default();
    let base = t.folder("data");
    let dir = t.folder("batch");
    let a = t.game("batch/A");
    let b = t.game("batch/B");
    let default = target(&base, &db, &t.folder("default"));
    db.config.game_dir = Some(default.clone());
    let bad = target(&base, &db, &t.folder("batch/A/deeper/target"));
    let scan = import::scan_with(
        &dir,
        &default.path,
        &[],
        false,
        Passwords::default(),
        Some(&default),
    )
    .unwrap();
    let mut games = vec![];
    for group in scan.groups {
        let mut game = group.choose(None).unwrap();
        if group.title() == "B" {
            group.set_destination(&mut game, &bad).unwrap();
        }
        games.push(game);
    }
    assert!(Placement::prepare(&base, &db, &mut games, vec![]).is_err());
    assert!(a.exe.is_file() && b.exe.is_file());
}
#[test]
fn preview_is_read_only_and_skips_offline_overlapping_and_already_moved_games() {
    let t = Lab::new();
    let base = t.folder("data");
    let mut db = Library::default();
    let dest = target(&base, &db, &t.folder("dest"));
    let missing = t.game("gone");
    fs::remove_file(&missing.exe).unwrap();
    let good = t.game("incoming/Go");
    db.games = vec![
        t.game("dest/known"),
        missing,
        t.game("overlap"),
        t.game("overlap/child"),
        good.clone(),
    ];
    let plan = Preview::scan(&base, &db, dest.clone()).unwrap();
    assert_eq!(plan.already, 1);
    assert_eq!(plan.skipped.len(), 3);
    assert_eq!(plan.ready.len(), 1);
    assert_eq!(plan.ready[0].bytes, 2);
    assert_eq!(plan.ready[0].from(), good.exe.parent().unwrap());
    drop(plan);
    assert!(!dest.path.join("Go").exists() && good.exe.is_file());
}
#[test]
fn historical_editions_collisions_and_save_restore_survive_a_cross_volume_move() {
    let t = Lab::new();
    let base = t.folder("data");
    let mut db = Library::default();
    let disk = Lab(Path::new("/dev/shm").join(Uuid::new_v4().to_string()));
    let dest = target(&base, &db, &disk.folder("dest"));
    let default = target(&base, &db, &t.folder("default"));
    db.config.game_dir = Some(default.clone());
    let mut active = t.game("first/Story");
    active.seconds = 123;
    active.workdir = active.exe.parent().unwrap().to_owned();
    let old = active.workdir.clone();
    active.save_dir = Some(t.folder("first/Story/save"));
    let save = old.join("save/file1.rpgsave");
    fs::write(&save, b"slot one").unwrap();
    let snapshot = crate::saves::backup(&base, &active, &db.saves, crate::saves::Reason::Manual)
        .unwrap()
        .unwrap();
    fs::write(&save, b"changed").unwrap();
    let previous = t.game("second/Story");
    active.previous.push(previous.clone());
    db.games.push(active.clone());
    let plan = Preview::scan(&base, &db, dest.clone()).unwrap();
    assert_eq!(plan.ready.len(), 2);
    assert!(!plan.ready[0].history && plan.ready[1].history);
    for job in plan.ready {
        let prepared = job.prepare(&base, &db).unwrap();
        let cleanup = prepared.save(&base, &mut db).unwrap();
        assert!(cleanup.run().is_empty());
    }
    let mut db = Library::load(&base).unwrap();
    assert_eq!(db.config.game_dir, Some(default));
    let g = &mut db.games[0];
    assert_eq!(g.exe, dest.path.join("Story/Game.exe"));
    assert_eq!(g.previous[0].exe, dest.path.join("Story (2)/Game.exe"));
    assert_eq!(g.seconds, 123);
    assert_eq!(g.past_dirs, vec![old]);
    assert!(!active.exe.exists() && !previous.exe.exists());
    crate::saves::restore(&base, g, &db.saves, &snapshot.key).unwrap();
    assert_eq!(
        fs::read(dest.path.join("Story/save/file1.rpgsave")).unwrap(),
        b"slot one"
    );
    crate::upgrade::switch(g, 0).unwrap();
    assert_eq!(g.id, previous.id);
    assert!(g.exe.is_file());
}
#[test]
fn legacy_import_moves_outer_folder_and_leaves_the_download_alone() {
    let t = Lab::new();
    let base = t.folder("data");
    let mut db = Library::default();
    let pack = archive(&t, "downloads");
    let scan = import::scan(&pack, &base.join("imports"), &[], true).unwrap();
    let mut stage = scan.stage.unwrap();
    stage.keep();
    db.games.push(scan.groups[0].choose(None).unwrap());
    let to = target(&base, &db, &t.folder("other"));
    let plan = Preview::scan(&base, &db, to.clone()).unwrap();
    assert_eq!(plan.ready.len(), 1, "{:?}", plan.skipped);
    let job = plan.ready.into_iter().next().unwrap();
    let cleanup = job
        .prepare(&base, &db)
        .unwrap()
        .save(&base, &mut db)
        .unwrap();
    assert!(cleanup.run().is_empty());
    assert_eq!(db.games[0].exe, to.path.join("custom/inside/Game.exe"));
    assert!(to.path.join("custom/readme.txt").is_file());
    assert!(pack.is_file() && !stage.path.exists());
}
#[test]
fn failed_save_or_changed_sources_do_not_authorize_cleanup() {
    for mode in 0..3 {
        let t = Lab::new();
        let base = t.folder("data");
        let g = t.game("original");
        let mut db = Library {
            games: vec![g.clone()],
            ..Default::default()
        };
        let dest = target(&base, &db, &t.folder("dest"));
        let plan = Preview::scan(&base, &db, dest.clone()).unwrap();
        let job = plan.ready.into_iter().next().unwrap();
        match mode {
            0 => {
                fs::write(&g.exe, b"updated").unwrap();
                assert!(job.prepare(&base, &db).is_err());
            }
            1 => {
                fs::write(dest.path.join(MARK), "changed").unwrap();
                assert!(job.prepare(&base, &db).is_err());
            }
            _ => {
                let prepared = job.prepare(&base, &db).unwrap();
                fs::create_dir(base.join("library.json")).unwrap();
                assert!(prepared.save(&base, &mut db).is_err());
            }
        }
        assert!(g.exe.is_file());
        assert_eq!(db.games[0].exe, g.exe);
        assert!(!dest.path.join("original").exists());
    }
}
