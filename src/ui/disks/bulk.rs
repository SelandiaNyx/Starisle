use super::*;
use storage::managed::{
    self,
    bulk::{Candidate, Preview},
};

impl Ui {
    pub(super) fn bulk_dialog(self: &App) {
        let (w, body, foot, error) = window(&self.win, "一键迁移游戏", 550);
        let db = self.lib.borrow();
        let default = db
            .config
            .game_dir
            .as_ref()
            .and_then(|t| t.path.to_str())
            .unwrap_or("");
        let (row, path) = input("迁移到", default, "选择存放已有游戏的文件夹", Some(true));
        body.append(&row);
        body.append(&wrapped(
            "优先使用默认游戏存放目录。在这里换位置仅对本次迁移生效。",
            "muted",
        ));
        body.append(&wrapped("先扫描所有已入库的游戏，预览所需空间并选择要迁移的版本。游戏设置、时长和存档记录都会保留。","small"));
        let go = buttons(&foot, "预览迁移");
        let ui = self.clone();
        go.connect_clicked(move |b| {
            if ui.file_busy() {
                complain(&error, "请先关闭游戏并等待文件任务结束。");
                return;
            }
            let result = managed::select(Path::new(path.text().trim()), &ui.root, &ui.lib.borrow());
            let target = match result {
                Ok(Some(t)) => t,
                Ok(None) => {
                    complain(&error, "请先选择迁移目标。");
                    return;
                }
                Err(e) => {
                    complain(&error, &e);
                    return;
                }
            };
            parent(b).close();
            ui.bulk_preview(target);
        });
        w.present()
    }
    fn bulk_preview(self: &App, target: Root) {
        let (w, body, foot, _) = window(&self.win, "正在扫描游戏", 450);
        foot.set_visible(false);
        let spin = gtk::Spinner::new();
        spin.start();
        body.append(&spin);
        body.append(&wrapped(
            "正在检查游戏目录、共享文件和硬盘空间。关闭此窗口会放弃预览。",
            "muted",
        ));
        w.present();
        self.drives.scanning.set(true);
        let hold = self.win.application().unwrap().hold();
        let ui = self.clone();
        let db = ui.lib.borrow().clone();
        let base = ui.root.clone();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let result = gio::spawn_blocking(move || Preview::scan(&base, &db, target)).await;
            ui.drives.scanning.set(false);
            if ui.tab.get() == PAGE {
                ui.render();
            }
            if !w.is_visible() {
                return;
            }
            w.close();
            match result {
                Ok(Ok(plan)) => ui.bulk_confirm(plan),
                Ok(Err(e)) => ui.problem("无法预览迁移", &e),
                Err(_) => ui.problem("扫描中断", "未移动游戏，请重试。"),
            }
        });
    }
    fn bulk_confirm(self: &App, plan: Preview) {
        let (w, body, foot, error) = window(&self.win, "确认迁移游戏", 694);
        let target = wrapped(&format!("迁移到    {}", plan.target.path.display()), "h3");
        target.set_selectable(true);
        target.set_focusable(false);
        body.append(&target);
        let free = plan.free;
        body.append(&wrapped(
            &format!(
                "可用 {}    ·    已在目标内 {} 项    ·    跳过 {} 项",
                size(free),
                plan.already,
                plan.skipped.len()
            ),
            "muted",
        ));
        if !plan.skipped.is_empty() {
            let details = gtk::Expander::new(Some("查看跳过原因"));
            let list = wrapped(&plan.skipped.join("\n"), "small");
            list.set_selectable(true);
            details.set_child(Some(&list));
            body.append(&details);
        }
        if plan.ready.is_empty() {
            body.append(&txt("没有需要迁移的游戏。", "status"));
            foot.append(&space());
            let close = btn("", "关闭", "primary", 1);
            close.connect_clicked(|b| parent(b).close());
            foot.append(&close);
            w.present();
            return;
        }
        body.append(&wrapped(
            "将复制下列完整游戏目录。同名目录自动加序号。请核对来源，迁移时暂停游戏与同步工具。",
            "small",
        ));
        if plan.ready.iter().any(|item| item.shared) {
            body.append(&wrapped(
                "标有「共享」的版本会先在原盘恢复文件，迁移后可重新共享。",
                "status",
            ));
        }
        let clear =
            gtk::CheckButton::with_label("每项校验并入库成功后直接删除原游戏目录，不经过回收站");
        clear.set_active(true);
        body.append(&clear);
        let actions = h(7);
        let current = btn("", "仅当前版本", "", 0);
        let all = btn("", "全选", "", 0);
        let none = btn("", "清空选择", "", 0);
        actions.append(&current);
        actions.append(&all);
        actions.append(&none);
        body.append(&actions);
        let mut controls = Vec::new();
        let mut history = false;
        for item in &plan.ready {
            if item.history && !history {
                history = true;
                body.append(&txt("历史版本   ·   可按需一起迁移", "muted"));
            }
            let row = area(H, 10, "panelrow");
            let check = gtk::CheckButton::new();
            check.set_active(!item.history);
            check.set_tooltip_text(Some(&item.name));
            row.append(&check);
            let info = v(4);
            info.set_hexpand(true);
            info.append(&one(&item.name, "h3"));
            let path = one(&short_path(item.from()), "small");
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            path.set_tooltip_text(Some(&item.from().to_string_lossy()));
            info.append(&path);
            row.append(&info);
            if item.shared {
                row.append(&txt("共享", "tag"));
            }
            row.append(&txt(&size(item.bytes), "status"));
            body.append(&row);
            controls.push((check, item.history, item.bytes));
        }
        current.set_visible(history);
        let total = txt("", "muted");
        foot.append(&total);
        let go = buttons(&foot, "开始迁移");
        let controls = Rc::new(controls);
        let changing = Rc::new(Cell::new(false));
        let refresh = {
            let controls = Rc::downgrade(&controls);
            let action = go.downgrade();
            Rc::new(move || {
                let (Some(rows), Some(action)) = (controls.upgrade(), action.upgrade()) else {
                    return;
                };
                let (n, bytes) = rows
                    .iter()
                    .filter(|(c, _, _)| c.is_active())
                    .fold((0, 0u64), |(n, b), (_, _, s)| (n + 1, b.saturating_add(*s)));
                total.set_text(&format!("已选 {n} 项    ·    需要 {}", size(bytes)));
                action.set_sensitive(n > 0 && bytes <= free);
                if bytes > free {
                    complain(&error, "目标盘可用空间不足，请减少选择或更换目录。");
                } else {
                    error.set_visible(false);
                }
            })
        };
        for (check, _, _) in controls.iter() {
            let flag = changing.clone();
            let run = refresh.clone();
            check.connect_toggled(move |_| {
                if !flag.get() {
                    run()
                }
            });
        }
        for (button, mode) in [(all, 0), (current, 1), (none, 2)] {
            let rows = controls.clone();
            let flag = changing.clone();
            let run = refresh.clone();
            button.connect_clicked(move |_| {
                flag.set(true);
                for (c, old, _) in rows.iter() {
                    c.set_active(mode == 0 || mode == 1 && !*old);
                }
                flag.set(false);
                run()
            });
        }
        refresh();
        let ui = self.clone();
        go.connect_clicked(move |b| {
            if ui.file_busy() {
                ui.notify("请先关闭游戏并等待文件任务结束。");
                return;
            }
            let jobs = plan
                .ready
                .iter()
                .zip(controls.iter())
                .filter(|(_, c)| c.0.is_active())
                .map(|(item, _)| item.clone())
                .collect::<Vec<_>>();
            if jobs.is_empty() {
                return;
            }
            parent(b).close();
            ui.bulk_run(jobs, clear.is_active());
        });
        w.present();
    }

    fn bulk_run(self: &App, jobs: Vec<Candidate>, remove: bool) {
        let (w, body, foot, _) = window(&self.win, "正在迁移游戏", 500);
        w.set_deletable(false);
        w.connect_close_request(|_| glib::Propagation::Stop);
        let status = wrapped("", "h3");
        body.append(&status);
        let progress = gtk::ProgressBar::new();
        body.append(&progress);
        body.append(&wrapped(
            "每款游戏独立校验并保存。请勿断开硬盘或修改文件。",
            "small",
        ));
        foot.append(&space());
        let stop = btn("", "完成当前项后停止", "", 0);
        let cancel = Rc::new(Cell::new(false));
        let flag = cancel.clone();
        stop.connect_clicked(move |b| {
            flag.set(true);
            b.set_sensitive(false);
            b.set_label("正在等待当前项完成…");
        });
        foot.append(&stop);
        w.present();
        self.storing.set(true);
        self.drives.scanning.set(true);
        let hold = self.win.application().unwrap().hold();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let n = jobs.len();
            let mut issues = vec![];
            let mut completed = 0;
            let mut attempted = 0;
            let mut failed = 0;
            for (i, item) in jobs.into_iter().enumerate() {
                if cancel.get() {
                    break;
                }
                attempted += 1;
                let title = item.name.clone();
                status.set_text(&format!("{} / {n}    正在复制并校验 {title}", i + 1));
                progress.set_fraction(i as f64 / n as f64);
                let base = ui.root.clone();
                let db = ui.lib.borrow().clone();
                let result = gio::spawn_blocking(move || item.prepare(&base, &db))
                    .await
                    .unwrap_or_else(|_| Err("复制中断，请核对原目录。".into()))
                    .and_then(|job| job.save(&ui.root, &mut ui.lib.borrow_mut()));
                match result {
                    Err(e) => {
                        failed += 1;
                        issues.push(format!("{title} · {e}"));
                    }
                    Ok(cleanup) => {
                        completed += 1;
                        if remove {
                            status.set_text(&format!(
                                "{} / {n}    正在检查并清理 {title} 的原目录",
                                i + 1
                            ));
                            issues.extend(
                                gio::spawn_blocking(move || cleanup.run())
                                    .await
                                    .unwrap_or_else(|_| {
                                        vec![format!("{title} · 清理中断，请核对原目录。")]
                                    }),
                            );
                        }
                    }
                }
            }
            w.destroy();
            ui.drives.scanning.set(false);
            ui.storing.set(false);
            ui.reports.take();
            ui.drives.usage.take();
            ui.drives.duplicate.take();
            ui.drives.orphan.take();
            let mut summary = format!(
                "已迁移 {completed} 项，失败 {failed} 项，未执行 {} 项。",
                n - attempted
            );
            if !remove && completed > 0 {
                summary.push_str("原目录已保留。");
            }
            ui.drives.msg.replace(summary.clone());
            ui.refresh_roots();
            ui.render();
            if issues.is_empty() {
                ui.notify(&summary);
            } else {
                ui.problem("迁移结果", &format!("{summary}\n{}", issues.join("\n")));
            }
        });
    }
}
