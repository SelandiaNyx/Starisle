use super::*;
use crate::saves::{self, Reason};
use std::os::unix::fs::symlink;
struct Lab(PathBuf);
impl Lab {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("starisle-test-{}", Uuid::new_v4()));
        fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn folder(&self, name: &str) -> PathBuf {
        let d = self.0.join(name);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn game(&self, name: &str) -> Game {
        let dir = self.folder(name);
        let exe = dir.join("Game.exe");
        fs::write(&exe, b"MZ").unwrap();
        Game::create(exe, name.to_string(), "RPG Maker MV".into(), Runner::Proton)
    }
}
impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn watched_roots_are_first_level_and_bound_to_a_volume() {
    let t = Lab::new();
    let base = t.folder("base");
    let mut db = Library::default();
    let path = t.folder("lib");
    let mut r = Root::add(&path, &base, &db).unwrap();
    db.config.roots.push(r.clone());
    assert!(Root::add(&path, &base, &db).is_err());
    let old = t.game("lib/known");
    db.games.push(old);
    let new = t.game("lib/new");
    fs::write(new.exe.with_file_name("second.exe"), b"MZ").unwrap();
    t.game("lib/nested/deeper");
    fs::write(path.join("file.zip"), b"").unwrap();
    let items = r.inspect(&db).unwrap().new;
    assert_eq!(items, vec![path.join("file.zip"), path.join("new")]);
    r.watch = false;
    assert!(r.inspect(&db).unwrap().new.is_empty());
    fs::rename(&path, t.0.join("offline")).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(r.check().is_err());
    let replacement = t.game("lib/known");
    assert!(db.config.check_game_disk(&replacement.exe).is_err());
    assert!(measure(&base, &db).games[&db.games[0].id].is_err());
    assert!(!path.join(MARK).exists());
}
#[test]
fn cross_disk_game_move_preserves_metadata_and_retargets_saved_progress() {
    let t = Lab::new();
    let base = t.folder("data");
    let disk = Lab(Path::new("/dev/shm").join(Uuid::new_v4().to_string()));
    let dest = disk.folder("games");
    let mut g = t.game("old/Game");
    let old = g.exe.parent().unwrap().to_owned();
    g.tags.push("角色扮演".into());
    g.collections.push("合集".into());
    g.workdir = old.clone();
    g.save_dir = Some(t.folder("old/Game/www/save"));
    let mut db = Library::default();
    let p = old.join("www/save/file1.rpgsave");
    fs::write(&p, b"history").unwrap();
    let r = saves::backup(&base, &g, &db.saves, Reason::Manual)
        .unwrap()
        .unwrap();
    fs::write(&p, b"current").unwrap();
    let root = Root::add(&dest, &base, &db).unwrap();
    db.config.roots.push(root.clone());
    db.games.push(g.clone());
    let m = moves::prepare(&base, &db, &g.id, &root).unwrap();
    assert_eq!(g.id, m.game.id);
    assert_eq!(m.game.tags, g.tags);
    assert_eq!(m.game.collections, g.collections);
    assert_eq!(m.game.workdir, dest.join("Game"));
    assert!(m.game.exe.is_file());
    assert!(moves::prepare(&base, &db, &g.id, &root).is_err());
    saves::restore(&base, &m.game, &db.saves, &r.key).unwrap();
    assert_eq!(
        fs::read(dest.join("Game/www/save/file1.rpgsave")).unwrap(),
        b"history"
    );
    assert_eq!(fs::read(p).unwrap(), b"current");
    assert!(m.trash().is_err());
    assert!(old.is_dir());
}
#[test]
fn moves_reject_external_links_and_collisions() {
    let t = Lab::new();
    let src = t.folder("a");
    let dest = t.0.join("b");
    symlink("/tmp", src.join("outside")).unwrap();
    assert!(moves::copy(&src, &dest, true).is_err());
    assert!(!dest.exists());
    fs::create_dir(&dest).unwrap();
    assert!(moves::copy(&src, &dest, false).is_err());
}
#[test]
fn data_migration_relocates_settings_and_preserves_original_backup_manifest() {
    let t = Lab::new();
    let src = t.folder("src");
    let dst = t.0.join("dst");
    let mut db = Library::default();
    let g = t.game("src/imports/Game");
    let f = t.folder("src/imports/Game/www/save").join("file1.rpgsave");
    fs::write(&f, b"first").unwrap();
    let old = saves::backup(&src, &g, &db.saves, Reason::Manual)
        .unwrap()
        .unwrap();
    fs::write(&f, b"latest").unwrap();
    db.games.push(g);
    db.config.proton = src.join("runners/foo").display().to_string();
    db.runtime_history.insert(
        src.join("runners/foo"),
        crate::runtimes::manage::History {
            first_seen: 1,
            last_used: 71,
        },
    );
    db.save(&src).unwrap();
    std::os::unix::fs::symlink(&f, src.join("link")).unwrap();
    let locked = data::lock(&src).unwrap();
    assert!(data::migrate(&src, &dst).is_err());
    drop(locked);
    data::migrate(&src, &dst).unwrap();
    assert_eq!(data::current(&src).unwrap(), dst);
    assert_eq!(fs::read_link(src.join("link")).unwrap(), f);
    assert_eq!(
        fs::read_link(dst.join("link")).unwrap(),
        dst.join("imports/Game/www/save/file1.rpgsave")
    );
    let mut loaded = Library::load(&dst).unwrap();
    assert_eq!(
        PathBuf::from(&loaded.config.proton),
        dst.join("runners/foo")
    );
    assert_eq!(
        loaded.runtime_history[&dst.join("runners/foo")].last_used,
        71
    );
    let new = &loaded.games[0];
    assert!(new.exe.starts_with(&dst));
    saves::restore(&dst, new, &loaded.saves, &old.key).unwrap();
    assert_eq!(
        fs::read(dst.join("imports/Game/www/save/file1.rpgsave")).unwrap(),
        b"first"
    );
    assert_eq!(fs::read(f).unwrap(), b"latest");
    let dest = t.folder("games");
    let root = Root::add(&dest, &dst, &loaded).unwrap();
    loaded.config.roots.push(root.clone());
    let m = moves::prepare(&dst, &loaded, &new.id, &root).unwrap();
    let relocated = dest.join("Game/www/save/file1.rpgsave");
    fs::write(&relocated, b"again").unwrap();
    saves::restore(&dst, &m.game, &loaded.saves, &old.key).unwrap();
    assert_eq!(fs::read(relocated).unwrap(), b"first");
    fs::rename(&dst, t.0.join("offline")).unwrap();
    assert!(data::current(&src).is_err());
    assert!(loaded.save(&dst).is_err());
    assert!(!dst.exists());
}
#[test]
fn generic_duplicates_are_checked_and_writes_remain_independent() {
    let t = Lab::new();
    let a = t.game("A");
    let b = t.game("B");
    let src = a.exe.with_file_name("video.bin");
    let dst = b.exe.with_file_name("movie.dat");
    let original = vec![23u8; 262144];
    fs::write(&src, &original).unwrap();
    fs::write(&dst, &original).unwrap();
    let db = Library {
        games: vec![a, b],
        ..Library::default()
    };
    let plan = dedup::scan(&db).unwrap();
    assert_eq!(plan.pairs.len(), 1);
    assert_eq!(plan.bytes(), original.len() as u64);
    let summary = dedup::execute(&plan);
    if std::env::var_os("STARISLE_REQUIRE_COW").is_some() {
        assert!(summary.contains("已处理 1 个"), "{summary}")
    }
    assert_ne!(src.metadata().unwrap().ino(), dst.metadata().unwrap().ino());
    fs::write(&dst, vec![11u8; original.len()]).unwrap();
    assert_eq!(fs::read(&src).unwrap(), original);
    assert!(dedup::execute(&plan).contains("已处理 0 个"));
}
#[test]
fn gc_protects_historical_and_shared_objects_and_rechecks_graph() {
    let t = Lab::new();
    let base = t.folder("data");
    let objects = t.folder("data/components/objects");
    let manifests = t.folder("data/components/manifests");
    let mut db = Library::default();
    let mut game = t.game("new");
    let mut old = t.game("old");
    let blob = catalog::Blob {
        hash: catalog::fingerprint(b"used"),
        size: 4,
    };
    fs::write(objects.join(&blob.hash), b"used").unwrap();
    let manifest = catalog::Manifest {
        name: "Test".into(),
        version: "1".into(),
        platform: "Linux".into(),
        arch: "x64".into(),
        files: BTreeMap::from([("x".into(), blob.clone())]),
    };
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let id = catalog::fingerprint(&bytes);
    fs::write(manifests.join(format!("{id}.json")), bytes).unwrap();
    let empty = clean::scan(&base, &db).unwrap();
    old.integration.detected.push(manifest.pin(id));
    game.previous.push(old);
    db.games.push(game);
    assert!(clean::execute(&base, &db, &empty).is_err());
    let extra = objects.join(catalog::fingerprint(b"unused"));
    fs::write(&extra, b"unused").unwrap();
    let plan = clean::scan(&base, &db).unwrap();
    assert_eq!(plan.files.len(), 1);
    clean::execute(&base, &db, &plan).unwrap();
    assert!(objects.join(&blob.hash).is_file() && !extra.exists());
    let shares = t.folder("data/shares");
    fs::write(shares.join("broken.json"), b"oops").unwrap();
    assert!(clean::scan(&base, &db).is_err())
}
#[test]
fn package_diagnostics_omit_secrets_and_refuse_overwrite() {
    let t = Lab::new();
    let g = t.game("secret-title");
    let base = t.folder("base");
    let log = crate::launch::log_path(&base, &g);
    fs::create_dir_all(log.parent().unwrap()).unwrap();
    fs::write(log, "/home/someuser/path password=secret permission denied").unwrap();
    let r = crate::diagnostics::inspect(&base, &g, &Config::default());
    assert!(r.summary().contains("权限不足"));
    let p = t.0.join("report.tar.gz");
    r.export(&p).unwrap();
    assert!(r.export(&p).is_err());
    let headers = std::process::Command::new("bsdtar")
        .arg("-tvf")
        .arg(&p)
        .output()
        .unwrap();
    assert!(headers.status.success());
    let entries = String::from_utf8(headers.stdout).unwrap();
    assert_eq!(entries.lines().count(), 2);
    assert!(entries.lines().all(|line| line
        .split_whitespace()
        .skip(2)
        .take(2)
        .eq(["root", "root"])));
    let out = std::process::Command::new("bsdtar")
        .arg("-xOf")
        .arg(p)
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("权限不足")
            && !text.contains("secret")
            && !text.contains("someuser")
            && !text.contains("/home/")
    );
}
#[test]
fn migrates_v1_through_v4_without_overwriting_prior_library() {
    let t = Lab::new();
    for version in 1..=4 {
        let base = t.folder(&version.to_string());
        let g = t.game("A");
        let src = serde_json::to_vec(
            &serde_json::json!({"version":version,"games":[{"id":g.id,"title":"old","exe":g.exe}]}),
        )
        .unwrap();
        fs::write(base.join("library.json"), &src).unwrap();
        let db = Library::load(&base).unwrap();
        assert_eq!(db.saves.auto_keep, 0);
        db.save(&base).unwrap();
        let loaded = Library::load(&base).unwrap();
        assert_eq!(loaded.games[0].title, "old");
        assert_eq!(fs::read(base.join("library.before-1.0.json")).unwrap(), src)
    }
}
