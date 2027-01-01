use super::*;
use dedup::{analyze, run, Progress};
const M: usize = 1 << 20;
fn chunk(seed: u32) -> Vec<u8> {
    let mut v = seed;
    (0..M)
        .map(|_| {
            v = v.wrapping_mul(1664525).wrapping_add(1013904223);
            (v >> 24) as u8
        })
        .collect()
}
fn test_files(t: &Lab) -> (Library, PathBuf, PathBuf) {
    let a = t.game("A");
    let b = t.game("B");
    let src = a.exe.with_file_name("first.dll");
    let dst = b.exe.with_file_name("second.dll");
    (
        Library {
            games: vec![a, b],
            ..Default::default()
        },
        src,
        dst,
    )
}
fn cow() -> bool {
    std::env::var_os("STARISLE_REQUIRE_COW").is_some()
}
#[test]
fn shifted_blocks_only_and_rescan_no_double_count() {
    let t = Lab::new();
    let (db, src, dst) = test_files(&t);
    let first = [chunk(1), chunk(2), chunk(3), chunk(4)].concat();
    let second = [chunk(2), chunk(3), chunk(9)].concat();
    fs::write(&src, &first).unwrap();
    fs::write(&dst, &second).unwrap();
    assert_eq!(dedup::scan(&db).unwrap().bytes(), 0);
    let pr = Progress::default();
    let plan = analyze(&db, true, &pr).unwrap();
    assert_eq!(plan.pairs.len(), 1);
    assert_eq!(plan.bytes(), 2 * M as u64);
    assert_eq!(plan.blocks(), plan.bytes());
    assert_eq!(plan.pairs[0].offsets(), (M as u64, 0));
    let out = run(&plan, &pr);
    if cow() {
        assert_eq!(out.done, 1, "{out:?}");
        assert_eq!(out.verified, plan.bytes(), "{out:?}");
        assert!(out.change.is_some());
        assert_eq!(run(&plan, &pr).done, 0);
        let next = analyze(&db, true, &pr).unwrap();
        assert_eq!(next.bytes(), 0);
        assert_eq!(next.shared, plan.bytes());
    }
    assert_eq!(fs::read(&dst).unwrap(), second);
    fs::write(&dst, chunk(8)).unwrap();
    assert_eq!(fs::read(&src).unwrap(), first);
}
#[test]
fn complete_files_are_not_counted_as_extra_blocks() {
    let t = Lab::new();
    let (db, src, dst) = test_files(&t);
    let bytes = chunk(1);
    fs::write(&src, &bytes).unwrap();
    fs::write(&dst, &bytes).unwrap();
    let pr = Progress::default();
    let plan = analyze(&db, true, &pr).unwrap();
    assert_eq!(plan.blocks(), 0);
    assert_eq!(plan.bytes(), M as u64);
    let out = run(&plan, &pr);
    if cow() {
        assert_eq!(out.verified, M as u64, "{out:?}");
        let rescan = dedup::scan(&db).unwrap();
        assert_eq!(rescan.bytes(), 0);
        assert_eq!(rescan.shared, M as u64);
    }
}
#[test]
fn whole_installation_small_assets_and_save_exclusions() {
    let t = Lab::new();
    let (mut db, src, dst) = test_files(&t);
    let data = vec![29u8; 32768];
    let root = t.folder("game");
    let deep = t.folder("game/bin");
    let exe = deep.join("Game.exe");
    fs::rename(&db.games[0].exe, &exe).unwrap();
    db.games[0].install_dir = Some(root.clone());
    db.games[0].exe = exe;
    let custom = t.folder("game/special");
    db.games[0].save_dir = Some(custom.clone());
    for path in [
        custom.join("a.dat"),
        t.folder("game/www/save").join("a.dat"),
        root.join("save01.sav"),
        root.join("out.png"),
        dst.clone(),
        src.clone(),
    ] {
        fs::write(path, &data).unwrap();
    }
    symlink(&src, root.join("alias.bin")).unwrap();
    let plan = dedup::scan(&db).unwrap();
    assert_eq!(plan.bytes(), 32768);
    let (a, b) = plan.pairs[0].paths();
    assert!(a == dst || b == dst);
    assert!(a.ends_with("out.png") || b.ends_with("out.png"));
}
#[test]
fn reject_swapped_or_changed_files_and_cancel_scans() {
    let t = Lab::new();
    let (db, src, dst) = test_files(&t);
    let pr = Progress::default();
    fs::write(&src, chunk(2)).unwrap();
    fs::write(&dst, [chunk(2), chunk(4)].concat()).unwrap();
    let plan = analyze(&db, true, &pr).unwrap();
    assert_eq!(plan.pairs.len(), 1);
    fs::write(&dst, [chunk(3), chunk(4)].concat()).unwrap();
    assert_eq!(run(&plan, &pr).done, 0);
    fs::remove_file(&dst).unwrap();
    symlink(&src, &dst).unwrap();
    assert_eq!(run(&plan, &pr).done, 0);
    assert_eq!(fs::read(&src).unwrap(), chunk(2));
    pr.cancel();
    assert!(analyze(&db, true, &pr).is_err());
}

#[test]
fn overlapping_whole_and_block_groups_are_stable_after_execution() {
    let t = Lab::new();
    let (db, src, dst) = test_files(&t);
    let common = [chunk(43), chunk(7)].concat();
    let extra = dst.with_file_name("copy2.dll");
    fs::write(&src, [chunk(5), common.clone()].concat()).unwrap();
    fs::write(&dst, &common).unwrap();
    fs::write(&extra, &common).unwrap();
    let pr = Progress::default();
    let plan = analyze(&db, true, &pr).unwrap();
    assert_eq!(plan.bytes(), 4 * M as u64);
    assert_eq!(plan.blocks(), 2 * M as u64);
    plan.validate_library(&db).unwrap();
    let out = run(&plan, &pr);
    if cow() {
        assert_eq!(out.verified, plan.bytes(), "{out:?}");
        let repeated = analyze(&db, true, &pr).unwrap();
        assert_eq!(repeated.bytes(), 0);
        assert_eq!(repeated.shared, plan.bytes());
    }
}
#[test]
fn whole_unaligned_tail_and_changes_to_game_scope() {
    let t = Lab::new();
    let (mut db, src, dst) = test_files(&t);
    let bytes = chunk(13)[..113355].to_vec();
    fs::write(&src, &bytes).unwrap();
    fs::write(&dst, &bytes).unwrap();
    let plan = dedup::scan(&db).unwrap();
    assert_eq!(plan.bytes(), bytes.len() as u64);
    plan.validate_library(&db).unwrap();
    let pr = Progress::default();
    let out = run(&plan, &pr);
    if cow() {
        assert_eq!(out.verified, bytes.len() as u64, "{out:?}");
    }
    db.games[0].save_dir = Some(src.parent().unwrap().to_owned());
    assert!(plan.validate_library(&db).is_err());
    db.games.remove(0);
    assert!(plan.validate_library(&db).is_err());
}
#[test]
fn component_net_charges_one_vault_copy_and_accounts_for_unused_objects() {
    let t = Lab::new();
    let root = t.folder("vault");
    let objects = t.folder("vault/components/objects");
    fs::write(objects.join("primary"), vec![7u8; 1024]).unwrap();
    fs::write(objects.join("unreferenced"), vec![3u8; 128]).unwrap();
    let game = t.game("game");
    let db = Library {
        games: vec![game],
        ..Default::default()
    };
    let stats = ComponentSpace::read(&root, &db);
    assert_eq!(stats.net(2048), Some(896));
    assert_eq!(stats.net(0), Some(-1152));
    assert_eq!(stats.games, Some(2));
    assert!(ComponentSpace::default().net(1234).is_none());
}
