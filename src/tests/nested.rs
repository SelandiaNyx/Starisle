use super::*;
use crate::storage::{
    self,
    managed::{self, bulk::Preview, Placement},
    Root,
};
use std::os::unix::fs::symlink;

fn file(root: &Path, rel: &str) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, b"MZ").unwrap();
    p
}

fn zip(t: &Temp) -> PathBuf {
    let src = t.0.join("source");
    for rel in [
        "外层/第一部/Game.exe",
        "外层/第一部/JP.exe",
        "外层/第二部/Game.exe",
        "外层/第二部/UnityPlayer.dll",
        "外层/第一部/www/js/rpg_core.js",
        "外层/Tools/fix.exe",
        "外层/更深/bin/Ignore.exe",
        "extra.dat",
    ] {
        file(&src, rel);
    }
    let dir = t.0.join("downloads");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("星之系列.zip");
    assert!(Command::new("bsdtar")
        .current_dir(src)
        .arg("-acf")
        .arg(&path)
        .args(["外层", "extra.dat"])
        .status()
        .unwrap()
        .success());
    path
}
fn target(t: &Temp) -> Root {
    fs::create_dir_all(t.0.join("destination")).unwrap();
    managed::select(
        &t.0.join("destination"),
        &t.0.join("db"),
        &Library::default(),
    )
    .unwrap()
    .unwrap()
}
fn scan(p: &Path, root: &Root, batch: bool) -> import::Pending {
    import::scan_with(p, &root.path, &[], !batch, Default::default(), Some(root)).unwrap()
}
fn selected(p: &mut import::Pending) -> Vec<Game> {
    p.split(&[0].into()).unwrap();
    assert!(p.batch);
    assert_eq!(p.groups.len(), 2);
    assert!(p.groups[0].choose(None).is_err());
    p.groups
        .iter()
        .map(|g| g.choose(Some(0)).unwrap())
        .collect()
}

#[test]
fn nested_search_respects_source_boundary_priority_and_depth() {
    let t = Temp::make();
    let top = t.0.join("library");
    let dir = top.join("我的命名");
    let exe = file(&dir, "A/bin/Play.EXE");
    for path in [
        "A/bin/UnityPlayer.dll",
        "B/Play.sh",
        "B/helper/Ignore.exe",
        "C/game/bin/Ignore.exe",
        "D/Tools/util.exe",
        "E/Engine/Crash.exe",
        "F/Game_Data/extra.exe",
        ".git/play.exe",
        "G/unins000.exe",
    ] {
        file(&dir, path);
    }
    symlink(
        file(&t.0, "outside/Link.exe").parent().unwrap(),
        dir.join("link"),
    )
    .unwrap();
    let dest = t.0.join("dest");
    for p in [
        import::scan(&dir, &dest, &[], true).unwrap(),
        import::inspect(&top, &dest, &[]).unwrap(),
    ] {
        assert_eq!(p.groups.len(), 1);
        let g = &p.groups[0];
        assert_eq!(g.title(), "我的命名");
        assert_eq!(g.choices.len(), 2);
        assert_eq!(g.branches().len(), 2);
        assert!(g.choose(None).is_err());
        let a = g.choose(Some(0)).unwrap();
        assert_eq!(a.exe, exe);
        assert_eq!(g.label(&a), "A/bin/Play.EXE");
        assert_eq!(a.engine, "Unity");
        assert_eq!(g.choose(Some(1)).unwrap().runner, Runner::Native);
    }
    let root = file(&dir, "Play.exe");
    assert_eq!(import::local_choices(&dir).unwrap()[0].exe, root);
    assert_eq!(import::local_choices(&dir).unwrap().len(), 1);
    file(&t.0, "deep/one/two/three/Play.exe");
    assert!(import::scan(&t.0.join("deep"), &dest, &[], true).is_err());
}

#[test]
fn partial_folder_split_keeps_unselected_siblings_and_outer_files() {
    let t = Temp::make();
    let root = target(&t);
    let dir = t.0.join("星之系列");
    let old = file(&dir, "第一部/bin/Play.exe");
    file(&dir, "第一部/bin/JP.exe");
    file(&dir, "第一部/first.dat");
    let skipped = file(&dir, "第二部/Play.exe");
    let notes = file(&dir, "Readme.txt");
    let mut p = scan(&dir, &root, false);
    let mut games = selected(&mut p);
    games.truncate(1);
    let mut db = Library::default();
    let data = t.0.join("db");
    let plan = Placement::prepare(&data, &db, &mut games, vec![]).unwrap();
    assert!(games[0].exe.is_file() && old.is_file());
    assert_eq!(
        games[0].install_dir.as_deref(),
        Some(root.path.join("第一部").as_path())
    );
    assert_eq!(games[0].collections, ["星之系列"]);
    db.games = games;
    db.save(&data).unwrap();
    assert!(plan.commit().run().is_empty());
    assert!(!old.exists() && notes.exists() && skipped.exists());
    assert!(root.path.join("第一部/first.dat").is_file());
}

#[test]
fn nested_install_migrates_outer_data_and_monitor_ignores_known_exe() {
    let t = Temp::make();
    let base = t.0.join("db");
    let top = t.0.join("sources");
    let dir = top.join("自定义名称");
    let old = file(&dir, "outer/bin/Game.exe");
    file(&dir, "sidecar.dat");
    let mut db = Library::default();
    let watched = Root::add(&top, &base, &db).unwrap();
    assert_eq!(watched.inspect(&db).unwrap().new, vec![dir.clone()]);
    let p = import::scan(&dir, &base, &[], true).unwrap();
    let game = p.groups[0].choose(None).unwrap();
    assert_eq!(game.title, "自定义名称");
    assert!(import::inspect(&top, &base, &[(old.clone(), None)]).is_err());
    db.games.push(game);
    assert!(watched.inspect(&db).unwrap().new.is_empty());
    db.save(&base).unwrap();
    let dst = target(&t);
    let preview = Preview::scan(&base, &db, dst.clone()).unwrap();
    let job = preview
        .ready
        .into_iter()
        .next()
        .unwrap()
        .prepare(&base, &db)
        .unwrap();
    assert!(job.save(&base, &mut db).unwrap().run().is_empty());
    assert!(!old.exists());
    assert_eq!(
        db.games[0].exe,
        dst.path.join("自定义名称/outer/bin/Game.exe")
    );
    assert!(dst.path.join("自定义名称/sidecar.dat").exists());
    assert_eq!(storage::measure(&base, &db).games[&db.games[0].id], Ok(4));
}

#[test]
fn archive_split_preserves_shared_wrapper_once_and_commits_once() {
    for batch in [true, false] {
        let t = Temp::make();
        let root = target(&t);
        let path = zip(&t);
        let mut p = scan(
            if batch { path.parent().unwrap() } else { &path },
            &root,
            batch,
        );
        assert_eq!(p.stage.is_none(), batch);
        assert_eq!(p.groups[0].choices.len(), 3);
        assert_eq!(p.groups[0].title(), "星之系列");
        assert_eq!(p.groups[0].choices[0].engine, "RPG Maker MV");
        let items = selected(&mut p);
        assert!(!items[0].same(&items[1]));
        assert!(!Identity::read(&items[0]).matches(&Identity::read(&items[1])));
        let (mut items, stages) = if batch {
            let out = import::expand_with(items, &root.path, p.passwords);
            assert!(out.errors.is_empty(), "{:?}", out.errors);
            (out.games, out.stages)
        } else {
            (items, vec![p.stage.unwrap()])
        };
        assert_eq!(stages.len(), 1);
        let base = t.0.join("db");
        let mut db = Library::default();
        let plan = Placement::prepare(&base, &db, &mut items, stages).unwrap();
        assert!(path.is_file());
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].engine, "Unity");
        for g in &items {
            let expected = root.path.join("星之系列/外层").join(&g.title);
            assert_eq!(g.install_dir.as_ref(), Some(&expected));
            assert!(g.exe.is_file() && g.exe.starts_with(expected));
            assert!(g.incoming.is_none() && g.origin.is_none());
        }
        db.games = items;
        db.save(&base).unwrap();
        assert!(plan.commit().run().is_empty());
        assert!(!path.exists() && root.path.join("星之系列/extra.dat").is_file());
        let db = Library::load(&base).unwrap();
        assert_eq!(db.games[0].collections, ["星之系列"]);
        assert!(!db.games[0].same(&db.games[1]));
    }
}

#[test]
fn incomplete_or_cancelled_split_never_removes_archive() {
    for cancel in [true, false] {
        let t = Temp::make();
        let root = target(&t);
        let path = zip(&t);
        let mut p = scan(&path, &root, false);
        let mut items = selected(&mut p);
        let mut db = Library::default();
        if !cancel {
            items.truncate(1);
        }
        let base = t.0.join("db");
        let plan = Placement::prepare(&base, &db, &mut items, vec![p.stage.unwrap()]).unwrap();
        db.games = items;
        if cancel {
            drop(plan);
        } else {
            db.save(&base).unwrap();
            assert!(plan.commit().run().is_empty());
        }
        assert!(path.is_file());
        assert_eq!(db.games[0].exe.exists(), !cancel);
    }
}

#[test]
fn split_rejects_same_member_twice_and_mismatched_targets() {
    let t = Temp::make();
    let path = zip(&t);
    let base = t.0.join("dest");
    let mut p = import::inspect(path.parent().unwrap(), &base, &[]).unwrap();
    let mut items = selected(&mut p);
    let dup = import::expand(vec![items[0].clone(), items[0].clone()], &base);
    assert_eq!(dup.errors.len(), 1);
    p.groups[0]
        .set_destination(&mut items[0], &target(&t))
        .unwrap();
    let bad = import::expand(items, &base);
    assert_eq!(bad.errors.len(), 1);
    assert!(path.is_file() && !base.exists());
}

#[test]
fn unsplit_archive_keeps_its_name_and_selected_program() {
    let t = Temp::make();
    let path = zip(&t);
    let base = t.0.join("dest");
    let mut p = import::scan(&path, &base, &[], true).unwrap();
    p.split(&Default::default()).unwrap();
    assert_eq!(p.groups.len(), 1);
    let mut games = vec![p.groups[0].choose(Some(2)).unwrap()];
    let plan = Placement::prepare(
        &t.0.join("db"),
        &Library::default(),
        &mut games,
        vec![p.stage.unwrap()],
    )
    .unwrap();
    assert!(plan.commit().run().is_empty());
    assert_eq!(games[0].title, "星之系列");
    assert!(path.exists() && games[0].exe.ends_with("外层/第二部/Game.exe"));
    assert!(games[0]
        .install_dir
        .as_ref()
        .unwrap()
        .join("extra.dat")
        .exists());
}

#[test]
fn rescanning_a_partial_collection_only_offers_new_siblings() {
    let t = Temp::make();
    let root = target(&t);
    let top = t.0.join("batch");
    let dir = top.join("系列");
    let known = file(&dir, "第一部/bin/Play.exe");
    let added = file(&dir, "第二部/Play.exe");
    for (source, single) in [(&top, false), (&dir, true)] {
        let p = import::scan_with(
            source,
            &root.path,
            &[(known.clone(), None)],
            single,
            Default::default(),
            Some(&root),
        )
        .unwrap();
        assert_eq!(p.groups.len(), 1);
        assert_eq!(p.skipped, 1);
        assert_eq!(p.groups[0].title(), "第二部");
        let game = p.groups[0].choose(None).unwrap();
        assert_eq!(game.incoming.as_ref().unwrap().path, dir.join("第二部"));
        assert_eq!(game.exe, added);
        assert!(known.is_file());
    }
}

#[test]
fn archive_wrapper_adds_one_level_only_when_no_shallower_choice_exists() {
    for (extra, expected) in [
        (None, Some("外层/发行版/程序/Game.exe")),
        (Some("外层/另一个/Play.exe"), Some("外层/另一个/Play.exe")),
        (Some("其他/readme"), None),
    ] {
        let t = Temp::make();
        let src = t.0.join("input");
        file(&src, "外层/发行版/程序/Game.exe");
        file(&src, "外层/发行版/程序/www/js/rpg_core.js");
        file(&src, "外层/发行版/程序/deeper/Helper.exe");
        if let Some(extra) = extra {
            file(&src, extra);
        }
        let pack = t.0.join("命名.zip");
        assert!(Command::new("bsdtar")
            .current_dir(src)
            .arg("-acf")
            .arg(&pack)
            .arg("外层")
            .args(if t.0.join("input/其他").exists() {
                vec!["其他"]
            } else {
                vec![]
            })
            .status()
            .unwrap()
            .success());
        let root = target(&t);
        let result = import::scan_with(
            &pack,
            &root.path,
            &[],
            true,
            Default::default(),
            Some(&root),
        );
        let Some(name) = expected else {
            assert!(result.is_err());
            continue;
        };
        let pending = result.unwrap();
        let game = pending.groups[0].choose(None).unwrap();
        assert!(game.exe.ends_with(name));
        assert_eq!(game.title, "命名");
        if extra.is_none() {
            assert_eq!(game.engine, "RPG Maker MV");
        }
        let mut items = vec![game];
        let plan = Placement::prepare(
            &t.0.join("db"),
            &Library::default(),
            &mut items,
            vec![pending.stage.unwrap()],
        )
        .unwrap();
        assert_eq!(
            managed::bulk::folder(&items[0]).unwrap(),
            root.path.join("命名")
        );
        assert!(items[0].exe.is_file());
        drop(plan);
        assert!(pack.is_file());
    }
}

#[test]
fn archive_of_archives_explains_next_step_without_extracting() {
    let t = Temp::make();
    file(&t.0, "source/inside.7z");
    let pack = t.0.join("outer.zip");
    assert!(Command::new("bsdtar")
        .current_dir(&t.0)
        .arg("-acf")
        .arg(&pack)
        .arg("source")
        .status()
        .unwrap()
        .success());
    let dest = t.0.join("dest");
    let msg = import::scan(&pack, &dest, &[], true).err().unwrap();
    assert!(msg.contains("解开外层"), "{msg}");
    assert!(pack.is_file() && !dest.exists());
}
