use super::*;
use crate::archive::{Answer, Passwords, Secret};
use std::{io::Write, process::Stdio, sync::Mutex};

fn pack(src: &Path, path: &Path, options: &[&str], key: &str) {
    pack_files(src, path, options, key, &["Game.exe", "data"]);
}
fn pack_files(src: &Path, path: &Path, options: &[&str], key: &str, files: &[&str]) {
    let tool = launch::find("7zz")
        .or_else(|| launch::find("7z"))
        .expect("7zip required for encrypted fixture tests");
    let mut child = Command::new(tool)
        .current_dir(src)
        .args(["a", "-p", "-sccUTF-8"])
        .args(options)
        .arg(path)
        .args(files)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    {
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{key}\n{key}").unwrap();
    }
    assert!(child.wait().unwrap().success())
}

fn fixture(t: &Temp) -> (PathBuf, PathBuf, PathBuf) {
    let src = t.0.join("original");
    let packs = t.0.join("games");
    fs::create_dir_all(src.join("data/empty")).unwrap();
    fs::create_dir_all(&packs).unwrap();
    fs::write(src.join("Game.exe"), b"MZ fixture").unwrap();
    fs::write(src.join("data/中文素材.dat"), b"content").unwrap();
    fs::write(src.join("data/blank"), b"").unwrap();
    (src, packs, t.0.join("expand"))
}

fn script(actions: Vec<(&'static str, bool, Answer)>) -> Passwords {
    let queue = Mutex::new(actions.into_iter());
    let mut keys = Passwords::default();
    keys.listen(move |path, retry| {
        let Some((name, again, value)) = queue.lock().unwrap().next() else {
            panic!("Unexpected prompt for {path:?}")
        };
        assert_eq!(path.file_name().unwrap(), name);
        assert_eq!(retry, again);
        value
    });
    keys
}
fn key(s: &str) -> Answer {
    Answer::Use(Secret::new(s).unwrap())
}

#[test]
fn zip_wrong_then_correct_and_no_saved_password() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let file = packs.join("甲.zip");
    let password = " P@ssword X%$! ";
    pack(&src, &file, &["-mem=AES256"], password);
    let keys = script(vec![
        ("甲.zip", false, key("mistaken")),
        ("甲.zip", true, key(password)),
    ]);
    let pending = import::scan_with(&file, &base, &[], true, keys, None).unwrap();
    let game = pending.groups[0].choose(None).unwrap();
    assert_eq!(fs::read(&game.exe).unwrap(), b"MZ fixture");
    assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
    assert!(!serde_json::to_string(&game).unwrap().contains(password));
    drop(pending);
    assert_eq!(fs::read_dir(base).unwrap().count(), 0);
    assert!(file.is_file());
}

#[test]
fn batch_keeps_primary_and_remembers_per_archive_header_exceptions() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    for (file, pw, opt) in [
        ("A.7z", "main", "-mhe=on"),
        ("B.7z", " 临时 密码 ", "-mhe=on"),
        ("C.zip", "main", "-mem=ZipCrypto"),
        ("D.zip", "override", "-mem=AES256"),
        ("E.7z", "main", "-mhe=off"),
    ] {
        pack(&src, &packs.join(file), &[opt], pw)
    }
    let keys = script(vec![
        ("A.7z", false, key("mistake")),
        ("A.7z", true, key("main")),
        ("B.7z", true, key(" 临时 密码 ")),
    ]);
    let mut scan = import::scan_with(&packs, &base, &[], false, keys, None).unwrap();
    assert_eq!(scan.groups.len(), 5, "{:?}", scan.errors);
    assert!(!base.exists());
    let selected = scan
        .groups
        .iter()
        .map(|g| g.choose(None).unwrap())
        .collect();
    scan.passwords.listen(|file, again| {
        assert_eq!(file.file_name().unwrap(), "D.zip");
        assert!(again);
        key("override")
    });
    let result = import::expand_with(selected, &base, scan.passwords);
    assert_eq!(result.games.len(), 5, "{:?}", result.errors);
    for g in &result.games {
        assert_eq!(fs::read(&g.exe).unwrap(), b"MZ fixture");
        assert!(g.exe.parent().unwrap().join("data/empty").is_dir());
        assert_eq!(
            fs::read(g.exe.parent().unwrap().join("data/中文素材.dat")).unwrap(),
            b"content"
        );
    }
    assert_eq!(fs::read_dir(&base).unwrap().count(), 5);
    drop(result);
    assert_eq!(fs::read_dir(base).unwrap().count(), 0);
}

#[test]
fn skipping_and_cancelling_preserve_archives_and_clean_attempts() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    for (file, k) in [("A.zip", "common"), ("B.7z", "other"), ("C.zip", "common")] {
        pack(&src, &packs.join(file), &[], k)
    }
    for cancel in [false, true] {
        let preview = import::inspect(&packs, &base, &[]).unwrap();
        assert_eq!(preview.groups.len(), 3);
        let selected = preview
            .groups
            .iter()
            .map(|g| g.choose(None).unwrap())
            .collect();
        let keys = script(vec![
            ("A.zip", false, key("common")),
            (
                "B.7z",
                true,
                if cancel { Answer::Cancel } else { Answer::Skip },
            ),
        ]);
        let out = import::expand_with(selected, &base, keys);
        assert_eq!(out.errors.len(), 1);
        assert_eq!(
            out.games.len(),
            if cancel { 0 } else { 2 },
            "{:?}",
            out.errors
        );
        if !cancel {
            assert!(out.errors[0].contains("已跳过"));
        }
        drop(out);
        assert_eq!(fs::read_dir(&base).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&packs).unwrap().count(), 3);
    }
}

#[test]
fn invalid_or_unselected_archives_never_need_an_extraction_password() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    pack(&src, &packs.join("A.zip"), &[], "notused");
    fs::write(packs.join("Broken.zip"), b"invalid").unwrap();
    let scan = import::scan_with(&packs, &base, &[], false, script(vec![]), None).unwrap();
    assert_eq!(scan.groups.len(), 1);
    assert_eq!(scan.errors.len(), 1);
    assert!(import::expand_with(vec![], &base, scan.passwords)
        .games
        .is_empty());
    assert!(!base.exists());
}

// Set STARISLE_RAR_FIXTURES to the extracted .rar samples from libarchive's
// test_read_format_rar_encryption.c, without the test_read_format_rar prefix.
#[test]
#[ignore = "requires upstream RAR test fixtures"]
fn rar4_and_rar5_headers_and_solid_data() {
    let base = PathBuf::from(std::env::var_os("STARISLE_RAR_FIXTURES").unwrap());
    let t = Temp::make();
    let mut failures = vec![];
    for name in [
        "4_solid_encrypted.rar",
        "5_solid_encrypted.rar",
        "4_encrypted_filenames.rar",
        "5_encrypted_filenames.rar",
    ] {
        let file = base.join(name);
        let mut keys = script(vec![
            (name, false, key("incorrect")),
            (name, true, key("password")),
        ]);
        match keys.entries(&file).and_then(|entries| {
            assert_eq!(entries.len(), 4);
            keys.extract(&file, &t.0, false)
        }) {
            Ok(stage) => {
                for item in ["a.txt", "b.txt", "c.txt", "d.txt"] {
                    assert_eq!(
                        fs::read_to_string(stage.path.join(item)).unwrap(),
                        format!("This is from {item}")
                    )
                }
            }
            Err(e) => failures.push((name, e)),
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn managed_batch_only_removes_successfully_imported_archives() {
    use crate::storage::managed;
    let t = Temp::make();
    let (src, packs, dest) = fixture(&t);
    let base = t.0.join("launcher");
    fs::create_dir(&dest).unwrap();
    let mut db = Library::default();
    db.config.game_dir = managed::select(&dest, &base, &db).unwrap();
    for (name, password) in [("A.zip", "one"), ("B.zip", "two"), ("C.zip", "one")] {
        pack(&src, &packs.join(name), &["-mem=AES256"], password);
    }
    let passwords = script(vec![
        ("A.zip", false, key("one")),
        ("B.zip", true, Answer::Skip),
    ]);
    let pending = import::scan_with(
        &packs,
        &dest,
        &[],
        false,
        passwords,
        db.config.game_dir.as_ref(),
    )
    .unwrap();
    let selected = pending
        .groups
        .iter()
        .map(|g| g.choose(None).unwrap())
        .collect();
    let mut result = import::expand_with(selected, &dest, pending.passwords);
    assert_eq!(result.errors.len(), 1);
    let placement =
        managed::Placement::prepare(&base, &db, &mut result.games, result.stages).unwrap();
    assert_eq!(fs::read_dir(&packs).unwrap().count(), 3);
    db.games = result.games;
    db.save(&base).unwrap();
    assert!(placement.commit().run().is_empty());
    assert_eq!(fs::read_dir(&packs).unwrap().count(), 1);
    assert!(packs.join("B.zip").is_file());
    for name in ["A", "C"] {
        assert_eq!(
            fs::read(dest.join(name).join("data/中文素材.dat")).unwrap(),
            b"content"
        );
    }
}

#[test]
fn encrypted_collection_prompts_once_and_extracts_once() {
    let t = Temp::make();
    let dir = t.0.join("library");
    let source = t.0.join("input");
    fs::create_dir_all(&dir).unwrap();
    win_game(&source, "合集/一");
    win_game(&source, "合集/二");
    let key_text = "test collection password";
    pack_files(
        &source,
        &dir.join("集合.7z"),
        &["-mhe=on"],
        key_text,
        &["合集"],
    );
    let keys = script(vec![("集合.7z", false, key(key_text))]);
    let base = t.0.join("games");
    let mut p = import::scan_with(&dir, &base, &[], false, keys, None).unwrap();
    p.split(&[0].into()).unwrap();
    let games = p.groups.iter().map(|g| g.choose(None).unwrap()).collect();
    let out = import::expand_with(games, &base, p.passwords);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.stages.len(), 1);
    assert_eq!(out.games.len(), 2);
    assert!(out.games.iter().all(|g| g.exe.is_file()));
    assert!(!serde_json::to_string(&out.games)
        .unwrap()
        .contains(key_text));
}

// A visible header with BCJ2 and four encrypted streams is rejected as
// "Damaged 7-Zip archive" by libarchive 3.8.12, before it sees any entry.
fn bcj2_archive(src: &Path, file: &Path) {
    pack(
        src,
        file,
        &[
            "-mhe=off",
            "-m0=BCJ2",
            "-m1=LZMA2:d=1m",
            "-m2=LZMA:d=1m:lc=0:lp=2",
            "-m3=LZMA:d=1m:lc=0:lp=2",
            "-mb0:1",
            "-mb0s1:2",
            "-mb0s2:3",
        ],
        "fixture-key",
    );
}

#[test]
fn bcj2_aes_direct_import_retries_and_checks_extracted_bytes() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let exe = [b"MZ".as_slice(), &[0xe8, 0, 0, 0x12, 0].repeat(8192)].concat();
    fs::write(src.join("Game.exe"), &exe).unwrap();
    let file = packs.join("Game.7z");
    bcj2_archive(&src, &file);
    let keys = script(vec![
        ("Game.7z", false, key("wrong")),
        ("Game.7z", true, key("fixture-key")),
    ]);
    let pending = import::scan_with(&file, &base, &[], true, keys, None).unwrap();
    let game = pending.groups[0].choose(None).unwrap();
    assert_eq!(fs::read(&game.exe).unwrap(), exe);
    assert_eq!(
        fs::read(game.exe.parent().unwrap().join("data/中文素材.dat")).unwrap(),
        b"content"
    );
    assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
    drop(pending);
    assert_eq!(fs::read_dir(base).unwrap().count(), 0);
    assert!(file.is_file());
}

#[test]
fn bcj2_aes_batch_preview_needs_no_key_and_expansion_reuses_one() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    for name in ["A.7z", "B.7z"] {
        bcj2_archive(&src, &packs.join(name));
    }
    let scan = import::scan_with(&packs, &base, &[], false, script(vec![]), None).unwrap();
    assert_eq!(scan.groups.len(), 2, "{:?}", scan.errors);
    assert!(!base.exists());
    let selected = scan
        .groups
        .iter()
        .map(|g| g.choose(None).unwrap())
        .collect();
    let out = import::expand_with(
        selected,
        &base,
        script(vec![("A.7z", false, key("fixture-key"))]),
    );
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.games.len(), 2);
    assert!(out
        .games
        .iter()
        .all(|g| fs::read(&g.exe).unwrap() == b"MZ fixture"));
}

#[test]
fn bcj2_aes_truncated_archive_is_rejected_without_cleanup_of_source() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let file = packs.join("Truncated.7z");
    bcj2_archive(&src, &file);
    let mut bytes = fs::read(&file).unwrap();
    bytes.truncate(bytes.len() / 2);
    fs::write(&file, &bytes).unwrap();
    assert!(import::scan_with(&file, &base, &[], true, script(vec![]), None).is_err());
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert!(!base.exists() || fs::read_dir(base).unwrap().count() == 0);
}

#[test]
fn bcj2_aes_asset_names_round_trip_as_distinct_unix_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let names = [b"sprite-\xfe.dat", b"sprite-\xff.dat"].map(|v| std::ffi::OsStr::from_bytes(v));
    for name in names {
        fs::write(src.join("data").join(name), name.as_bytes()).unwrap();
    }
    let file = packs.join("Assets.7z");
    bcj2_archive(&src, &file);
    let pending = import::scan_with(
        &file,
        &base,
        &[],
        true,
        script(vec![("Assets.7z", false, key("fixture-key"))]),
        None,
    )
    .unwrap();
    let game = pending.groups[0].choose(None).unwrap();
    assert!(serde_json::to_string(&game).is_ok());
    for name in names {
        let path = game.exe.parent().unwrap().join("data").join(name);
        assert_eq!(fs::read(path).unwrap(), name.as_bytes());
    }
    drop(pending);
    assert!(file.is_file());
}

#[test]
fn nested_encryption_reuses_outer_key_and_remembers_inner_exception() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let inner = t.0.join("parts");
    fs::create_dir_all(&inner).unwrap();
    pack(&src, &inner.join("A.7z"), &["-mhe=off"], "outer");
    pack(&src, &inner.join("B.7z"), &["-mhe=on"], "separate");
    let file = packs.join("Both.7z");
    pack_files(&inner, &file, &["-mhe=off"], "outer", &["A.7z", "B.7z"]);
    let mut preview = import::scan_with(&file, &base, &[], true, script(vec![]), None).unwrap();
    assert_eq!(preview.bundles.len(), 1);
    assert!(!base.exists());
    preview.passwords = script(vec![
        ("Both.7z", false, key("incorrect")),
        ("Both.7z", true, key("outer")),
        ("B.7z", true, key("separate")),
    ]);
    let p = preview
        .open_bundles(
            vec![import::inner::Selection {
                split: true,
                indices: vec![0, 1],
            }],
            &base,
        )
        .unwrap();
    let games = p.groups.iter().map(|g| g.choose(None).unwrap()).collect();
    let out = import::expand_ready(games, &base, p.passwords, p.prepared);
    assert!(out.errors.is_empty(), "{:?}", out.errors);
    assert_eq!(out.games.len(), 2);
    for g in &out.games {
        assert_eq!(fs::read(&g.exe).unwrap(), b"MZ fixture");
        let json = serde_json::to_string(g).unwrap();
        assert!(!json.contains("separate") && !json.contains(".starisle-import-"));
    }
    assert_eq!(fs::read_dir(&base).unwrap().count(), 1);
    drop(out);
    assert!(file.exists() && fs::read_dir(base).unwrap().count() == 0);
}

#[test]
fn nested_member_password_cancellation_rolls_back_all_stages() {
    let t = Temp::make();
    let (src, packs, base) = fixture(&t);
    let inner = t.0.join("input");
    fs::create_dir_all(&inner).unwrap();
    for name in ["A.7z", "B.7z"] {
        pack(&src, &inner.join(name), &["-mhe=off"], name);
    }
    let file = packs.join("Pair.7z");
    pack_files(&inner, &file, &["-mhe=off"], "A.7z", &["A.7z", "B.7z"]);
    let keys = script(vec![
        ("Pair.7z", false, key("A.7z")),
        ("B.7z", true, Answer::Cancel),
    ]);
    let p = import::scan_with(&file, &base, &[], true, keys, None)
        .unwrap()
        .open_bundles(
            vec![import::inner::Selection {
                split: true,
                indices: vec![0, 1],
            }],
            &base,
        )
        .unwrap();
    let games = p.groups.iter().map(|g| g.choose(None).unwrap()).collect();
    let out = import::expand_ready(games, &base, p.passwords, p.prepared);
    assert_eq!(out.errors, ["已取消导入。"]);
    assert!(out.games.is_empty() && out.stages.is_empty());
    assert!(file.exists() && fs::read_dir(base).unwrap().count() == 0);
}
