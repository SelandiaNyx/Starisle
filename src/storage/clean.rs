//! Fail closed on incomplete reference graphs, including disconnected games.
use super::*;
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Plan {
    pub files: Vec<(PathBuf, String)>,
    pub manifests: usize,
    pub bytes: u64,
}
fn files(dir: &Path) -> Res<Vec<PathBuf>> {
    if !dir.try_exists().map_err(err)? {
        return Ok(vec![]);
    }
    if dir.canonicalize().map_err(err)? != dir {
        return Err("仓库路径含链接。".into());
    }
    let mut out = vec![];
    for item in fs::read_dir(dir).map_err(err)? {
        let item = item.map_err(err)?;
        if !item.file_type().map_err(err)?.is_file() {
            return Err("仓库内存在链接或未识别的子目录。".into());
        }
        out.push(item.path());
    }
    out.sort();
    Ok(out)
}
pub fn scan(base: &Path, db: &Library) -> Res<Plan> {
    let mut protected = HashSet::new();
    let mut live = HashSet::new();
    let mut plan = Plan::default();
    for g in db
        .games
        .iter()
        .flat_map(|g| std::iter::once(g).chain(&g.previous))
    {
        for c in g
            .integration
            .components
            .iter()
            .chain(&g.integration.detected)
        {
            live.insert(c.manifest_id.clone());
        }
        if g.integration.storage_manifest.is_some() {
            return Err("未知存储格式，已停止清理。".into());
        }
    }
    for p in files(&base.join("shares"))? {
        let raw = fs::read_to_string(&p).map_err(err)?;
        let (hash, data) = raw.split_once('\n').ok_or("共享清单不完整。")?;
        if catalog::fingerprint(data.as_bytes()) != hash {
            return Err("共享清单校验失败。".into());
        }
        let journal: sharing::Plan = serde_json::from_str(data).map_err(err)?;
        if journal.files.is_empty() || p.file_stem() != Some(journal.id.as_ref()) {
            return Err("共享记录不匹配。".into());
        }
        protected.extend(journal.files.into_iter().map(|f| f.blob.hash));
    }
    let shared = protected.clone();
    let vault = catalog::root(base);
    for p in files(&vault.join("manifests"))? {
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let id = p
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or("清单名称无效")?;
        let manifest = catalog::manifest(base, id)?;
        if live.remove(id) || manifest.files.values().any(|b| shared.contains(&b.hash)) {
            protected.extend(manifest.files.into_values().map(|b| b.hash));
        } else {
            plan.bytes += p.metadata().map_err(err)?.len();
            plan.files.push((p.clone(), id.to_owned()));
            plan.manifests += 1;
        }
    }
    if !live.is_empty() {
        return Err("存在缺失的组件清单，请重新扫描组件。".into());
    }
    for p in files(&vault.join("objects"))? {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.len() != 64
            || !name.bytes().all(|b| b.is_ascii_hexdigit())
            || protected.contains(name)
        {
            continue;
        }
        let blob = catalog::pump(&p, None)?;
        if blob.hash != name {
            return Err("发现损坏的仓库对象，请先检查公共仓库。".into());
        }
        plan.bytes += blob.size;
        plan.files.push((p, blob.hash))
    }
    Ok(plan)
}
pub fn execute(base: &Path, db: &Library, plan: &Plan) -> Res<String> {
    if &scan(base, db)? != plan {
        return Err("引用或文件已变化，请重新扫描。".into());
    }
    for (n, (p, hash)) in plan.files.iter().enumerate() {
        if !p.symlink_metadata().is_ok_and(|m| m.is_file()) || catalog::pump(p, None)?.hash != *hash
        {
            return Err(format!("内容发生变化，已清理 {n} 项。"));
        }
        fs::remove_file(p).map_err(|e| format!("已清理 {n} 项后停止，{e}"))?;
    }
    Ok(format!("已清理 {} 个未使用的仓库文件。", plan.files.len()))
}
