//! Cold migration. The switch is a tiny, last-step pointer on the startup disk.
//! The original tree stays untouched and can be used to roll back.
use super::*;
use std::sync::OnceLock;
static ACTIVE: OnceLock<Pointer> = OnceLock::new();
#[derive(Serialize, Deserialize)]
struct Pointer {
    target: PathBuf,
    id: Uuid,
    previous: Vec<PathBuf>,
}
const POINTER: &str = ".starisle-location.json";
const ID: &str = ".starisle-data";
pub fn relocate(root: &Path, p: &mut PathBuf) {
    if let Some(ptr) = ACTIVE.get() {
        if ptr.target == root {
            for old in ptr.previous.iter().rev() {
                if p.starts_with(old) {
                    rebase(p, old, root);
                    break;
                }
            }
        }
    }
}
fn read(anchor: &Path) -> Res<Option<Pointer>> {
    let f = anchor.join(POINTER);
    if !f.try_exists().map_err(err)? {
        return Ok(None);
    }
    let ptr: Pointer = serde_json::from_slice(&fs::read(f).map_err(err)?).map_err(err)?;
    if ptr.target.canonicalize().ok().as_ref() != Some(&ptr.target)
        || marker(&ptr.target.join(ID)).ok() != Some(ptr.id)
        || !ptr.target.join("library.json").is_file()
    {
        return Err(format!(
            "迁移后的数据盘离线或标记不符，请检查 {}",
            ptr.target.display()
        ));
    }
    Ok(Some(ptr))
}
pub fn current(anchor: &Path) -> Res<PathBuf> {
    if let Some(ptr) = read(anchor)? {
        let target = ptr.target.clone();
        let _ = ACTIVE.set(ptr);
        Ok(target)
    } else {
        Ok(anchor.to_owned())
    }
}
pub fn ensure_active(root: &Path) -> Res<()> {
    if let Some(ptr) = ACTIVE.get().filter(|ptr| ptr.target == root) {
        if root.canonicalize().ok().as_deref() != Some(root)
            || marker(&root.join(ID)).ok() != Some(ptr.id)
        {
            return Err("迁移后的数据盘离线或标记不符，未写入游戏库。".into());
        }
    }
    Ok(())
}
pub fn lock(anchor: &Path) -> Res<File> {
    fs::create_dir_all(anchor).map_err(err)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(anchor.join(".starisle-lock"))
        .map_err(err)?;
    file.try_lock()
        .map_err(|_| "请先关闭其他星屿实例和游戏。")?;
    Ok(file)
}
pub fn migrate(anchor: &Path, dest: &Path) -> Res<String> {
    let _lock = lock(anchor)?;
    let _active = read(anchor)?.map(|ptr| lock(&ptr.target)).transpose()?;
    migrate_locked(anchor, dest)
}
pub fn migrate_locked(anchor: &Path, dest: &Path) -> Res<String> {
    let active = read(anchor)?;
    let src = active
        .as_ref()
        .map_or(anchor, |p| p.target.as_path())
        .to_owned();
    if !src.join("library.json").is_file() {
        return Err("找不到待迁移的游戏库。".into());
    }
    let mut db = Library::load(&src)?;
    let mut previous = active.map_or_else(Vec::new, |p| p.previous);
    if !dest.is_absolute()
        || dest.to_str().is_none()
        || previous
            .iter()
            .chain(std::iter::once(&src))
            .any(|p| overlaps(dest, p))
        || db.config.roots.iter().any(|r| overlaps(dest, &r.path))
        || db
            .config
            .game_dir
            .as_ref()
            .is_some_and(|r| overlaps(dest, &r.path))
        || db
            .games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
            .any(|g| {
                g.exe.parent().is_some_and(|d| overlaps(dest, d))
                    || (g.exe.starts_with(&src) && sharing::managed(&src, g))
            })
    {
        return Err("目标需使用独立的绝对路径。迁移数据目录内的共享游戏前请先恢复原件。".into());
    }
    if db
        .saves
        .location
        .as_ref()
        .is_some_and(|l| l.dir.starts_with(&src) || overlaps(dest, &l.dir))
    {
        return Err("自定义备份盘应独立于新旧数据目录。".into());
    }
    moves::copy(&src, dest, false)?;
    // Wine dosdevices and other internal absolute links must follow the new tree.
    let mut links = Vec::new();
    walk(dest, &mut |path, meta| {
        if meta.is_symlink() {
            let mut target = fs::read_link(path).map_err(err)?;
            if target.starts_with(&src) {
                rebase(&mut target, &src, dest);
                links.push((path.to_owned(), target));
            }
        }
        Ok(())
    })?;
    for (path, target) in links {
        let tmp = path.with_file_name(format!(".redirect-{}", Uuid::new_v4()));
        std::os::unix::fs::symlink(target, &tmp).map_err(err)?;
        fs::rename(tmp, &path).map_err(err)?;
        sync(path.parent().ok_or("无效的链接路径")?)?;
    }
    for current in &mut db.games {
        let update = |g: &mut Game| {
            repath(g, &src, dest);
            for p in &mut g.past_dirs {
                rebase(p, &src, dest)
            }
        };
        update(current);
        for g in &mut current.previous {
            update(g)
        }
    }
    db.runtime_history = std::mem::take(&mut db.runtime_history)
        .into_iter()
        .map(|(mut p, history)| {
            rebase(&mut p, &src, dest);
            (p, history)
        })
        .collect();
    let cfg = &mut db.config;
    for p in [&mut cfg.wine, &mut cfg.umu, &mut cfg.proton] {
        rebase_text(p, &src, dest)
    }
    rebase(&mut cfg.archive_dir, &src, dest);
    db.save(dest)?;
    let loaded = Library::load(dest)?;
    if loaded.games.len() != db.games.len() {
        return Err("迁移后游戏数量不符。".into());
    }
    let id = Uuid::new_v4();
    if dest.join(ID).exists() {
        fs::remove_file(dest.join(ID)).map_err(err)?
    }
    write_new(&dest.join(ID), id.to_string().as_bytes())?;
    sync(dest)?;
    previous.push(src.clone());
    let pointer = Pointer {
        target: dest.to_owned(),
        id,
        previous,
    };
    let tmp = anchor.join(format!(".pointer-{}", Uuid::new_v4()));
    write_new(&tmp, &serde_json::to_vec(&pointer).map_err(err)?)?;
    fs::rename(tmp, anchor.join(POINTER)).map_err(err)?;
    sync(anchor)?;
    Ok(format!(
        "已迁移 {} 款游戏的管理数据至 {}。原目录 {} 已保留。",
        loaded.games.len(),
        dest.display(),
        src.display()
    ))
}
pub fn command() -> Option<bool> {
    let args = std::env::args_os().collect::<Vec<_>>();
    let action = args.get(1)?.to_str()?;
    let anchor = crate::model::anchor();
    let result = match action {
        "--migrate-data" if args.len() == 3 => migrate(&anchor, Path::new(&args[2])),
        "--check-data" => current(&anchor).and_then(|root| {
            if !root.join("library.json").is_file() {
                return Err("找不到游戏库文件".to_string());
            }
            let db = Library::load(&root)?;
            let mut issues = db
                .config
                .roots
                .iter()
                .filter(|r| r.check().is_err())
                .count();
            for g in db
                .games
                .iter()
                .flat_map(|g| std::iter::once(g).chain(&g.previous))
            {
                if !g.exe.is_file() || sharing::mounts(&root, g).is_err() {
                    issues += 1
                }
                issues += crate::saves::inspect(&root, g, &db.saves).damaged;
                for c in g
                    .integration
                    .detected
                    .iter()
                    .chain(&g.integration.components)
                {
                    if catalog::verify(&root, &c.manifest_id).is_err() {
                        issues += 1
                    }
                }
            }
            let report = format!(
                "游戏库格式 {} · {} 款游戏 · {} 项待检查",
                db.version,
                db.games.len(),
                issues
            );
            if issues == 0 {
                Ok(report)
            } else {
                Err(report)
            }
        }),
        "--version" => Ok(format!("Starisle {}", env!("CARGO_PKG_VERSION"))),
        _ => return None,
    };
    Some(match result {
        Ok(s) => {
            println!("{s}");
            true
        }
        Err(e) => {
            eprintln!("{e}");
            false
        }
    })
}
pub fn icon_base() -> PathBuf {
    ACTIVE
        .get()
        .map(|p| p.target.clone())
        .unwrap_or_else(crate::model::anchor)
}
