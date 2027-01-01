pub mod session;
use crate::{model::*, services::*};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

pub fn executable(p: &Path) -> bool {
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
fn choose<'a>(choices: &[&'a str]) -> &'a str {
    choices
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("")
}
pub fn find(bin: &str) -> Option<PathBuf> {
    let p = Path::new(bin);
    if p.is_absolute() {
        return executable(p).then(|| p.to_owned());
    }
    if bin.contains('/') || bin.is_empty() {
        return None;
    }
    if let Some(path) = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(bin))
        .find(|p| executable(p))
    {
        return Some(path);
    }
    let data = gtk::glib::user_data_dir();
    match bin {
        "wine" => installed_in(&data.join("lutris/runners/wine"), "bin/wine")
            .into_iter()
            .next()
            .map(|p| p.join("bin/wine")),
        "umu-run" => Some(data.join("lutris/runtime/umu/umu-run")).filter(|p| executable(p)),
        _ => None,
    }
}
pub(crate) fn installed_in(base: &Path, bin: &str) -> Vec<PathBuf> {
    let mut found: Vec<_> = fs::read_dir(base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|d| d.path())
        .filter(|p| executable(&p.join(bin)))
        .collect();
    found.sort_by_cached_key(|p| {
        std::cmp::Reverse(p.metadata().ok().and_then(|m| m.modified().ok()))
    });
    found
}
pub fn installed_proton() -> Vec<PathBuf> {
    let data = gtk::glib::user_data_dir();
    let mut options = installed_in(&data.join("Steam/compatibilitytools.d"), "proton");
    options.extend(installed_in(&data.join("umu/compatibilitytools"), "proton"));
    options.sort_by_key(|d| {
        !d.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .starts_with("UMU-Proton")
    });
    options
}
pub fn prefix(root: &Path, g: &Game) -> PathBuf {
    if g.prefix.as_os_str().is_empty() {
        root.join("prefixes").join(&g.id).join(g.runner.slug())
    } else {
        g.prefix.clone()
    }
}
pub fn command(g: &Game, s: &Config, root: &Path, view: &Prepared) -> Res<Command> {
    let exe = &view.entry;
    if !exe.is_file() {
        return Err("找不到启动文件。请检查硬盘挂载或修改游戏设置。".into());
    }
    if !view.cwd.is_dir() {
        return Err("工作目录不存在，请检查游戏设置。".into());
    }
    let args = shlex::split(&g.args).ok_or("启动参数的引号不匹配。")?;
    let mut cmd = match g.runner {
        Runner::Native => {
            if executable(exe) {
                Command::new(exe)
            } else if exe.extension().is_some_and(|s| s == "sh") {
                let mut c = Command::new("/bin/bash");
                c.arg(exe);
                c
            } else {
                return Err("此文件没有执行权限。请检查程序和启动方式。".into());
            }
        }
        r => {
            let bin = if r == Runner::Wine {
                choose(&[&g.wine, &s.wine, "wine"])
            } else {
                choose(&[&g.umu, &s.umu, "umu-run"])
            };
            let program = find(bin)
                .ok_or_else(|| format!("找不到可执行的 {bin}。请安装它或在设置中指定完整路径。"))?;
            let mut c = Command::new(program);
            let dir = prefix(root, g);
            if !dir.is_absolute() {
                return Err("前缀目录必须是绝对路径。".into());
            }
            if r == Runner::Proton {
                let proton = choose(&[&g.proton, &s.proton]);
                if proton.contains('/') && !Path::new(proton).is_dir() {
                    return Err("找不到指定的 Proton 目录。".into());
                }
                c.env_remove("PROTONPATH").env("GAMEID", "umu-default");
                if !proton.is_empty() {
                    c.env("PROTONPATH", proton);
                } else if let Some(installed) = installed_proton().first() {
                    c.env("PROTONPATH", installed);
                }
            }
            c.env("WINEPREFIX", dir).arg(exe);
            c
        }
    };
    cmd.current_dir(&view.cwd).args(args).stdin(Stdio::null());
    crate::display::args(g, &mut cmd);
    Ok(cmd)
}
pub fn log_path(root: &Path, g: &Game) -> PathBuf {
    root.join("logs").join(format!("{}.log", g.id))
}
// Wine may reuse a server whose mount namespace belongs to wineboot or the
// previous run. Only wait for it when entering or leaving a mapped session.
fn wait_for_prefix(wine: &Path, prefix: &Path) -> Res<()> {
    use std::time::{Duration, Instant};
    let sibling = wine.with_file_name("wineserver");
    let server = if executable(&sibling) {
        sibling
    } else {
        find("wineserver").ok_or("切换组件需要与 Wine 配套的 wineserver")?
    };
    let mut wait = Command::new(server)
        .arg("-w")
        .env("WINEPREFIX", prefix)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(err)?;
    let start = Instant::now();
    loop {
        if let Some(status) = wait.try_wait().map_err(err)? {
            return if status.success() {
                Ok(())
            } else {
                Err("无法检查 Wine 前缀，请确认 wineserver 版本。".into())
            };
        }
        if start.elapsed() > Duration::from_secs(20) {
            // Stop only our own -w client. Never shut down an active Wine session.
            let _ = wait.kill();
            let _ = wait.wait();
            return Err("Wine 前缀仍被占用。请等待前一次运行结束，或使用独立前缀。".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
pub fn start(
    g: &Game,
    s: &Config,
    root: &Path,
    components: &dyn ComponentProvider,
    storage: &dyn SharedStorage,
) -> Res<(Child, Prepared)> {
    crate::storage::data::ensure_active(root)?;
    s.check_game_disk(&g.exe)?;
    let deps = components.resolve(g)?;
    let mut view = storage.prepare(g, &deps)?;
    let cmd = command(g, s, root, &view)?;
    if g.runner != Runner::Native {
        fs::create_dir_all(prefix(root, g)).map_err(err)?
    }
    fs::create_dir_all(root.join("logs")).map_err(err)?;
    let f = fs::File::create(log_path(root, g)).map_err(err)?;
    // Legacy split-architecture Wine-GE can block in the WOW64 installer under
    // XWayland. Initialize only our own new prefixes without a display. The
    // actual game inherits the normal desktop session and its full environment.
    let px = prefix(root, g);
    let wine = Path::new(cmd.get_program());
    if g.runner == Runner::Wine
        && g.prefix.as_os_str().is_empty()
        && !px.join("system.reg").exists()
        && wine.with_file_name("wineboot").is_file()
        && wine.with_file_name("wine64").is_file()
    {
        let result = Command::new(wine)
            .arg("wineboot.exe")
            .arg("-i")
            .env("WINEPREFIX", &px)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
            .stdin(Stdio::null())
            .stdout(Stdio::from(f.try_clone().map_err(err)?))
            .stderr(Stdio::from(f.try_clone().map_err(err)?))
            .status()
            .map_err(err)?;
        if !result.success() {
            return Err(format!(
                "初始化 Wine 前缀失败，请检查 {}",
                log_path(root, g).display()
            ));
        }
    }
    let wine = wine.to_path_buf();
    let cmd = crate::display::wrap(cmd, g, root, &mut view)?;
    if g.runner == Runner::Wine {
        let last = log_path(root, g).with_extension("mounted");
        if !view.mounts.is_empty() || last.exists() {
            wait_for_prefix(&wine, &px)?;
            if view.mounts.is_empty() {
                let _ = fs::remove_file(last);
            } else {
                fs::write(last, []).map_err(err)?;
            }
        }
    }
    let child =
        session::spawn(cmd, g, f, &mut view).map_err(|e| format!("无法启动 {}，{e}", g.title))?;
    Ok((child, view))
}

#[cfg(test)]
mod runtime_smoke {
    use super::*;
    // Optional offline check against installed tools in a disposable XDG tree.
    #[test]
    #[ignore]
    fn real_runners() {
        let root = PathBuf::from(env::var_os("STARISLE_TEST_ROOT").unwrap());
        assert_eq!(gtk::glib::user_data_dir(), root.join("data"));
        for (r, fixture) in [
            (Runner::Wine, "wine-test.exe"),
            (Runner::Proton, "proton-test.exe"),
        ] {
            if env::var("STARISLE_ONLY").is_ok_and(|v| v != r.slug()) {
                continue;
            }
            let mut g = Game::create(
                root.join("fixtures").join(fixture),
                "probe".into(),
                "".into(),
                r,
            );
            if let Some(path) = env::var_os("STARISLE_FIXTURE_PREFIX") {
                g.prefix = path.into();
            }
            let marker = format!("starisle-{}.txt", g.id);
            let dir = root.join("fixtures");
            let pkg = dir.join("package.json");
            let doc = br#"{"name":"fixture","window":{"width":816}}"#;
            fs::write(&pkg, doc).unwrap();
            let old = dir.join("www/js/rpg_core.js");
            let new = dir.join("other/www/js/rpg_core.js");
            for (script, version) in [(&old, "1.5.0"), (&new, "1.6.2")] {
                fs::create_dir_all(script.parent().unwrap()).unwrap();
                fs::write(script, format!("Utils.RPGMAKER_VERSION = '{version}';")).unwrap();
            }
            g.engine = "RPG Maker MV".into();
            g.display.mode = crate::display::Mode::Windowed;
            g.display.resolution = Some([1280, 720]);
            let mut other = g.clone();
            other.id = uuid::Uuid::new_v4().to_string();
            other.exe = dir.join("other").join(format!("{}.exe", g.id));
            fs::copy(&g.exe, &other.exe).unwrap();
            // The disposable Windows command interpreter stands in for the NW.js host.
            fs::write(dir.join("nw.dll"), b"0.12.3\0%nwver").unwrap();
            g.integration.detected = crate::catalog::extract(&root, &g).unwrap();
            let db = vec![g.clone()];
            let plan = crate::sharing::scan(&root, &db).remove(0).plan.unwrap();
            assert!(plan.files.iter().any(|f| f.rel == Path::new(fixture)));
            crate::sharing::reclaim(&root, &db, &g, &plan).unwrap();
            assert_eq!(fs::metadata(&g.exe).unwrap().len(), 0);
            g.integration.components = crate::catalog::extract(&root, &other).unwrap();
            g.args = format!(
                r"/d /c 'type package.json >{marker} & type www\js\rpg_core.js >>{marker}'"
            );
            let (mut child, _view) = start(
                &g,
                &Config::default(),
                &root,
                &crate::catalog::Vault(root.clone()),
                &Local,
            )
            .unwrap();
            let status = child.wait().unwrap();
            let log = String::from_utf8_lossy(&fs::read(log_path(&root, &g)).unwrap()).to_string();
            println!("{r:?}: {status} output={log}");
            let content = fs::read_to_string(root.join("fixtures").join(&marker)).unwrap();
            assert!(
                status.success() && content.contains("1280") && content.contains("1.6.2"),
                "{content}"
            );
            drop(_view);
            g.display = Default::default();
            g.integration.components.clear();
            let (mut back, _) = start(
                &g,
                &Config::default(),
                &root,
                &crate::catalog::Vault(root.clone()),
                &Local,
            )
            .unwrap();
            assert!(back.wait().unwrap().success());
            let original = fs::read_to_string(root.join("fixtures").join(&marker)).unwrap();
            assert!(
                original.contains("816") && original.contains("1.5.0"),
                "{original}"
            );
            assert_eq!(fs::metadata(&old).unwrap().len(), 0);
            crate::sharing::restore(&root, &g).unwrap();
            assert!(fs::metadata(&g.exe).unwrap().len() > 0);
            assert_eq!(fs::read(&pkg).unwrap(), doc);
            assert!(fs::read_to_string(&old).unwrap().contains("1.5.0"));

            if env::var_os("STARISLE_TEST_BINARY").is_some() {
                use std::time::{Duration, Instant};
                let ready = format!("ready-{}.txt", g.id);
                fs::write(
                    dir.join("hang.cmd"),
                    format!("@echo off\r\necho ready > {ready}\r\n:loop\r\ngoto loop\r\n"),
                )
                .unwrap();
                g.args = "/d /c hang.cmd".into();
                let (mut hung, view) = start(
                    &g,
                    &Config::default(),
                    &root,
                    &crate::catalog::Vault(root.clone()),
                    &Local,
                )
                .unwrap();
                let started = Instant::now();
                while !dir.join(&ready).exists() {
                    assert!(hung.try_wait().unwrap().is_none() && started.elapsed().as_secs() < 20);
                    std::thread::sleep(Duration::from_millis(80));
                }
                let stop = Instant::now();
                session::request(view.control.as_ref().unwrap(), true, false).unwrap();
                while hung.try_wait().unwrap().is_none() {
                    assert!(stop.elapsed().as_secs() < 12);
                    std::thread::sleep(Duration::from_millis(80));
                }
                println!("{r:?} stop verified in {:?}", stop.elapsed());
            }
        }
    }
}
