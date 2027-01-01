//! ZIP / 7z / RAR read-only libarchive reader. Never delegate path creation to archive entries.
mod password;
mod seven;
pub use password::{Answer, Passwords, Secret};

enum Failure {
    Password,
    Seven,
    Other(String),
}
impl From<String> for Failure {
    fn from(value: String) -> Self {
        Self::Other(value)
    }
}
impl From<&str> for Failure {
    fn from(value: &str) -> Self {
        Self::Other(value.to_owned())
    }
}
impl Failure {
    fn message(self) -> String {
        match self {
            Self::Other(s) => s,
            Self::Password | Self::Seven => "不支持加密的运行环境安装包。".into(),
        }
    }
}
type ReadResult<T> = Result<T, Failure>;
use crate::model::{err, Res};
use libc::{c_char, c_int, c_void, mode_t};
use std::{
    ffi::{CStr, CString, OsString},
    fs,
    io::Write,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};

#[link(name = "archive")]
unsafe extern "C" {
    fn archive_read_support_format_tar(a: *mut c_void) -> c_int;
    fn archive_read_support_filter_gzip(a: *mut c_void) -> c_int;
    fn archive_read_support_filter_xz(a: *mut c_void) -> c_int;
    fn archive_read_support_filter_zstd(a: *mut c_void) -> c_int;
    fn archive_read_support_filter_bzip2(a: *mut c_void) -> c_int;
    fn archive_entry_symlink(e: *mut c_void) -> *const c_char;
    fn archive_read_add_passphrase(a: *mut c_void, password: *const c_char) -> c_int;
    fn archive_format(a: *mut c_void) -> c_int;
    fn archive_read_new() -> *mut c_void;
    fn archive_read_support_format_zip(a: *mut c_void) -> c_int;
    fn archive_read_support_format_7zip(a: *mut c_void) -> c_int;
    fn archive_read_support_format_rar(a: *mut c_void) -> c_int;
    fn archive_read_support_format_rar5(a: *mut c_void) -> c_int;
    fn archive_entry_is_encrypted(e: *mut c_void) -> c_int;
    fn archive_entry_size(e: *mut c_void) -> i64;
    fn archive_read_open_filename(a: *mut c_void, name: *const c_char, block: usize) -> c_int;
    fn archive_read_next_header(a: *mut c_void, entry: *mut *mut c_void) -> c_int;
    fn archive_read_data(a: *mut c_void, buf: *mut c_void, len: usize) -> isize;
    fn archive_entry_pathname(e: *mut c_void) -> *const c_char;
    fn archive_entry_filetype(e: *mut c_void) -> mode_t;
    fn archive_entry_hardlink(e: *mut c_void) -> *const c_char;
    fn archive_entry_perm(e: *mut c_void) -> mode_t;
    fn archive_error_string(a: *mut c_void) -> *const c_char;
    fn archive_read_free(a: *mut c_void) -> c_int;
}
struct Reader(*mut c_void);
impl Drop for Reader {
    fn drop(&mut self) {
        unsafe {
            archive_read_free(self.0);
        }
    }
}
impl Reader {
    fn error(&self, runner: bool) -> Failure {
        // SAFETY: the reader lives for the entire string copy.
        unsafe {
            let p = archive_error_string(self.0);
            if p.is_null() {
                "压缩包损坏或格式不支持".into()
            } else {
                let msg = CStr::from_ptr(p).to_string_lossy();
                let lower = msg.to_ascii_lowercase();
                if lower.contains("passphrase") || lower.contains("wrong password") {
                    Failure::Password
                } else if (lower.contains("encrypt") && !lower.contains("unencrypted"))
                    || lower.contains("rar solid archive support unavailable")
                    // libarchive 3.8 can reject a valid BCJ2 + AES folder before
                    // reporting encrypted entries. Let 7-Zip verify game archives
                    // independently. Never retry our path, size or write errors.
                    || (!runner && lower.trim() == "damaged 7-zip archive")
                {
                    Failure::Seven
                } else {
                    Failure::Other(format!("解压失败，{msg}"))
                }
            }
        }
    }
}
pub struct Staging {
    pub path: PathBuf,
    kept: bool,
    identity: (u64, u64),
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.kept && self.current() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
impl Staging {
    pub(crate) fn track(path: PathBuf) -> Res<Self> {
        let m = path.symlink_metadata().map_err(err)?;
        if !m.is_dir() {
            return Err("临时目录已更改。".into());
        }
        Ok(Self {
            path,
            kept: false,
            identity: (m.dev(), m.ino()),
        })
    }
    pub(crate) fn current(&self) -> bool {
        self.path
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && self.identity == (m.dev(), m.ino()))
    }
    pub fn keep(&mut self) {
        self.kept = true
    }
}
fn relative(raw: impl AsRef<[u8]>) -> Res<PathBuf> {
    // Unix names can contain non-UTF-8 bytes. Check the exact bytes that will
    // be written so normalization cannot hide separators or merge two names.
    let mut bytes = raw.as_ref().to_vec();
    for byte in &mut bytes {
        if *byte == b'\\' {
            *byte = b'/';
        }
    }
    let path = PathBuf::from(OsString::from_vec(bytes));
    if path.is_absolute()
        || path
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|b| matches!(b, 0 | b':'))
        || path.as_os_str().is_empty()
        || path
            .components()
            .any(|c| !matches!(c, Component::CurDir | Component::Normal(_)))
    {
        return Err(format!("拒绝压缩包中的不安全路径 {}", path.display()));
    }
    Ok(path)
}
pub(crate) fn staging(file: &Path, base: &Path, managed: bool) -> Res<Staging> {
    if !base.is_absolute() {
        return Err("解压目录需要绝对路径。".into());
    }
    if !managed {
        fs::create_dir_all(base).map_err(err)?;
    }
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let dest = if managed {
        base.join(format!(".starisle-import-{}", uuid::Uuid::new_v4()))
    } else {
        base.join(format!(
            "{}-{}",
            stem.chars().take(45).collect::<String>(),
            uuid::Uuid::new_v4().simple()
        ))
    };
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dest)
        .map_err(err)?;
    Staging::track(dest)
}
// libarchive decodes file names through the C locale. Use UTF-8 on just
// this worker, including when called outside a running GTK application.
struct Utf8Locale {
    active: libc::locale_t,
    previous: libc::locale_t,
}
impl Utf8Locale {
    fn enter() -> Option<Self> {
        // SAFETY: a new locale is owned by this guard until the thread is reset.
        unsafe {
            let active = libc::newlocale(
                libc::LC_CTYPE_MASK,
                c"C.UTF-8".as_ptr(),
                std::ptr::null_mut(),
            );
            if active.is_null() {
                return None;
            }
            let previous = libc::uselocale(active);
            if previous.is_null() {
                libc::freelocale(active);
                return None;
            }
            Some(Self { active, previous })
        }
    }
}
impl Drop for Utf8Locale {
    fn drop(&mut self) {
        // SAFETY: this thread-local guard cannot be sent to another thread.
        unsafe {
            libc::uselocale(self.previous);
            libc::freelocale(self.active)
        }
    }
}
// One extraction budget covers an outer package and all selected inner
// packages. Failed password attempts never commit a debit.
#[derive(Clone, Copy)]
pub(crate) struct Budget {
    bytes: u64,
    entries: usize,
}
#[test]
fn outer_and_inner_archives_share_limits_and_failed_debits_do_not_count() {
    let mut budget = Budget::default();
    assert!(budget.debit(199_999, (128 << 30) - 3).is_ok());
    assert!(budget.debit(2, 3).is_err());
    assert!(budget.debit(1, 4).is_err());
    assert!(budget.debit(1, 3).is_ok());
    assert!(budget.debit(0, 1).is_err());
    assert!(budget.debit(1, 0).is_err());
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            bytes: 128 << 30,
            entries: 200_000,
        }
    }
}
impl Budget {
    fn debit(&mut self, entries: usize, bytes: u64) -> ReadResult<()> {
        let entries = self
            .entries
            .checked_sub(entries)
            .ok_or("压缩包累计条目超过 20 万。")?;
        let bytes = self
            .bytes
            .checked_sub(bytes)
            .ok_or("累计解压数据超过 128 GiB 限制。")?;
        *self = Self { entries, bytes };
        Ok(())
    }
}

// Runner archives have relative links. Defer creating every link until all writes
// have finished. The game extraction path still rejects all links.
pub fn proton(file: &Path, dir: &Path) -> Res<()> {
    unpack(file, Some(dir), true, None, &mut Budget::default())
        .map(|_| ())
        .map_err(Failure::message)
}
fn unpack(
    file: &Path,
    dest: Option<&Path>,
    runner: bool,
    password: Option<&Secret>,
    budget: &mut Budget,
) -> ReadResult<Vec<(PathBuf, bool)>> {
    let max = if runner { 16 << 30 } else { budget.bytes };
    let too_large = if runner {
        "解压数据超过 16 GiB 限制。"
    } else {
        "累计解压数据超过 128 GiB 限制。"
    };
    let mut links: Vec<(PathBuf, PathBuf, bool)> = vec![];
    let mut found = vec![];
    let _locale = Utf8Locale::enter();
    let mut declared = 0u64;
    let name = CString::new(file.as_os_str().as_bytes()).map_err(err)?;
    // SAFETY: Reader owns the opaque handle. Each entry and its strings are
    // consumed before advancing the reader. The buffer length is passed exactly.
    unsafe {
        let handle = archive_read_new();
        if handle.is_null() {
            return Err("无法初始化 libarchive".into());
        }
        let r = Reader(handle);
        if runner {
            archive_read_support_filter_gzip(handle);
            archive_read_support_filter_bzip2(handle);
            archive_read_support_filter_xz(handle);
            archive_read_support_filter_zstd(handle);
            archive_read_support_format_tar(handle);
        }
        archive_read_support_format_zip(handle);
        archive_read_support_format_7zip(handle);
        archive_read_support_format_rar(handle);
        archive_read_support_format_rar5(handle);
        if let Some(secret) = password {
            // Secret owns a NUL-terminated buffer until the reader has been freed.
            if archive_read_add_passphrase(handle, secret.bytes().as_ptr().cast()) != 0 {
                return Err(r.error(runner));
            }
        }
        if archive_read_open_filename(handle, name.as_ptr(), 65536) != 0 {
            return Err(r.error(runner));
        }
        let mut buffer = vec![0u8; 128 * 1024];
        let mut total = 0u64;
        for count in 0..=budget.entries {
            let mut ent = std::ptr::null_mut();
            match archive_read_next_header(handle, &mut ent) {
                1 => {
                    budget.debit(count, total.max(declared))?;
                    if let Some(dir) = dest {
                        links.sort_by_key(|l| !l.2);
                        for (path, target, hard) in links {
                            fs::create_dir_all(path.parent().ok_or("链接路径无效")?)
                                .map_err(err)?;
                            if hard {
                                let src = dir.join(target);
                                if !src.symlink_metadata().is_ok_and(|m| m.is_file()) {
                                    return Err("硬链接目标无效".into());
                                }
                                fs::hard_link(src, path).map_err(err)?;
                            } else {
                                std::os::unix::fs::symlink(target, path).map_err(err)?;
                            }
                        }
                    }
                    return Ok(found);
                }
                0 if count == budget.entries => return Err("压缩包累计条目超过 20 万。".into()),
                0 if !ent.is_null() => {}
                _ => return Err(r.error(runner)),
            }
            let raw = archive_entry_pathname(ent);
            if raw.is_null() {
                return Err("压缩包内有无法识别的路径。".into());
            }
            let rel = relative(
                CStr::from_ptr(raw)
                    .to_str()
                    .map_err(|_| "文件名编码不支持，请先用解压工具解压。")?,
            )?;
            let hard = archive_entry_hardlink(ent);
            let sym = archive_entry_symlink(ent);
            if !hard.is_null() || !sym.is_null() {
                if !runner {
                    return Err("压缩包包含链接，请检查后手动导入。".into());
                }
                let target = PathBuf::from(
                    CStr::from_ptr(if hard.is_null() { sym } else { hard })
                        .to_str()
                        .map_err(err)?,
                );
                if target.is_absolute()
                    || target.as_os_str().is_empty()
                    || (!hard.is_null() && target.components().any(|x| x == Component::ParentDir))
                {
                    return Err("压缩包的链接指向外部。".into());
                }
                let mut depth = rel
                    .parent()
                    .ok_or("无效链接")?
                    .components()
                    .filter(|c| matches!(c, Component::Normal(_)))
                    .count();
                for c in target.components() {
                    match c {
                        Component::ParentDir => depth = depth.checked_sub(1).ok_or("链接越界")?,
                        Component::Normal(_) => depth += 1,
                        _ => {}
                    }
                }
                links.push((
                    dest.ok_or("需要安装目录")?.join(rel),
                    target,
                    !hard.is_null(),
                ));
                continue;
            }
            if archive_entry_is_encrypted(ent) > 0 {
                if runner {
                    return Err(Failure::Password);
                }
                // Plaintext member names are enough for the preview. Ask only
                // when a selected archive needs to be expanded.
                if dest.is_some() {
                    const FORMAT_ZIP: c_int = 0x50000;
                    if archive_format(handle) & 0xff0000 != FORMAT_ZIP {
                        return Err(Failure::Seven);
                    }
                    if password.is_none() {
                        return Err(Failure::Password);
                    }
                }
            }
            declared = declared.saturating_add(archive_entry_size(ent).max(0) as u64);
            if declared > max {
                return Err(too_large.into());
            }
            let rel: PathBuf = rel
                .components()
                .filter(|v| matches!(v, Component::Normal(_)))
                .collect();
            let path = dest.map(|d| d.join(&rel));
            match archive_entry_filetype(ent) {
                libc::S_IFDIR => {
                    if let Some(path) = path {
                        fs::create_dir_all(path).map_err(err)?;
                    }
                    continue;
                }
                libc::S_IFREG => {}
                _ => return Err("压缩包包含链接或特殊文件，请检查后手动导入。".into()),
            }
            let Some(path) = path else {
                found.push((rel, archive_entry_perm(ent) & 0o111 != 0));
                continue;
            };
            fs::create_dir_all(path.parent().ok_or("无效的文件路径")?).map_err(err)?;
            let mut f = fs::File::create_new(&path).map_err(err)?;
            loop {
                let n = archive_read_data(handle, buffer.as_mut_ptr().cast(), buffer.len());
                if n < 0 {
                    return Err(r.error(runner));
                }
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > max {
                    return Err(too_large.into());
                }
                f.write_all(&buffer[..n as usize]).map_err(err)?;
            }
            if archive_entry_perm(ent) & 0o111 != 0 {
                f.set_permissions(fs::Permissions::from_mode(0o700))
                    .map_err(err)?
            }
        }
    }
    Err("压缩包条目过多。".into())
}
#[test]
fn traversal() {
    for p in ["/tmp/x", "a/../b", "..\\x", "C:\\abc", ""] {
        assert!(relative(p).is_err())
    }
    assert!(relative("./素材/测试.txt").is_ok());
}
