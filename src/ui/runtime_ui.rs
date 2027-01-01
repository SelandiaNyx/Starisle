use super::*;
use crate::runtimes::{Release, ALL};
use dialogs::{parent, window};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

fn installed(ui: &App, rows: &Row) {
    clear(rows);
    let db = ui.lib.borrow();
    let mut count = 0;
    for kind in ALL {
        for path in kind.installed(&ui.root) {
            count += 1;
            let item = h(12);
            let current = kind.setting(&path) == kind.configured(&db.config);
            let label = one(
                &path.file_name().unwrap_or_default().to_string_lossy(),
                if current { "kicker" } else { "h3" },
            );
            label.set_tooltip_text(Some(&path.to_string_lossy()));
            item.append(&label);
            let choose = btn(
                "",
                if current {
                    "当前默认"
                } else {
                    "设为默认"
                },
                "",
                0,
            );
            choose.set_sensitive(!current);
            let app = ui.clone();
            let list = rows.downgrade();
            choose.connect_clicked(move |_| {
                if app.update(|db| kind.activate(&mut db.config, &path)) {
                    if let Some(rows) = list.upgrade() {
                        installed(&app, &rows)
                    }
                    app.notify("已设为默认运行环境，单款游戏的指定版本优先。");
                }
            });
            item.append(&choose);
            rows.append(&item)
        }
    }
    if count == 0 {
        rows.append(&wrapped(
            "这里会列出由星屿安装的版本。系统和其他启动器的安装保持原状。",
            "small",
        ))
    }
}

impl Ui {
    pub(super) fn runtime_center(self: &App) {
        let (w, body, foot, _) = window(&self.win, "运行环境", 654);
        body.append(&wrapped("使用 Proton 还需要 umu-run。安装后可在下方设为默认，单款游戏的设置优先。关闭此窗口会取消未完成的下载。","muted"));
        let installed_list = v(6);
        let check = btn("history", "检查全部更新", "primary", 2);
        let mut checks = vec![];
        for kind in ALL {
            let row = area(H, 0, "card");
            let inside = h(10);
            margins(&inside, 14, 10);
            inside.set_hexpand(true);
            let info = v(4);
            info.set_hexpand(true);
            let heading = h(12);
            heading.append(&txt(kind.name(), "h2"));
            heading.append(&txt(kind.repo(), "small"));
            let status = wrapped("尚未检查", "muted");
            info.append(&heading);
            info.append(&status);
            inside.append(&info);
            let action = Button::with_label("检查更新");
            action.set_valign(Align::Center);
            inside.append(&action);
            row.append(&inside);
            body.append(&row);
            let latest = Rc::new(RefCell::new(None::<Release>));
            let ui = self.clone();
            let rows = installed_list.clone();
            let state = latest.clone();
            let check_one = check.downgrade();
            let in_progress = Rc::new(Cell::new(false));
            let handle = in_progress.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let cancel = stop.clone();
            w.connect_close_request(move |_| {
                cancel.store(true, Ordering::Relaxed);
                glib::Propagation::Proceed
            });
            action.connect_clicked(move |b| {
                if handle.replace(true) {
                    stop.store(true, Ordering::Relaxed);
                    b.set_sensitive(false);
                    return;
                }
                stop.store(false, Ordering::Relaxed);
                let stop = stop.clone();
                let busy = handle.clone();
                let app = ui.clone();
                let root = app.root.clone();
                let rows = rows.clone();
                let latest = latest.clone();
                let status = status.clone();
                let b = b.clone();
                b.set_sensitive(false);
                status.remove_css_class("error");
                status.remove_css_class("status");
                let release = latest.take();
                let all = check_one.clone();
                let hold = ui.win.application().unwrap().hold();
                glib::spawn_future_local(async move {
                    let _hold = hold;
                    let result = if let Some(r) = release {
                        status.set_text("正在下载…");
                        b.set_label("取消下载");
                        b.set_sensitive(true);
                        let button = b.clone();
                        let path = r.progress_dir(&root);
                        let file = path.join("download");
                        let size = r.bytes;
                        let label = status.clone();
                        let timer =
                            glib::timeout_add_local(Duration::from_millis(350), move || {
                                if let Ok(meta) = file.metadata() {
                                    if meta.len() == size {
                                        button.set_sensitive(false);
                                        button.set_label("安装中");
                                        label.set_text("正在校验并解压…")
                                    } else {
                                        label.set_text(&format!(
                                            "正在下载    {:.1}%    ·    {:.1} MiB",
                                            100. * meta.len() as f64 / size as f64,
                                            meta.len() as f64 / 1048576.
                                        ))
                                    }
                                }
                                glib::ControlFlow::Continue
                            });
                        let label = r.label.clone();
                        let outcome =
                            gio::spawn_blocking(move || r.install(&root, &path, &stop)).await;
                        timer.remove();
                        outcome
                            .unwrap_or_else(|_| Err("安装任务已中止。".into()))
                            .map(|_| {
                                installed(&app, &rows);
                                status.set_text(&format!("{label} 已安装，可在下方设为默认。"));
                                status.add_css_class("status");
                                app.notify(&format!("已安装 {label}"))
                            })
                    } else {
                        status.set_text("正在读取发布信息…");
                        gio::spawn_blocking(move || kind.check())
                            .await
                            .unwrap_or_else(|_| Err("查询意外中止。".into()))
                            .map(|release| {
                                let have = kind
                                    .installed(&root)
                                    .contains(&kind.folder(&root).join(&release.label));
                                let note = if have {
                                    format!("{} 已安装", release.label)
                                } else {
                                    let text = format!(
                                        "{}   ·   {:.1} MiB   ·   SHA-256",
                                        release.label,
                                        release.bytes as f64 / 1048576.
                                    );
                                    latest.replace(Some(release));
                                    text
                                };
                                status.set_text(&note);
                                status.add_css_class("status")
                            })
                    };
                    if let Err(e) = result {
                        status.add_css_class("error");
                        status.set_text(&e)
                    }
                    if latest.borrow().is_some() {
                        b.set_label("下载安装");
                        b.add_css_class("chosen")
                    } else {
                        b.set_label("检查更新");
                        b.remove_css_class("chosen")
                    }
                    busy.set(false);
                    b.set_sensitive(true);
                    if let Some(check) = all.upgrade() {
                        check.set_sensitive(true)
                    }
                });
            });
            checks.push((action, state, in_progress));
        }
        body.append(&txt("星屿已安装", "h2"));
        installed(self, &installed_list);
        body.append(&installed_list);
        let folder = self.root.join("runners");
        let path = wrapped(&folder.display().to_string(), "small");
        path.set_selectable(true);
        body.append(&path);
        check.connect_clicked(move |b| {
            // Bulk checks must never activate a button now offering a download.
            let mut n = 0;
            for (action, latest, busy) in &checks {
                if !busy.get() {
                    latest.take();
                    action.emit_clicked();
                    n += 1;
                }
            }
            if n > 0 {
                b.set_sensitive(false)
            }
        });
        let close = btn("", "关闭", "", 0);
        close.connect_clicked(|b| parent(b).close());
        foot.append(&check);
        foot.append(&space());
        foot.append(&close);
        w.present()
    }
}
