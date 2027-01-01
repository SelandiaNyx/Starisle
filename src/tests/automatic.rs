use super::*;
use crate::sharing::{self, automatic};
use crate::storage::dedup;
use std::collections::HashSet;

fn unity(root: &Path, name: &str) -> Game {
    let game = win_game(root, name);
    fs::write(game.exe.with_file_name("UnityPlayer.dll"), b"unity runtime").unwrap();
    game
}

#[test]
fn batch_shares_only_selected_games_and_restores_them() {
    let Temp(ref root) = Temp::make();
    let mut db = Library {
        games: vec![
            unity(root, "older"),
            unity(root, "first"),
            unity(root, "second"),
        ],
        ..Default::default()
    };
    db.save(root).unwrap();
    let ids = db.games[1..].iter().map(|g| g.id.clone()).collect();
    let batch = automatic::prepare(root, &db, &ids);
    assert!(batch.warnings.is_empty(), "{:?}", batch.warnings);
    db.enable_sharing(root).unwrap();
    batch.register(&mut db);
    db.save(root).unwrap();
    for g in &db.games {
        assert_eq!(
            fs::read(g.exe.with_file_name("UnityPlayer.dll")).unwrap(),
            b"unity runtime"
        );
    }
    let out = automatic::run(root, batch).unwrap();
    assert_eq!(out.components, 2, "{:?}", out.warnings);
    for (i, g) in db.games.iter().enumerate() {
        assert_eq!(sharing::managed(root, g), i != 0);
        let dll = g.exe.with_file_name("UnityPlayer.dll");
        if i != 0 {
            assert!(fs::read(&dll).unwrap().is_empty());
            sharing::restore(root, g).unwrap();
        }
        assert_eq!(fs::read(dll).unwrap(), b"unity runtime");
    }
}

#[test]
fn no_reclaim_without_committed_manifest_or_with_overlapping_dirs() {
    let Temp(ref root) = Temp::make();
    let mut db = Library {
        version: 4,
        games: vec![unity(root, "game")],
        ..Default::default()
    };
    db.save(root).unwrap();
    let ids = HashSet::from([db.games[0].id.clone()]);
    let batch = automatic::prepare(root, &db, &ids);
    assert!(!batch.empty());
    let out = automatic::run(root, batch).unwrap();
    assert_eq!(out.components, 0);
    assert_eq!(out.warnings.len(), 1);
    db.games[0].previous.push(win_game(root, "game/previous"));
    let batch = automatic::prepare(root, &db, &ids);
    assert!(batch.empty());
    assert_eq!(batch.warnings.len(), 1);
    assert_eq!(
        fs::read(root.join("game/UnityPlayer.dll")).unwrap(),
        b"unity runtime"
    );
}

#[test]
fn single_import_deduplicates_only_into_new_game_without_engine() {
    let Temp(ref root) = Temp::make();
    let mut db = Library {
        version: 4,
        games: vec![
            win_game(root, "z_old"),
            win_game(root, "y_old"),
            win_game(root, "a_new"),
        ],
        ..Default::default()
    };
    let content = vec![41; 32768];
    for g in &db.games {
        fs::write(g.exe.with_file_name("asset.bin"), &content).unwrap();
    }
    let new_id = db.games[2].id.clone();
    let ids = HashSet::from([new_id.clone()]);
    let pr = dedup::Progress::default();
    let plan = dedup::imported(&db, &ids, &pr).unwrap();
    assert_eq!(plan.pairs.len(), 1);
    assert_eq!(plan.pairs[0].game(), new_id);
    assert!(!plan.deep);
    let batch = automatic::prepare(root, &db, &ids);
    batch.register(&mut db);
    db.save(root).unwrap();
    let out = automatic::run(root, batch).unwrap();
    assert_eq!(out.components, 0);
    if std::env::var_os("STARISLE_REQUIRE_COW").is_some() {
        assert_eq!(out.duplicates.unwrap().done, 1, "{:?}", out.warnings);
    }
    fs::write(root.join("a_new/asset.bin"), b"update").unwrap();
    assert_eq!(fs::read(root.join("z_old/asset.bin")).unwrap(), content);
    assert_eq!(fs::read(root.join("y_old/asset.bin")).unwrap(), content);
}

#[test]
fn name_choice_is_independent_from_settings_and_version() {
    let Temp(ref root) = Temp::make();
    let mut old = win_game(root, "old");
    old.title = "手动名称".into();
    old.runner = Runner::Wine;
    let mut new = win_game(root, "新版目录");
    new.runner = Runner::Proton;
    new.game_version = Some(crate::game_version::Version {
        value: "1.3.0".into(),
        source: "version.txt".into(),
    });
    for keep_title in [true, false] {
        for launcher in [true, false] {
            let mut game = upgrade::replace(
                root,
                old.clone(),
                new.clone(),
                &Choices {
                    keep_title,
                    launcher,
                    ..Default::default()
                },
            );
            let title = if keep_title { &old.title } else { &new.title };
            assert_eq!(&game.title, title);
            assert_eq!(game.display_title(), format!("{title} V1.3.0"));
            assert_eq!(game.runner, if launcher { old.runner } else { new.runner });
            assert_eq!(game.exe, new.exe);
            upgrade::switch(&mut game, 0).unwrap();
            assert_eq!(game.title, old.title);
            assert_eq!(&game.previous[0].title, title);
        }
    }
}
