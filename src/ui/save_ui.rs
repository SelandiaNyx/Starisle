//! Save tasks outlive the visible page. All scans, hashing and copying run off GTK.
use super::*;
use crate::saves::{self, Location, Reason, Record, Report, Schedule};
use space::size;
use std::{collections::HashMap, sync::Arc};

pub(super) const PAGE: usize = 9;
#[derive(Default, Copy, Clone, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Found,
    BackedUp,
    Missing,
}
#[derive(Default)]
pub(super) struct Hub {
    reports: RefCell<HashMap<String, Report>>,
    jobs: RefCell<HashMap<String, String>>,
    errors: RefCell<HashMap<String, String>>,
    deferred: RefCell<HashMap<String, Game>>,
    storage_error: RefCell<Option<String>>,
    scan: Cell<u64>,
    scanning: Cell<bool>,
    editing: Cell<bool>,
    filter: Cell<Filter>,
    expanded: RefCell<String>,
    confirm: RefCell<String>,
    checked: RefCell<HashSet<String>>,
    history_limit: Cell<usize>,
}
impl Hub {
    pub(super) fn busy(&self) -> bool {
        self.editing.get() || !self.jobs.borrow().is_empty()
    }
    pub(super) fn locked(&self, id: &str) -> bool {
        self.jobs.borrow().contains_key(id)
    }
}
enum Task {
    Backup(Reason),
    Restore(String),
    Delete(Vec<String>),
    Trim(Vec<String>),
}
fn button(text: &str, css: &str) -> Button {
    let b = btn("", text, css, 0);
    b.set_valign(Align::Center);
    b
}
fn show_path(p: &Path) -> String {
    p.strip_prefix(glib::home_dir())
        .map(|p| format!("~/{}", p.display()))
        .unwrap_or_else(|_| p.display().to_string())
}
fn path_text(path: &Path) -> Label {
    let label = one(&show_path(path), "muted");
    label.set_tooltip_text(Some(&path.display().to_string()));
    label.set_selectable(true);
    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    label
}
fn time(ts: u64) -> String {
    glib::DateTime::from_unix_local((ts / 1000) as i64)
        .and_then(|d| d.format("%Y-%m-%d %H:%M:%S"))
        .map(|s| s.to_string())
        .unwrap_or_else(|_| "未知时间".into())
}
impl Ui {
    pub(super) fn save_nav(self: &App) -> Button {
        let b = Button::new();
        b.add_css_class("nav");
        let active = self.tab.get() == PAGE;
        if active {
            b.add_css_class("selected")
        }
        let row = h(12);
        row.append(&icon("file", 19, if active { 1 } else { 0 }));
        row.append(&txt("存档管理中心", ""));
        row.append(&space());
        if self.saves.busy() || self.saves.scanning.get() {
            let spin = gtk::Spinner::new();
            spin.start();
            row.append(&spin)
        } else if !self.saves.errors.borrow().is_empty() {
            row.append(&txt("!", "error"))
        }
        b.set_child(Some(&row));
        let ui = self.clone();
        b.connect_clicked(move |_| ui.open_saves());
        b
    }
    pub(super) fn open_saves(self: &App) {
        self.tab.set(PAGE);
        self.saves.confirm.take();
        self.saves.checked.borrow_mut().clear();
        self.search.set_text("");
        self.sc.vadjustment().set_value(0.);
        self.scan_saves()
    }
    fn save_refresh(self: &App) {
        if self.tab.get() == PAGE {
            self.render()
        } else {
            self.sidebar(&self.lib.borrow())
        }
    }
    fn scan_saves(self: &App) {
        let seq = self.saves.scan.get() + 1;
        self.saves.scan.set(seq);
        let root = self.root.clone();
        let games = self.lib.borrow().games.clone();
        let settings = self.lib.borrow().saves.clone();
        self.saves.scanning.set(true);
        self.save_refresh();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                let error = settings.location(&root).check().err();
                let reports = games
                    .iter()
                    .map(|g| (g.id.clone(), saves::inspect(&root, g, &settings)))
                    .collect();
                (error, reports)
            })
            .await;
            if ui.saves.scan.get() != seq {
                return;
            }
            ui.saves.scanning.set(false);
            match result {
                Ok((error, rows)) => {
                    ui.saves.storage_error.replace(error);
                    ui.saves.reports.replace(rows);
                }
                Err(_) => ui.notify("存档扫描未完成，请重试。"),
            }
            ui.save_refresh()
        });
    }
    pub(super) fn auto_save(self: &App, game: &Game, reason: Reason) {
        let schedule = self.lib.borrow().saves.schedule;
        if schedule == Schedule::Manual || (reason == Reason::Timed && schedule != Schedule::Timed)
        {
            return;
        }
        if self.saves.locked(&game.id) {
            if reason == Reason::Exit {
                self.saves
                    .deferred
                    .borrow_mut()
                    .insert(game.id.clone(), game.clone());
            }
            return;
        }
        // The user can adjust a game's limit while it is running.
        let Some(current) = self
            .lib
            .borrow()
            .games
            .iter()
            .find(|g| g.id == game.id)
            .cloned()
        else {
            return;
        };
        self.run_save_jobs(vec![current], Task::Backup(reason));
    }
    fn run_save_jobs(self: &App, mut games: Vec<Game>, task: Task) {
        let auto = matches!(task, Task::Backup(Reason::Exit | Reason::Timed));
        if !auto && (self.storing.get() || self.saves.editing.get()) {
            self.notify("请先等待文件任务完成。");
            return;
        }
        let label = match &task {
            Task::Backup(_) => "正在备份",
            Task::Restore(_) => "正在恢复",
            Task::Trim(_) | Task::Delete(_) => "正在清理",
        };
        games.retain(|g| {
            !self.saves.locked(&g.id) && (auto || !self.running.borrow().contains(&g.id))
        });
        if games.is_empty() {
            self.notify("当前没有可处理的存档，请先退出游戏并重新扫描。");
            return;
        }
        let batch = games.len() > 1;
        for g in &games {
            self.saves
                .jobs
                .borrow_mut()
                .insert(g.id.clone(), label.into());
            self.saves.errors.borrow_mut().remove(&g.id);
        }
        self.saves.confirm.take();
        self.saves.checked.borrow_mut().clear();
        self.save_refresh();
        let ui = self.clone();
        let settings = self.lib.borrow().saves.clone();
        let hold = self.win.application().unwrap().hold();
        let task = Arc::new(task);
        glib::spawn_future_local(async move {
            let _hold = hold;
            let mut count = 0;
            let mut failed = 0;
            for game in games {
                let root = ui.root.clone();
                let settings = settings.clone();
                let task = task.clone();
                let g = game.clone();
                let config = ui.lib.borrow().config.clone();
                let res = gio::spawn_blocking(move || {
                    crate::storage::data::ensure_active(&root)?;
                    if matches!(task.as_ref(), Task::Backup(_) | Task::Restore(_)) {
                        config.check_game_disk(&g.exe)?;
                    }
                    match task.as_ref() {
                        Task::Backup(reason) => {
                            saves::backup(&root, &g, &settings, *reason).map(|opt| {
                                opt.map(|r| {
                                    format!(
                                        "{}完成，{} 个文件 · {}",
                                        reason.title(),
                                        r.count,
                                        size(r.bytes)
                                    )
                                })
                            })
                        }
                        Task::Restore(key) => saves::restore(&root, &g, &settings, key).map(Some),
                        Task::Delete(keys) => saves::delete_selected(&root, &g, keys)
                            .map(|n| Some(format!("已删除 {n} 份历史备份。"))),
                        Task::Trim(keys) => saves::prune(&root, &g, &settings, Some(keys))
                            .map(|n| Some(format!("已清理 {n} 份超额自动备份。"))),
                    }
                })
                .await
                .unwrap_or_else(|_| Err("存档任务意外停止，请检查磁盘。".into()));
                ui.saves.jobs.borrow_mut().remove(&game.id);
                match res {
                    Ok(Some(msg)) => {
                        count += 1;
                        if !batch {
                            ui.notify(&format!("{} · {msg}", game.title))
                        }
                    }
                    Ok(None) => {
                        if !auto && !batch {
                            ui.notify("没有找到可备份的存档，请检查存档目录。")
                        }
                    }
                    Err(e) => {
                        failed += 1;
                        if !batch {
                            ui.notify(&format!("{} · {e}", game.title))
                        }
                        ui.saves.errors.borrow_mut().insert(game.id.clone(), e);
                    }
                }
                let pending = ui.saves.deferred.borrow_mut().remove(&game.id);
                if let Some(next) = pending {
                    ui.auto_save(&next, Reason::Exit)
                }
            }
            if batch {
                ui.notify(&format!("已备份 {count} 款游戏，{failed} 款失败。"))
            }
            if ui.tab.get() == PAGE {
                ui.scan_saves()
            } else {
                ui.save_refresh()
            }
        });
    }
    fn path_editor(self: &App, trigger: &Button, game: Option<Game>) -> Row {
        let form = v(7);
        let note = if game.is_some() {
            "只选择这款游戏专用的存档目录。保存后将使用此目录，替代自动识别的位置。"
        } else {
            "将在所选目录中创建 Starisle-Saves 文件夹。原有备份仍保留在原位置。"
        };
        form.append(&wrapped(note, "muted"));
        let row = h(8);
        let path = gtk::Entry::new();
        path.set_hexpand(true);
        path.set_placeholder_text(Some("输入现有文件夹的绝对路径，或点击浏览"));
        row.append(&path);
        let input = path.clone();
        let browse = button("浏览…", "");
        browse.connect_clicked(move |b| {
            let dialog = gtk::FileDialog::builder().title("选择文件夹").build();
            let target = input.clone();
            dialog.select_folder(
                Some(&dialogs::parent(b)),
                gio::Cancellable::NONE,
                move |result| {
                    if let Some(p) = result.ok().and_then(|f| f.path()) {
                        target.set_text(&p.to_string_lossy())
                    }
                },
            );
        });
        row.append(&browse);
        let apply = button("保存", "chosen");
        let field = path.clone();
        let ui = self.clone();
        apply.connect_clicked(move |_| {
            let dir = PathBuf::from(field.text().trim());
            if !dir.is_absolute() {
                ui.notify("请输入文件夹的绝对路径。");
                return;
            }
            ui.apply_save_path(game.clone(), dir);
        });
        let submit = apply.downgrade();
        path.connect_activate(move |_| {
            if let Some(b) = submit.upgrade() {
                b.emit_clicked()
            }
        });
        row.append(&apply);
        let cancel = button("取消", "");
        let hide = form.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(w) = hide.upgrade() {
                w.set_visible(false)
            }
        });
        row.append(&cancel);
        form.append(&row);
        form.set_visible(false);
        let panel = form.clone();
        trigger.connect_clicked(move |_| {
            panel.set_visible(!panel.is_visible());
            if panel.is_visible() {
                path.grab_focus();
            }
        });
        form
    }
    fn apply_save_path(self: &App, game: Option<Game>, path: PathBuf) {
        let ui = self.clone();
        if ui.saves.busy() {
            ui.notify("请等待存档任务完成后再选择位置。");
            return;
        }
        let root = ui.root.clone();
        let db = ui.lib.borrow().clone();
        ui.saves.editing.set(true);
        ui.save_refresh();
        let app = ui.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || -> Res<_> {
                if let Some(mut g) = game {
                    let p = path.canonicalize().map_err(err)?;
                    if p.to_str().is_none() {
                        return Err("目录名不是有效 UTF-8。".into());
                    }
                    g.save_dir = Some(p.clone());
                    let check = saves::inspect(&root, &g, &db.saves);
                    if let Some(e) = check.error {
                        return Err(e);
                    }
                    Ok((Some((g.id, p)), None))
                } else {
                    Ok((None, Some(Location::select(&path, &root, &db.games)?)))
                }
            })
            .await
            .unwrap_or_else(|_| Err("无法检查目录。".into()));
            app.saves.editing.set(false);
            match result {
                Ok((Some((id, p)), _)) => app.set_source(&id, Some(p)),
                Ok((None, location)) => app.set_location(location),
                Err(e) => {
                    app.notify(&e);
                    app.save_refresh()
                }
            }
        });
    }
    fn set_location(self: &App, dir: Option<Location>) {
        if self.saves.busy() {
            self.notify("请等待当前备份或恢复完成。");
            return;
        }
        if self.update(|db| db.saves.location = dir) {
            self.saves.confirm.take();
            self.saves.errors.borrow_mut().clear();
            self.notify("新备份将写入所选位置，已有备份保留在原硬盘。");
            self.scan_saves()
        }
    }
    fn set_source(self: &App, id: &str, p: Option<PathBuf>) {
        if self.saves.locked(id) || self.running.borrow().contains(id) {
            self.notify("请先退出游戏并等待存档任务完成。");
            return;
        }
        if self.update(|db| {
            if let Some(g) = db.games.iter_mut().find(|g| g.id == id) {
                g.save_dir = p
            }
        }) {
            self.saves.errors.borrow_mut().remove(id);
            self.saves.confirm.take();
            self.scan_saves()
        }
    }
    fn open_save_folder(self: &App, path: PathBuf) -> Button {
        let b = tool("folder", "打开目录", 0);
        let ui = self.clone();
        b.connect_clicked(move |_| {
            if let Err(e) = dialogs::reveal(&path) {
                ui.notify(&e)
            }
        });
        b
    }
    fn save_settings(self: &App, db: &Library) {
        let panel = area(V, 0, "well");
        panel.set_margin_top(16);
        panel.set_margin_bottom(17);
        let content = v(11);
        margins(&content, 16, 14);
        let location = db.saves.location(&self.root);
        let top = h(12);
        let badge = area(V, 0, "tile");
        badge.append(&icon("folder", 22, 1));
        badge.set_valign(Align::Center);
        top.append(&badge);
        let info = v(4);
        info.set_hexpand(true);
        info.set_valign(Align::Center);
        info.append(&txt(
            if db.saves.location.is_some() {
                "备份位置 · 自定义"
            } else {
                "备份位置"
            },
            "h3",
        ));
        info.append(&path_text(&location.dir));
        top.append(&info);
        let open = button("打开目录", "");
        let ui = self.clone();
        open.connect_clicked(move |_| {
            if let Err(e) = location.open().and_then(|_| dialogs::reveal(&location.dir)) {
                ui.notify(&e)
            }
        });
        top.append(&open);
        let pick = button(
            if self.saves.editing.get() {
                "检查中…"
            } else {
                "更换位置"
            },
            "",
        );
        pick.set_sensitive(!self.saves.busy());

        top.append(&pick);
        if db.saves.location.is_some() {
            let reset = tool("history", "恢复默认备份位置", 0);
            reset.set_sensitive(!self.saves.busy());
            let ui = self.clone();
            reset.connect_clicked(move |_| ui.set_location(None));
            top.append(&reset)
        }
        content.append(&top);
        content.append(&self.path_editor(&pick, None));
        if let Some(e) = self.saves.storage_error.borrow().as_ref() {
            content.append(&wrapped(e, "error"))
        }
        content.append(&sep());
        let row = h(10);
        row.append(&txt("自动备份", "h3"));
        let choose =
            gtk::DropDown::from_strings(&["退出游戏时", "每 15 分钟及退出时", "仅手动备份"]);
        choose.set_selected(db.saves.schedule as u32);
        let ui = self.clone();
        choose.connect_selected_notify(move |d| {
            let Some(&policy) =
                [Schedule::Exit, Schedule::Timed, Schedule::Manual].get(d.selected() as usize)
            else {
                return;
            };
            if ui.update(|db| db.saves.schedule = policy) {
                ui.notify("备份方式已保存。")
            } else {
                let original = ui.lib.borrow().saves.schedule;
                d.set_selected(original as u32)
            }
        });
        row.append(&choose);
        row.append(&space());
        row.append(&txt("默认保留", "h3"));
        self.limit_controls(&row, None, db.saves.auto_keep);
        content.append(&row);
        content.append(&wrapped(
            "0 表示不限。下次自动备份时清理最早的超额记录，手动备份和恢复前备份不参与自动清理。",
            "small",
        ));
        panel.append(&content);
        self.body.append(&panel);
    }
    pub(super) fn save_page(self: &App, db: &Library, query: &str) {
        let rows = self.saves.reports.borrow();
        let pending = self.saves.scanning.get();
        let head = h(9);
        head.append(&txt("存档管理中心", "h1"));
        head.append(&space());
        let scan = button(
            if pending {
                "扫描中…"
            } else {
                "重新扫描"
            },
            "",
        );
        scan.set_sensitive(!pending && !self.saves.editing.get());
        let ui = self.clone();
        scan.connect_clicked(move |_| {
            ui.saves.confirm.take();
            ui.scan_saves()
        });
        head.append(&scan);
        let all = button("全部备份", "primary");

        let available = db
            .games
            .iter()
            .filter(|g| {
                rows.get(&g.id).is_some_and(|r| r.count > 0)
                    && !self.running.borrow().contains(&g.id)
            })
            .cloned()
            .collect::<Vec<_>>();
        all.set_sensitive(
            !pending
                && !self.saves.busy()
                && !available.is_empty()
                && self.saves.storage_error.borrow().is_none(),
        );
        let ui = self.clone();
        all.connect_clicked(move |_| {
            ui.run_save_jobs(available.clone(), Task::Backup(Reason::Manual))
        });
        head.append(&all);
        self.body.append(&head);
        self.save_settings(db);
        let selected = self.saves.filter.get();
        let filter = |g: &Game, f: Filter| {
            let r = rows.get(&g.id);
            match f {
                Filter::All => true,
                Filter::Found => r.is_some_and(|r| r.count > 0),
                Filter::BackedUp => r.is_some_and(|r| !r.history.is_empty()),
                Filter::Missing => r.is_some_and(|r| r.count == 0),
            }
        };
        let tabs = h(8);
        tabs.set_margin_bottom(14);
        for (mode, name) in [
            (Filter::All, "全部游戏"),
            (Filter::Found, "已识别"),
            (Filter::BackedUp, "有备份"),
            (Filter::Missing, "未找到"),
        ] {
            let count = db.games.iter().filter(|g| filter(g, mode)).count();
            let tab = button(
                &format!("{name}  {count}"),
                if selected == mode { "chosen" } else { "flat" },
            );
            let ui = self.clone();
            tab.connect_clicked(move |_| {
                ui.saves.filter.set(mode);
                ui.saves.confirm.take();
                ui.reset()
            });
            tabs.append(&tab)
        }
        self.body.append(&tabs);
        let mut games = db
            .games
            .iter()
            .rev()
            .filter(|g| {
                filter(g, selected)
                    && (query.is_empty()
                        || g.display_title().to_lowercase().contains(query)
                        || g.engine.to_lowercase().contains(query)
                        || rows.get(&g.id).is_some_and(|r| {
                            r.dirs
                                .iter()
                                .any(|p| p.to_string_lossy().to_lowercase().contains(query))
                        }))
            })
            .collect::<Vec<_>>();
        games.sort_by_key(|g| std::cmp::Reverse(g.last_play));
        if games.is_empty() {
            let empty = if db.games.is_empty() {
                "导入游戏后，可在这里查找和备份存档。"
            } else if pending {
                "正在查找存档…"
            } else {
                "没有符合条件的游戏。"
            };
            let label = txt(empty, "muted");
            label.set_halign(Align::Center);
            label.set_margin_top(42);
            self.body.append(&label);
        }
        for g in games.iter().take(self.limit.get()) {
            self.save_row(g, rows.get(&g.id), db.saves.auto_keep)
        }
        if games.len() > self.limit.get() {
            let more = button("显示更多游戏", "");
            let ui = self.clone();
            more.connect_clicked(move |_| {
                ui.limit.set(ui.limit.get() + LIMIT);
                ui.render()
            });
            self.body.append(&more)
        }
    }
    fn save_row(self: &App, g: &Game, report: Option<&Report>, default_limit: u16) {
        let panel = area(V, 0, "runtime-line");
        panel.set_margin_bottom(9);
        let line = h(12);
        margins(&line, 14, 13);
        let image = art(Some(g), 48, false);
        image.set_size_request(72, 48);
        image.set_valign(Align::Center);
        image.add_css_class("save-cover");
        line.append(&image);
        let id = g.id.clone();
        let open = *self.saves.expanded.borrow() == id;
        let busy = self.saves.locked(&id);
        let running = self.running.borrow().contains(&id);
        let info = v(5);
        info.set_valign(Align::Center);
        info.set_hexpand(true);
        let title = one(&g.display_title(), "h2");
        title.set_tooltip_text(Some(&g.display_title()));
        info.append(&title);
        let found = report.is_some_and(|r| r.count != 0);
        let meta = match report {
            Some(r) if found => format!(
                "{} 个文件  ·  {}  ·  {}",
                r.count,
                size(r.bytes),
                if g.save_dir.is_some() {
                    "自定义目录".into()
                } else {
                    format!("{} 处存档", r.dirs.len())
                }
            ),
            Some(r) if r.error.is_some() => "位置不可用".into(),
            Some(r) if !r.dirs.is_empty() => "已找到目录，暂无存档".into(),
            Some(_) => "未找到存档，可手动指定目录".into(),
            None => "等待扫描…".into(),
        };
        let sub = one(&meta, "small");
        sub.set_tooltip_text(Some(&meta));
        info.append(&sub);
        line.append(&info);
        let latest = v(4);
        latest.set_width_request(123);
        latest.set_valign(Align::Center);
        if let Some(job) = self.saves.jobs.borrow().get(&id) {
            latest.append(&txt(job, "status"))
        } else if running {
            latest.append(&txt("游戏运行中", "status"))
        } else if let Some(r) = report.filter(|r| !r.history.is_empty()) {
            latest.append(&txt(&format!("{} 份备份", r.history.len()), "status"));
            let when = r.history[0].created;
            let stamp = txt(&activity::last(when / 1000), "small");
            stamp.set_tooltip_text(Some(&time(when)));
            latest.append(&stamp)
        } else {
            latest.append(&txt("暂无备份", "muted"))
        }
        line.append(&latest);
        let backup = button("立即备份", "chosen");
        backup.set_sensitive(
            found
                && !running
                && !busy
                && !self.saves.editing.get()
                && self.saves.storage_error.borrow().is_none(),
        );
        let ui = self.clone();
        let game = g.clone();
        backup.connect_clicked(move |_| {
            ui.run_save_jobs(vec![game.clone()], Task::Backup(Reason::Manual))
        });
        line.append(&backup);
        let expand = button(
            if open {
                "收起"
            } else if report.is_some_and(|r| !r.history.is_empty()) {
                "历史"
            } else {
                "详情"
            },
            "",
        );
        let ui = self.clone();
        let target = id.clone();
        expand.connect_clicked(move |_| {
            ui.saves
                .expanded
                .replace(if open { String::new() } else { target.clone() });
            ui.saves.checked.borrow_mut().clear();
            ui.saves.history_limit.set(6);
            ui.saves.confirm.take();
            ui.render()
        });
        line.append(&expand);
        panel.append(&line);
        let errors = self.saves.errors.borrow();
        if let Some(e) = errors
            .get(&id)
            .or_else(|| report.and_then(|r| r.error.as_ref()))
        {
            let msg = wrapped(e, "error");
            margins(&msg, 15, 10);
            msg.set_margin_top(0);
            panel.append(&msg)
        }
        if open {
            let detail = v(10);
            margins(&detail, 15, 14);
            detail.set_margin_top(0);
            detail.append(&sep());
            let head = h(8);
            head.append(&txt(
                if g.save_dir.is_some() {
                    "自定义存档位置"
                } else {
                    "存档位置"
                },
                "h3",
            ));
            head.append(&space());
            if g.save_dir.is_some() {
                let auto = button("恢复自动识别", "");
                let ui = self.clone();
                let target = id.clone();
                auto.set_sensitive(!busy && !running);
                auto.connect_clicked(move |_| ui.set_source(&target, None));
                head.append(&auto);
            }
            let select = button("指定目录", "");
            select.set_tooltip_text(Some("只选择这款游戏的存档文件夹，将替代自动识别的位置。"));
            select.set_sensitive(!self.saves.busy() && !running);

            head.append(&select);
            detail.append(&head);
            detail.append(&self.path_editor(&select, Some(g.clone())));
            if let Some(r) = report {
                if r.dirs.is_empty() {
                    detail.append(&wrapped("可以先在游戏内保存一次，然后重新扫描。若仍未识别，请指定该游戏专用的存档目录。","muted"))
                }
                for path in &r.dirs {
                    let row = h(8);
                    row.append(&path_text(path));
                    row.append(&self.open_save_folder(path.clone()));
                    detail.append(&row);
                }
                if r.damaged > 0 {
                    detail.append(&wrapped(
                        &format!("{} 份历史索引未通过校验，已跳过。", r.damaged),
                        "error",
                    ))
                }
                detail.append(&sep());
                let limits = h(8);
                limits.append(&txt("自动备份上限", "h3"));
                limits.append(&space());
                self.limit_controls(&limits, Some(g), default_limit);
                detail.append(&limits);
                if !r.history.is_empty() {
                    detail.append(&sep());
                    self.manage_history(
                        g,
                        r,
                        &detail,
                        default_limit,
                        busy || running || self.saves.editing.get(),
                    );
                    for record in r.history.iter().take(self.saves.history_limit.get()) {
                        self.history_row(
                            g,
                            record,
                            &detail,
                            busy || running || self.saves.editing.get(),
                        )
                    }
                    if r.history.len() > self.saves.history_limit.get() {
                        let more = button("更多历史版本", "");
                        let ui = self.clone();
                        more.connect_clicked(move |_| {
                            ui.saves
                                .history_limit
                                .set(ui.saves.history_limit.get() + 12);
                            ui.render()
                        });
                        detail.append(&more)
                    }
                }
            }
            panel.append(&detail)
        }
        self.body.append(&panel)
    }
    fn history_row(self: &App, g: &Game, r: &Record, detail: &Row, blocked: bool) {
        let row = h(10);
        let select = gtk::CheckButton::new();
        select.set_active(self.saves.checked.borrow().contains(&r.key));
        select.set_hexpand(true);
        select.add_css_class("snapshot");
        select.set_sensitive(!blocked);
        let key = r.key.clone();
        let ui = self.clone();
        select.connect_toggled(move |b| {
            if b.is_active() {
                ui.saves.checked.borrow_mut().insert(key.clone());
            } else {
                ui.saves.checked.borrow_mut().remove(&key);
            }
            ui.saves.confirm.take();
            let ui = ui.clone();
            glib::idle_add_local_once(move || ui.render());
        });
        row.append(&select);
        let text = v(3);
        text.set_hexpand(true);
        text.set_valign(Align::Center);
        let first = h(9);
        first.append(&txt(&time(r.created), "h3"));
        first.append(&txt(r.reason.title(), "tag"));
        text.append(&first);
        let note = one(
            &format!("{}  ·  {} 个文件  ·  {}", r.title, r.count, size(r.bytes)),
            "small",
        );
        note.set_tooltip_text(Some(&show_path(&r.path)));
        text.append(&note);
        select.set_child(Some(&text));
        row.append(&self.open_save_folder(r.path.clone()));
        let active = *self.saves.confirm.borrow() == r.key;
        let action = button(if active { "取消" } else { "恢复" }, "");
        let key = r.key.clone();
        let ui = self.clone();
        action.set_sensitive((!blocked && self.saves.checked.borrow().is_empty()) || active);
        action.connect_clicked(move |_| {
            ui.saves
                .confirm
                .replace(if active { String::new() } else { key.clone() });
            ui.render()
        });
        row.append(&action);
        detail.append(&row);
        if active {
            let confirm = area(V, 0, "save-confirm");
            let inner = v(9);
            margins(&inner, 13, 12);
            inner.append(&wrapped("将先备份当前存档，再覆盖同名文件、补回缺失文件。其他存档保留。请先退出游戏，确认要写入以下位置。","sub"));
            for p in &r.targets {
                let label = wrapped(&show_path(p), "muted");
                label.set_selectable(true);
                inner.append(&label)
            }
            let accept = button("确认恢复", "primary");
            accept.set_sensitive(!blocked);
            accept.set_halign(Align::End);
            let ui = self.clone();
            let game = g.clone();
            let key = r.key.clone();
            accept.connect_clicked(move |_| {
                ui.run_save_jobs(vec![game.clone()], Task::Restore(key.clone()))
            });
            inner.append(&accept);
            confirm.append(&inner);
            detail.append(&confirm);
            self.reveal_save_confirmation(confirm);
        }
    }
    fn reveal_save_confirmation(&self, confirm: Row) {
        let view = self.sc.clone();
        let box_ = self.body.clone();
        glib::timeout_add_local_once(Duration::from_millis(180), move || {
            if let Some(rect) = confirm.compute_bounds(&box_) {
                let y = rect.y() as f64;
                let adj = view.vadjustment();
                let bottom = y + rect.height() as f64 + 60.;
                if bottom > adj.value() + adj.page_size() {
                    adj.set_value(bottom - adj.page_size());
                }
            }
        });
    }
    fn limit_controls(self: &App, row: &Row, g: Option<&Game>, default: u16) {
        let controls = h(4);
        let field = gtk::Entry::new();
        field.set_input_purpose(gtk::InputPurpose::Digits);
        field.set_width_chars(4);
        field.set_max_width_chars(5);
        field.set_max_length(5);
        field.set_text(&g.and_then(|g| g.auto_keep).unwrap_or(default).to_string());
        field.set_tooltip_text(Some("输入 0 到 9999 的整数，0 表示不限。"));
        controls.append(&field);
        for (sign, delta) in [("−", -1), ("+", 1)] {
            let step = button(sign, "save-step");
            let input = field.clone();
            step.connect_clicked(move |_| {
                let n = input.text().parse::<i32>().unwrap_or_default();
                input.set_text(&(n + delta).clamp(0, 9999).to_string())
            });
            controls.append(&step)
        }
        let inherit = gtk::CheckButton::with_label("跟随默认");
        if let Some(game) = g {
            inherit.set_active(game.auto_keep.is_none());
            controls.set_sensitive(!inherit.is_active());
            let group = controls.clone();
            let value = field.clone();
            inherit.connect_toggled(move |b| {
                group.set_sensitive(!b.is_active());
                if b.is_active() {
                    value.set_text(&default.to_string())
                }
            });
            row.append(&inherit)
        }
        row.append(&controls);
        row.append(&txt("份", "muted"));
        let save = button("保存", "");
        save.set_sensitive(!self.saves.busy());
        let id = g.map(|game| game.id.clone());
        let ui = self.clone();
        save.connect_clicked(move |_| {
            if ui.saves.busy() {
                ui.notify("请等待存档任务完成。");
                return;
            }
            let Ok(n @ 0..=9999) = field.text().trim().parse::<u16>() else {
                ui.notify("请输入 0 到 9999 的整数，0 表示不限。");
                return;
            };
            let follow = inherit.is_active();
            if ui.update(|db| match &id {
                Some(id) => {
                    if let Some(game) = db.games.iter_mut().find(|g| &g.id == id) {
                        game.auto_keep = (!follow).then_some(n)
                    }
                }
                None => db.saves.auto_keep = n,
            }) {
                ui.saves.confirm.take();
                ui.render();
                ui.notify(if follow {
                    "已改为跟随默认上限。"
                } else if n == 0 {
                    "自动备份保留数量已设为不限。"
                } else {
                    "已保存上限。下次自动备份时生效，也可以在历史中立即清理。"
                })
            }
        });
        row.append(&save);
    }
    fn manage_history(self: &App, g: &Game, r: &Report, detail: &Row, default: u16, blocked: bool) {
        let auto = r.history.iter().filter(|r| r.reason.automatic()).count();
        let bytes = r.history.iter().map(|r| r.bytes).sum();
        let expired = saves::excess(&r.history, g.auto_keep.unwrap_or(default));
        let picked = r
            .history
            .iter()
            .filter(|r| self.saves.checked.borrow().contains(&r.key))
            .collect::<Vec<_>>();
        let head = h(8);
        let summary = v(3);
        summary.append(&txt("备份历史", "h3"));
        summary.append(&one(
            &format!(
                "共 {} 份 · 自动 {auto} 份 · {}",
                r.history.len(),
                size(bytes)
            ),
            "small",
        ));
        head.append(&summary);
        let delete_mode = self.saves.confirm.borrow().as_str() == "delete";
        let trim_mode = self.saves.confirm.borrow().as_str() == "trim";
        if !expired.is_empty() && picked.is_empty() {
            let trim = button(if trim_mode { "取消" } else { "清理超额" }, "");
            trim.set_sensitive(!blocked);
            let ui = self.clone();
            trim.connect_clicked(move |_| {
                ui.saves.confirm.replace(if trim_mode {
                    String::new()
                } else {
                    "trim".into()
                });
                ui.render()
            });
            head.append(&trim)
        }
        let label = if delete_mode {
            "取消".into()
        } else if picked.is_empty() {
            "删除所选".into()
        } else {
            format!("删除所选  {}", picked.len())
        };
        let delete = button(
            &label,
            if picked.is_empty() || delete_mode {
                ""
            } else {
                "danger"
            },
        );
        delete.set_sensitive(!blocked && !picked.is_empty());
        let ui = self.clone();
        delete.connect_clicked(move |_| {
            ui.saves.confirm.replace(if delete_mode {
                String::new()
            } else {
                "delete".into()
            });
            ui.render()
        });
        head.append(&delete);
        detail.append(&head);
        let (verb, items) = if delete_mode {
            ("已选", picked)
        } else if trim_mode {
            ("超额自动", expired)
        } else {
            return;
        };
        if items.is_empty() {
            return;
        }
        let panel = area(V, 0, "save-confirm");
        let inner = v(8);
        margins(&inner, 12, 10);
        let bytes = items.iter().map(|r| r.bytes).sum();
        inner.append(&wrapped(
            &format!(
                "将永久删除 {} 份{verb}备份，合计 {}。当前游戏存档不受影响。",
                items.len(),
                size(bytes)
            ),
            "sub",
        ));
        let protected = items.iter().filter(|r| !r.reason.automatic()).count();
        if protected > 0 {
            inner.append(&wrapped(
                &format!("所选记录包含 {protected} 份手动或恢复前备份。删除后无法撤回。"),
                "error",
            ))
        }
        for r in items.iter().take(4) {
            inner.append(&txt(
                &format!(
                    "{}    ·    {}    ·    {}",
                    time(r.created),
                    r.reason.title(),
                    size(r.bytes)
                ),
                "muted",
            ))
        }
        if items.len() > 4 {
            inner.append(&txt(&format!("另有 {} 份", items.len() - 4), "muted"))
        }
        let confirm = button("确认删除", "danger");
        confirm.set_sensitive(!blocked);
        confirm.set_halign(Align::End);
        let keys = items.into_iter().map(|r| r.key.clone()).collect::<Vec<_>>();
        let ui = self.clone();
        let game = g.clone();
        confirm.connect_clicked(move |_| {
            let task = if trim_mode {
                Task::Trim(keys.clone())
            } else {
                Task::Delete(keys.clone())
            };
            ui.run_save_jobs(vec![game.clone()], task)
        });
        inner.append(&confirm);
        panel.append(&inner);
        detail.append(&panel);
        self.reveal_save_confirmation(panel);
    }
}
