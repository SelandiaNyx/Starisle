//! libarchive cannot decode some encrypted headers or 7z/RAR data. Run 7-Zip
//! only as a decoder. Paths, writes, limits and cleanup stay inside Starisle.
use super::{relative, Failure, ReadResult, Secret};
use crate::model::err;
use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
};
const MAX_BYTES: u64 = 128 << 30;
const MAX_LIST: u64 = 128 << 20;

fn decoder<T>(
    file: &Path,
    key: Option<&Secret>,
    list: bool,
    consume: impl FnOnce(&mut ChildStdout) -> ReadResult<T>,
) -> ReadResult<T> {
    let binary = ["7zz", "7z"]
        .iter()
        .find_map(|n| crate::launch::find(n))
        .ok_or("内置解压器无法读取此压缩包。请安装 7-Zip（7z 或 7zz）后重试。")?;
    let mut cmd = Command::new(binary);
    if list {
        cmd.args(["l", "-slt", "-ba"]);
    } else {
        cmd.args(["x", "-so", "-y"]);
    }
    let mut child = cmd
        .args(["-sccUTF-8", "-bsp0", "-bse2", "--"])
        .arg(file)
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(err)?;
    // Passwords go only to stdin, never in process arguments, logs or env.
    if let (Some(mut input), Some(key)) = (child.stdin.take(), key) {
        let _ = input
            .write_all(key.bytes())
            .and_then(|_| input.write_all(b"\n"));
    }
    let mut stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut msg = Vec::new();
        let _ = (&mut stderr).take(16384).read_to_end(&mut msg);
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        String::from_utf8_lossy(&msg).to_ascii_lowercase()
    });
    let result = consume(&mut child.stdout.take().unwrap());
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(err)?;
    let msg = errors.join().unwrap_or_default();
    if msg.contains("wrong password") || msg.contains("incorrect password") {
        return Err(Failure::Password);
    }
    if !status.success() && result.is_ok() {
        return Err("7-Zip 读取失败，请检查压缩包是否损坏、缺少分卷或格式不受支持。".into());
    }
    result
}

struct Member {
    path: PathBuf,
    size: u64,
    directory: bool,
    exec: bool,
    encrypted: bool,
    crc: Option<u32>,
}
fn manifest(raw: impl AsRef<[u8]>) -> ReadResult<Vec<Member>> {
    let mut members = Vec::new();
    let mut total = 0u64;
    let mut count = 0;
    // Even with -sccUTF-8, Unix 7-Zip can emit raw filename bytes. Parse
    // metadata as text, but never round-trip a path through lossy Unicode.
    let mut lines = raw.as_ref().split(|&b| b == b'\n');
    while let Some(first) = lines.find(|line| !line.is_empty()) {
        if count == 0 && first == b"Enter password:" {
            continue;
        }
        count += 1;
        if count > 200000 {
            return Err("压缩包条目过多。".into());
        }
        let mut fields = std::collections::HashMap::new();
        let mut path = None;
        for line in std::iter::once(first).chain(lines.by_ref().take_while(|l| !l.is_empty())) {
            if let Some(value) = line.strip_prefix(b"Path = ") {
                if path.replace(relative(value)?).is_some() {
                    return Err("压缩包目录存在重复字段。".into());
                }
                continue;
            }
            let line = std::str::from_utf8(line).map_err(|_| "无法识别压缩包清单字段。")?;
            let (name, value) = line.split_once(" = ").ok_or("无法安全识别压缩包文件名。")?;
            if fields.insert(name, value).is_some() {
                return Err("压缩包目录存在重复字段。".into());
            }
        }
        let get = |k: &str| fields.get(k).copied().unwrap_or_default();
        let path = path.ok_or("压缩包中文件名为空。")?;
        let path: PathBuf = path
            .components()
            .filter(|v| matches!(v, std::path::Component::Normal(_)))
            .collect();
        let size = get("Size")
            .parse::<u64>()
            .map_err(|_| "无法确认文件大小。")?;
        let attr = get("Attributes");
        let mode = attr.split_ascii_whitespace().find(|s| {
            s.len() >= 10
                && s.is_ascii()
                && s.as_bytes()[1..10].iter().all(|b| b"rwxstST-".contains(b))
        });
        if [
            "Symbolic Link",
            "Hard Link",
            "Copy Link",
            "Link",
            "Reparse Point",
            "Alternate Stream",
        ]
        .iter()
        .any(|k| !matches!(get(k), "" | "-"))
            || mode.is_some_and(|s| !s.starts_with(['-', 'd']))
        {
            return Err("压缩包包含链接或特殊文件，请检查后手动导入。".into());
        }
        let directory = get("Folder") == "+"
            || attr.starts_with('D')
            || mode.is_some_and(|s| s.starts_with('d'));
        if directory && size != 0 {
            return Err("压缩包目录大小异常。".into());
        }
        if directory && path.as_os_str().is_empty() {
            continue;
        }
        if path.as_os_str().is_empty() {
            return Err("压缩包中文件名为空。".into());
        }
        total = total.saturating_add(size);
        if total > MAX_BYTES {
            return Err("解压数据超过 128 GiB 限制。".into());
        }
        let exec = mode.is_some_and(|s| s.contains('x'));
        let crc = match get("CRC") {
            "" => None,
            v => Some(u32::from_str_radix(v, 16).map_err(|_| "压缩包校验信息无效。")?),
        };
        members.push(Member {
            path,
            size,
            directory,
            exec,
            encrypted: get("Encrypted") == "+",
            crc,
        })
    }
    Ok(members)
}

fn write_files(dir: &Path, members: &[Member], stream: &mut impl Read) -> ReadResult<()> {
    let mut buf = vec![0u8; 128 * 1024];
    for member in members {
        let path = dir.join(&member.path);
        if member.directory {
            fs::create_dir_all(path).map_err(err)?;
            continue;
        }
        fs::create_dir_all(path.parent().ok_or("无效路径")?).map_err(err)?;
        let mut out = File::create_new(path).map_err(err)?;
        let mut left = member.size;
        let mut hash = crc32fast::Hasher::new();
        while left != 0 {
            let n = left.min(buf.len() as u64) as usize;
            stream
                .read_exact(&mut buf[..n])
                .map_err(|_| "解压数据不完整。")?;
            out.write_all(&buf[..n]).map_err(err)?;
            hash.update(&buf[..n]);
            left -= n as u64;
        }
        if member.crc.is_some_and(|v| v != hash.finalize()) {
            return Err("解压内容校验失败。".into());
        }
        if member.exec {
            out.set_permissions(Permissions::from_mode(0o700))
                .map_err(err)?;
        }
    }
    if stream.read(&mut buf[..1]).map_err(err)? != 0 {
        return Err("压缩包实际大小和目录不符。".into());
    }
    Ok(())
}
pub(super) fn unpack(
    file: &Path,
    dir: Option<&Path>,
    password: Option<&Secret>,
    budget: &mut super::Budget,
) -> ReadResult<Vec<(PathBuf, bool)>> {
    let list = decoder(file, password, true, |stream| {
        let mut bytes = Vec::new();
        stream
            .take(MAX_LIST + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        if bytes.len() as u64 > MAX_LIST {
            return Err("压缩包文件清单过大。".into());
        }
        if password.is_none()
            && bytes
                .strip_prefix(b"\n")
                .unwrap_or(&bytes)
                .starts_with(b"Enter password:")
        {
            return Err(Failure::Password);
        }
        Ok(bytes)
    })?;
    let members = manifest(&list)?;
    budget.debit(members.len(), members.iter().map(|m| m.size).sum())?;
    if let Some(dir) = dir {
        if password.is_none() && members.iter().any(|m| m.encrypted) {
            return Err(Failure::Password);
        }
        decoder(file, password, false, |stream| {
            write_files(dir, &members, stream)
        })?;
        Ok(vec![])
    } else {
        Ok(members
            .into_iter()
            .filter(|m| !m.directory)
            .map(|m| (m.path, m.exec))
            .collect())
    }
}

#[test]
fn manifest_rejects_unsafe_paths_links_and_excessive_sizes() {
    assert!(manifest(b"Path = \xff\\..\\outside\nSize = 0").is_err());
    assert!(manifest(b"Path = \0bad\nSize = 0").is_err());
    assert!(manifest(b"Path = a\nPath = b\nSize = 0").is_err());
    assert!(manifest(b"Path = \xfe\nSize = 1\nLink = other").is_err());
    for raw in [
        "Path = ../outside\nSize = 4",
        "Path = game\nSize = 2\nAttributes = A lrwxrwxrwx",
        "Path = game\nSize = 0\nHard Link = target",
        "Path = game\nSize = 0\nCopy Link = elsewhere",
        "Path = game\nSize = 3\nSize = 1",
        "Path = game\nSize = 137438953473",
        "Path = game\nSize = 3\nFolder = +",
    ] {
        assert!(manifest(raw).is_err(), "{raw}")
    }
    assert!(manifest("Path = demo/data\nSize = 0\nAttributes = D drwxr-xr-x\n\nPath = demo/start.sh\nSize = 12\nAttributes = A -rwxr-xr-x").is_ok())
}
