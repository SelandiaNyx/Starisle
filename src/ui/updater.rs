use super::*;
use crate::software::{self, Action, Release, CURRENT, RELEASES};
use std::sync::OnceLock;

pub(super) const PAGE: usize = 12;
static RESTART: OnceLock<PathBuf> = OnceLock::new();
pub fn restart_path() -> Option<PathBuf> {
    RESTART.get().cloned()
}

#[derive(Default)]
pub(super) struct Hub {
    pub(super) busy: Cell<bool>,
    installing: Cell<bool>,
    release: RefCell<Option<Release>>,
    error: RefCell<String>,
    installed: RefCell<Option<(String, PathBuf, bool)>>,
}
fn toggle(body: &Row, title: &str, active: bool) -> gtk::Switch {
    let row = h(12);
    let switch = gtk::Switch::new();
    switch.set_active(active);
    switch.set_valign(Align::Center);
    let label = txt(title, "h3");
    label.set_mnemonic_widget(Some(&switch));
    row.append(&label);
    row.append(&space());
    row.append(&switch);
    body.append(&row);
    switch
}
fn section(body: &Row) -> Row {
    let card = area(V, 0, "card");
    let inner = v(13);
    margins(&inner, 22, 20);
    card.append(&inner);
    card.set_margin_bottom(16);
    body.append(&card);
    inner
}
impl Ui {
    pub(super) fn desktop_settings(
        &self,
        body: &Row,
        cfg: &Config,
    ) -> (gtk::Switch, gtk::Switch, gtk::Switch) {
        let tray = toggle(body, "显示系统托盘图标", !cfg.disable_tray);
        let hide = toggle(body, "关闭主窗口时隐藏到托盘", !cfg.exit_on_close);
        tray.bind_property("active", &hide, "sensitive")
            .sync_create()
            .build();
        body.append(&wrapped(
            "桌面没有可用托盘时，关闭窗口仍会退出星屿。",
            "small",
        ));
        let check = toggle(body, "启动时自动检查软件更新", cfg.check_launcher_updates);
        body.append(&wrapped(
            "每 24 小时检查一次正式版。下载和安装前会先征得你的确认。",
            "small",
        ));
        (tray, hide, check)
    }
    pub(super) fn software_button(self: &App, cfg: &Config) -> Button {
        let b = Button::new();
        b.add_css_class("nav");
        let active = self.tab.get() == PAGE;
        if active {
            b.add_css_class("selected")
        }
        let row = h(11);
        let symbol = gtk::Image::from_icon_name("view-refresh-symbolic");
        symbol.set_pixel_size(19);
        row.append(&symbol);
        row.append(&txt("软件更新", ""));
        row.append(&space());
        if self.updater.busy.get() {
            let spin = gtk::Spinner::new();
            spin.start();
            row.append(&spin)
        } else if let Some((_, _, pkg)) = self.updater.installed.borrow().as_ref() {
            row.append(&txt(
                if *pkg { "已下载" } else { "待重启" },
                "release-number",
            ))
        } else if self
            .updater
            .release
            .borrow()
            .as_ref()
            .is_some_and(Release::newer)
            || software::newer(&cfg.last_launcher_version)
        {
            row.append(&txt("新版本", "release-number"))
        } else {
            row.append(&txt(&format!("V{CURRENT}"), "small"))
        }
        b.set_child(Some(&row));
        let ui = self.clone();
        b.connect_clicked(move |_| ui.open_tool(PAGE));
        b
    }
    pub(super) fn schedule_update_check(self: &App) {
        let cfg = &self.lib.borrow().config;
        let last = cfg.last_update_check;
        if cfg.check_launcher_updates && (last > now() || now().saturating_sub(last) >= 86400) {
            let ui = self.clone();
            glib::idle_add_local_once(move || {
                if ui.lib.borrow().config.check_launcher_updates {
                    ui.check_software()
                }
            });
        }
    }
    fn refresh_updates(self: &App) {
        if self.tab.get() == PAGE {
            self.render()
        } else {
            self.sidebar(&self.lib.borrow())
        }
    }
    fn check_software(self: &App) {
        if self.storing.get() || self.updater.installed.borrow().is_some() {
            self.notify("请等待文件操作完成或重启后再检查。");
            return;
        }
        if self.updater.busy.replace(true) {
            return;
        }
        self.updater.release.take();
        self.updater.error.take();
        self.refresh_updates();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let _hold = ui.win.application().map(|app| app.hold());
            let result = gio::spawn_blocking(software::check)
                .await
                .unwrap_or_else(|_| Err("检查更新中断".into()));
            ui.updater.busy.set(false);
            match result {
                Ok(release) => {
                    ui.update(|db| {
                        db.config.last_update_check = now();
                        db.config.last_launcher_version = release.number.clone();
                    });
                    if release.newer() {
                        ui.notify(&format!(
                            "星屿 V{} 已发布，可在「软件更新」中安装。",
                            release.number
                        ))
                    }
                    ui.updater.release.replace(Some(release));
                }
                Err(e) => {
                    ui.updater.error.replace(e);
                }
            }
            ui.refresh_updates()
        });
    }
    fn request_install(self: &App, action: Action) {
        let number = action.number();
        let (title, description, button) = if action.package() {
            (
                format!("下载星屿 V{number}"),
                "校验后将 Arch 安装包保存到本机缓存。请使用系统软件包管理器安装。",
                "下载并校验",
            )
        } else if matches!(action, Action::Rollback(_)) {
            (format!("回退到 V{number}"),"将校验备份并替换当前启动程序。游戏、存档和设置保持原样，旧版可能无法识别新版的某些设置。","确认回退")
        } else {
            (format!("更新到 V{number}"),"将从 GitHub 下载并校验正式版，只替换启动程序。当前版本会成为唯一的回退副本。游戏、存档和设置保持原样。","下载并安装")
        };
        let (dialog, body, foot, _) = dialogs::window(&self.win, &title, 500);
        body.append(&wrapped(description, "sub"));
        if !action.package() {
            if let Ok(path) = std::env::current_exe() {
                body.append(&wrapped(&path.to_string_lossy(), "small"))
            }
        }
        let confirm = dialogs::buttons(&foot, button);
        let ui = self.clone();
        let pending = RefCell::new(Some(action));
        confirm.connect_clicked(move |b| {
            dialogs::parent(b).close();
            if let Some(action) = pending.take() {
                ui.apply_software(action)
            }
        });
        dialog.present();
    }
    fn apply_software(self: &App, action: Action) {
        if self.storing.get()
            || self.updater.installed.borrow().is_some()
            || self.updater.busy.replace(true)
        {
            self.notify("请等待当前任务完成。");
            return;
        }
        self.updater.installing.set(true);
        self.updater.error.take();
        self.refresh_updates();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let _hold = ui.win.application().map(|app| app.hold());
            let number = action.number().to_string();
            let package = action.package();
            let result = gio::spawn_blocking(move || software::install(&action))
                .await
                .unwrap_or_else(|_| Err("更新中断，请重新检查当前版本。".into()));
            ui.updater.busy.set(false);
            ui.updater.installing.set(false);
            match result {
                Ok(path) => {
                    ui.updater.installed.replace(Some((number, path, package)));
                    ui.notify(if package {
                        "安装包已校验，请在「软件更新」查看。"
                    } else {
                        "星屿已更新，重启后生效。"
                    });
                }
                Err(e) => {
                    ui.updater.error.replace(e);
                    ui.notify("操作失败，详情见「软件更新」。");
                }
            }
            ui.refresh_updates()
        });
    }
    fn restart(self: &App, path: &Path) {
        if self.file_busy() || self.runtimes.downloading() || self.updater.busy.get() {
            self.notify("请先关闭游戏并等待后台任务结束，再重启星屿。");
            return;
        }
        if !path.is_file() {
            self.notify("找不到启动程序，请检查安装目录。");
            return;
        }
        if let Some(app) = self.win.application() {
            let _ = RESTART.set(path.to_owned());
            app.quit();
        }
    }

    pub(super) fn software_page(self: &App, db: &Library) {
        let header = h(12);
        header.append(&txt("软件更新", "h1"));
        header.append(&space());
        let link = btn("arrow", "发布记录", "", 0);
        let ui = self.clone();
        link.connect_clicked(move |_| {
            if let Err(e) =
                gio::AppInfo::launch_default_for_uri(RELEASES, gio::AppLaunchContext::NONE)
            {
                ui.notify(&format!("无法打开发布页，{e}"))
            }
        });
        header.append(&link);
        header.set_margin_bottom(17);
        self.body.append(&header);
        let hub = &self.updater;
        let busy = hub.busy.get();
        let done = hub.installed.borrow();
        let release = hub.release.borrow();
        let overview = section(&self.body);
        let head = h(17);
        let logo =
            gtk::Image::from_paintable(Some(&texture(include_bytes!("../../assets/starisle.png"))));
        logo.set_pixel_size(68);
        head.append(&logo);
        let meta = v(6);
        meta.set_valign(Align::Center);
        meta.append(&txt(&format!("星屿  V{CURRENT}"), "paneltitle"));
        meta.append(&txt(
            if done
                .as_ref()
                .map_or_else(software::system_install, |(_, _, pkg)| *pkg)
            {
                "Linux  ·  系统软件包"
            } else {
                "Linux  ·  正式版"
            },
            "muted",
        ));
        head.append(&meta);
        head.append(&space());
        if busy {
            let spinner = gtk::Spinner::new();
            spinner.start();
            head.append(&spinner);
            head.append(&txt(
                if hub.installing.get() {
                    "正在校验和准备更新…"
                } else {
                    "正在检查更新…"
                },
                "status",
            ));
        } else if let Some((_, path, package)) = done.as_ref() {
            let b = btn(
                "",
                if *package {
                    "打开下载目录"
                } else {
                    "立即重启"
                },
                "primary",
                2,
            );
            let ui = self.clone();
            let path = path.clone();
            let package = *package;
            b.connect_clicked(move |_| {
                if package {
                    if let Err(e) = dialogs::reveal(path.parent().unwrap()) {
                        ui.notify(&e)
                    }
                } else {
                    ui.restart(&path)
                }
            });
            b.set_valign(Align::Center);
            head.append(&b);
        } else {
            let available = release.as_ref().is_some_and(Release::newer);
            let check = btn(
                "history",
                "检查更新",
                if available { "" } else { "primary" },
                if available { 0 } else { 2 },
            );
            let ui = self.clone();
            check.connect_clicked(move |_| ui.check_software());
            check.set_valign(Align::Center);
            head.append(&check);
        }
        overview.append(&head);
        overview.append(&sep());
        if let Some((number, path, package)) = done.as_ref() {
            if *package {
                overview.append(&txt(
                    &format!("V{number} 已校验，请使用 pacman 安装"),
                    "status",
                ));
                let path = wrapped(&path.to_string_lossy(), "small");
                path.set_selectable(true);
                overview.append(&path)
            } else {
                overview.append(&txt(
                    &format!("V{number} 已就绪，重启星屿后生效。"),
                    "status",
                ))
            }
        } else if let Some(r) = release.as_ref() {
            let row = h(10);
            let info = v(4);
            let text = if r.newer() {
                format!("发现新版本  V{}", r.number)
            } else if r.number == CURRENT {
                "已是最新正式版".into()
            } else {
                format!("当前版本领先于正式版 V{}", r.number)
            };
            info.append(&txt(&text, "status"));
            info.append(&txt(
                &format!(
                    "{}   ·   {}",
                    r.channel(),
                    activity::last(db.config.last_update_check)
                ),
                "small",
            ));
            row.append(&info);
            row.append(&space());
            if r.newer() && !busy {
                let b = btn(
                    "",
                    if r.package {
                        "下载安装包"
                    } else {
                        "下载并安装"
                    },
                    "primary",
                    2,
                );
                let ui = self.clone();
                let r = r.clone();
                b.connect_clicked(move |_| ui.request_install(Action::Update(r.clone())));
                row.append(&b)
            }
            overview.append(&row)
        } else {
            let last = db.config.last_update_check;
            overview.append(&txt(
                &if software::newer(&db.config.last_launcher_version) {
                    format!(
                        "上次发现 V{}，请重新检查以获取安装包。",
                        db.config.last_launcher_version
                    )
                } else if last == 0 {
                    "尚未检查正式版更新".into()
                } else {
                    format!("上次检查    {}", activity::last(last))
                },
                "muted",
            ))
        }
        if !hub.error.borrow().is_empty() {
            overview.append(&wrapped(&hub.error.borrow(), "error"))
        }
        let prefs = section(&self.body);
        let automatic = toggle(
            &prefs,
            "启动时自动检查软件更新",
            db.config.check_launcher_updates,
        );
        let ui = self.clone();
        automatic.connect_state_set(move |_, enabled| {
            if ui.update(|db| db.config.check_launcher_updates = enabled) {
                ui.schedule_update_check();
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
        prefs.append(&wrapped(
            "每 24 小时检查一次。发现新版本后在侧栏提醒，确认后才会下载。",
            "muted",
        ));
        prefs.append(&sep());
        prefs.append(&txt("更新来源", "h3"));
        prefs.append(&wrapped(
            "优先从 GitHub Releases 获取正式版。私有仓库可使用本机已配置的 GitHub SSH 权限。",
            "muted",
        ));
        if done.is_none() {
            let backup = section(&self.body);
            let row = h(12);
            if software::system_install() {
                row.append(&txt("系统管理安装", "h3"));
                backup.append(&row);
                backup.append(&wrapped(
                    "安装包通过 SHA-256 校验后，可交给系统软件包管理器安装。",
                    "muted",
                ))
            } else {
                row.append(&txt("版本回退", "h3"));
                row.append(&space());
                let prev = software::previous();
                if let Some(number) = prev.clone() {
                    let b = btn("history", &format!("回退到 V{number}"), "", 0);
                    b.set_sensitive(!busy);
                    let ui = self.clone();
                    b.connect_clicked(move |_| {
                        ui.request_install(Action::Rollback(number.clone()))
                    });
                    row.append(&b)
                }
                backup.append(&row);
                backup.append(&wrapped(
                    if prev.is_none() {
                        "首次在这里更新后，将保留上一版启动程序。游戏和存档不受影响。"
                    } else {
                        "只保留上一版启动程序。回退时，游戏和存档保持原样。"
                    },
                    "muted",
                ))
            }
        }
    }
}
