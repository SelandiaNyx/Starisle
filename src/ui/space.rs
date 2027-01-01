use super::*;
use crate::sharing::{self, Report};

pub(super) fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GiB", bytes as f64 / (1u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1u64 << 20) as f64)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{bytes} B")
    }
}
pub(super) fn change(n: Option<i64>) -> String {
    match n {
        None => "暂无读数".into(),
        Some(0) => size(0),
        Some(n) => format!(
            "{}{}",
            if n < 0 { "−" } else { "+" },
            size(n.unsigned_abs())
        ),
    }
}
fn totals(items: &[Report]) -> (usize, u64) {
    items
        .iter()
        .filter_map(|r| r.plan.as_ref().ok())
        .fold((0, 0), |(n, b), p| (n + p.files.len(), b + p.size()))
}
impl Ui {
    pub(super) fn open_sharing(self: &App) {
        let pending = self.drives.scanning_dedup();
        self.drives.in_dedup.set(pending);
        self.tab.set(7);
        self.search.set_text("");
        self.reset();
        if !pending {
            self.start_check()
        }
    }

    pub(super) fn start_check(self: &App) {
        if self.storing.get() || self.indexing.get() || self.checking.replace(true) {
            return;
        }
        self.reports.replace(None);
        let base = self.root.clone();
        let db = self.lib.borrow().clone();
        self.render();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                (
                    sharing::scan(&base, &db.games),
                    crate::storage::ComponentSpace::read(&base, &db),
                )
            })
            .await;
            ui.checking.set(false);
            match result {
                Ok((reports, totals)) => {
                    ui.component_space.set(totals);
                    ui.reports.replace(Some(reports));
                }
                Err(_) => ui.notify("扫描中止，请重试"),
            }
            if !ui.drives.in_dedup.get() && ui.tab.get() == 7 {
                ui.render();
            }
        });
    }
    pub(super) fn storage_page(self: &App, db: &Library, query: &str) {
        let head = h(10);
        head.append(&txt("文件共享", "h1"));
        head.append(&space());
        let dup = self.drives.in_dedup.get();
        for (go, title) in [(false, "引擎组件"), (true, "通用与数据块去重")] {
            let b = btn("", title, if dup == go { "chosen" } else { "flat" }, 0);
            let ui = self.clone();
            b.connect_clicked(move |_| {
                ui.drives.in_dedup.set(go);
                ui.search.set_text("");
                ui.reset();
                if !go && ui.reports.borrow().is_none() {
                    ui.start_check()
                }
            });
            head.append(&b);
        }
        if dup {
            head.set_margin_bottom(17);
            self.body.append(&head);
            self.duplicates_page(db, query);
            return;
        }
        let scan = btn("", "重新扫描", "", 0);
        let pending = self.checking.get() || self.storing.get() || self.indexing.get();
        scan.set_sensitive(!pending && !db.games.is_empty());
        let ui = self.clone();
        scan.connect_clicked(move |_| ui.start_check());
        head.append(&scan);
        self.body.append(&head);
        if pending {
            let label = if self.storing.get() {
                "正在校验和处理文件，请勿断开硬盘…"
            } else if self.indexing.get() {
                "组件入库完成后将自动检查…"
            } else {
                "正在逐个比对游戏原件与仓库副本…"
            };
            let row = h(12);
            let spinner = gtk::Spinner::new();
            spinner.start();
            row.append(&spinner);
            row.append(&txt(label, "sub"));
            row.set_halign(Align::Center);
            row.set_margin_top(80);
            self.body.append(&row);
            return;
        }
        let reports = self.reports.borrow();
        let Some(all) = reports.as_ref() else { return };
        if all.is_empty() {
            let note = txt("导入游戏后，即可扫描可共享的文件。", "muted");
            note.set_margin_top(32);
            self.body.append(&note);
            return;
        }
        let mut bytes = 0;
        let mut files = 0;
        let mut shared = 0;
        let mut count = 0;
        for r in all {
            if let Ok(p) = &r.plan {
                if r.shared {
                    shared += p.size()
                } else if !p.files.is_empty() {
                    bytes += p.size();
                    files += p.files.len();
                    count += 1
                }
            }
        }
        let usage = self.component_space.get();
        let valid = all.iter().all(|r| !r.shared || r.plan.is_ok());
        let net = usage.net(shared).filter(|_| valid);
        let display = net
            .map(|x| size(x.unsigned_abs()))
            .unwrap_or_else(|| "暂不可用".into());
        let stats = super::insights::metrics([
            (
                if net.is_some_and(|n| n < 0) {
                    "仓库额外占用"
                } else {
                    "组件净节省"
                },
                display,
            ),
            ("已移除原件", size(shared)),
            (
                "仓库对象占用",
                usage.store.map(size).unwrap_or_else(|| "未知".into()),
            ),
            ("可回收原件", size(bytes)),
        ]);
        stats.set_margin_top(16);
        self.body.append(&stats);
        let mut info = String::from("净节省按已移除原件减去全部仓库对象计算，含尚未回收的副本。");
        if let (Some(before), Some(net)) = (
            usage
                .games
                .and_then(|n| n.checked_add(shared))
                .filter(|n| *n > 0),
            net,
        ) {
            info.push_str(&format!(
                "相对游戏原始大小 {}，{} {:.2}%。",
                size(before),
                if net < 0 { "额外占用" } else { "节省" },
                net.unsigned_abs() as f64 * 100. / before as f64
            ));
        }
        info.push_str(&format!("\n可回收 {count} 款游戏的 {files} 个文件。以上为逻辑大小，实际可用空间受压缩和快照影响。"));
        if let Some(delta) = db.config.last_component_change {
            info.push_str(&format!("上次操作可用空间变化 {}。", change(Some(delta))));
        }
        self.body.append(&wrapped(&info, "muted"));
        if let Some(prev) = &db.config.last_dedup {
            self.body.append(&wrapped(
                &format!(
                    "上次通用去重   ·   已验证共享 {}   ·   可用空间变化 {}",
                    size(prev.verified),
                    change(prev.change)
                ),
                "status",
            ));
        }
        let tools = h(10);
        margins(&tools, 0, 16);
        let all_button = Button::with_label("全选");
        let selected = txt("未选择游戏", "muted");
        tools.append(&all_button);
        tools.append(&selected);
        tools.append(&space());
        let undo = btn("", "一键恢复全部", "", 0);
        let active: Vec<_> = all.iter().filter(|r| r.shared).cloned().collect();
        if !active.is_empty() {
            let ui = self.clone();
            undo.connect_clicked(move |_| ui.run_storage(active.clone(), true));
            tools.append(&undo);
        }
        let review = btn("", "查看回收清单", "primary", 2);
        review.set_sensitive(false);
        tools.append(&review);
        self.body.append(&tools);
        let mut picks = vec![];
        let mut shown = 0;
        for r in all {
            let g = &r.game;
            if !format!("{} {}", g.display_title(), g.engine)
                .to_lowercase()
                .contains(query)
            {
                continue;
            }
            shown += 1;
            let card = area(V, 0, "well");
            card.set_margin_bottom(10);
            let content = v(8);
            margins(&content, 16, 13);
            let line = h(12);
            let check = gtk::CheckButton::new();
            let available = !r.shared && r.plan.as_ref().is_ok_and(|p| !p.files.is_empty());
            check.set_sensitive(available);
            if available {
                picks.push((check.clone(), r.clone()))
            }
            line.append(&check);
            let title = v(4);
            let label = one(&g.display_title(), "h2");
            label.set_tooltip_text(Some(&g.exe.to_string_lossy()));
            title.append(&label);
            match &r.plan {
                Ok(p) => {
                    let detail = if p.files.is_empty() && p.skipped == 0 {
                        if !g.integration.scanned {
                            "尚未完成组件识别".into()
                        } else if g.engine.is_empty() {
                            "未识别引擎，可使用通用与数据块去重".into()
                        } else {
                            format!("{}   ·   未找到独立运行库，可扫描重复文件", g.engine)
                        }
                    } else {
                        let skipped = if p.skipped > 0 {
                            format!("   ·   跳过 {} 个", p.skipped)
                        } else {
                            String::new()
                        };
                        format!(
                            "{}   ·   {} 个文件{skipped}",
                            if g.engine.is_empty() {
                                "其他引擎"
                            } else {
                                &g.engine
                            },
                            p.files.len()
                        )
                    };
                    title.append(&one(&detail, "muted"));
                    line.append(&title);
                    let n = txt(&size(p.size()), "h2");
                    if available {
                        n.add_css_class("linux")
                    }
                    line.append(&n);
                }
                Err(e) => {
                    let l = one(e, "error");
                    l.set_tooltip_text(Some(e));
                    title.append(&l);
                    line.append(&title);
                }
            }
            if r.shared {
                let b = btn("", "恢复原件", "", 0);
                let current = r.clone();
                let ui = self.clone();
                b.connect_clicked(move |_| ui.run_storage(vec![current.clone()], true));
                line.append(&b)
            } else if available {
                let tag = txt("可回收", "tag");
                tag.set_valign(Align::Center);
                line.append(&tag)
            }
            content.append(&line);
            if let Ok(p) = &r.plan {
                if !p.files.is_empty() {
                    let fold = gtk::Expander::new(Some(if r.shared {
                        "已共享 · 查看文件"
                    } else {
                        "查看文件明细"
                    }));
                    let plan = p.clone();
                    let first = Cell::new(true);
                    fold.connect_expanded_notify(move |fold| {
                        if !fold.is_expanded() || !first.replace(false) {
                            return;
                        }
                        let rows = v(5);
                        rows.set_margin_top(8);
                        rows.set_margin_start(32);
                        let mut last = String::new();
                        for f in &plan.files {
                            if last != f.component {
                                last.clone_from(&f.component);
                                rows.append(&txt(&last, "status"))
                            }
                            let row = h(12);
                            let path = one(&f.rel.to_string_lossy(), "muted");
                            path.set_tooltip_text(Some(&format!(
                                "{}\n{}",
                                f.rel.display(),
                                f.blob.hash
                            )));
                            row.append(&path);
                            row.append(&txt(&size(f.blob.size), "small"));
                            rows.append(&row)
                        }
                        fold.set_child(Some(&rows));
                    });
                    content.append(&fold);
                }
            }
            card.append(&content);
            self.body.append(&card);
        }
        if shown == 0 {
            self.body.append(&txt("没有匹配的游戏", "muted"))
        }
        all_button.set_sensitive(!picks.is_empty());
        let controls: Vec<_> = picks
            .iter()
            .map(|(c, r)| (c.downgrade(), r.plan.as_ref().unwrap().size()))
            .collect();
        let total = controls.len();
        let state = Rc::new(Cell::new((0usize, 0u64)));
        for (c, report) in &picks {
            let state = state.clone();
            let all = all_button.downgrade();
            let n = report.plan.as_ref().unwrap().size();
            let selected = selected.clone();
            let review = review.downgrade();
            c.connect_toggled(move |c| {
                let (count, bytes) = state.get();
                let (count, bytes) = if c.is_active() {
                    (count + 1, bytes + n)
                } else {
                    (count - 1, bytes - n)
                };
                state.set((count, bytes));
                selected.set_text(&format!("已选 {count} 款   ·   {}", size(bytes)));
                if let Some(b) = review.upgrade() {
                    b.set_sensitive(count > 0)
                }
                if let Some(b) = all.upgrade() {
                    b.set_label(if count == total {
                        "取消全选"
                    } else {
                        "全选"
                    })
                }
            });
        }
        all_button.connect_clicked(move |b| {
            let list: Vec<_> = controls.iter().filter_map(|(c, _)| c.upgrade()).collect();
            let on = list.iter().any(|c| !c.is_active());
            for c in list {
                c.set_active(on)
            }
            b.set_label(if on { "取消全选" } else { "全选" });
        });
        let ui = self.clone();
        review.connect_clicked(move |_| {
            let selected = picks
                .iter()
                .filter(|(c, _)| c.is_active())
                .map(|(_, r)| r.clone())
                .collect();
            ui.review_storage(selected)
        });
    }
    fn review_storage(self: &App, items: Vec<Report>) {
        if items.is_empty() {
            return;
        }
        let (w, body, foot, _) = dialogs::window(&self.win, "确认空间回收", 565);
        let (n, bytes) = totals(&items);
        body.append(&txt(
            &format!(
                "{} 款游戏   ·   {n} 个文件   ·   {}",
                items.len(),
                size(bytes)
            ),
            "h2",
        ));
        body.append(&wrapped("确认后将删除这些文件的本地内容，留下只读的零字节占位文件。完整副本保存在公共仓库。请先关闭游戏及更新工具。","sub"));
        body.append(&wrapped("此后请通过星屿启动，并保持仓库在线。移动、更新或单独运行游戏前，请先恢复原件。请勿删除仓库或恢复清单。","status"));
        for r in &items {
            let row = h(8);
            let plan = r.plan.as_ref().unwrap();
            row.append(&one(&r.game.display_title(), "h3"));
            row.append(&txt(
                &format!("{} 个   ·   {}", plan.files.len(), size(plan.size())),
                "muted",
            ));
            body.append(&row)
        }
        let confirm = dialogs::buttons(&foot, "确认回收");
        confirm.remove_css_class("primary");
        confirm.add_css_class("danger");
        let ui = self.clone();
        confirm.connect_clicked(move |b| {
            dialogs::parent(b).close();
            ui.run_storage(items.clone(), false)
        });
        w.present();
    }
    fn run_storage(self: &App, items: Vec<Report>, restore: bool) {
        if self.file_busy() {
            self.notify("请先关闭运行中的游戏，等待其他任务完成。");
            return;
        }
        if items.is_empty() {
            return;
        }
        if !restore {
            let result = self.lib.borrow_mut().enable_sharing(&self.root);
            if let Err(e) = result {
                self.problem("无法备份游戏库", &e);
                return;
            }
        }
        self.storing.set(true);
        self.render();
        self.win.set_sensitive(false);
        let base = self.root.clone();
        let db = self.lib.borrow().games.clone();
        let ui = self.clone();
        let hold = self.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _keep = hold;
            let result = gio::spawn_blocking(move || {
                let meter =
                    crate::storage::Meter::start(items.iter().filter_map(|r| r.game.exe.parent()));
                let mut done = 0;
                let mut errors = vec![];
                for item in items {
                    let Some(game) = db
                        .iter()
                        .find(|g| g.id == item.game.id && g.exe == item.game.exe)
                    else {
                        errors.push("游戏库已变化，请重新扫描".into());
                        continue;
                    };
                    let result = if restore {
                        sharing::restore(&base, game)
                    } else {
                        item.plan
                            .and_then(|p| sharing::reclaim(&base, &db, game, &p))
                    };
                    match result {
                        Ok(()) => done += 1,
                        Err(e) => errors.push(format!("{} · {e}", game.title)),
                    }
                }
                (done, errors, meter.change())
            })
            .await;
            ui.storing.set(false);
            ui.win.set_sensitive(true);
            let (done, errors, delta) =
                result.unwrap_or_else(|_| (0, vec!["任务中断，请检查恢复清单。".into()], None));
            ui.update(|db| db.config.last_component_change = delta);
            ui.drives.invalidate_plan();
            let msg = format!(
                "{} {done} 款游戏",
                if restore {
                    "已恢复"
                } else {
                    "已启用共享"
                }
            );
            ui.start_check();
            if errors.is_empty() {
                ui.notify(&msg)
            } else {
                ui.problem(&msg, &errors.join("\n"))
            }
        });
    }
}
