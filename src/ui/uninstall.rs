use super::*;
use crate::{
    sharing,
    storage::managed::uninstall::{Options, Plan},
};
use dialogs::{buttons, complain, parent, window};
use space::{change, size};

fn path_label(s: &str) -> Label {
    let label = wrapped(s, "small");
    label.set_selectable(true);
    label.set_focusable(false);
    label
}

impl Ui {
    pub(super) fn pick_removals(self: &App, ids: &[String]) {
        let (w, body, foot, _) = window(&self.win, "批量删除游戏", 660);
        let actions = h(8);
        let query = gtk::SearchEntry::new();
        query.set_placeholder_text(Some("按名称或路径筛选"));
        query.set_hexpand(true);
        let all = btn("", "全选当前结果", "", 0);
        let clear = btn("", "清空选择", "", 0);
        actions.append(&query);
        actions.append(&all);
        actions.append(&clear);
        body.append(&actions);
        let list = v(6);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(298)
            .child(&list)
            .build();
        body.append(&scroll);
        body.append(&wrapped(
            "下一步可选择只移出游戏库，或一并删除文件。筛选不会取消已有勾选。",
            "small",
        ));
        let total = txt("已选 0 款", "muted");
        foot.append(&total);
        let go = buttons(&foot, "下一步");
        go.set_sensitive(false);
        let db = self.lib.borrow();
        let games = db
            .games
            .iter()
            .map(|g| (&g.id, g))
            .collect::<std::collections::HashMap<_, _>>();
        let selected = Rc::new(RefCell::new(HashSet::<String>::new()));
        let mut rows = vec![];
        for id in ids {
            let Some(g) = games.get(id) else { continue };
            let check = gtk::CheckButton::new();
            check.add_css_class("panelrow");
            let row = h(10);
            let title = g.display_title();
            let info = v(3);
            info.append(&one(&title, "h3"));
            let path = one(&disks::short_path(&g.exe), "small");
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            info.append(&path);
            row.append(&info);
            if !g.previous.is_empty() {
                row.append(&txt(&format!("历史 {}", g.previous.len()), "tag"));
            }
            if sharing::managed(&self.root, g) {
                row.append(&txt("共享", "tag"));
            }
            check.set_tooltip_text(Some(&g.exe.to_string_lossy()));
            check.set_child(Some(&row));
            let selection = selected.clone();
            let label = total.clone();
            let next = go.clone();
            let id = id.clone();
            check.connect_toggled(move |c| {
                let mut active = selection.borrow_mut();
                if c.is_active() {
                    active.insert(id.clone());
                } else {
                    active.remove(&id);
                }
                label.set_text(&format!("已选 {} 款", active.len()));
                next.set_sensitive(!active.is_empty());
            });
            list.append(&check);
            rows.push((check, format!("{title} {}", g.exe.display()).to_lowercase()));
        }
        let rows = Rc::new(rows);
        let items = rows.clone();
        query.connect_search_changed(move |q| {
            let query = q.text().trim().to_lowercase();
            for (item, key) in items.iter() {
                item.set_visible(key.contains(&query));
            }
        });
        let items = rows.clone();
        all.connect_clicked(move |_| {
            for (item, _) in items.iter().filter(|(c, _)| c.is_visible()) {
                item.set_active(true);
            }
        });
        clear.connect_clicked(move |_| {
            for (item, _) in rows.iter() {
                item.set_active(false);
            }
        });
        let ui = self.clone();
        go.connect_clicked(move |b| ui.removal_options(&parent(b), selected.borrow().clone()));
        w.present();
    }
    pub(super) fn removal_options(self: &App, owner: &gtk::Window, ids: HashSet<String>) {
        let (w, body, foot, error) = window(owner, "移出或删除游戏", 590);
        let db = self.lib.borrow();
        let games = db
            .games
            .iter()
            .filter(|g| ids.contains(&g.id))
            .collect::<Vec<_>>();
        if games.len() != ids.len() || games.is_empty() {
            self.notify("游戏库已变化，请重新选择。");
            return;
        }
        let title = if games.len() == 1 {
            games[0].display_title()
        } else {
            format!("已选择 {} 款游戏", games.len())
        };
        body.append(&wrapped(&title, "h2"));
        let retain = gtk::CheckButton::with_label("仅移出游戏库");
        retain.set_active(true);
        let files = gtk::CheckButton::with_label("移出并删除游戏文件");
        files.set_group(Some(&retain));
        body.append(&retain);
        body.append(&wrapped(
            "保留所有版本的文件、前缀及存档。要保留的共享版本会先自动恢复原件。",
            "small",
        ));
        body.append(&sep());
        body.append(&files);
        let extra = area(V, 8, "panelrow");
        let history = gtk::CheckButton::with_label("同时删除历史版本的游戏文件");
        history.set_visible(games.iter().any(|g| !g.previous.is_empty()));
        let prefixes = gtk::CheckButton::with_label("删除独占的 Wine / Proton 前缀");
        let saves = gtk::CheckButton::with_label("删除存档（外部目录仅清理明确识别的文件）");
        let backups = gtk::CheckButton::with_label("删除全部存档备份（含手动备份）");
        for c in [&history, &prefixes, &saves, &backups] {
            extra.append(c);
        }
        extra.append(&wrapped(
            "选项只应用于要删除的版本。其他游戏共用的前缀、自定义前缀和公共仓库都会保留。",
            "small",
        ));
        files
            .bind_property("active", &extra, "visible")
            .sync_create()
            .build();
        body.append(&extra);
        body.append(&wrapped(
            "直接删除的版本无需恢复共享文件。下一步可核对目录和预计释放空间。",
            "small",
        ));
        let go = buttons(&foot, "查看清单");
        let ui = self.clone();
        go.connect_clicked(move |b| {
            if ui.file_busy() {
                complain(&error, "请先关闭游戏并等待文件任务结束。");
                return;
            }
            let options = if files.is_active() {
                Options {
                    files: true,
                    history: history.is_active(),
                    prefixes: prefixes.is_active(),
                    saves: saves.is_active(),
                    backups: backups.is_active(),
                }
            } else {
                Options::default()
            };
            ui.preview_removals(&parent(b), ids.clone(), options);
        });
        w.set_default_height(511);
        w.present();
    }

    fn preview_removals(self: &App, owner: &gtk::Window, ids: HashSet<String>, options: Options) {
        let (w, body, foot, _) = window(owner, "正在核对游戏文件", 430);
        foot.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        body.append(&spinner);
        body.append(&wrapped(
            "正在检查目录、共享引用和占用空间。关闭窗口可放弃预览。",
            "muted",
        ));
        w.present();
        let hold = self.win.application().unwrap().hold();
        let ui = self.clone();
        let base = ui.root.clone();
        let db = ui.lib.borrow().clone();
        let owner = owner.clone();
        let count = ids.len();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let result = gio::spawn_blocking(move || Plan::scan(&base, &db, ids, options)).await;
            if !w.is_visible() {
                return;
            }
            w.close();
            match result {
                Ok(Ok(plan)) => ui.confirm_removals(&owner, count, plan),
                other => {
                    let (w, body, foot, _) = window(&owner, "未移出游戏", 526);
                    let msg = match other {
                        Ok(Err(e)) => e,
                        _ => "预览任务中断，请重试。".into(),
                    };
                    body.append(&path_label(&msg));
                    foot.append(&space());
                    let back = btn("", "返回修改", "primary", 0);
                    back.connect_clicked(|b| parent(b).close());
                    foot.append(&back);
                    w.present();
                }
            }
        });
    }

    fn confirm_removals(self: &App, owner: &gtk::Window, count: usize, plan: Plan) {
        let deleting = plan.destructive();
        let (w, body, foot, error) = window(
            owner,
            if deleting {
                "确认删除游戏"
            } else {
                "确认移出游戏库"
            },
            684,
        );
        let head = h(10);
        head.append(&txt(&format!("移出 {count} 款游戏"), "h2"));
        head.append(&space());
        let expected = if plan.bytes >= plan.restoring {
            format!("预计释放 {}", size(plan.bytes - plan.restoring))
        } else {
            format!("预计需额外空间 {}", size(plan.restoring - plan.bytes))
        };
        head.append(&txt(&expected, "status"));
        body.append(&head);
        if plan.restoring > 0 {
            body.append(&wrapped(
                &format!(
                    "要保留的共享版本将先恢复原件，需预留 {}。",
                    size(plan.restoring)
                ),
                "muted",
            ));
        }
        if deleting {
            body.append(&wrapped("将永久删除下列目录中的文件，包括补丁和模组。仅能保护识别到的存档，请先备份。快照、压缩和共享区段会影响实际释放量。","muted"));
        } else {
            body.append(&wrapped("游戏文件、前缀、存档和备份均保留。", "muted"));
        }
        body.append(&wrapped("移出后，游戏设置、历史版本和游玩记录将从库中移除，保留的备份不会自动关联到重新导入的条目。","small"));
        for item in &plan.lines {
            let card = area(V, 5, "panelrow");
            let line = h(8);
            line.append(&one(&item.title, "h3"));
            if deleting {
                line.append(&txt(&size(item.bytes), "tag"));
            }
            card.append(&line);
            for s in &item.details {
                card.append(&path_label(s));
            }
            body.append(&card);
        }
        let ack = gtk::CheckButton::with_label("我已核对路径，确认永久删除，不经过回收站");
        if deleting {
            foot.append(&ack);
        }
        let ok = buttons(
            &foot,
            if deleting {
                "永久删除"
            } else {
                "确认移出"
            },
        );
        if deleting {
            ok.remove_css_class("primary");
            ok.add_css_class("danger");
            ack.bind_property("active", &ok, "sensitive")
                .sync_create()
                .build();
        }
        let ui = self.clone();
        let pending = RefCell::new(Some(plan));
        ok.connect_clicked(move |b| {
            if deleting && !ack.is_active() {
                return;
            }
            if ui.file_busy() {
                complain(&error, "请关闭游戏并等待文件任务结束。");
                return;
            }
            let Some(plan) = pending.take() else {
                return;
            };
            let mut dialog = parent(b);
            while let Some(owner) = dialog.transient_for() {
                if owner == ui.win {
                    break;
                }
                dialog = owner;
            }
            dialog.close();
            ui.run_removals(plan, count);
        });
        w.present();
    }

    fn run_removals(self: &App, plan: Plan, count: usize) {
        self.storing.set(true);
        let (w, body, foot, _) = window(&self.win, "正在移出游戏", 475);
        foot.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        body.append(&spinner);
        let status = wrapped("正在复查游戏和保留版本，请勿断开硬盘或修改文件。", "muted");
        body.append(&status);
        w.set_deletable(false);
        w.connect_close_request(|_| glib::Propagation::Stop);
        w.present();
        let ui = self.clone();
        let hold = ui.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let base = ui.root.clone();
            let prepared = gio::spawn_blocking(move || plan.prepare(&base))
                .await
                .unwrap_or_else(|_| Err("复查中断，未删除文件。".into()))
                .and_then(|job| {
                    job.commit(&ui.root, &mut ui.lib.borrow_mut())?;
                    Ok(job)
                });
            let job = match prepared {
                Ok(job) => job,
                Err(e) => {
                    w.destroy();
                    ui.storing.set(false);
                    ui.reports.take();
                    ui.drives.removed_games();
                    ui.render();
                    ui.problem("未删除游戏文件", &e);
                    return;
                }
            };
            status.set_text("已从游戏库移出，正在处理清单中的文件…");
            let base = ui.root.clone();
            let result = gio::spawn_blocking(move || job.run(&base))
                .await
                .unwrap_or_else(|_| Err("清理任务中断，请检查原目录。".into()));
            w.destroy();
            ui.storing.set(false);
            ui.reports.take();
            ui.drives.removed_games();
            ui.refresh_roots();
            ui.reset();
            match result {
                Ok(out) if out.warnings.is_empty() => {
                    let delta = out.change.map_or_else(String::new, |n| {
                        format!("   ·   可用空间变化 {}", change(Some(n)))
                    });
                    ui.notify(&format!("已移出 {count} 款游戏{delta}"));
                }
                Ok(out) => ui.problem("已移出，部分文件未能清理", &out.warnings.join("\n")),
                Err(e) => ui.problem("已移出，请检查剩余文件", &e),
            }
        });
    }
}
