//! Verified same-filesystem sharing. A plan never authorizes writing file
//! contents, replacing paths, deleting files or falling back to hard links.
use super::*;
use blake2::{Blake2s256, Digest};
use std::{
    collections::HashMap,
    os::unix::fs::FileExt,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
mod apply;
mod layout;
mod scan;
pub use apply::{run, Outcome};
use layout::Map;
pub use scan::{analyze, imported};
// A removal preview cannot assume that shared blocks will be freed.
pub(crate) fn exclusive_bytes(path: &Path, meta: &fs::Metadata) -> u64 {
    if !meta.is_file() || meta.nlink() != 1 {
        return 0;
    }
    let allocated = meta.blocks().saturating_mul(512).min(meta.len());
    if allocated < MIN {
        return allocated;
    }
    let layout = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(err)
        .and_then(|f| Map::read(&f, meta.len()));
    allocated.saturating_sub(layout.map_or(0, |m| m.shared(0, meta.len())))
}
const MIN: u64 = 4096;
const BLOCK: u64 = 1 << 20;
const MAX_RANGE: u64 = 16 << 20;
type Hash = [u8; 32];
#[derive(Default)]
pub struct Progress {
    stop: AtomicBool,
    text: Mutex<String>,
}
impl Progress {
    pub fn message(&self) -> String {
        self.text.lock().unwrap().clone()
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed)
    }
    fn show(&self, s: String) {
        *self.text.lock().unwrap() = s
    }
    fn check(&self) -> Res<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err("已停止扫描，未改动文件。".into());
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    game: String,
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
}
impl Entry {
    fn new(path: &Path, game: &str, m: &fs::Metadata) -> Self {
        Self {
            path: path.to_owned(),
            game: game.into(),
            dev: m.dev(),
            ino: m.ino(),
            len: m.len(),
            mtime: (m.mtime(), m.mtime_nsec()),
        }
    }
    fn open(&self, write: bool) -> Res<File> {
        if self.path.canonicalize().map_err(err)? != self.path {
            return Err("文件位置已改变".into());
        }
        let f = fs::OpenOptions::new()
            .read(true)
            .write(write)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path)
            .map_err(err)?;
        self.check(&f)?;
        Ok(f)
    }
    fn check(&self, f: &File) -> Res<()> {
        let m = f.metadata().map_err(err)?;
        if !m.is_file()
            || m.nlink() != 1
            || m.dev() != self.dev
            || m.ino() != self.ino
            || m.len() != self.len
            || (m.mtime(), m.mtime_nsec()) != self.mtime
        {
            return Err("文件已改变，请重新扫描。".into());
        }
        Ok(())
    }
    fn layout(&self) -> Res<Map> {
        Map::read(&self.open(false)?, self.len)
    }
}
#[derive(Clone)]
pub struct Pair {
    src: Arc<Entry>,
    dst: Arc<Entry>,
    first: u64,
    second: u64,
    pub len: u64,
    pub block: bool,
    proof: Vec<Hash>,
}
impl Pair {
    pub fn paths(&self) -> (&Path, &Path) {
        (&self.src.path, &self.dst.path)
    }
    pub fn offsets(&self) -> (u64, u64) {
        (self.first, self.second)
    }
    pub fn game(&self) -> &str {
        &self.dst.game
    }
}
#[derive(Default, Clone)]
pub struct Plan {
    roots: Vec<Root>,
    pub pairs: Vec<Pair>,
    pub cross: u64,
    pub skipped: usize,
    pub shared: u64,
    pub protected: u64,
    pub deep: bool,
    pub scanned: usize,
}
impl Plan {
    pub fn validate_library(&self, db: &Library) -> Res<()> {
        let roots: Vec<_> = db
            .config
            .roots
            .iter()
            .cloned()
            .chain(db.config.game_dir.iter().cloned())
            .collect();
        if roots != self.roots {
            return Err("存储位置已变化，请重新扫描".into());
        }
        let dirs: HashMap<_, _> = db
            .games
            .iter()
            .filter_map(|g| managed::bulk::folder(g).ok().map(|d| (&g.id, d)))
            .collect();
        let saves: Vec<_> = db
            .games
            .iter()
            .filter_map(|g| g.save_dir.as_deref())
            .collect();
        for f in self.pairs.iter().flat_map(|p| [&p.src, &p.dst]) {
            if !dirs.get(&f.game).is_some_and(|d| f.path.starts_with(d))
                || saves.iter().any(|s| f.path.starts_with(s))
            {
                return Err("游戏或存档目录已变化，请重新扫描".into());
            }
        }
        Ok(())
    }
    pub fn bytes(&self) -> u64 {
        self.pairs.iter().map(|p| p.len).sum()
    }
    pub fn blocks(&self) -> u64 {
        self.pairs.iter().filter(|p| p.block).map(|p| p.len).sum()
    }
    pub fn by_game(&self) -> BTreeMap<&str, u64> {
        let mut m = BTreeMap::new();
        for p in &self.pairs {
            *m.entry(p.game()).or_default() += p.len
        }
        m
    }
}
fn digest(f: &File, mut offset: u64, mut n: u64, buf: &mut [u8], progress: &Progress) -> Res<Hash> {
    let mut h = Blake2s256::new();
    while n > 0 {
        progress.check()?;
        let size = n.min(buf.len() as u64) as usize;
        f.read_exact_at(&mut buf[..size], offset).map_err(err)?;
        h.update(&buf[..size]);
        n -= size as u64;
        offset += size as u64;
    }
    Ok(h.finalize().into())
}
#[cfg(test)]
pub fn scan(db: &Library) -> Res<Plan> {
    analyze(db, false, &Progress::default())
}
#[cfg(test)]
pub fn execute(plan: &Plan) -> String {
    run(plan, &Progress::default()).message()
}
