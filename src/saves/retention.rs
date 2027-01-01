//! The trusted index determines which snapshot owns a directory. Never remove
//! an arbitrary folder, follow a link, or compensate for an offline old disk
//! by deleting a newer snapshot.
use super::*;

pub fn excess(history: &[Record], limit: u16) -> Vec<&Record> {
    if limit == 0 {
        return Vec::new();
    }
    let mut auto = history
        .iter()
        .filter(|r| r.reason.automatic())
        .collect::<Vec<_>>();
    auto.sort_by_key(|r| std::cmp::Reverse(r.created));
    auto.into_iter().skip(limit as usize).rev().collect()
}
pub fn prune(
    root: &Path,
    g: &Game,
    settings: &Settings,
    confirmed: Option<&[String]>,
) -> Res<usize> {
    let limit = settings.limit(g);
    if limit == 0 {
        return Ok(0);
    }
    let (history, _) = records(root, g)?;
    let remove = excess(&history, limit);
    if let Some(keys) = confirmed {
        if !keys
            .iter()
            .map(String::as_str)
            .eq(remove.iter().map(|r| r.key.as_str()))
        {
            return Err("备份列表或上限已改变，请重新核对。".into());
        }
    }
    if remove.is_empty() {
        return Ok(0);
    }
    // Never replace a known good prior version with an unverified one.
    let newest = history
        .iter()
        .find(|r| r.reason.automatic())
        .ok_or("未找到可保留的自动备份。")?;
    let (last, bytes) = load(root, g, &newest.key)?;
    last.verify(&bytes)
        .map_err(|e| format!("最新自动备份不可验证，保留旧记录。{e}"))?;
    for item in &remove {
        remove_snapshot(root, g, &item.key, true)?
    }
    Ok(remove.len())
}
fn validate_store(root: &Path, g: &Game, store: &Location) -> Res<()> {
    let index_dir = index(root, g);
    if index_dir.is_symlink()
        || root.join("save-index").is_symlink()
        || Uuid::parse_str(&g.id).is_err()
    {
        return Err("本地索引路径异常。".into());
    }
    if (store.token.is_none() && store.dir != root.join("save-backups"))
        || (store.token.is_some() && !store.dir.ends_with("Starisle-Saves"))
    {
        return Err("备份仓库与原始记录不符。".into());
    }
    store.check()?;
    Ok(())
}
pub(super) fn check_selected(root: &Path, g: &Game, keys: &[String]) -> Res<()> {
    let mut seen = std::collections::HashSet::new();
    for key in keys {
        if !seen.insert(key) {
            return Err("重复的备份编号。".into());
        }
        let (s, manifest) = load(root, g, key)?;
        validate_store(root, g, &s.location)?;
        if s.dir().try_exists().map_err(err)? {
            s.verify(&manifest)?;
            check_layout(&s.dir(), s.files.len())?
        } else {
            check_pending(&s, &manifest)?;
        }
    }
    Ok(())
}
pub fn delete_selected(root: &Path, g: &Game, keys: &[String]) -> Res<usize> {
    check_selected(root, g, keys)?;
    for (n, key) in keys.iter().enumerate() {
        remove_snapshot(root, g, key, false)
            .map_err(|e| format!("已删除 {n} 份，其余未完成。{e}"))?;
    }
    Ok(keys.len())
}
fn check_layout(dir: &Path, n: usize) -> Res<()> {
    for entry in fs::read_dir(dir).map_err(err)? {
        let entry = entry.map_err(err)?;
        let ty = entry.file_type().map_err(err)?;
        if ty.is_file() && entry.file_name() == "manifest.json" {
            continue;
        }
        if !ty.is_dir() || entry.file_name() != "files" {
            return Err("备份目录存在额外文件或链接，已停止删除。".into());
        }
        for file in fs::read_dir(entry.path()).map_err(err)? {
            let file = file.map_err(err)?;
            let p = file.path();
            let i = p
                .file_stem()
                .and_then(|x| x.to_str())
                .and_then(|x| x.parse::<usize>().ok());
            if i.is_none_or(|i| i >= n || p != stored(dir, i))
                || !file.file_type().map_err(err)?.is_file()
            {
                return Err("备份目录含未知内容，未执行清理。".into());
            }
        }
    }
    Ok(())
}
// On retry the payload may already be partly deleted. Its manifest
// must match the local index until the directory is completely empty.
fn check_pending(s: &Snapshot, manifest: &[u8]) -> Res<()> {
    let stage = s.dir().with_file_name(format!(".deleting-{}", s.id));
    if !stage.is_dir() || stage.is_symlink() || stage.parent().is_none_or(Path::is_symlink) {
        return Err("原备份不可用，请先连接对应硬盘。".into());
    }
    check_layout(&stage, s.files.len())?;
    if fs::read_dir(&stage).map_err(err)?.next().is_some() {
        let mut data = vec![];
        regular(&stage.join("manifest.json"))?
            .take(manifest.len() as u64 + 1)
            .read_to_end(&mut data)
            .map_err(err)?;
        if data != manifest {
            return Err("清理中的备份与本地清单不匹配。".into());
        }
    }
    Ok(())
}
fn remove_snapshot(root: &Path, g: &Game, key: &str, automatic: bool) -> Res<()> {
    let (s, manifest) = load(root, g, key)?;
    if automatic && !s.reason.automatic() {
        return Err("自动清理不处理手动或恢复前备份。".into());
    }
    let index_dir = index(root, g);
    validate_store(root, g, &s.location)?;
    let dir = s.dir();
    let parent = dir.parent().ok_or("无效的备份目录。")?;
    let stage = parent.join(format!(".deleting-{}", s.id));
    if parent.is_symlink() || dir.is_symlink() || stage.is_symlink() {
        return Err("备份目录出现链接。".into());
    }
    if dir.try_exists().map_err(err)? {
        s.verify(&manifest)?;
        check_layout(&dir, s.files.len())?;
        if stage.try_exists().map_err(err)? {
            return Err("存在同名的清理任务，请检查存储位置。".into());
        }
        crate::sharing::rename(&dir, &stage, libc::RENAME_NOREPLACE)?;
        sync(parent)?;
    }
    // Retry a partially completed removal after unplug or interruption.
    // Only the exact numbered files and manifest may be deleted.
    check_pending(&s, &manifest)?;
    let payload = stage.join("files");
    if payload.try_exists().map_err(err)? {
        for i in 0..s.files.len() {
            let p = stored(&stage, i);
            if p.try_exists().map_err(err)? {
                fs::remove_file(&p).map_err(err)?
            }
        }
        fs::remove_dir(&payload).map_err(err)?;
    }
    let m = stage.join("manifest.json");
    if m.try_exists().map_err(err)? {
        fs::remove_file(m).map_err(err)?
    }
    sync(&stage)?;
    // Keep the empty stage until the local index entry has been removed.
    fs::remove_file(index_dir.join(format!("{key}.json"))).map_err(err)?;
    sync(&index_dir)?;
    fs::remove_dir(stage).map_err(err)?;
    sync(parent)
}
