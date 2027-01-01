use super::*;
use crate::{
    saves,
    storage::{
        clean,
        managed::uninstall::{Options, Plan},
    },
};
use std::{collections::HashSet, os::unix::fs::symlink};

fn db(root: &Path, games: Vec<Game>) -> Library {
    let d = Library {
        games,
        version: 4,
        ..Default::default()
    };
    d.save(root).unwrap();
    d
}
fn files() -> Options {
    Options {
        files: true,
        ..Default::default()
    }
}
fn select(games: &[Game]) -> HashSet<String> {
    games.iter().map(|g| g.id.clone()).collect()
}
fn share(root: &Path, g: &Game) {
    let entries = std::slice::from_ref(g);
    let plan = sharing::scan(root, entries).remove(0).plan.unwrap();
    sharing::reclaim(root, entries, g, &plan).unwrap();
}
fn apply(root: &Path, d: &mut Library, p: Plan) {
    let job = p.prepare(root).unwrap();
    job.commit(root, d).unwrap();
    let report = job.run(root).unwrap();
    assert!(report.warnings.is_empty(), "{:?}", report.warnings);
}
#[test]
fn remove_shared_batch_keeps_common_runtime_and_remaining_game_launchable() {
    let Temp(ref root) = Temp::make();
    let a = mv(root, "imports/first", "1.6.2");
    let b = mv(root, "imports/second", "1.6.2");
    let c = mv(root, "imports/third", "1.6.2");
    for g in [&a, &b, &c] {
        share(root, g);
    }
    let mut d = db(root, vec![a.clone(), b.clone(), c.clone()]);
    let plan = Plan::scan(root, &d, select(&d.games[..2]), files()).unwrap();
    assert_eq!(plan.restoring, 0);
    assert!(plan.destructive());
    let job = plan.prepare(root).unwrap();
    assert!(sharing::managed(root, &a));
    assert_eq!(
        fs::metadata(a.exe.with_file_name("www").join("js/rpg_core.js"))
            .unwrap()
            .len(),
        0
    );
    job.commit(root, &mut d).unwrap();
    assert!(job.run(root).unwrap().warnings.is_empty());
    assert!(!a.exe.parent().unwrap().exists() && !b.exe.exists());
    assert!(!sharing::managed(root, &a) && !sharing::managed(root, &b));
    assert_eq!(Library::load(root).unwrap().games.len(), 1);
    assert!(sharing::managed(root, &c));
    assert!(clean::scan(root, &d).unwrap().files.is_empty());
    let vault = Vault(root.clone());
    let (mut child, _) = launch::start(&c, &d.config, root, &vault, &Local).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(fs::read_to_string(launch::log_path(root, &c))
        .unwrap()
        .contains("1.6.2"));
    sharing::restore(root, &c).unwrap();
}
#[test]
fn retained_shared_history_is_restored_automatically() {
    let Temp(ref root) = Temp::make();
    let old = mv(root, "imports/beta", "1.5.1");
    let mut new = mv(root, "imports/release", "1.6.2");
    share(root, &old);
    share(root, &new);
    new.previous.push(old.clone());
    let mut d = db(root, vec![new.clone()]);
    let plan = Plan::scan(root, &d, select(&d.games), files()).unwrap();
    assert!(plan.restoring > 0 && sharing::managed(root, &old));
    apply(root, &mut d, plan);
    assert!(!new.exe.exists() && old.exe.exists() && !sharing::managed(root, &old));
    assert_eq!(
        fs::read(root.join("imports/beta/www/js/rpg_scenes.js")).unwrap(),
        b"common"
    );
}
#[test]
fn removal_only_keeps_files_and_restores_shared_versions() {
    let Temp(ref root) = Temp::make();
    let game = mv(root, "imports/keep", "1.5.1");
    share(root, &game);
    let mut d = db(root, vec![game.clone()]);
    let plan = Plan::scan(root, &d, select(&d.games), Options::default()).unwrap();
    assert!(!plan.destructive() && plan.restoring > 0);
    apply(root, &mut d, plan);
    assert!(game.exe.is_file() && !sharing::managed(root, &game));
    assert!(d.games.is_empty());
}
#[test]
fn deleting_history_does_not_require_materializing_objects() {
    let Temp(ref root) = Temp::make();
    let old = mv(root, "imports/beta", "1.5.1");
    share(root, &old);
    let mut new = mv(root, "imports/release", "1.6.2");
    new.previous.push(old.clone());
    let mut d = db(root, vec![new.clone()]);
    let repo = catalog::root(root);
    fs::rename(&repo, root.join("offline-components")).unwrap();
    let plan = Plan::scan(
        root,
        &d,
        select(&d.games),
        Options {
            history: true,
            ..files()
        },
    )
    .unwrap();
    assert_eq!(plan.restoring, 0);
    apply(root, &mut d, plan);
    assert!(!old.exe.exists() && !new.exe.exists() && !sharing::managed(root, &old));
}
#[test]
fn default_file_removal_keeps_saves_prefix_and_snapshots() {
    let Temp(ref root) = Temp::make();
    let g = win_game(root, "imports/Game");
    let folder = g.exe.parent().unwrap();
    fs::create_dir_all(folder.join("www/save")).unwrap();
    fs::write(folder.join("www/save/slot.dat"), b"slot").unwrap();
    fs::write(folder.join("Save01.rvdata2"), b"loose").unwrap();
    let prefix = launch::prefix(root, &g);
    fs::create_dir_all(&prefix).unwrap();
    let mut d = db(root, vec![g.clone()]);
    let r = saves::backup(root, &g, &d.saves, saves::Reason::Manual)
        .unwrap()
        .unwrap();
    let plan = Plan::scan(root, &d, select(&d.games), files()).unwrap();
    apply(root, &mut d, plan);
    assert!(!g.exe.exists() && prefix.is_dir() && r.path.is_dir());
    assert_eq!(fs::read(folder.join("www/save/slot.dat")).unwrap(), b"slot");
    assert_eq!(fs::read(folder.join("Save01.rvdata2")).unwrap(), b"loose");
}
#[test]
fn private_prefix_history_and_backup_choices_do_not_follow_links() {
    let Temp(ref root) = Temp::make();
    let g = win_game(root, "imports/Game");
    let folder = g.exe.parent().unwrap();
    let survivor = win_game(root, "imports/other");
    let px = launch::prefix(root, &g);
    fs::create_dir_all(px.join("dosdevices")).unwrap();
    symlink(survivor.exe.parent().unwrap(), px.join("dosdevices/z:")).unwrap();
    fs::write(folder.join("Save01.sav"), b"data").unwrap();
    let mut d = db(root, vec![g.clone(), survivor.clone()]);
    let r = saves::backup(root, &g, &d.saves, saves::Reason::Manual)
        .unwrap()
        .unwrap();
    let options = Options {
        prefixes: true,
        saves: true,
        backups: true,
        ..files()
    };
    let plan = Plan::scan(root, &d, select(&d.games[..1]), options).unwrap();
    apply(root, &mut d, plan);
    assert!(survivor.exe.is_file());
    assert!(!px.exists() && !folder.exists() && !r.path.exists());
    assert!(saves::inspect(root, &g, &d.saves).history.is_empty());
}
#[test]
fn shared_prefix_and_external_save_directories_survive() {
    let Temp(ref root) = Temp::make();
    let mut g = win_game(root, "imports/one");
    let mut b = win_game(root, "imports/two");
    b.prefix = launch::prefix(root, &g);
    fs::create_dir_all(&b.prefix).unwrap();
    let saves = root.parent().unwrap().join(format!("external-{}", g.id));
    let _external = Temp(saves.clone());
    fs::create_dir(&saves).unwrap();
    fs::write(saves.join("test.sav"), b"data").unwrap();
    g.save_dir = Some(saves.clone());
    b.save_dir = g.save_dir.clone();
    let mut d = db(root, vec![g, b.clone()]);
    let opts = Options {
        prefixes: true,
        saves: true,
        ..files()
    };
    let plan = Plan::scan(root, &d, select(&d.games[..1]), opts).unwrap();
    apply(root, &mut d, plan);
    assert!(b.exe.is_file() && b.prefix.is_dir() && saves.join("test.sav").exists());
}
#[test]
fn stale_preview_overlap_and_uncommitted_cleanup_are_rejected() {
    let Temp(ref root) = Temp::make();
    let g = win_game(root, "imports/Game");
    let mut d = db(root, vec![g.clone()]);
    let ids = select(&d.games);
    let p = Plan::scan(root, &d, ids.clone(), files()).unwrap();
    let job = p.prepare(root).unwrap();
    assert!(job.run(root).is_err());
    let p = Plan::scan(root, &d, ids.clone(), files()).unwrap();
    fs::write(g.exe.with_file_name("new.bin"), b"new").unwrap();
    assert!(p.prepare(root).is_err());
    let p = Plan::scan(root, &d, ids.clone(), files()).unwrap();
    let job = p.prepare(root).unwrap();
    d.games.push(win_game(root, "imports/Game/sub"));
    assert!(job.commit(root, &mut d).is_err());
    assert!(Plan::scan(root, &d, ids, files()).is_err());
    assert!(g.exe.exists() && d.games[1].exe.exists());
}

#[test]
fn explicit_external_saves_do_not_authorize_deleting_mixed_folders() {
    let Temp(ref root) = Temp::make();
    let Temp(ref custom) = Temp::make();
    let mut game = win_game(root, "imports/saga");
    game.save_dir = Some(custom.clone());
    fs::write(custom.join("file1.rpgsave"), b"data").unwrap();
    fs::write(custom.join("notes.txt"), b"other").unwrap();
    let mut d = db(root, vec![game]);
    let plan = Plan::scan(
        root,
        &d,
        select(&d.games),
        Options {
            saves: true,
            ..files()
        },
    )
    .unwrap();
    apply(root, &mut d, plan);
    assert_eq!(fs::read(custom.join("notes.txt")).unwrap(), b"other");
    assert!(!custom.join("file1.rpgsave").exists());
}
#[test]
fn offline_backup_and_changed_disk_block_destruction() {
    let Temp(ref root) = Temp::make();
    let Temp(ref disk) = Temp::make();
    let g = win_game(root, "imports/G");
    fs::write(g.exe.with_file_name("save1.sav"), b"game").unwrap();
    let mut d = db(root, vec![g.clone()]);
    d.saves.location = Some(saves::Location::select(disk, root, &d.games).unwrap());
    d.save(root).unwrap();
    let r = saves::backup(root, &g, &d.saves, saves::Reason::Manual)
        .unwrap()
        .unwrap();
    let opts = Options {
        backups: true,
        ..files()
    };
    let plan = Plan::scan(root, &d, select(&d.games), opts).unwrap();
    fs::rename(disk.join("Starisle-Saves"), disk.join("offline")).unwrap();
    assert!(plan.prepare(root).is_err());
    assert!(Plan::scan(root, &d, select(&d.games), opts).is_err());
    assert!(g.exe.exists());
    fs::rename(disk.join("offline"), disk.join("Starisle-Saves")).unwrap();
    let plan = Plan::scan(root, &d, select(&d.games), opts).unwrap();
    apply(root, &mut d, plan);
    assert!(!r.path.exists());
    assert_eq!(
        fs::read(g.exe.with_file_name("save1.sav")).unwrap(),
        b"game"
    );
}
#[test]
fn replacement_after_commit_keeps_foreign_directory_and_journal() {
    let Temp(ref root) = Temp::make();
    let game = mv(root, "imports/G", "1.6.2");
    share(root, &game);
    let mut d = db(root, vec![game.clone()]);
    let plan = Plan::scan(root, &d, select(&d.games), files()).unwrap();
    let job = plan.prepare(root).unwrap();
    job.commit(root, &mut d).unwrap();
    fs::rename(root.join("imports/G"), root.join("elsewhere")).unwrap();
    let other = win_game(root, "imports/G");
    let out = job.run(root).unwrap();
    assert_eq!(out.warnings.len(), 1);
    assert!(other.exe.exists() && sharing::managed(root, &game));
}
#[test]
fn blocked_roots_linked_installs_and_source_archives_are_never_erased() {
    let Temp(ref root) = Temp::make();
    let Temp(ref disk) = Temp::make();
    let mut game = win_game(disk, "games");
    let src = disk.join("games/archive.zip");
    fs::write(&src, b"pack").unwrap();
    game.origin = Some((src.clone(), "Game.exe".into()));
    let mut d = db(root, vec![game.clone()]);
    let ids = select(&d.games);
    assert!(Plan::scan(root, &d, ids.clone(), files()).is_err());
    d.games[0].origin = None;
    d.config.archive_dir = disk.join("games");
    assert!(Plan::scan(root, &d, ids.clone(), files()).is_err());
    d.config.archive_dir.clear();
    symlink(disk.join("games"), disk.join("alias")).unwrap();
    d.games[0].exe = disk.join("alias/Game.exe");
    assert!(Plan::scan(root, &d, ids, files()).is_err());
    assert!(src.is_file() && game.exe.exists());
}
