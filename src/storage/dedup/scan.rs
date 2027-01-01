use super::*;
use std::collections::hash_map::Entry as Slot;

fn private(rel: &Path) -> bool {
    let name = rel
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let ext = rel
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    rel.iter().any(|v| {
        let s = v.to_string_lossy().to_ascii_lowercase();
        s.starts_with('.')
            || matches!(
                s.as_str(),
                "save"
                    | "saves"
                    | "savedata"
                    | "savegame"
                    | "savegames"
                    | "save_data"
                    | "logs"
                    | "cache"
                    | "backup"
                    | "backups"
                    | "config"
                    | "screenshots"
                    | "prefs"
                    | "userdata"
                    | "user data"
                    | "persistent"
                    | "crashdumps"
                    | "存档"
            )
    }) || name.starts_with("save")
        || name.starts_with("config.")
        || name.starts_with("persistent.")
        || matches!(
            ext.as_str(),
            "sav"
                | "save"
                | "rpgsave"
                | "rmmzsave"
                | "rxdata"
                | "log"
                | "dmp"
                | "bak"
                | "ini"
                | "cfg"
                | "sqlite"
                | "db"
                | "sfs"
                | "lnk"
                | "tmp"
                | "url"
        )
}
fn gather(db: &Library, p: &mut Plan, progress: &Progress) -> Res<BTreeMap<u64, Vec<Arc<Entry>>>> {
    let mut sizes = BTreeMap::<u64, Vec<Arc<Entry>>>::new();
    let mut seen = HashSet::new();
    let mut roots = HashSet::new();
    let saves: Vec<_> = db
        .games
        .iter()
        .flat_map(|g| std::iter::once(g).chain(&g.previous))
        .filter_map(|g| g.save_dir.as_deref())
        .collect();
    for (i, g) in db.games.iter().enumerate() {
        progress.check()?;
        progress.show(format!("正在读取安装目录   {} / {}", i + 1, db.games.len()));
        let Ok(d) = managed::bulk::folder(g) else {
            p.skipped += 1;
            continue;
        };
        if db.config.check_game_disk(d).is_err()
            || !d.is_absolute()
            || d.parent().is_none()
            || d.canonicalize().ok().as_deref() != Some(d)
            || d == gtk::glib::home_dir()
            || !g.exe.is_file()
        {
            p.skipped += 1;
            continue;
        }
        if !roots.insert(d) {
            continue;
        }
        if walk(d, &mut |path, m| {
            progress.check()?;
            if m.is_file()
                && m.len() >= MIN
                && m.nlink() == 1
                && !private(path.strip_prefix(d).map_err(err)?)
                && !saves.iter().any(|s| path.starts_with(s))
                && seen.insert((m.dev(), m.ino()))
            {
                sizes
                    .entry(m.len())
                    .or_default()
                    .push(Arc::new(Entry::new(path, &g.id, m)));
                p.scanned += 1;
            }
            Ok(())
        })
        .is_err()
        {
            p.skipped += 1;
        }
    }
    progress.check()?;
    Ok(sizes)
}

struct Sample {
    file: Arc<Entry>,
    offset: u64,
    layout: Arc<Map>,
}
impl Sample {
    fn hash(&self, n: u64, buf: &mut [u8], pr: &Progress) -> Res<Hash> {
        let f = self.file.open(false)?;
        let h = digest(&f, self.offset, n, buf, pr)?;
        self.file.check(&f)?;
        Ok(h)
    }
    fn shared(&self, n: u64) -> u64 {
        self.layout.shared(self.offset, n)
    }
}
impl Plan {
    fn consider(
        &mut self,
        a: &Sample,
        b: &Sample,
        n: u64,
        hash: Hash,
        block: bool,
        pr: &Progress,
    ) -> Res<()> {
        if a.file.dev != b.file.dev || a.file.ino == b.file.ino {
            return Ok(());
        }
        let present = a.layout.common(a.offset, &b.layout, b.offset, n);
        self.shared += present;
        let mut fresh = 0;
        for (offset, len) in b.layout.available(b.offset, n) {
            let src = a.offset + (offset - b.offset);
            if !src.is_multiple_of(MIN)
                || !offset.is_multiple_of(MIN)
                || len < MIN
                || !a.layout.allocated(src, len)
            {
                continue;
            }
            let proof = if len == n {
                hash
            } else {
                let mut buf = vec![0; BLOCK as usize];
                let Ok(h) = b
                    .file
                    .open(false)
                    .and_then(|f| digest(&f, offset, len, &mut buf, pr))
                else {
                    self.skipped += 1;
                    continue;
                };
                h
            };
            fresh += len;
            if block && len == BLOCK {
                if let Some(last) = self.pairs.last_mut().filter(|v| {
                    v.block
                        && v.len.is_multiple_of(BLOCK)
                        && v.len + BLOCK <= MAX_RANGE
                        && v.first + v.len == src
                        && v.second + v.len == offset
                        && Arc::ptr_eq(&v.src, &a.file)
                        && Arc::ptr_eq(&v.dst, &b.file)
                }) {
                    last.len += len;
                    last.proof.push(proof);
                    continue;
                }
            }
            if self.pairs.len() >= 500_000 {
                return Err("重复区段超过 50 万，请缩小扫描范围。".into());
            }
            self.pairs.push(Pair {
                src: a.file.clone(),
                dst: b.file.clone(),
                first: src,
                second: offset,
                len,
                block,
                proof: vec![proof],
            });
        }
        self.protected += n.saturating_sub(fresh + present);
        Ok(())
    }
}

// Exact-file representatives only are sent to the block stage. A destination
// can never be counted twice, even when its entire contents are identical.
pub fn analyze(db: &Library, deep: bool, pr: &Progress) -> Res<Plan> {
    analyze_for(db, deep, pr, None)
}
pub fn imported(db: &Library, ids: &HashSet<String>, pr: &Progress) -> Res<Plan> {
    analyze_for(db, false, pr, Some(ids))
}
fn analyze_for(
    db: &Library,
    deep: bool,
    pr: &Progress,
    selected: Option<&HashSet<String>>,
) -> Res<Plan> {
    let wanted = |file: &Entry| selected.is_none_or(|ids| ids.contains(&file.game));
    let mut plan = Plan {
        roots: db
            .config
            .roots
            .iter()
            .cloned()
            .chain(db.config.game_dir.iter().cloned())
            .collect(),
        deep,
        ..Default::default()
    };
    let sizes = gather(db, &mut plan, pr)?;
    let mut candidates = Vec::new();
    let mut buf = vec![0; BLOCK as usize];
    let mut processed = 0;
    for (len, mut group) in sizes {
        pr.check()?;
        if processed % 128 < group.len() {
            pr.show(format!("正在比对完整文件   {processed} / {}", plan.scanned));
        }
        processed += group.len();
        if selected.is_some() && !group.iter().any(|f| wanted(f)) {
            continue;
        }
        if group.len() == 1 {
            if deep && len >= BLOCK {
                candidates.push(group.pop().unwrap())
            }
            continue;
        }
        group.sort_by(|a, b| a.path.cmp(&b.path));
        let mut by_hash = HashMap::<Hash, BTreeMap<u64, Vec<Arc<Entry>>>>::new();
        for file in group {
            let Ok(hash) = file.open(false).and_then(|f| {
                let hash = digest(&f, 0, len, &mut buf, pr)?;
                file.check(&f)?;
                Ok(hash)
            }) else {
                pr.check()?;
                plan.skipped += 1;
                continue;
            };
            by_hash
                .entry(hash)
                .or_default()
                .entry(file.dev)
                .or_default()
                .push(file);
        }
        for (hash, by_dev) in by_hash {
            plan.cross += len * (by_dev.len() - 1) as u64;
            for files in by_dev.into_values() {
                if selected.is_some() && !files.iter().any(|f| wanted(f)) {
                    continue;
                }
                if files.len() == 1 {
                    if deep && len >= BLOCK {
                        candidates.extend(files)
                    }
                    continue;
                }
                let mut group = vec![];
                for file in files {
                    pr.check()?;
                    match file.layout() {
                        Ok(layout) if layout.allocated(0, len) => group.push(Sample {
                            file,
                            offset: 0,
                            layout: Arc::new(layout),
                        }),
                        _ => plan.skipped += 1,
                    }
                }
                // Automatic imports may read the older library, never use it
                // as a destination, even when an imported path sorts first.
                group.sort_by_key(|s| {
                    (
                        selected.is_some() && wanted(&s.file),
                        std::cmp::Reverse(s.shared(len)),
                    )
                });
                if let Some((a, others)) = group.split_first() {
                    if deep && len >= BLOCK {
                        candidates.push(a.file.clone())
                    }
                    for b in others.iter().filter(|b| wanted(&b.file)) {
                        plan.consider(a, b, len, hash, false, pr)?;
                    }
                }
            }
        }
    }
    if deep {
        blocks(candidates, &mut plan, pr)?;
    }
    pr.check()?;
    plan.pairs.sort_by(|a, b| {
        b.block
            .cmp(&a.block)
            .then_with(|| b.len.cmp(&a.len))
            .then_with(|| a.dst.path.cmp(&b.dst.path))
            .then_with(|| a.second.cmp(&b.second))
    });
    Ok(plan)
}

// Two CRCs are a fast index only. A candidate must also pass BLAKE2s,
// revalidation on both open descriptors, and a final kernel byte comparison.
fn blocks(mut files: Vec<Arc<Entry>>, plan: &mut Plan, pr: &Progress) -> Res<()> {
    let mut index = HashMap::<(u64, u32, u32), (Sample, Option<Hash>)>::new();
    let mut buf = vec![0; BLOCK as usize];
    let mut check = buf.clone();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let total = files.iter().map(|s| s.len / BLOCK).sum::<u64>();
    let mut read = 0u64;
    let mut mapped = vec![];
    for file in files {
        pr.check()?;
        match file.layout() {
            Ok(map) => mapped.push((map.shared(0, file.len), file, map)),
            Err(_) => plan.skipped += 1,
        }
    }
    mapped.sort_by_key(|(n, _, _)| std::cmp::Reverse(*n));
    for (_, file, map) in mapped {
        pr.check()?;
        let Ok(f) = file.open(false) else {
            plan.skipped += 1;
            continue;
        };
        let map = Arc::new(map);
        for i in 0..file.len / BLOCK {
            pr.check()?;
            let offset = i * BLOCK;
            if read.is_multiple_of(32) {
                pr.show(format!("深度扫描   {read} / {total} MiB"))
            }
            read += 1;
            if !map.allocated(offset, BLOCK) {
                continue;
            }
            if f.read_exact_at(&mut buf, offset).is_err() {
                plan.skipped += 1;
                break;
            }
            if buf.iter().all(|b| *b == 0) {
                continue;
            }
            let (left, right) = buf.split_at(buf.len() / 2);
            let key = (file.dev, crc32fast::hash(left), crc32fast::hash(right));
            if index.len() >= 2_000_000 {
                return Err("深度扫描索引已达上限，请分批扫描。".into());
            }
            let b = Sample {
                file: file.clone(),
                offset,
                layout: map.clone(),
            };
            match index.entry(key) {
                Slot::Vacant(slot) => {
                    slot.insert((b, None));
                }
                Slot::Occupied(mut slot) => {
                    let (a, cached) = slot.get_mut();
                    if file.ino == a.file.ino {
                        continue;
                    }
                    let hash: Hash = Blake2s256::digest(&buf).into();
                    if cached.is_none() {
                        *cached = a.hash(BLOCK, &mut check, pr).ok()
                    }
                    if *cached != Some(hash) {
                        continue;
                    }
                    plan.consider(a, &b, BLOCK, hash, true, pr)?;
                }
            }
        }
    }
    Ok(())
}
