use super::*;
use crate::{
    import::inner::Selection,
    storage::{
        managed::{self, Placement},
        Root,
    },
};
fn pack(folder: &Path, path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let names = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name());
    assert!(Command::new("bsdtar")
        .current_dir(folder)
        .arg("-acf")
        .arg(path)
        .args(names)
        .status()
        .unwrap()
        .success());
}
fn setup(t: &Temp, extra: bool) -> (PathBuf, Root, PathBuf) {
    let source = t.0.join("parts");
    let first = win_game(&t.0, "one/outer/bin");
    fs::write(&first.exe, b"MZ1").unwrap();
    fs::write(first.exe.with_file_name("CN.exe"), b"MZ-CN").unwrap();
    fs::write(t.0.join("one/cover.dat"), b"asset").unwrap();
    let second = win_game(&t.0, "two/game");
    fs::write(&second.exe, b"MZ2").unwrap();
    fs::write(second.exe.with_file_name("UnityPlayer.dll"), b"lib").unwrap();
    pack(&t.0.join("one"), &source.join("合集/一.zip"));
    pack(&t.0.join("two"), &source.join("合集/二.7z"));
    if extra {
        fs::write(source.join("说明.txt"), b"keep").unwrap();
    }
    let outer = t.0.join("downloads/我的系列.7z");
    pack(&source, &outer);
    let dir = t.0.join("games");
    fs::create_dir_all(&dir).unwrap();
    let base = t.0.join("data");
    let root = managed::select(&dir, &base, &Library::default())
        .unwrap()
        .unwrap();
    (outer, root, base)
}
fn scan(file: &Path, target: &Root, batch: bool) -> import::Pending {
    let p = import::scan_with(
        if batch { file.parent().unwrap() } else { file },
        &target.path,
        &[],
        !batch,
        Default::default(),
        Some(target),
    )
    .unwrap();
    assert_eq!(p.bundles.len(), 1);
    assert_eq!(p.bundles[0].members.len(), 2);
    assert!(p.stage.is_none());
    assert_eq!(fs::read_dir(&target.path).unwrap().count(), 1);
    p
}
fn pick(split: bool, indices: &[usize]) -> Vec<Selection> {
    vec![Selection {
        split,
        indices: indices.to_vec(),
    }]
}
fn expand(p: import::Pending, base: &Path) -> import::Expanded {
    let chosen = p
        .groups
        .iter()
        .map(|g| g.choose(Some(0)).unwrap())
        .collect();
    import::expand_ready(chosen, base, p.passwords, p.prepared)
}
#[test]
fn direct_selects_one_inner_keeps_outer_and_never_copies_other_installs() {
    let t = Temp::make();
    let (outer, root, base) = setup(&t, false);
    let p = scan(&outer, &root, false)
        .open_bundles(pick(false, &[1]), &root.path)
        .unwrap();
    assert_eq!(p.groups.len(), 1);
    let a = p.groups[0].choose(None).unwrap();
    assert_eq!(a.title, "我的系列");
    assert_eq!(a.engine, "Unity");
    assert!(a.collections.is_empty());
    let mut result = expand(p, &base);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let mut db = Library::default();
    let plan = Placement::prepare(&base, &db, &mut result.games, result.stages).unwrap();
    db.games = result.games;
    db.save(&base).unwrap();
    assert!(plan.commit().run().is_empty());
    assert!(outer.is_file());
    let dest = root.path.join("我的系列");
    assert_eq!(fs::read_dir(&dest).unwrap().count(), 1);
    assert_eq!(fs::read(&db.games[0].exe).unwrap(), b"MZ2");
    assert_eq!(db.games[0].install_dir.as_ref(), Some(&dest.join("二")));
}
#[test]
fn split_uses_inner_titles_commits_once_and_preserves_unimported_extras() {
    for (extra, partial) in [(false, false), (true, false), (false, true)] {
        let t = Temp::make();
        let (file, root, base) = setup(&t, extra);
        let mut p = scan(&file, &root, true)
            .open_bundles(pick(true, &[0, 1]), &root.path)
            .unwrap();
        assert!(p.groups[0].choose(None).is_err());
        assert_eq!(p.groups[0].title(), "一");
        assert_eq!(p.groups[1].title(), "二");
        if partial {
            p.groups.truncate(1);
        }
        let mut out = expand(p, &base);
        assert!(out.errors.is_empty(), "{:?}", out.errors);
        assert_eq!(out.stages.len(), 1);
        assert!(out.games.iter().all(|g| g.collections == ["我的系列"]));
        assert_eq!(fs::read(&out.games[0].exe).unwrap(), b"MZ-CN");
        let mut db = Library::default();
        let plan = Placement::prepare(&base, &db, &mut out.games, out.stages).unwrap();
        db.games = out.games;
        db.save(&base).unwrap();
        assert!(file.is_file());
        assert!(plan.commit().run().is_empty());
        assert_eq!(file.exists(), extra || partial);
        let loaded = Library::load(&base).unwrap();
        assert_eq!(loaded.games.len(), if partial { 1 } else { 2 });
        assert_eq!(
            fs::read(root.path.join("我的系列/一/cover.dat")).unwrap(),
            b"asset"
        );
        assert!(loaded.games.iter().all(|g| g.exe.is_file()));
        assert_eq!(fs::read_dir(&root.path).unwrap().count(), 2);
    }
}
#[test]
fn nested_preview_cancellation_or_changed_source_rolls_back() {
    let t = Temp::make();
    let (file, root, base) = setup(&t, false);
    let selected = || {
        scan(&file, &root, false)
            .open_bundles(pick(true, &[0, 1]), &root.path)
            .unwrap()
    };
    drop(selected());
    assert_eq!(fs::read_dir(&root.path).unwrap().count(), 1);
    let mut a = expand(selected(), &base);
    drop(Placement::prepare(&base, &Library::default(), &mut a.games, a.stages).unwrap());
    assert_eq!(fs::read_dir(&root.path).unwrap().count(), 1);
    let p = selected();
    fs::write(&file, b"new archive").unwrap();
    let a = expand(p, &base);
    assert!(a.games.is_empty() && !a.errors.is_empty());
    assert_eq!(fs::read(&file).unwrap(), b"new archive");
    assert_eq!(fs::read_dir(&root.path).unwrap().count(), 1);
}
#[test]
fn malformed_member_does_not_remove_the_bundle_or_block_valid_siblings() {
    let t = Temp::make();
    let (file, root, base) = setup(&t, false);
    fs::write(t.0.join("parts/合集/二.7z"), b"broken").unwrap();
    pack(&t.0.join("parts"), &file);
    let p = scan(&file, &root, false)
        .open_bundles(pick(true, &[0, 1]), &root.path)
        .unwrap();
    assert_eq!(p.groups.len(), 1);
    assert_eq!(p.errors.len(), 1);
    let mut result = expand(p, &base);
    let mut db = Library::default();
    let plan = Placement::prepare(&base, &db, &mut result.games, result.stages).unwrap();
    db.games = result.games;
    db.save(&base).unwrap();
    assert!(plan.commit().run().is_empty());
    assert!(file.exists() && db.games[0].exe.exists());
}
#[test]
fn plain_game_with_zipped_assets_keeps_its_regular_launcher() {
    let t = Temp::make();
    win_game(&t.0, "root");
    fs::write(t.0.join("root/data.zip"), b"assets").unwrap();
    let file = t.0.join("game.zip");
    pack(&t.0.join("root"), &file);
    let p = import::scan(&file, &t.0.join("imports"), &[], true).unwrap();
    assert!(p.bundles.is_empty());
    assert!(p.groups[0].choose(None).unwrap().exe.ends_with("Game.exe"));
}
#[test]
fn mixed_batch_supports_an_override_and_same_named_inner_archives() {
    let t = Temp::make();
    let (outer, root, base) = setup(&t, false);
    win_game(&t.0, "downloads/other");
    let folder = t.0.join("parts");
    fs::create_dir_all(folder.join("extra")).unwrap();
    fs::rename(folder.join("合集/二.7z"), folder.join("extra/一.7z")).unwrap();
    pack(&folder, &outer);
    let d = outer.parent().unwrap();
    let mut p = import::scan(d, &base, &[], false)
        .unwrap()
        .open_bundles(pick(true, &[0, 1]), &base)
        .unwrap();
    assert_eq!(p.groups.len(), 3);
    let mut chosen = vec![];
    for g in p.groups.drain(..) {
        let mut game = g.choose(Some(0)).unwrap();
        if g.packed() {
            g.set_destination(&mut game, &root).unwrap();
        }
        chosen.push(game);
    }
    let result = import::expand_ready(chosen, &base, p.passwords, p.prepared);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert_eq!(result.games.len(), 3);
    assert!(result.stages[0].path.starts_with(&root.path));
    assert!(result.stages[0].path.join("一").is_dir());
    assert!(result.stages[0].path.join("一 (2)").is_dir());
    assert!(result.games.iter().any(|g| g.title == "一 (2)"));
    assert!(result.games.iter().all(|g| g.exe.exists()));
    assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
}
#[test]
fn nested_too_deep_is_rejected_and_no_temporary_files_survive() {
    let t = Temp::make();
    let (outer, root, _) = setup(&t, false);
    pack(&t.0.join("parts"), &t.0.join("extra/three.zip"));
    pack(&t.0.join("extra"), &outer);
    let p = import::scan(&outer, &root.path, &[], true).unwrap();
    let e = p.open_bundles(pick(false, &[0]), &root.path).err().unwrap();
    assert!(e.contains("解开一层"));
    assert!(outer.is_file());
    assert_eq!(fs::read_dir(root.path).unwrap().count(), 1);
}
