//! Explicit, side-by-side installs from a fixed GitHub Releases catalogue.
use crate::{launch, model::*};
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Command,
};
use uuid::Uuid;
pub mod inventory;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Ge,
    UmuProton,
    Dw,
    Em,
    Cachy,
    Wineland,
    Rtsp,
    Wine,
    Staging,
    WineTkg,
    WineProton,
    Umu,
}
pub const ALL: [Kind; 12] = [
    Kind::Ge,
    Kind::UmuProton,
    Kind::Dw,
    Kind::Em,
    Kind::Cachy,
    Kind::Wineland,
    Kind::Rtsp,
    Kind::Wine,
    Kind::Staging,
    Kind::WineTkg,
    Kind::WineProton,
    Kind::Umu,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Family {
    Proton,
    Wine,
    Umu,
}
impl Family {
    pub fn title(self) -> &'static str {
        match self {
            Self::Proton => "Proton",
            Self::Wine => "Wine",
            Self::Umu => "umu-run",
        }
    }
    pub fn entry(self) -> &'static str {
        match self {
            Self::Proton => "proton",
            Self::Wine => "bin/wine",
            Self::Umu => "umu-run",
        }
    }
    pub fn configured(self, c: &Config) -> &str {
        match self {
            Self::Proton => &c.proton,
            Self::Wine => &c.wine,
            Self::Umu => &c.umu,
        }
    }
    pub fn set(self, c: &mut Config, val: String) {
        match self {
            Self::Proton => c.proton = val,
            Self::Wine => c.wine = val,
            Self::Umu => c.umu = val,
        }
    }
    pub fn setting(self, folder: &Path) -> PathBuf {
        if self == Self::Proton {
            folder.to_path_buf()
        } else {
            folder.join(self.entry())
        }
    }
}
impl Kind {
    pub fn family(self) -> Family {
        match self {
            Self::Wine | Self::Staging | Self::WineTkg | Self::WineProton => Family::Wine,
            Self::Umu => Family::Umu,
            _ => Family::Proton,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Ge => "GE-Proton",
            Self::UmuProton => "UMU-Proton",
            Self::Dw => "DW-Proton",
            Self::Em => "Proton-EM",
            Self::Cachy => "Proton-CachyOS",
            Self::Wineland => "Proton-Wineland",
            Self::Rtsp => "Proton-RTSP",
            Self::Wine => "Wine",
            Self::Staging => "Wine-Staging",
            Self::WineTkg => "Wine-Staging-Tkg",
            Self::WineProton => "Wine-Proton",
            Self::Umu => "umu-run",
        }
    }
    pub fn repo(self) -> &'static str {
        match self {
            Self::Ge => "GloriousEggroll/proton-ge-custom",
            Self::UmuProton => "Open-Wine-Components/umu-proton",
            Self::Dw => "dawn-winery/dwproton-mirror",
            Self::Em => "BananaWorks07/Proton",
            Self::Cachy => "CachyOS/proton-cachyos",
            Self::Wineland => "nanomatters/proton-salkim",
            Self::Rtsp => "SpookySkeletons/proton-rtsp",
            Self::Wine | Self::Staging | Self::WineTkg | Self::WineProton => "Kron4ek/Wine-Builds",
            Self::Umu => "Open-Wine-Components/umu-launcher",
        }
    }
    fn entry(self) -> &'static str {
        self.family().entry()
    }
    pub fn folder(self, base: &Path) -> PathBuf {
        base.join("runners").join(self.name())
    }
    pub fn installed(self, root: &Path) -> Vec<PathBuf> {
        let mut paths: Vec<_> = fs::read_dir(self.folder(root))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| {
                f.file_type().is_ok_and(|t| t.is_dir())
                    && !f.file_name().to_string_lossy().starts_with('.')
            })
            .map(|f| f.path())
            .filter(|p| self.valid(p))
            .collect();
        paths.sort_by_cached_key(|p| {
            std::cmp::Reverse(p.metadata().ok().and_then(|m| m.modified().ok()))
        });
        paths
    }
    fn valid(self, p: &Path) -> bool {
        let entry = p.join(self.entry());
        launch::executable(&entry)
            && p.canonicalize()
                .is_ok_and(|dir| entry.canonicalize().is_ok_and(|e| e.starts_with(dir)))
    }
    // One request per upstream, even for the four Wine build variants.
    pub fn fetch(self) -> Res<Vec<Response>> {
        if !cfg!(target_arch = "x86_64") {
            return Err("当前仅提供 x86-64 运行环境。".into());
        }
        let url = format!(
            "https://api.github.com/repos/{}/releases?per_page=30",
            self.repo()
        );
        let raw = request(&url, 8 * 1024 * 1024, None)?;
        serde_json::from_slice(&raw).map_err(err)
    }
    pub fn releases(self, docs: &[Response]) -> Res<Vec<Release>> {
        let mut out = Vec::new();
        let mut reason = "未找到可验证的 x86-64 发布包。".to_string();
        for doc in docs.iter().filter(|d| !d.draft && !d.prerelease) {
            match self.parse_release(doc) {
                Ok(release) => out.push(release),
                Err(e) if e.contains("校验") || e.contains("SHA-256") => reason = e,
                Err(_) => {}
            }
        }
        if out.is_empty() {
            Err(reason)
        } else {
            Ok(out)
        }
    }
    #[cfg(test)]
    fn parse(self, raw: &[u8]) -> Res<Release> {
        self.parse_release(&serde_json::from_slice(raw).map_err(err)?)
    }
    fn parse_release(self, doc: &Response) -> Res<Release> {
        let tag = &doc.tag_name;
        if tag.len() > 96
            || !tag.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
        {
            return Err("版本标签无效。".into());
        }
        let label = match self {
            Self::Wine if !tag.starts_with("proton-") => format!("wine-{tag}"),
            Self::Staging if !tag.starts_with("proton-") => format!("wine-{tag}-staging"),
            Self::WineTkg if !tag.starts_with("proton-") => format!("wine-{tag}-staging-tkg"),
            Self::WineProton if tag.starts_with("proton-") => format!("wine-{tag}"),
            Self::Umu => format!("umu-{tag}"),
            Self::Cachy if tag.starts_with("cachyos-") => format!("proton-{tag}"),
            Self::Wineland if tag.starts_with("wineland-") => format!("proton-{tag}"),
            Self::Em if tag.starts_with("EM-") => format!("proton-{tag}"),
            Self::Dw if tag.starts_with("dwproton-") => tag.clone(),
            Self::Rtsp if tag.starts_with("proton-rtsp-") => tag.clone(),
            Self::UmuProton if tag.starts_with("UMU-Proton-") => tag.clone(),
            Self::Ge if tag.starts_with("GE-Proton") => tag.clone(),
            _ => return Err("不属于此分支。".into()),
        };
        let names = match self {
            Self::Wine | Self::Staging | Self::WineTkg | Self::WineProton => {
                vec![format!("{label}-amd64.tar.xz")]
            }
            Self::Umu => vec![format!("umu-launcher-{tag}-zipapp.tar")],
            Self::Dw | Self::Cachy | Self::Wineland => {
                vec![format!("{label}-x86_64.tar.xz"), format!("{label}.tar.xz")]
            }
            Self::Em => vec![format!("{label}.tar.xz")],
            _ => vec![format!("{label}-x86_64.tar.gz"), format!("{label}.tar.gz")],
        };
        let a = names
            .iter()
            .find_map(|name| doc.assets.iter().find(|a| &a.name == name))
            .ok_or("发布页暂无适用的 x86-64 包。")?;
        let url = format!(
            "https://github.com/{}/releases/download/{tag}/{}",
            self.repo(),
            a.name
        );
        if url != a.browser_download_url || a.size == 0 || a.size > 2 * 1024 * 1024 * 1024 {
            return Err("下载地址或大小校验失败。".into());
        }
        let hash = a
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("缺少 SHA-256，无法安全安装。")?
            .to_ascii_lowercase();
        Ok(Release {
            kind: self,
            label,
            bytes: a.size,
            url,
            hash,
        })
    }
}
#[derive(Deserialize)]
pub struct Response {
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    tag_name: String,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}
#[derive(Clone, Debug)]
pub struct Release {
    pub kind: Kind,
    pub label: String,
    pub bytes: u64,
    url: String,
    hash: String,
}
fn request(url: &str, size: u64, destination: Option<(&Path, &AtomicBool)>) -> Res<Vec<u8>> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "-q",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--max-redirs",
        "5",
        "--fail",
        "--silent",
        "--show-error",
        "--retry",
        "2",
        "--connect-timeout",
        "16",
        "--max-time",
        if destination.is_some() { "2400" } else { "45" },
        "--max-filesize",
        &size.to_string(),
        "--user-agent",
        concat!("Starisle/", env!("CARGO_PKG_VERSION")),
    ]);
    let o = if let Some((path, stop)) = destination {
        let mut download = cmd
            .arg("--output")
            .arg(path)
            .arg(url)
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法调用 curl，{e}"))?;
        while download.try_wait().map_err(err)?.is_none() {
            if stop.load(Ordering::Relaxed) {
                let _ = download.kill();
                let _ = download.wait();
                return Err("下载已取消，未更改已安装的版本。".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(160));
        }
        download.wait_with_output().map_err(err)?
    } else {
        cmd.arg(url)
            .output()
            .map_err(|e| format!("无法调用 curl，{e}"))?
    };
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr)
            .trim()
            .chars()
            .take(250)
            .collect());
    }
    Ok(o.stdout)
}
struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
impl Release {
    pub fn install(&self, root: &Path, progress: &Path, stop: &AtomicBool) -> Res<PathBuf> {
        let base = self.kind.folder(root);
        fs::create_dir_all(&base).map_err(err)?;
        if progress.parent() != Some(base.as_path()) {
            return Err("下载目录无效。".into());
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(progress)
            .map_err(err)?;
        let temp = Stage(progress.to_owned());
        let file = temp.0.join("download");
        request(&self.url, self.bytes, Some((&file, stop)))?;
        if stop.load(Ordering::Relaxed) {
            return Err("下载已取消。".into());
        }
        self.unpack(&base, &file)
    }
    pub fn progress_dir(&self, root: &Path) -> PathBuf {
        self.kind
            .folder(root)
            .join(format!(".tmp-{}", Uuid::new_v4()))
    }
    fn unpack(&self, base: &Path, file: &Path) -> Res<PathBuf> {
        if file.metadata().map_err(err)?.len() != self.bytes {
            return Err("下载长度不符。".into());
        }
        let sha = Command::new("sha256sum")
            .stdin(fs::File::open(file).map_err(err)?)
            .output()
            .map_err(err)?;
        if !sha.status.success()
            || String::from_utf8_lossy(&sha.stdout)
                .split_whitespace()
                .next()
                != Some(&self.hash)
        {
            return Err("下载包 SHA-256 校验失败，原有版本未更改。".into());
        }
        let dest = base.join(&self.label);
        if dest.try_exists().map_err(err)? {
            return Err("该版本的目录已存在，未覆盖。".into());
        }
        let extracted = file.parent().unwrap().join("unpacked");
        fs::create_dir(&extracted).map_err(err)?;
        // Keep libarchive's traversal and symlink protections enabled. Proton
        // relies on internal relative symlinks, so do not flatten its tree.
        let out = Command::new("bsdtar")
            .current_dir(&extracted)
            .args([
                "--no-same-owner",
                "--no-same-permissions",
                "--no-acls",
                "--no-xattrs",
                "-xf",
            ])
            .arg(file)
            .output()
            .map_err(|e| format!("无法运行 bsdtar，{e}"))?;
        if !out.status.success() {
            return Err(format!(
                "解包失败，{}",
                String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(160)
                    .collect::<String>()
            ));
        }
        let mut dirs = fs::read_dir(&extracted)
            .map_err(err)?
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && self.kind.valid(&e.path()));
        let folder = dirs.next().ok_or("包内没有可执行的运行器。")?.path();
        if dirs.next().is_some() {
            return Err("包内存在多个运行器，未安装。".into());
        }
        fs::rename(folder, &dest).map_err(err)?;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_rejects_unverified_or_wrong_origin() {
        let kind = Kind::Wine;
        let url = format!(
            "https://github.com/{}/releases/download/11.0/wine-11.0-amd64.tar.xz",
            kind.repo()
        );
        let mut doc = serde_json::json!({"tag_name":"11.0","assets":[{"name":"wine-11.0-amd64.tar.xz","size":100,"browser_download_url":url,"digest":format!("sha256:{}","a".repeat(64))}]});
        assert!(kind.parse(doc.to_string().as_bytes()).is_ok());
        let mut bad = doc.clone();
        bad["assets"][0]["digest"] = serde_json::Value::Null;
        assert!(kind.parse(bad.to_string().as_bytes()).is_err());
        doc["assets"][0]["browser_download_url"] = "https://example.org/wine".into();
        assert!(kind.parse(doc.to_string().as_bytes()).is_err());
    }
    #[test]
    fn isolated_installs_reject_damage_and_never_replace_old_paths() {
        use std::os::unix::fs::PermissionsExt;
        let temp = Stage(std::env::temp_dir().join(format!("starisle-package-{}", Uuid::new_v4())));
        for kind in ALL {
            let base = kind.folder(&temp.0);
            let dir = base.join(".fixture");
            let bin = dir.join("package").join(kind.entry());
            fs::create_dir_all(bin.parent().unwrap()).unwrap();
            fs::write(&bin, b"fixture").unwrap();
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
            let file = dir.join("archive.tar");
            assert!(Command::new("bsdtar")
                .current_dir(&dir)
                .args(["-cf", "archive.tar", "package"])
                .status()
                .unwrap()
                .success());
            let mut r = Release {
                kind,
                label: "v1".into(),
                bytes: file.metadata().unwrap().len(),
                hash: "incorrect".into(),
                url: "".into(),
            };
            assert!(r.unpack(&base, &file).is_err());
            assert!(kind.installed(&temp.0).is_empty());
            r.hash = String::from_utf8(
                Command::new("sha256sum")
                    .arg(&file)
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_owned();
            let path = r.unpack(&base, &file).unwrap();
            assert!(r.unpack(&base, &file).is_err());
            assert_eq!(kind.installed(&temp.0), vec![path.clone()]);
            let mut cfg = Config::default();
            kind.family()
                .set(&mut cfg, kind.family().setting(&path).display().to_string());
            assert_eq!(
                Path::new(kind.family().configured(&cfg)),
                kind.family().setting(&path)
            );
        }
    }
    #[test]
    #[ignore = "requires internet and upstream release assets"]
    fn online_check_and_install() {
        let kind = ALL
            .into_iter()
            .find(|k| k.name() == std::env::var("STARISLE_TEST_KIND").unwrap_or_default())
            .unwrap();
        let r = kind.releases(&kind.fetch().unwrap()).unwrap().remove(0);
        let temp = Stage(std::env::temp_dir().join(format!("runner-test-{}", Uuid::new_v4())));
        let path = r
            .install(&temp.0, &r.progress_dir(&temp.0), &AtomicBool::new(false))
            .unwrap();
        assert!(kind.installed(&temp.0).contains(&path));
        println!("Verified {}", r.label);
    }
    #[test]
    fn catalogue_uses_exact_target_and_preserves_history() {
        let k = Kind::Cachy;
        let docs=["cachyos-11.0-test","cachyos-11.0","cachyos-10.0"]
            .iter().map(|tag|{
            let assets=["x86_64_v3", "arm64", "x86_64-llvm", "x86_64"].map(|arch|{
                let name=format!("proton-{tag}-{arch}.tar.xz");
                let url=format!("https://github.com/{}/releases/download/{tag}/{name}",k.repo());
                serde_json::json!({"name":name,"size":240,"digest":format!("sha256:{}","a".repeat(64)),"browser_download_url":url})
            });
            serde_json::from_value(serde_json::json!({"tag_name":tag,"assets":assets,"prerelease":tag.ends_with("-test")})).unwrap()
        }).collect::<Vec<Response>>();
        let builds = k.releases(&docs).unwrap();
        assert_eq!(builds.len(), 2);
        assert_eq!(builds[0].label, "proton-cachyos-11.0");
        assert!(builds[0].url.ends_with("-x86_64.tar.xz"));
        assert_eq!(builds[1].label, "proton-cachyos-10.0");
        assert!(Kind::Wineland.releases(&docs).is_err());
    }
    #[test]
    #[ignore = "set STARISLE_TEST_METADATA to a directory of downloaded release lists"]
    fn catalogue_with_release_lists() {
        let base = PathBuf::from(std::env::var_os("STARISLE_TEST_METADATA").unwrap());
        for k in ALL {
            let path = base.join(format!("{}.json", k.repo().replace('/', "--")));
            let docs: Vec<Response> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
            let list = k.releases(&docs).unwrap_or_else(|e| panic!("{k:?} {e}"));
            println!("{}: {} versions, {}", k.name(), list.len(), list[0].label);
            assert!(list
                .iter()
                .all(|r| r.kind == k && !r.url.contains("arm64") && !r.url.contains("aarch64")));
        }
    }
}
