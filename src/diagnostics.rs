//! Export only enumerated results. Never store raw paths, arguments or log text.
use crate::{catalog, launch, model::*, runtimes::inventory::Choice, services::ComponentProvider};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    process::Command,
};
#[derive(serde::Serialize, Clone)]
pub struct Report {
    version: &'static str,
    platform: &'static str,
    arch: &'static str,
    runner: &'static str,
    engine: &'static str,
    pub checks: Vec<(&'static str, bool, &'static str)>,
    pub hints: Vec<&'static str>,
}
fn tail(p: &Path) -> String {
    let Ok(mut f) = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)
    else {
        return String::new();
    };
    let Ok(m) = f.metadata() else {
        return String::new();
    };
    if !m.is_file()
        || f.seek(SeekFrom::Start(m.len().saturating_sub(131072)))
            .is_err()
    {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = f.take(131072).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).to_lowercase()
}
pub fn inspect(root: &Path, g: &Game, cfg: &Config) -> Report {
    let choice = Choice::for_game(g, &Choice::defaults(cfg));
    let mut checks = vec![
        (
            "游戏硬盘",
            cfg.check_game_disk(&g.exe).is_ok(),
            "请挂载正确的游戏盘并核对游戏库标记",
        ),
        ("游戏文件", g.exe.is_file(), "检查游戏硬盘及启动文件位置"),
        (
            "工作目录",
            if g.workdir.as_os_str().is_empty() {
                g.exe.parent().is_some_and(Path::is_dir)
            } else {
                g.workdir.is_dir()
            },
            "恢复默认工作目录或重新指定",
        ),
        (
            "参数引号",
            shlex::split(&g.args).is_some(),
            "检查单引号、双引号和转义字符",
        ),
        (
            "显示参数",
            g.display.validate().is_ok(),
            "恢复游戏默认分辨率",
        ),
    ];
    let mut hints = vec![];
    match g.runner {
        Runner::Native => checks.push((
            "执行权限",
            launch::executable(&g.exe) || g.exe.extension().is_some_and(|e| e == "sh"),
            "检查执行权限及硬盘挂载选项",
        )),
        Runner::Wine => checks.push((
            "Wine",
            launch::find(&choice.wine).is_some(),
            "在运行环境中安装或选择 Wine",
        )),
        Runner::Proton => {
            checks.push((
                "umu-run",
                launch::find(&choice.umu).is_some(),
                "在运行环境中安装并设置默认 umu-run",
            ));
            if choice.proton.contains('/') {
                checks.push((
                    "Proton 入口",
                    launch::executable(&Path::new(&choice.proton).join("proton")),
                    "重新选择包含 proton 的运行器目录",
                ))
            } else {
                hints.push("当前 Proton 由 UMU 解析。若初始化停滞，可在运行环境中指定已安装版本。")
            }
        }
    }
    if g.runner != Runner::Native {
        let prefix = launch::prefix(root, g);
        checks.push((
            "前缀路径",
            prefix.is_absolute() && (!prefix.exists() || prefix.is_dir()),
            "检查前缀路径和所在硬盘",
        ))
    }
    let components = catalog::Vault(root.to_owned()).resolve(g);
    checks.push((
        "组件与共享清单",
        components.is_ok(),
        "检查组件仓库、原始游戏盘和共享状态",
    ));
    let custom = g.display.custom() && g.engine != "Unity";
    let nw = custom
        && matches!(g.engine.as_str(), "RPG Maker MV" | "RPG Maker MZ")
        && g.exe
            .parent()
            .is_some_and(|p| p.join("package.json").is_file());
    if nw || components.is_ok_and(|c| !c.paths.is_empty()) {
        checks.push((
            "bubblewrap",
            launch::find("bwrap").is_some(),
            "安装 bubblewrap，并检查用户命名空间支持",
        ))
    }
    if custom
        && (!nw
            || g.display.resolution.is_some()
                && matches!(
                    g.display.mode,
                    crate::display::Mode::Fullscreen | crate::display::Mode::Borderless
                ))
    {
        checks.push((
            "gamescope",
            launch::find("gamescope").is_some(),
            "安装 gamescope 或切回游戏默认显示",
        ))
    }
    let log = tail(&launch::log_path(root, g));
    for (key, hint) in [
        (
            "permission denied",
            "日志提示权限不足，请检查执行权限与挂载选项。",
        ),
        (
            "no space left on device",
            "日志提示磁盘已满，请检查游戏和前缀所在分区。",
        ),
        (
            "vulkan_error",
            "日志出现 Vulkan 错误，请核对显卡驱动及 32 位运行库。",
        ),
        (
            "err:module:import_dll",
            "Wine 报告 DLL 缺失，请检查游戏组件和对应前缀。",
        ),
        (
            "error while loading shared libraries",
            "系统动态库加载失败，请核对发行版依赖。",
        ),
        (
            "bwrap:",
            "日志提及 bubblewrap，请检查用户命名空间和共享文件。",
        ),
        (
            "segmentation fault",
            "进程发生段错误，可尝试上次成功的运行环境。",
        ),
    ] {
        if log.contains(key) {
            hints.push(hint)
        }
    }
    let engine = [
        "Unity",
        "RPG Maker MV",
        "RPG Maker MZ",
        "Unreal Engine",
        "RPG Maker VX Ace",
    ]
    .into_iter()
    .find(|v| *v == g.engine)
    .unwrap_or("其他");
    Report {
        version: env!("CARGO_PKG_VERSION"),
        platform: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        runner: g.runner.slug(),
        engine,
        checks,
        hints,
    }
}
impl Report {
    pub fn summary(&self) -> String {
        let mut s = format!(
            "星屿 {} · {} {} · {} · {}\n",
            self.version, self.platform, self.arch, self.runner, self.engine
        );
        for (name, ok, msg) in &self.checks {
            s.push_str(&format!(
                "\n{}  {name}    {}",
                if *ok { "✓" } else { "!" },
                if *ok { "正常" } else { msg }
            ))
        }
        for h in &self.hints {
            s.push_str(&format!("\n\n{h}"))
        }
        s
    }
    pub fn export(&self, dst: &Path) -> Res<()> {
        let d = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&d).map_err(err)?;
        let result = (|| {
            fs::write(
                d.join("report.json"),
                serde_json::to_vec_pretty(self).map_err(err)?,
            )
            .map_err(err)?;
            fs::write(d.join("summary.txt"), self.summary()).map_err(err)?;
            let out = Command::new("bsdtar")
                .current_dir(&d)
                // Archive headers otherwise include the exporting user's login name.
                .args([
                    "--format",
                    "ustar",
                    "--uid",
                    "0",
                    "--gid",
                    "0",
                    "--uname",
                    "root",
                    "--gname",
                    "root",
                    "--no-acls",
                    "--no-xattrs",
                    "-czf",
                    "-",
                    "report.json",
                    "summary.txt",
                ])
                .output()
                .map_err(err)?;
            if !out.status.success() {
                return Err("生成诊断包失败".into());
            }
            let mut f = File::create_new(dst).map_err(err)?;
            f.write_all(&out.stdout)
                .and_then(|_| f.sync_all())
                .map_err(err)
        })();
        let _ = fs::remove_dir_all(d);
        result
    }
}
