use super::*;
use gtk::glib;
use std::{io, os::unix::fs::OpenOptionsExt};

// Only the asset URL is rewritten. Release metadata and digests are obtained directly.
pub fn mirrored(template: &str, url: &str) -> Res<String> {
    let template = template.trim();
    let error = "请输入 HTTPS 镜像前缀，或使用一个 {url} 占位符。地址不可含账户或密码。";
    if !template.starts_with("https://")
        || template.len() > 2048
        || template.contains(['#', '\\'])
        || template
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        || template.matches("{url}").count() > 1
        || template[8..]
            .split(['/', '?'])
            .next()
            .unwrap_or("")
            .contains(['{', '}', '@'])
        || template.replace("{url}", "").contains(['{', '}'])
    {
        return Err(error.into());
    }
    let result = if template.contains("{url}") {
        template.replace("{url}", url)
    } else {
        if template.contains('?') {
            return Err(error.into());
        }
        format!("{}/{url}", template.trim_end_matches('/'))
    };
    let uri = glib::Uri::parse(&result, glib::UriFlags::NONE).map_err(|_| error)?;
    if uri.host().is_none_or(|s| s.is_empty()) || uri.userinfo().is_some() {
        return Err(error.into());
    }
    Ok(result)
}
impl Release {
    pub fn use_source(&mut self, cfg: &Config) -> Res<()> {
        if cfg.mirror_enabled {
            self.url = mirrored(&cfg.mirror, &self.url)?
        }
        Ok(())
    }
}
fn links(root: &Path, dir: &Path) -> Res<()> {
    for e in fs::read_dir(dir).map_err(err)? {
        let e = e.map_err(err)?;
        let ty = e.file_type().map_err(err)?;
        if ty.is_dir() {
            links(root, &e.path())?
        } else if ty.is_symlink() && !e.path().canonicalize().is_ok_and(|p| p.starts_with(root)) {
            return Err("运行器含外部或损坏的链接。".into());
        }
    }
    Ok(())
}
pub fn install(root: &Path, file: &Path, expected: &str) -> Res<String> {
    let hash = expected.trim().to_ascii_lowercase();
    if !hash.is_empty() && (hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit())) {
        return Err("SHA-256 应为 64 位十六进制字符。".into());
    }
    let base = Kind::Local.folder(root);
    fs::create_dir_all(&base).map_err(err)?;
    if base.canonicalize().map_err(err)?
        != root
            .canonicalize()
            .map_err(err)?
            .join("runners/Local-Proton")
    {
        return Err("本地运行器目录包含链接。".into());
    }
    let source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .map_err(err)?;
    let meta = source.metadata().map_err(err)?;
    const MAX: u64 = 4 << 30;
    if !meta.is_file() || !(1..=MAX).contains(&meta.len()) {
        return Err("请选择不超过 4 GiB 的本地压缩包。".into());
    }
    let temp = base.join(format!(".tmp-{}", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&temp)
        .map_err(err)?;
    let stage = Stage(temp);
    let copy = stage.0.join("pkg");
    let mut out = fs::File::create_new(&copy).map_err(err)?;
    if io::copy(&mut io::Read::take(source, MAX + 1), &mut out).map_err(err)? != meta.len() {
        return Err("导入期间压缩包已变化。".into());
    }
    let result = Command::new("sha256sum")
        .stdin(fs::File::open(&copy).map_err(err)?)
        .output()
        .map_err(err)?;
    let digest = String::from_utf8_lossy(&result.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned();
    if !result.status.success()
        || digest.len() != 64
        || !digest.bytes().all(|c| c.is_ascii_hexdigit())
        || (!hash.is_empty() && hash != digest)
    {
        return Err("本地压缩包 SHA-256 校验失败，未安装。".into());
    }
    let data = stage.0.join("tree");
    fs::create_dir(&data).map_err(err)?;
    crate::archive::proton(&copy, &data)?;
    let mut candidates = vec![data.clone()];
    for e in fs::read_dir(&data).map_err(err)? {
        let e = e.map_err(err)?;
        if e.file_type().map_err(err)?.is_dir() {
            candidates.push(e.path())
        }
    }
    candidates
        .retain(|p| Kind::Local.valid(p) && p.join("proton").metadata().is_ok_and(|m| m.len() > 0));
    let [folder] = candidates.as_slice() else {
        return Err("需要且只能有一个包含可执行 proton 的目录，请检查压缩包结构和权限。".into());
    };
    links(&folder.canonicalize().map_err(err)?, folder)?;
    let raw = if folder == &data {
        file.file_name()
    } else {
        folder.file_name()
    }
    .and_then(|n| n.to_str())
    .ok_or("无法识别版本名")?;
    let name = raw
        .trim_end_matches(".gz")
        .trim_end_matches(".xz")
        .trim_end_matches(".zst")
        .trim_end_matches(".tar")
        .trim_end_matches(".zip")
        .trim_end_matches(".tgz");
    if name.is_empty()
        || name.starts_with('.')
        || name.len() > 150
        || name.chars().any(|c| c.is_control())
    {
        return Err("运行器名称无效。".into());
    }
    let dest = base.join(name);
    if dest.try_exists().map_err(err)? {
        return Err("本地导入中已有同名版本，未覆盖。".into());
    }
    crate::sharing::rename(folder, &dest, libc::RENAME_NOREPLACE)?;
    Ok(format!(
        "已安装 {name}  ·  {} SHA-256  {digest}",
        if hash.is_empty() {
            "本地计算"
        } else {
            "已核对"
        }
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};
    #[test]
    fn direct_and_mirror_assets_keep_digest() {
        let mut r = Release {
            kind: Kind::Ge,
            url: "https://github.com/a/b".into(),
            hash: "f".repeat(64),
            bytes: 1,
            label: "Test".into(),
        };
        let mut cfg = Config::default();
        r.use_source(&cfg).unwrap();
        assert_eq!(r.url, "https://github.com/a/b");
        cfg.mirror_enabled = true;
        cfg.mirror = "https://mirror.invalid/".into();
        r.use_source(&cfg).unwrap();
        assert_eq!(r.url, "https://mirror.invalid/https://github.com/a/b");
        assert_eq!(r.hash, "f".repeat(64));
        assert_eq!(
            mirrored("https://mirror.invalid/get?u={url}", "X").unwrap(),
            "https://mirror.invalid/get?u=X"
        );
        for s in [
            "http://bad",
            "https://",
            "https://u:p@host/",
            "https://{url}",
            "file:///etc",
            "https://example.com/{url}/{url}",
        ] {
            assert!(mirrored(s, "X").is_err(), "{s}")
        }
    }
    #[test]
    fn offline_archive_validates_links_checksum_and_collisions() {
        let t = Stage(std::env::temp_dir().join(Uuid::new_v4().to_string()));
        let d = t.0.join("Test-Proton");
        fs::create_dir_all(d.join("bin")).unwrap();
        fs::write(d.join("proton"), b"#!/bin/sh\nexit 42").unwrap();
        fs::set_permissions(d.join("proton"), fs::Permissions::from_mode(0o755)).unwrap();
        symlink("../proton", d.join("bin/tool")).unwrap();
        let f = t.0.join("Test.tar.gz");
        let pack = || {
            assert!(Command::new("bsdtar")
                .arg("-czf")
                .arg(&f)
                .current_dir(&t.0)
                .arg("Test-Proton")
                .status()
                .unwrap()
                .success())
        };
        pack();
        assert!(install(&t.0, &f, &"a".repeat(64)).is_err());
        install(&t.0, &f, "").unwrap();
        let local = Kind::Local.installed(&t.0);
        assert_eq!(local.len(), 1);
        assert!(local[0].join("bin/tool").is_file());
        assert!(inventory::proton_choices(&t.0)
            .iter()
            .any(|r| r.owned == Some(Kind::Local)));
        assert!(install(&t.0, &f, "").is_err());
        symlink("/etc", d.join("external")).unwrap();
        pack();
        assert!(install(&t.0.join("other"), &f, "").is_err());
    }
}
