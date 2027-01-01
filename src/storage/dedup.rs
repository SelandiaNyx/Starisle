//! Linux extent deduplication keeps independent inodes and private future writes.
use super::*;
use std::os::fd::AsRawFd;
#[derive(Default, Clone)]
pub struct Plan {
    roots: Vec<Root>,
    pub pairs: Vec<Pair>,
    pub cross: u64,
    pub skipped: usize,
}
#[derive(Clone)]
pub struct Pair {
    pub src: PathBuf,
    pub dst: PathBuf,
    pub blob: catalog::Blob,
}
impl Plan {
    pub fn bytes(&self) -> u64 {
        self.pairs.iter().map(|p| p.blob.size).sum()
    }
}
pub fn scan(db: &Library) -> Res<Plan> {
    let mut sizes = BTreeMap::<u64, Vec<(u64, PathBuf)>>::new();
    let mut seen = HashSet::new();
    let mut plan = Plan {
        roots: db.config.roots.clone(),
        ..Default::default()
    };
    for g in &db.games {
        let Some(d) = g.exe.parent() else { continue };
        if db.config.check_game_disk(d).is_err()
            || !d.is_absolute()
            || d.canonicalize().ok().as_deref() != Some(d)
            || d.parent().is_none()
            || d == gtk::glib::home_dir()
        {
            plan.skipped += 1;
            continue;
        }
        if walk(d, &mut |p, m| {
            if m.is_file() && m.nlink() == 1 && m.len() >= 65536 && seen.insert(p.to_owned()) {
                sizes
                    .entry(m.len())
                    .or_default()
                    .push((m.dev(), p.to_owned()));
            }
            Ok(())
        })
        .is_err()
        {
            plan.skipped += 1
        }
    }
    for group in sizes.values_mut().filter(|v| v.len() > 1) {
        group.sort();
        let mut first = BTreeMap::new();
        let mut hashes = HashSet::new();
        for (dev, path) in group.iter() {
            let Ok(b) = catalog::pump(path, None) else {
                plan.skipped += 1;
                continue;
            };
            let key = (*dev, b.hash.clone());
            if let Some(src) = first.get(&key) {
                plan.pairs.push(Pair {
                    src: PathBuf::clone(src),
                    dst: path.clone(),
                    blob: b,
                });
            } else {
                if !hashes.insert(b.hash.clone()) {
                    plan.cross += b.size
                }
                first.insert(key, path.clone());
            }
        }
    }
    plan.pairs.sort_by_key(|p| std::cmp::Reverse(p.blob.size));
    Ok(plan)
}
// Linux UAPI linux/fs.h, file_dedupe_range with exactly one trailing destination.
#[repr(C)]
#[derive(Default)]
struct Request {
    offset: u64,
    length: u64,
    count: u16,
    reserved: u16,
    zero: u32,
    fd: i64,
    at: u64,
    bytes: u64,
    status: i32,
    pad: u32,
}
fn apply(p: &Pair) -> Res<u64> {
    let open = |path: &Path, write: bool| -> Res<File> {
        if path.canonicalize().map_err(err)? != path {
            return Err("文件位置已改变".into());
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .write(write)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(err)?;
        let m = file.metadata().map_err(err)?;
        if !m.is_file() || m.nlink() != 1 || m.len() != p.blob.size {
            return Err("文件已改变".into());
        }
        catalog::check_blob(path, &p.blob)?;
        Ok(file)
    };
    let src = open(&p.src, false)?;
    let dst = open(&p.dst, true)?;
    let mut offset = 0;
    while offset < p.blob.size {
        let mut req = Request {
            offset,
            length: (p.blob.size - offset).min(16 << 20),
            count: 1,
            fd: dst.as_raw_fd().into(),
            at: offset,
            ..Default::default()
        };
        // SAFETY: FIDEDUPERANGE encodes the 24-byte header. The kernel checks
        // both live file descriptors and compares the bytes before sharing.
        if unsafe { libc::ioctl(src.as_raw_fd(), 0xc0189436, &mut req) } < 0 {
            return Err(err(std::io::Error::last_os_error()));
        }
        if req.status < 0 {
            return Err(err(std::io::Error::from_raw_os_error(-req.status)));
        }
        if req.status != 0 || req.bytes == 0 || req.bytes > req.length {
            return Err("内容变化或文件系统不支持该范围。".into());
        }
        offset += req.bytes;
    }
    Ok(offset)
}
pub fn execute(plan: &Plan) -> String {
    let mut done = 0;
    let mut bytes = 0;
    let mut error = None;
    for p in &plan.pairs {
        let result = plan
            .roots
            .iter()
            .filter(|r| p.src.starts_with(&r.path) || p.dst.starts_with(&r.path))
            .try_for_each(Root::check)
            .and_then(|_| apply(p));
        match result {
            Ok(n) => {
                done += 1;
                bytes += n
            }
            Err(e) => error = Some(e),
        }
    }
    format!(
        "已处理 {done} 个文件，共 {:.1} MiB。跳过 {} 个。{}",
        bytes as f64 / 1048576.,
        plan.pairs.len() - done,
        error.map_or(String::new(), |e| format!("部分文件无法共享，{e}"))
    )
}
