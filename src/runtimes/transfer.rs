//! Keep verified-range downloads separate from the disposable extraction
//! stage. The SHA-256 from GitHub identifies the cache across app restarts.
use super::*;
use std::{
    fs::File,
    io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};
const PIECES: u64 = 4;
const THRESHOLD: u64 = 16 * 1024 * 1024;
const PAUSED: &str = "已暂停，继续下载时会复用已有进度。";

fn piece(dir: &Path, i: u64) -> PathBuf {
    dir.join(format!("part-{i}"))
}
fn chunk(bytes: u64, i: u64) -> (u64, u64) {
    (bytes * i / PIECES, bytes * (i + 1) / PIECES)
}
fn len(path: &Path) -> u64 {
    path.symlink_metadata()
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len())
}
fn headers(path: &Path) -> (u16, String) {
    let text = fs::read_to_string(path).unwrap_or_default();
    let mut status = 0;
    let mut range = String::new();
    for line in text.lines() {
        if line.starts_with("HTTP/") {
            status = line
                .split_whitespace()
                .nth(1)
                .and_then(|x| x.parse().ok())
                .unwrap_or(0);
            range.clear()
        } else if let Some((name, v)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-range") {
                range = v.trim().to_ascii_lowercase()
            }
        }
    }
    (status, range)
}

struct Transfer<'a> {
    release: &'a Release,
    cache: &'a Path,
    stage: &'a Path,
    stop: &'a AtomicBool,
    serial: AtomicBool,
}
impl Transfer<'_> {
    fn range(&self, slot: u64) -> Res<()> {
        let url = &self.release.url;
        let total = self.release.bytes;
        let single = slot == PIECES;
        let (start, end) = if single {
            (0, total)
        } else {
            chunk(total, slot)
        };
        let path = piece(self.cache, slot);
        let header = self.stage.join(format!("headers-{slot}"));
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(err)?;
        let stat = file.metadata().map_err(err)?;
        if !stat.is_file() || stat.nlink() != 1 || stat.len() > end - start {
            return Err("下载缓存异常，请清除该版本缓存后重试。".into());
        }
        for attempt in 0..3 {
            if self.stop.load(Ordering::Relaxed) {
                return Err(PAUSED.into());
            }
            if !single && self.serial.load(Ordering::Relaxed) {
                return Ok(());
            }
            let prev = file.metadata().map_err(err)?.len();
            let at = start + prev;
            if at == end {
                return Ok(());
            }
            let ranged = !single || at > 0;
            let mut cmd = curl();
            if ranged {
                cmd.args(["--range", &format!("{at}-{}", end - 1)]);
            }
            // Curl writes stdout to an already opened append-only file. Read
            // the final response headers even on pause or network timeout.
            let mut child = cmd
                .args([
                    "--speed-limit",
                    "256",
                    "--speed-time",
                    "90",
                    "--max-filesize",
                    &(end - at).to_string(),
                    "--dump-header",
                ])
                .arg(&header)
                .arg(url)
                .stdout(Stdio::from(file.try_clone().map_err(err)?))
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("无法调用 curl，{e}"))?;
            while child.try_wait().map_err(err)?.is_none() {
                if self.stop.load(Ordering::Relaxed)
                    || (!single && self.serial.load(Ordering::Relaxed))
                {
                    let _ = child.kill();
                    break;
                }
                thread::sleep(Duration::from_millis(140));
            }
            let output = child.wait_with_output().map_err(err)?;
            let (code, range) = headers(&header);
            let _ = fs::remove_file(&header);
            let received = file.metadata().map_err(err)?.len();
            let correct = if ranged {
                code == 206 && range == format!("bytes {at}-{}/{total}", end - 1)
            } else {
                code == 200
            };
            if !correct || received > end - start {
                file.set_len(prev).map_err(err)?
            }
            if self.stop.load(Ordering::Relaxed) {
                return Err(PAUSED.into());
            }
            if ranged && matches!(code, 200 | 206 | 416) && !correct {
                if !single {
                    self.serial.store(true, Ordering::Relaxed);
                    return Ok(());
                }
                // A server without byte ranges can only retry a whole file.
                file.set_len(0).map_err(err)?;
            }
            if correct && received == end - start {
                file.sync_all().map_err(err)?;
                return Ok(());
            }
            if attempt == 2 {
                let detail = String::from_utf8_lossy(&output.stderr)
                    .trim()
                    .chars()
                    .take(155)
                    .collect::<String>();
                return Err(format!(
                    "下载中断，已保留进度，可继续下载。HTTP {code} {detail}"
                ));
            }
            thread::sleep(Duration::from_millis(600));
        }
        Err("未能完成下载。".into())
    }
    fn run(&self, connections: Connections) -> Res<PathBuf> {
        if !self.serial.load(Ordering::Relaxed) {
            // The ranges are stable across changes to the connection limit.
            let next = AtomicU64::new(0);
            let result = thread::scope(|scope| {
                let workers = (0..connections.count())
                    .map(|_| {
                        scope.spawn(|| loop {
                            let slot = next.fetch_add(1, Ordering::Relaxed);
                            if slot >= PIECES || self.serial.load(Ordering::Relaxed) {
                                break Ok(());
                            }
                            self.range(slot)?;
                        })
                    })
                    .collect::<Vec<_>>();
                let mut error = None;
                for handle in workers {
                    if let Err(e) = handle
                        .join()
                        .unwrap_or_else(|_| Err("分段任务异常结束。".into()))
                    {
                        error = Some(e)
                    }
                }
                error
            });
            if let Some(e) = result.filter(|_| !self.serial.load(Ordering::Relaxed)) {
                return Err(e);
            }
        }
        let single = self.serial.load(Ordering::Relaxed);
        if single {
            self.range(PIECES)?
        }
        let dest = self.stage.join("download");
        let mut out = File::create_new(&dest).map_err(err)?;
        let slots = if single {
            PIECES..PIECES + 1
        } else {
            0..PIECES
        };
        for i in slots {
            if self.stop.load(Ordering::Relaxed) {
                return Err(PAUSED.into());
            }
            let mut f = File::open(piece(self.cache, i)).map_err(err)?;
            io::copy(&mut f, &mut out).map_err(err)?;
        }
        out.sync_all().map_err(err)?;
        Ok(dest)
    }
}
impl Release {
    pub fn progress_dir(&self, root: &Path) -> PathBuf {
        self.kind
            .folder(root)
            .join(format!(".partial-{}", self.hash))
    }
    pub fn downloaded(&self, cache: &Path) -> u64 {
        let fallback = piece(cache, PIECES);
        if fallback.is_file() {
            len(&fallback)
        } else {
            (0..PIECES).map(|i| len(&piece(cache, i))).sum::<u64>()
        }
        .min(self.bytes)
    }
    pub fn discard(&self, root: &Path) -> Res<()> {
        let dir = self.progress_dir(root);
        if dir.is_symlink() {
            return Err("缓存目录包含链接。".into());
        }
        for i in 0..=PIECES {
            let p = piece(&dir, i);
            if p.is_file() && !p.is_symlink() {
                fs::remove_file(p).map_err(err)?
            }
        }
        if dir.exists() {
            fs::remove_dir(dir).map_err(err)?
        }
        Ok(())
    }
    pub fn install(
        &self,
        root: &Path,
        progress: &Path,
        stop: &AtomicBool,
        connections: Connections,
    ) -> Res<PathBuf> {
        if self.hash.len() != 64
            || !self.hash.bytes().all(|c| c.is_ascii_hexdigit())
            || progress != self.progress_dir(root)
        {
            return Err("下载目录无效。".into());
        }
        let base = self.kind.folder(root);
        fs::create_dir_all(&base).map_err(err)?;
        if !progress.try_exists().map_err(err)? {
            fs::DirBuilder::new()
                .mode(0o700)
                .create(progress)
                .map_err(err)?
        }
        if !progress.is_dir() || progress.is_symlink() {
            return Err("下载缓存目录不可用。".into());
        }
        let stage = base.join(format!(".tmp-{}", Uuid::new_v4()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&stage)
            .map_err(err)?;
        let tmp = Stage(stage);
        let transfer = Transfer {
            release: self,
            cache: progress,
            stage: &tmp.0,
            stop,
            serial: AtomicBool::new(self.bytes < THRESHOLD || piece(progress, PIECES).exists()),
        };
        let file = transfer.run(connections)?;
        if stop.load(Ordering::Relaxed) {
            return Err(PAUSED.into());
        }
        let result = self.unpack(&base, &file);
        if result.is_ok()
            || result
                .as_ref()
                .is_err_and(|e| e.contains("SHA-256 校验失败") || e.contains("下载长度不符"))
        {
            let _ = self.discard(root);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(bytes: u64) -> (Release, Stage, PathBuf) {
        let temp = Stage(std::env::temp_dir().join(format!("starisle-dl-{}", Uuid::new_v4())));
        let r = Release {
            kind: Kind::Ge,
            label: "GE-Proton-fixture".into(),
            bytes,
            url: "".into(),
            hash: "0".repeat(64),
        };
        let cache = r.progress_dir(&temp.0);
        fs::create_dir_all(&cache).unwrap();
        (r, temp, cache)
    }
    #[test]
    fn only_the_final_response_controls_resume() {
        let (_, _dir, cache) = fixture(16);
        let h = cache.join("headers");
        fs::write(&h, b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/2 302\r\nLocation: https://test.invalid/\r\n\r\nHTTP/2 206\r\nCoNTent-RanGe: bytes 4-7/16\r\n\r\n").unwrap();
        assert_eq!(headers(&h), (206, "bytes 4-7/16".to_owned()));
        fs::write(
            &h,
            b"HTTP/2 302\r\nContent-Range: bytes 4-7/16\r\n\r\nHTTP/2 200\r\n\r\n",
        )
        .unwrap();
        assert_eq!(headers(&h), (200, String::new()));
    }
    #[test]
    fn resume_complete_pieces_in_order_and_clear_only_this_version() {
        let bytes = b"Uneven segment length";
        let (release, tmp, cache) = fixture(bytes.len() as u64);
        let mut last = 0;
        for slot in 0..PIECES {
            let (start, end) = chunk(release.bytes, slot);
            assert_eq!(start, last);
            fs::write(piece(&cache, slot), &bytes[start as usize..end as usize]).unwrap();
            assert_eq!(release.downloaded(&cache), end);
            last = end;
        }
        assert_eq!(last, release.bytes);
        let stop = AtomicBool::new(true);
        let transfer = Transfer {
            release: &release,
            cache: &cache,
            stage: &tmp.0,
            stop: &stop,
            serial: AtomicBool::new(false),
        };
        assert!(transfer.run(Connections::Four).is_err());
        assert_eq!(release.downloaded(&cache), release.bytes);
        stop.store(false, Ordering::Relaxed);
        let file = transfer.run(Connections::One).unwrap();
        assert_eq!(fs::read(&file).unwrap(), bytes);
        let mut other = release.clone();
        other.hash = "1".repeat(64);
        let other_dir = other.progress_dir(&tmp.0);
        fs::create_dir(&other_dir).unwrap();
        fs::write(piece(&other_dir, 0), b"other").unwrap();
        release.discard(&tmp.0).unwrap();
        assert!(!cache.exists());
        assert_eq!(other.downloaded(&other_dir), 5);
        assert!(file.exists());
    }
    #[test]
    fn invalid_cached_archive_is_discarded_before_install() {
        let (release, tmp, cache) = fixture(3);
        fs::write(piece(&cache, PIECES), b"bad").unwrap();
        assert!(release
            .install(&tmp.0, &cache, &AtomicBool::new(false), Connections::Two)
            .unwrap_err()
            .contains("SHA-256"));
        assert!(!cache.exists());
        assert!(release.kind.installed(&tmp.0).is_empty());
    }
}
