//! Launcher releases use a fixed origin, independent of game and runner mirrors.
use crate::model::{err, Res};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES: &str = "https://github.com/SelandiaNyx/Starisle/releases";
const API: &str = "https://api.github.com/repos/SelandiaNyx/Starisle/releases/latest";
const ORIGIN: &str = "git@github.com:SelandiaNyx/Starisle.git";
const CHANNEL: &str = "refs/heads/updates/linux-x86_64/v";
const MAX: u64 = 64 * 1024 * 1024;

fn version(s: &str) -> Option<[u32; 3]> {
    let mut result = [0; 3];
    let mut fields = s.split('.');
    for n in &mut result {
        let part = fields.next()?;
        *n = part.parse().ok()?;
        if n.to_string() != part {
            return None;
        }
    }
    fields.next().is_none().then_some(result)
}

pub fn newer(number: &str) -> bool {
    version(number) > version(CURRENT)
}

fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Clone)]
enum Source {
    Https { digest: String, size: u64 },
    Ssh(String),
}
#[derive(Clone)]
pub struct Release {
    pub number: String,
    source: Source,
    pub package: bool,
}
fn asset(number: &str, package: bool) -> String {
    if package {
        format!("starisle-{number}-1-x86_64.pkg.tar.zst")
    } else {
        format!("Starisle-{number}-linux-x86_64.tar.gz")
    }
}
fn url(number: &str, package: bool) -> String {
    format!("{RELEASES}/download/v{number}/{}", asset(number, package))
}
impl Release {
    pub fn newer(&self) -> bool {
        newer(&self.number)
    }
    pub fn channel(&self) -> &'static str {
        match self.source {
            Source::Https { .. } => "GitHub Releases",
            Source::Ssh(_) => "GitHub · SSH",
        }
    }
}

fn public(json: &[u8], package: bool) -> Res<Release> {
    let doc: serde_json::Value =
        serde_json::from_slice(json).map_err(|_| "无法解析 GitHub 发布信息")?;
    let number = doc["tag_name"]
        .as_str()
        .and_then(|s| s.strip_prefix('v'))
        .filter(|s| version(s).is_some())
        .ok_or("无效的星屿版本号")?;
    if doc["draft"] != false || doc["prerelease"] != false {
        return Err("仅支持正式版".into());
    }
    let item = doc["assets"]
        .as_array()
        .and_then(|list| list.iter().find(|a| a["name"] == asset(number, package)))
        .ok_or("发布页尚未提供对应的 Linux 安装包")?;
    if item["browser_download_url"] != url(number, package) {
        return Err("安装包地址与官方发布地址不符".into());
    }
    let digest = item["digest"]
        .as_str()
        .and_then(|s| s.strip_prefix("sha256:"))
        .filter(|s| hex(s, 64))
        .ok_or("发布页缺少 SHA-256 校验值")?
        .to_ascii_lowercase();
    let size = item["size"]
        .as_u64()
        .filter(|n| (1..=MAX).contains(n))
        .ok_or("安装包大小异常")?;
    Ok(Release {
        number: number.into(),
        package,
        source: Source::Https { digest, size },
    })
}
fn private(refs: &str, package: bool) -> Res<Release> {
    refs.lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            let number = name.strip_prefix(CHANNEL)?;
            if !hex(id, 40) {
                return None;
            }
            Some((
                version(number)?,
                Release {
                    number: number.into(),
                    package,
                    source: Source::Ssh(id.into()),
                },
            ))
        })
        .max_by_key(|(v, _)| *v)
        .map(|(_, r)| r)
        .ok_or("GitHub 仓库暂时没有适用的正式版更新包".into())
}

fn curl(url: &str, size: u64, seconds: &str) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--max-redirs",
        "4",
        "--fail",
        "--silent",
        "--connect-timeout",
        "8",
        "--max-time",
        seconds,
        "--max-filesize",
        &size.to_string(),
        url,
    ]);
    cmd
}
fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.args([
        "--kill-after=5",
        if dir == Path::new("/") { "35" } else { "180" },
        "git",
    ]);
    cmd.current_dir(dir)
        .env_remove("GIT_DIR").env_remove("GIT_WORK_TREE")
        .env("GIT_TERMINAL_PROMPT","0")
        .env("GIT_SSH_COMMAND","ssh -o BatchMode=yes -o StrictHostKeyChecking=yes -o ConnectTimeout=10 -o ServerAliveInterval=10 -o ServerAliveCountMax=3")
        .args(["-c","protocol.allow=never","-c","protocol.ssh.allow=always","-c","core.hooksPath=/dev/null"]);
    cmd
}
// Bound reads even for malformed manifests or archive members.
fn read(cmd: &mut Command, limit: u64) -> Res<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let mut buf = Vec::new();
    let result = child
        .stdout
        .take()
        .unwrap()
        .take(limit + 1)
        .read_to_end(&mut buf);
    if result.is_err() || buf.len() as u64 > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err("更新数据不完整或过大".into());
    }
    if !child.wait().map_err(err)?.success() {
        return Err("读取更新数据失败".into());
    }
    Ok(buf)
}
pub fn check() -> Res<Release> {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return Err("当前仅提供 Linux x86_64 安装包".into());
    }
    let package = managed(&std::env::current_exe().map_err(err)?);
    let limit = 2 * 1024 * 1024;
    if let Ok(data) = read(&mut curl(API, limit, "15"), limit) {
        return public(&data, package);
    }
    let refs = read(
        git(Path::new("/")).args(["ls-remote", "--refs", ORIGIN, &format!("{CHANNEL}*")]),
        limit,
    )
    .map_err(|_| "无法连接 GitHub。私有仓库需要已配置的 Git、SSH 和仓库读取权限。")?;
    private(&String::from_utf8_lossy(&refs), package)
}

struct Temp(PathBuf);
impl Temp {
    fn new(root: &Path) -> Res<Self> {
        let path = root.join(format!(".starisle-update-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(err)?;
        Ok(Self(path))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sha(path: &Path) -> Res<String> {
    let out = Command::new("sha256sum")
        .stdin(File::open(path).map_err(err)?)
        .output()
        .map_err(err)?;
    let s = String::from_utf8_lossy(&out.stdout);
    let digest = s.split_whitespace().next().unwrap_or("");
    if !out.status.success() || !hex(digest, 64) {
        return Err("无法计算文件的 SHA-256".into());
    }
    Ok(digest.into())
}
fn expected(sums: &str, name: &str) -> Res<String> {
    let mut found = sums
        .lines()
        .filter_map(|s| s.split_once("  "))
        .filter(|(_, file)| *file == name);
    match (found.next(), found.next()) {
        (Some((hash, _)), None) if hex(hash, 64) => Ok(hash.to_ascii_lowercase()),
        _ => Err("安装包校验清单无效".into()),
    }
}

fn download(r: &Release, temp: &Path) -> Res<PathBuf> {
    let name = asset(&r.number, r.package);
    let file = temp.join(&name);
    let digest = match &r.source {
        Source::Https { digest, size } => {
            let status = curl(&url(&r.number, r.package), *size, "180")
                .stdout(File::create_new(&file).map_err(err)?)
                .stdin(Stdio::null())
                .status()
                .map_err(err)?;
            if !status.success() || fs::metadata(&file).map_err(err)?.len() != *size {
                return Err("下载未完成，请检查网络后重试。".into());
            }
            digest.clone()
        }
        Source::Ssh(pin) => {
            let repo = temp.join("repo");
            fs::create_dir(&repo).map_err(err)?;
            read(git(&repo).args(["init", "--bare", "--quiet"]), 8192)?;
            read(
                git(&repo).args([
                    "fetch",
                    "--quiet",
                    "--no-tags",
                    "--depth=1",
                    ORIGIN,
                    &format!("{CHANNEL}{}", r.number),
                ]),
                8192,
            )
            .map_err(|_| "无法通过 SSH 下载更新包，请检查网络和仓库权限。")?;
            let id = read(git(&repo).args(["rev-parse", "FETCH_HEAD"]), 128)?;
            if String::from_utf8_lossy(&id).trim() != pin {
                return Err("发布内容已变化，请重新检查更新。".into());
            }
            let blob = |name: &str, max| {
                read(
                    git(&repo).args(["cat-file", "blob", &format!("FETCH_HEAD:{name}")]),
                    max,
                )
            };
            let digest = expected(&String::from_utf8_lossy(&blob("SHA256SUMS", 16384)?), &name)?;
            fs::write(&file, blob(&name, MAX)?).map_err(err)?;
            digest
        }
    };
    if sha(&file)? != digest {
        return Err("安装包 SHA-256 校验失败，已取消安装。".into());
    }
    Ok(file)
}

fn managed(path: &Path) -> bool {
    ["/usr", "/bin", "/opt", "/app"]
        .iter()
        .any(|root| path.starts_with(root))
        || path.file_name().is_none_or(|n| n != "starisle")
        || !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.uid() == unsafe { libc::geteuid() })
}
pub fn system_install() -> bool {
    std::env::current_exe().map_or(true, |p| managed(&p))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Record {
    version: String,
    sha256: String,
}
fn record(dir: &Path) -> Res<Record> {
    let info = dir.join("record.json");
    let bin = dir.join("starisle");
    if !dir
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0 && m.uid() == unsafe { libc::geteuid() })
        || !info
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() < 4096)
        || !bin
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= MAX)
        || fs::read_dir(dir).map_err(err)?.count() != 2
    {
        return Err("备份目录异常，已停止操作。".into());
    }
    let r: Record = serde_json::from_slice(&fs::read(info).map_err(err)?).map_err(err)?;
    if version(&r.version).is_none() || !hex(&r.sha256, 64) {
        return Err("无法验证旧版信息".into());
    }
    Ok(r)
}
pub fn previous() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    if managed(&exe) {
        return None;
    }
    let old = record(&exe.with_file_name(".starisle-rollback")).ok()?;
    (old.version != CURRENT).then_some(old.version)
}

fn write_program(path: &Path, bytes: &[u8], number: &str) -> Res<()> {
    if !bytes.starts_with(b"\x7fELF") {
        return Err("更新包内缺少 Linux 启动程序".into());
    }
    fs::write(path, bytes).map_err(err)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(err)?;
    File::open(path).and_then(|f| f.sync_all()).map_err(err)?;
    let out = read(
        Command::new("timeout").arg("10").arg(path).arg("--version"),
        256,
    )
    .map_err(|_| "新程序无法在本机启动，请检查系统依赖。")?;
    if String::from_utf8_lossy(&out).trim() != format!("Starisle {number}") {
        return Err("更新包与目标版本不一致".into());
    }
    Ok(())
}

fn replace(exe: &Path, temp: &Path, bin: &Path, identity: &fs::Metadata) -> Res<()> {
    let old = exe.with_file_name(".starisle-rollback");
    let backup = temp.join("backup");
    let lock = File::open(exe).map_err(err)?;
    lock.try_lock().map_err(|_| "另一个进程正在更新星屿")?;
    let same = || {
        exe.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.dev() == identity.dev() && m.ino() == identity.ino())
    };
    if !same() {
        return Err("启动程序已改变，请重新打开星屿。".into());
    }
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&backup)
        .map_err(err)?;
    let copy = backup.join("starisle");
    fs::copy(exe, &copy).map_err(err)?;
    let saved = Record {
        version: CURRENT.into(),
        sha256: sha(&copy)?,
    };
    if saved.sha256 != sha(exe)? {
        return Err("旧版备份校验失败".into());
    }
    let info = backup.join("record.json");
    fs::write(&info, serde_json::to_vec(&saved).map_err(err)?).map_err(err)?;
    for p in [&copy, &info, &backup] {
        File::open(p).and_then(|f| f.sync_all()).map_err(err)?;
    }
    let existed = old.try_exists().map_err(err)?;
    if existed {
        record(&old)?;
    }
    crate::sharing::rename(
        &backup,
        &old,
        if existed {
            libc::RENAME_EXCHANGE
        } else {
            libc::RENAME_NOREPLACE
        },
    )?;
    if !same() || fs::rename(bin, exe).is_err() {
        if existed {
            crate::sharing::rename(&backup, &old, libc::RENAME_EXCHANGE)?;
        }
        return Err("替换程序失败，请检查目录权限并重新启动。".into());
    }
    let _ = File::open(exe.parent().unwrap()).and_then(|f| f.sync_all());
    Ok(())
}

pub enum Action {
    Update(Release),
    Rollback(String),
}
impl Action {
    pub fn number(&self) -> &str {
        match self {
            Self::Update(r) => &r.number,
            Self::Rollback(n) => n,
        }
    }
    pub fn package(&self) -> bool {
        matches!(self,Self::Update(r) if r.package)
    }
}

pub fn install(action: &Action) -> Res<PathBuf> {
    let exe = std::env::current_exe().map_err(err)?;
    let identity = fs::metadata("/proc/self/exe").map_err(err)?;
    if let Action::Update(r) = action {
        if !r.newer() {
            return Err("没有可安装的新版本".into());
        }
        if r.package {
            let root = gtk::glib::user_cache_dir().join("starisle/updates");
            fs::create_dir_all(&root).map_err(err)?;
            let temp = Temp::new(&root)?;
            let package = download(r, &temp.0)?;
            let dest = root.join(asset(&r.number, true));
            if dest.try_exists().map_err(err)? && sha(&dest)? == sha(&package)? {
                return Ok(dest);
            }
            crate::sharing::rename(&package, &dest, libc::RENAME_NOREPLACE)?;
            return Ok(dest);
        }
    }
    if managed(&exe) {
        return Err("启动程序已经改变或由系统管理，请重新打开星屿。".into());
    }
    let temp = Temp::new(exe.parent().ok_or("未找到安装目录")?)?;
    let bytes = match action {
        Action::Update(r) => {
            let archive = download(r, &temp.0)?;
            read(
                Command::new("bsdtar")
                    .arg("-xOf")
                    .arg(archive)
                    .arg("Starisle/starisle"),
                MAX,
            )?
        }
        Action::Rollback(number) => {
            let dir = exe.with_file_name(".starisle-rollback");
            let old = record(&dir)?;
            let path = dir.join("starisle");
            if number != &old.version || old.sha256 != sha(&path)? {
                return Err("旧版本校验失败，已取消回退。".into());
            }
            fs::read(path).map_err(err)?
        }
    };
    let bin = temp.0.join("starisle");
    write_program(&bin, &bytes, action.number())?;
    replace(&exe, &temp.0, &bin, &identity)?;
    Ok(exe)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_stable_releases_only() {
        for bad in [
            "1.0",
            "1.01.0",
            "v1.2.3",
            "2.3.4-rc1",
            "1.2.3.4",
            "1.2.+3",
            "1.0.0/..",
        ] {
            assert!(version(bad).is_none(), "{bad}");
        }
        let id = "a".repeat(40);
        let refs=format!("{id}\t{CHANNEL}1.9.1\n{id}\t{CHANNEL}1.10.1\n{id}\t{CHANNEL}2.0.0-rc1\nbogus\t{CHANNEL}3.0.0\n{id}\trefs/tags/v4.0.0\n");
        assert_eq!(private(&refs, false).unwrap().number, "1.10.1");
        assert!(private("", true).is_err());
        assert!(!private(&format!("{id}\t{CHANNEL}{CURRENT}"), true)
            .unwrap()
            .newer());
    }
    #[test]
    fn require_official_asset_and_checksum() {
        let name = asset("2.3.0", false);
        let mut doc = serde_json::json!({"tag_name":"v2.3.0","draft":false,"prerelease":false,"assets":[{"name":name,"size":12,"digest":format!("sha256:{}","b".repeat(64)),"browser_download_url":url("2.3.0",false)}]});
        let valid =
            |doc: &serde_json::Value, package| public(doc.to_string().as_bytes(), package).is_ok();
        assert!(valid(&doc, false));
        assert!(!valid(&doc, true));
        for key in ["draft", "prerelease"] {
            doc[key] = true.into();
            assert!(!valid(&doc, false));
            doc[key] = false.into();
        }
        for (key, value) in [
            ("digest", "sha256:abc".into()),
            ("size", 0.into()),
            ("size", (MAX + 1).into()),
            ("browser_download_url", "https://example.com/test".into()),
        ] {
            let mut bad = doc.clone();
            bad["assets"][0][key] = value;
            assert!(!valid(&bad, false))
        }
        let sums = format!("{}  {name}\n", "a".repeat(64));
        assert!(expected(&sums, &name).is_ok());
        assert!(expected(&sums, "other").is_err());
        assert!(expected(&sums.repeat(2), &name).is_err());
    }
    #[test]
    fn replace_preserves_a_verified_previous_program() {
        let root = Temp::new(&std::env::temp_dir()).unwrap();
        let app = root.0.join("starisle");
        let old = root.0.join(".starisle-rollback");
        fs::write(&app, b"first").unwrap();
        let first = app.metadata().unwrap();
        for data in [b"second", b"third!"] {
            let temp = Temp::new(&root.0).unwrap();
            let bin = temp.0.join("starisle");
            fs::write(&bin, data).unwrap();
            let last = sha(&app).unwrap();
            replace(&app, &temp.0, &bin, &app.metadata().unwrap()).unwrap();
            assert_eq!(fs::read(&app).unwrap(), data);
            assert_eq!(record(&old).unwrap().sha256, last);
            assert_eq!(sha(&old.join("starisle")).unwrap(), last);
        }
        let temp = Temp::new(&root.0).unwrap();
        let path = temp.0.join("missing");
        assert!(replace(&app, &temp.0, &path, &first).is_err());
        assert!(replace(&app, &temp.0, &path, &app.metadata().unwrap()).is_err());
        assert_eq!(fs::read(&app).unwrap(), b"third!");
        assert_eq!(fs::read(old.join("starisle")).unwrap(), b"second");
    }
    #[test]
    fn reject_unrelated_files_and_corrupt_binaries() {
        let root = Temp::new(&std::env::temp_dir()).unwrap();
        let app = root.0.join("starisle");
        assert!(write_program(&app, b"invalid", CURRENT).is_err());
        assert!(!app.exists());
        fs::write(&app, b"keep").unwrap();
        let other = root.0.join(".starisle-rollback");
        fs::write(&other, b"unrelated").unwrap();
        let temp = Temp::new(&root.0).unwrap();
        let bin = temp.0.join("starisle");
        fs::write(&bin, b"bad").unwrap();
        assert!(replace(&app, &temp.0, &bin, &app.metadata().unwrap()).is_err());
        assert_eq!(fs::read(other).unwrap(), b"unrelated");
        assert_eq!(fs::read(app).unwrap(), b"keep");
    }
}
