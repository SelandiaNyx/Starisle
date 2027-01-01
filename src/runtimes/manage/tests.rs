use super::*;
use crate::runtimes::{Kind, Stage};
use std::os::unix::fs::{symlink, PermissionsExt};

fn lab() -> Stage {
    let root = std::env::temp_dir().join(format!("starisle-versions-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    Stage(root)
}
fn runner(root: &Path, k: Kind, name: &str) -> PathBuf {
    let dir = k.folder(root).join(name);
    let entry = dir.join(k.family().entry());
    fs::create_dir_all(entry.parent().unwrap()).unwrap();
    fs::write(&entry, b"#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(entry, fs::Permissions::from_mode(0o755)).unwrap();
    k.family().setting(&dir)
}
fn game(r: Runner) -> Game {
    Game::create("/game/Game.exe".into(), "Test".into(), "Unity".into(), r)
}
fn path(p: &Path) -> String {
    p.display().to_string()
}
#[test]
fn batch_migrates_pins_defaults_history_and_clears_only_stale_success() {
    let root = lab();
    let base = &root.0;
    let a = runner(base, Kind::Ge, "old");
    let b = runner(base, Kind::Local, "imported");
    let c = runner(base, Kind::Dw, "new");
    let w = runner(base, Kind::Wine, "wine9");
    let x = runner(base, Kind::Staging, "wine11");
    let alias = base.join("alias");
    symlink(&b, &alias).unwrap();
    let mut db = Library::default();
    db.config.proton = path(&a);
    let mut p = game(Runner::Proton);
    p.proton = path(&alias);
    p.last_good = Some(Choice {
        runner: Runner::Proton,
        proton: path(&b),
        ..Default::default()
    });
    let mut old = game(Runner::Wine);
    old.wine = path(&w);
    p.previous.push(old);
    let mut good = game(Runner::Proton);
    good.proton = path(&c);
    good.last_good = Some(Choice {
        runner: Runner::Proton,
        proton: path(&c),
        ..Default::default()
    });
    db.games = vec![p, game(Runner::Proton), good];
    db.save(base).unwrap();
    let live = Sessions::new();
    let selected = HashSet::from([a.clone(), b.clone(), w.clone()]);
    let plan = Plan::preview(base, &db, &live, &selected).unwrap();
    assert_eq!(plan.groups[0].games.len(), 2);
    assert_eq!(plan.groups[1].history.len(), 1);
    assert_eq!(plan.groups[0].last_good.len(), 1);
    for wrong in [&a, &w] {
        let bad = HashMap::from([(Family::Proton, wrong.clone()), (Family::Wine, x.clone())]);
        assert!(plan.commit(base, &db, &live, &bad).is_err())
    }
    assert_eq!(Library::load(base).unwrap().config.proton, path(&a));
    let dest = HashMap::from([(Family::Proton, c.clone()), (Family::Wine, x.clone())]);
    plan.commit(base, &db, &live, &dest).unwrap();
    let updated = Library::load(base).unwrap();
    assert_eq!(updated.config.proton, path(&c));
    assert_eq!(updated.games[0].proton, path(&c));
    assert_eq!(updated.games[0].previous[0].wine, path(&x));
    assert!(updated.games[0].last_good.is_none());
    assert!(updated.games[1].proton.is_empty());
    assert!(updated.games[2].last_good.is_some());
    assert!(a.is_dir() && b.is_dir() && w.is_file());
}
#[test]
fn no_target_cancel_or_new_session_cannot_break_library() {
    let root = lab();
    let base = &root.0;
    let p = runner(base, Kind::Ge, "old");
    let mut db = Library::default();
    db.config.proton = path(&p);
    db.save(base).unwrap();
    let selected = HashSet::from([p.clone()]);
    let plan = Plan::preview(base, &db, &Sessions::new(), &selected).unwrap();
    assert!(plan.groups[0].needs_target);
    assert!(plan
        .commit(base, &db, &Sessions::new(), &HashMap::new())
        .is_err());
    let next = runner(base, Kind::Local, "other");
    let dest = HashMap::from([(Family::Proton, next)]);
    let plan = Plan::preview(base, &db, &Sessions::new(), &selected).unwrap();
    let live = HashMap::from([("running".into(), Choice::defaults(&db.config))]);
    assert!(plan.commit(base, &db, &live, &dest).is_err());
    db.games.push(game(Runner::Proton));
    assert!(plan.commit(base, &db, &Sessions::new(), &dest).is_err());
    assert_eq!(Library::load(base).unwrap().config.proton, path(&p));
    assert!(p.is_dir())
}
#[test]
fn rejects_external_versions_nested_user_data_and_replaced_directories() {
    let root = lab();
    let base = &root.0;
    let p = runner(base, Kind::Ge, "old");
    let foreign = runner(&base.join("external"), Kind::Ge, "old");
    let mut db = Library::default();
    db.config.proton = path(&foreign);
    let live = Sessions::new();
    assert!(Plan::preview(base, &db, &live, &HashSet::from([foreign])).is_err());
    let selected = HashSet::from([p.clone()]);
    let mut g = game(Runner::Native);
    g.save_dir = Some(p.join("saves"));
    db.games.push(g);
    assert!(Plan::preview(base, &db, &live, &selected).is_err());
    db.games.clear();
    let plan = Plan::preview(base, &db, &live, &selected).unwrap();
    fs::rename(&p, base.join("copy")).unwrap();
    runner(base, Kind::Ge, "old");
    assert!(plan.commit(base, &db, &live, &HashMap::new()).is_err());
    assert!(p.is_dir())
}
#[test]
fn failed_config_save_leaves_all_installations() {
    let root = lab();
    let base = &root.0;
    let a = runner(base, Kind::Ge, "old");
    let b = runner(base, Kind::Ge, "new");
    let mut db = Library::default();
    db.config.proton = path(&a);
    let plan = Plan::preview(base, &db, &Sessions::new(), &HashSet::from([a.clone()])).unwrap();
    fs::create_dir(base.join("library.json")).unwrap();
    let dest = HashMap::from([(Family::Proton, b.clone())]);
    assert!(plan.commit(base, &db, &Sessions::new(), &dest).is_err());
    assert_eq!(db.config.proton, path(&a));
    assert!(a.is_dir() && b.is_dir())
}
#[test]
fn measurements_do_not_count_link_targets_or_duplicate_inodes() {
    let root = lab();
    let base = &root.0;
    let p = runner(base, Kind::Ge, "test");
    let f = p.join("data");
    fs::write(&f, vec![13; 65536]).unwrap();
    fs::hard_link(&f, p.join("link")).unwrap();
    let other = base.join("secret");
    fs::write(&other, vec![42; 131072]).unwrap();
    symlink(&other, p.join("outside")).unwrap();
    let item = inventory::discover(base, &Library::default())
        .into_iter()
        .find(|i| i.path == p)
        .unwrap();
    let count = [p.clone(), p.join("proton"), p.join("outside"), f]
        .iter()
        .map(|p| p.symlink_metadata().unwrap().blocks() * 512)
        .sum::<u64>();
    assert_eq!(item.measure().unwrap().bytes, count);
}
#[test]
fn history_starts_at_observation_and_records_only_real_runner_selection() {
    let root = lab();
    let base = &root.0;
    let p = runner(base, Kind::Ge, "test");
    let w = runner(base, Kind::Wine, "wine11");
    let u = runner(base, Kind::Umu, "umu");
    let mut db = Library::default();
    let items = inventory::discover(base, &db);
    let start = 1000;
    assert!(observe(&mut db, &items, start));
    let t = start + 30 * 86400;
    assert!(!observe(&mut db, &items, t));
    assert!(db.runtime_history[&p].idle(30, t));
    assert!(!db.runtime_history[&p].idle(30, t - 1));
    let choice = Choice {
        runner: Runner::Proton,
        proton: path(&p),
        umu: path(&u),
        ..Default::default()
    };
    record(&mut db, &items, &choice, t);
    db.save(base).unwrap();
    let stored = Library::load(base).unwrap();
    assert!(!stored.runtime_history[&p].idle(30, t));
    assert_eq!(stored.runtime_history[&u].last_used, t);
    assert_eq!(stored.runtime_history[&w].last_used, 0);
}
