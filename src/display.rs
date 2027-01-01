use crate::{launch::find, model::*, services::Prepared};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Default,
    Windowed,
    Fullscreen,
    Borderless,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    pub mode: Mode,
    pub resolution: Option<[u32; 2]>,
}
impl Display {
    pub fn custom(&self) -> bool {
        self.mode != Mode::Default || self.resolution.is_some()
    }
    pub fn validate(&self) -> Res<()> {
        if let Some([w, h]) = self.resolution {
            if !(320..=16384).contains(&w) || !(200..=16384).contains(&h) {
                return Err("宽度应为 320–16384，高度应为 200–16384。".into());
            }
        }
        Ok(())
    }
}
pub fn args(g: &Game, cmd: &mut Command) {
    if g.engine != "Unity" {
        return;
    }
    let windows = g.runner != Runner::Native;
    match g.display.mode {
        Mode::Default => {}
        Mode::Windowed => {
            cmd.args(["-screen-fullscreen", "0"]);
        }
        mode => {
            cmd.args(["-screen-fullscreen", "1"]);
            if windows {
                cmd.args([
                    "-window-mode",
                    if mode == Mode::Borderless {
                        "borderless"
                    } else {
                        "exclusive"
                    },
                ]);
            } else if mode == Mode::Borderless {
                cmd.arg("-popupwindow");
            }
        }
    }
    if let Some([w, h]) = g.display.resolution {
        cmd.arg("-screen-width")
            .arg(w.to_string())
            .arg("-screen-height")
            .arg(h.to_string());
    }
}
fn nested(old: Command, mut outer: Command) -> Command {
    outer.arg("--").arg(old.get_program()).args(old.get_args());
    if let Some(d) = old.get_current_dir() {
        outer.current_dir(d);
    }
    for (k, v) in old.get_envs() {
        if let Some(v) = v {
            outer.env(k, v);
        } else {
            outer.env_remove(k);
        }
    }
    outer.stdin(Stdio::null());
    outer
}
struct Leased(PathBuf);
impl Drop for Leased {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn nw_config(original: &Path, display: &Display) -> Res<Vec<u8>> {
    use serde_json::{json, Value};
    if fs::metadata(original).map_err(err)?.len() > 4 * 1024 * 1024 {
        return Err("package.json 太大，无法读取".into());
    }
    let doc = fs::read_to_string(original).map_err(err)?;
    let mut data: Value = serde_json::from_str(doc.trim_start_matches('\u{feff}')).map_err(err)?;
    let obj = data.as_object_mut().ok_or("NW.js 清单格式不正确")?;
    let win = obj
        .entry("window")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("NW.js 窗口设置格式不正确")?;
    if display.mode != Mode::Default {
        let full = matches!(display.mode, Mode::Fullscreen | Mode::Borderless);
        win.insert("fullscreen".into(), json!(full));
        win.insert("frame".into(), json!(display.mode != Mode::Borderless));
        win.insert("kiosk".into(), json!(false));
    }
    if let Some([w, h]) = display.resolution {
        win.insert("width".into(), json!(w));
        win.insert("height".into(), json!(h));
        for name in ["min_width", "min_height", "max_width", "max_height"] {
            win.remove(name);
        }
    }
    serde_json::to_vec(&data).map_err(err)
}
pub fn wrap(mut cmd: Command, g: &Game, root: &Path, view: &mut Prepared) -> Res<Command> {
    g.display.validate()?;
    if g.display.custom() && g.engine != "Unity" {
        let pkg = g.exe.parent().ok_or("无效主程序路径")?.join("package.json");
        let nw = matches!(g.engine.as_str(), "RPG Maker MV" | "RPG Maker MZ")
            && pkg.is_file()
            && !pkg.is_symlink();
        if nw {
            let data = nw_config(&pkg, &g.display)?;
            let tmp = root.join("sessions");
            fs::create_dir_all(&tmp).map_err(err)?;
            let file = tmp.join(format!("{}.json", uuid::Uuid::new_v4()));
            fs::write(&file, data).map_err(err)?;
            view.mounts.push((file.clone(), pkg));
            view._lease = Some(Box::new(Leased(file)));
        }
        // Let gamescope expose a virtual display when the game has no standard
        // options, or when NW.js needs a custom fullscreen output size.
        if !nw
            || (g.display.resolution.is_some()
                && matches!(g.display.mode, Mode::Fullscreen | Mode::Borderless))
        {
            let mut display = Command::new(
                find("gamescope")
                    .ok_or("此显示模式需要 gamescope，请安装它或使用游戏默认显示设置。")?,
            );
            match g.display.mode {
                Mode::Fullscreen => {
                    display.arg("-f");
                }
                Mode::Borderless => {
                    display.args(["-b", "-f"]);
                }
                _ => {}
            }
            if let Some([w, h]) = g.display.resolution {
                display
                    .arg("-w")
                    .arg(w.to_string())
                    .arg("-h")
                    .arg(h.to_string())
                    .arg("-W")
                    .arg(w.to_string())
                    .arg("-H")
                    .arg(h.to_string());
            }
            cmd = nested(cmd, display)
        }
    }
    if !view.mounts.is_empty() {
        let mut ns = Command::new(
            find("bwrap").ok_or("应用仓库组件或 NW.js 窗口设置需要 bubblewrap（bwrap）。")?,
        );
        ns.args(["--dev-bind", "/", "/"]);
        for (src, dest) in &view.mounts {
            if !src.is_file() || !dest.is_file() || src.is_symlink() || dest.is_symlink() {
                return Err(format!("映射文件不可用 · {}", dest.display()));
            }
            ns.arg("--ro-bind").arg(src).arg(dest);
        }
        cmd = nested(cmd, ns);
    }
    Ok(cmd)
}
