//! ZIP / 7z / RAR read-only libarchive reader. Never delegate path creation to archive entries.
use crate::model::{err, Res};
use libc::{c_char, c_int, c_void, mode_t};
use std::{
    ffi::{CStr, CString},
    fs,
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, PermissionsExt},
    },
    path::{Component, Path, PathBuf},
};

#[link(name = "archive")]
unsafe extern "C" {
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
    fn error(&self) -> String {
        // SAFETY: the reader lives for the entire string copy.
        unsafe {
            let p = archive_error_string(self.0);
            if p.is_null() {
                "压缩包损坏或格式不支持".into()
            } else {
                format!("解压失败，{}", CStr::from_ptr(p).to_string_lossy())
            }
        }
    }
}
pub struct Staging {
    pub path: PathBuf,
    kept: bool,
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
impl Staging {
    pub fn keep(&mut self) {
        self.kept = true
    }
}
fn relative(raw: &str) -> Res<PathBuf> {
    let s = raw.replace('\\', "/");
    let p = Path::new(&s);
    if p.is_absolute()
        || s.contains(':')
        || s.is_empty()
        || p.components()
            .any(|c| !matches!(c, Component::CurDir | Component::Normal(_)))
    {
        return Err(format!("拒绝压缩包中的不安全路径 {raw}"));
    }
    Ok(p.to_owned())
}
pub fn extract(file: &Path, base: &Path) -> Res<Staging> {
    if !base.is_absolute() {
        return Err("解压目录需要绝对路径。".into());
    }
    fs::create_dir_all(base).map_err(err)?;
    let stem = file.file_stem().and_then(|s| s.to_str()).unwrap_or("game");
    let dest = base.join(format!(
        "{}-{}",
        stem.chars().take(45).collect::<String>(),
        uuid::Uuid::new_v4().simple()
    ));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&dest)
        .map_err(err)?;
    let out = Staging {
        path: dest,
        kept: false,
    };
    walk(file, Some(&out.path))?;
    Ok(out)
}
pub fn entries(file: &Path) -> Res<Vec<(PathBuf, bool)>> {
    walk(file, None)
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
fn walk(file: &Path, dest: Option<&Path>) -> Res<Vec<(PathBuf, bool)>> {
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
        archive_read_support_format_zip(handle);
        archive_read_support_format_7zip(handle);
        archive_read_support_format_rar(handle);
        archive_read_support_format_rar5(handle);
        if archive_read_open_filename(handle, name.as_ptr(), 65536) != 0 {
            return Err(r.error());
        }
        let mut buffer = vec![0u8; 128 * 1024];
        let mut total = 0u64;
        for _ in 0..200000 {
            let mut ent = std::ptr::null_mut();
            match archive_read_next_header(handle, &mut ent) {
                1 => return Ok(found),
                0 if !ent.is_null() => {}
                _ => return Err(r.error()),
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
            if !archive_entry_hardlink(ent).is_null() {
                return Err("压缩包包含硬链接，请检查后手动导入。".into());
            }
            if archive_entry_is_encrypted(ent) > 0 {
                return Err("加密压缩包需要先手动解压".into());
            }
            declared = declared.saturating_add(archive_entry_size(ent).max(0) as u64);
            if declared > 128 * 1024 * 1024 * 1024 {
                return Err("解压数据超过 128 GiB 限制。".into());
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
                    return Err(r.error());
                }
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > 128 * 1024 * 1024 * 1024 {
                    return Err("解压数据超过 128 GiB 限制。".into());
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
