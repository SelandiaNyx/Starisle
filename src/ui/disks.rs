use super::*;
mod bulk;
mod duplicates;
use super::{
    dialogs::{buttons, complain, input, parent, window},
    insights::{bar, inner, metrics, panel},
    space::size,
};
use crate::storage::{self, clean, dedup, moves, Info, Root, Usage};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;
const PAGE: usize = 10;
pub(super) fn short_path(p: &Path) -> String {
    p.strip_prefix(glib::home_dir())
        .map(|r| format!("~/{}", r.display()))
        .unwrap_or_else(|_| p.display().to_string())
}
#[derive(Default)]
pub(super) struct Hub {
    section: Cell<usize>,
    roots: RefCell<HashMap<Uuid, Res<Info>>>,
    pub(super) polling: Cell<bool>,
    monitors: RefCell<Vec<gio::FileMonitor>>,
    refresh: Cell<bool>,
    usage: RefCell<Option<Usage>>,
    duplicate: RefCell<Option<Arc<dedup::Plan>>>,
    progress: RefCell<Option<Arc<dedup::Progress>>>,
    pub(super) in_dedup: Cell<bool>,
    orphan: RefCell<Option<clean::Plan>>,
    msg: RefCell<String>,
    scanning: Cell<bool>,
}
impl Hub {
    pub(super) fn scanning_dedup(&self) -> bool {
        self.progress.borrow().is_some()
    }
    pub(super) fn removed_games(&self) {
        self.invalidate_plan();
        self.orphan.take();
        self.usage.take();
    }
    pub(super) fn invalidate_plan(&self) {
        if self.duplicate.take().is_some() {
            self.msg.take();
        }
    }
    pub(super) fn found(&self) -> usize {
        self.roots
            .borrow()
            .values()
            .filter_map(|r| r.as_ref().ok())
            .map(|i| i.new.len())
            .sum()
    }
}
enum Job {
    Measure,
    Dups(bool),
    Garbage,
    Dedup(dedup::Plan),
    Clean(clean::Plan),
    Move(String, Root, bool),
}
enum ResultType {
    Usage(Usage),
    Dups(dedup::Plan),
    Clean(clean::Plan),
    Note(String),
    Finished(dedup::Outcome),
    Moved(Box<moves::Moved>, bool),
}
impl Ui {
    pub(super) fn watch_roots(self: &App) {
        self.bind_roots();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_secs(45), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            ui.refresh_roots();
            glib::ControlFlow::Continue
        });
    }
    fn bind_roots(self: &App) {
        let mut watchers = self.drives.monitors.borrow_mut();
        for m in watchers.drain(..) {
            m.cancel();
        }
        for root in &self.lib.borrow().config.roots {
            if !root.watch || root.check().is_err() {
                continue;
            }
            if let Ok(monitor) = gio::File::for_path(&root.path)
                .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            {
                let weak = Rc::downgrade(self);
                monitor.connect_changed(move |_, _, _, _| {
                    if let Some(ui) = weak.upgrade() {
                        if ui.drives.refresh.replace(true) {
                            return;
                        }
                        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
                            ui.drives.refresh.set(false);
                            ui.refresh_roots()
                        });
                    }
                });
                watchers.push(monitor)
            }
        }
        self.refresh_roots()
    }
    pub(super) fn refresh_roots(self: &App) {
        if self.drives.polling.replace(true) {
            self.drives.refresh.set(true);
            return;
        }
        let db = self.lib.borrow().clone();
        if db.config.roots.is_empty() {
            self.drives.roots.borrow_mut().clear();
            self.drives.polling.set(false);
            return;
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                db.config
                    .roots
                    .iter()
                    .map(|v| (v.id, v.inspect(&db)))
                    .collect::<HashMap<_, _>>()
            })
            .await;
            ui.drives.polling.set(false);
            if let Ok(roots) = result {
                let found = ui.drives.found();
                let initial = ui.drives.roots.borrow().is_empty();
                let changed = *ui.drives.roots.borrow() != roots;
                ui.drives.roots.replace(roots);
                if changed {
                    if ui.tab.get() == PAGE && ui.drives.section.get() == 0 {
                        ui.render()
                    } else {
                        ui.sidebar(&ui.lib.borrow())
                    }
                    if !initial && ui.drives.found() > found {
                        ui.notify("游戏库有新的待导入项目，可在「硬盘与空间」中查看。")
                    }
                }
            }
            if ui.drives.refresh.replace(false) {
                ui.refresh_roots()
            }
        });
    }
    pub(super) fn file_busy(&self) -> bool {
        self.busy.get()
            || self.storing.get()
            || self.indexing.get()
            || self.checking.get()
            || self.saves.busy()
            || self.drives.scanning.get()
            || self.refreshing_versions.get()
            || !self.starting.borrow().is_empty()
            || !self.running.borrow().is_empty()
    }
    fn storage_job(self: &App, job: Job) {
        let write = matches!(&job, Job::Clean(_) | Job::Move(..) | Job::Dedup(_));
        if self.drives.scanning.get() || self.storing.get() || (write && self.file_busy()) {
            self.notify("请先关闭游戏并等待其他文件任务结束。");
            return;
        }
        let progress = Arc::new(dedup::Progress::default());
        if matches!(&job, Job::Dups(_) | Job::Dedup(_)) {
            self.drives.progress.replace(Some(progress.clone()));
            self.drives.duplicate.take();
        }
        self.drives.scanning.set(true);
        self.storing.set(write);
        self.drives.msg.replace(
            match job {
                Job::Move(..) => "正在复制游戏并校验文件，请勿断开硬盘…",
                Job::Dedup(_) => "正在核对并共享重复数据块…",
                Job::Clean(_) => "正在复查仓库引用…",
                _ => "正在扫描文件，可切换到其他页面…",
            }
            .into(),
        );
        // Short jobs often finish within a frame. Avoid rebuilding the
        // whole page twice while GTK is still handling the same click.
        let ui = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(160), move || {
            if ui.drives.scanning.get() && matches!(ui.tab.get(), PAGE | 7) {
                ui.render()
            }
        });
        let root = self.root.clone();
        let db = self.lib.borrow().clone();
        let ui = self.clone();
        let hold = self.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let result = gio::spawn_blocking(move || -> Res<ResultType> {
                Ok(match job {
                    Job::Measure => ResultType::Usage(storage::measure(&root, &db)),
                    Job::Dups(deep) => ResultType::Dups(dedup::analyze(&db, deep, &progress)?),
                    Job::Garbage => ResultType::Clean(clean::scan(&root, &db)?),
                    Job::Clean(plan) => ResultType::Note(clean::execute(&root, &db, &plan)?),
                    Job::Dedup(plan) => {
                        plan.validate_library(&db)?;
                        ResultType::Finished(dedup::run(&plan, &progress))
                    }
                    Job::Move(id, to, trash) => {
                        ResultType::Moved(Box::new(moves::prepare(&root, &db, &id, &to)?), trash)
                    }
                })
            })
            .await
            .unwrap_or_else(|_| Err("文件任务中断，请重新核对。".into()));
            let msg = match result {
                Err(e) => format!("未完成 · {e}"),
                Ok(ResultType::Usage(v)) => {
                    ui.drives.usage.replace(Some(v));
                    "空间统计已更新。".into()
                }
                Ok(ResultType::Dups(v)) => {
                    ui.drives.duplicate.replace(Some(Arc::new(v)));
                    "扫描完成。勾选想处理的目标游戏，其他游戏只作为读取来源。".into()
                }
                Ok(ResultType::Clean(v)) => {
                    ui.drives.orphan.replace(Some(v));
                    "已核对当前游戏、历史版本和共享清单。".into()
                }
                Ok(ResultType::Note(s)) => s,
                Ok(ResultType::Finished(result)) => {
                    let mut msg = result.message();
                    if !ui.update(|db| db.config.last_dedup = Some(result)) {
                        msg.push_str("未能保存本次统计。");
                    }
                    msg
                }
                Ok(ResultType::Moved(m, trash)) => {
                    let mut game = m.game.clone();
                    let valid = ui.lib.borrow().games.iter().any(|g| {
                        g.id == game.id
                            && g.exe.parent() == game.past_dirs.last().map(|p| p.as_path())
                    });
                    if valid
                        && ui.update(|db| {
                            if let Some(g) = db.games.iter_mut().find(|g| g.id == game.id) {
                                game.favorite = g.favorite;
                                *g = game
                            }
                        })
                    {
                        if trash {
                            match gio::spawn_blocking(move || m.trash()).await {
                                Ok(Ok(())) => "迁移成功，原目录已移入回收站。".into(),
                                Ok(Err(e)) => format!("已切换到新目录，旧目录保留。{e}"),
                                Err(_) => "已切换目录，请核对旧副本。".into(),
                            }
                        } else {
                            "迁移完成，原目录已保留。共享游戏可重新扫描并回收。".into()
                        }
                    } else {
                        "新副本已创建，游戏库未切换，原目录保留。".into()
                    }
                }
            };
            ui.drives.progress.take();
            ui.drives.scanning.set(false);
            ui.storing.set(false);
            if write {
                ui.reports.take();
                ui.drives.usage.take();
                ui.drives.duplicate.take();
                ui.drives.orphan.take();
                ui.refresh_roots()
            }
            ui.drives.msg.replace(msg.clone());
            ui.render();
            if ui.tab.get() == 7 && !ui.drives.in_dedup.get() && write {
                ui.start_check();
            }
            if ui.tab.get() != PAGE && (ui.tab.get() != 7 || !ui.drives.in_dedup.get()) {
                ui.notify(&msg)
            }
        });
    }
    fn add_root(self: &App) {
        let (w, body, foot, error) = window(&self.win, "添加游戏目录", 525);
        let (row, path) = input("游戏总目录", "", "例如 /mnt/games/28games", Some(true));
        body.append(&row);
        body.append(&wrapped("在目录内创建 .starisle-library 标记，用来识别硬盘。启动器运行时监控第一层游戏目录和压缩包，发现新项目后由你确认导入。","muted"));
        let ok = buttons(&foot, "添加并监控");
        let ui = self.clone();
        ok.connect_clicked(move |b| {
            let result = Root::add(Path::new(path.text().trim()), &ui.root, &ui.lib.borrow());
            match result {
                Err(e) => complain(&error, &e),
                Ok(r) => {
                    if ui.update(|db| db.config.roots.push(r)) {
                        parent(b).close();
                        ui.bind_roots();
                        ui.render()
                    }
                }
            }
        });
        w.present()
    }
    fn move_dialog(self: &App, g: &Game) {
        let (w, body, foot, error) = window(&self.win, "迁移游戏", 550);
        let old = crate::storage::managed::bulk::folder(g).unwrap_or(Path::new(""));
        let targets = self
            .lib
            .borrow()
            .config
            .roots
            .iter()
            .filter(|r| r.path != old.parent().unwrap_or(old) && r.check().is_ok())
            .cloned()
            .collect::<Vec<_>>();
        if targets.is_empty() {
            self.notify("请先添加另一个在线的游戏总目录。");
            return;
        }
        body.append(&game_heading(g, "h2"));
        body.append(&wrapped(&format!("源目录    {}", short_path(old)), "muted"));
        body.append(&txt("目标游戏库", "h3"));
        let names: Vec<_> = targets.iter().map(|r| short_path(&r.path)).collect();
        let dest =
            gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
        body.append(&dest);
        body.append(&wrapped("将复制上方的完整源目录，包括启动程序和外层资源。校验通过后切换路径，保留游戏设置、历史备份和游玩记录。请先关闭游戏和外部同步程序。","sub"));
        if crate::sharing::managed(&self.root, g) {
            body.append(&wrapped(
                "这款游戏将先恢复共享原件。请确保原盘空间充足，迁移结束后可重新共享。",
                "status",
            ))
        }
        let trash = gtk::CheckButton::with_label("切换成功后将原目录移入回收站");
        body.append(&trash);
        let ok = buttons(&foot, "确认迁移");
        let ui = self.clone();
        let id = g.id.clone();
        ok.connect_clicked(move |b| {
            if ui.file_busy() {
                complain(&error, "请先关闭游戏并等待文件任务结束。");
                return;
            }
            if let Some(dest) = targets.get(dest.selected() as usize) {
                parent(b).close();
                ui.storage_job(Job::Move(id.clone(), dest.clone(), trash.is_active()))
            }
        });
        w.present()
    }
    fn confirm_cleanup(self: &App, task: Job) {
        let remove = matches!(task, Job::Clean(_));
        let (w, body, foot, _) = window(
            &self.win,
            if remove {
                "确认清理仓库"
            } else {
                "确认文件去重"
            },
            555,
        );
        match &task {
            Job::Clean(p) => body.append(&wrapped(
                &format!(
                    "将永久删除 {} 个无引用清单和 {} 个仓库对象，共 {}。执行前会重新检查。",
                    p.manifests,
                    p.files.len() - p.manifests,
                    size(p.bytes)
                ),
                "sub",
            )),
            Job::Dedup(p) => {
                body.append(&wrapped(
                    &format!(
                        "将处理 {} 款目标游戏的 {} 个区段。整文件 {}，相同数据块 {}。",
                        p.by_game().len(),
                        p.pairs.len(),
                        size(p.bytes() - p.blocks()),
                        size(p.blocks())
                    ),
                    "h3",
                ));
                body.append(&wrapped("请关闭游戏和更新程序。只在同一文件系统内共享相同内容，保留文件路径和独立写入能力。不会删除原件。实际可用空间变化受压缩、快照和其他读写影响。","muted"));
            }
            _ => return,
        }
        let go = buttons(
            &foot,
            if remove {
                "确认永久清理"
            } else {
                "确认去重"
            },
        );
        if remove {
            go.remove_css_class("primary");
            go.add_css_class("danger")
        }
        let task = RefCell::new(Some(task));
        let ui = self.clone();
        go.connect_clicked(move |b| {
            if let Some(job) = task.take() {
                parent(b).close();
                ui.storage_job(job)
            }
        });
        w.present()
    }
    pub(super) fn disks_page(self: &App, db: &Library, q: &str) {
        let tab = self.drives.section.get();
        let header = h(10);
        header.append(&txt("硬盘与空间", "h1"));
        header.append(&space());
        if tab == 0 {
            let bulk = btn("folder", "一键迁移游戏", "", 1);
            let ui = self.clone();
            bulk.connect_clicked(move |_| ui.bulk_dialog());
            bulk.set_sensitive(
                !self.storing.get() && !self.drives.scanning.get() && !db.games.is_empty(),
            );
            header.append(&bulk);
            let data = btn("", "迁移星屿数据", "", 0);
            let ui = self.clone();
            data.connect_clicked(move |_| ui.migrate_launcher());
            data.set_sensitive(!self.storing.get());
            header.append(&data);
            let b = btn("history", "刷新", "", 0);
            let ui = self.clone();
            b.connect_clicked(move |_| {
                ui.refresh_roots();
                ui.notify("正在核对硬盘和游戏目录。")
            });
            header.append(&b);
        }
        let go = btn(
            if tab == 0 { "plus" } else { "" },
            ["添加目录", "统计空间", "扫描重复文件", "扫描仓库"][tab],
            "primary",
            2,
        );
        go.set_sensitive(!self.drives.scanning.get() && !self.storing.get());
        let ui = self.clone();
        go.connect_clicked(move |_| match tab {
            0 => ui.add_root(),
            1 => ui.storage_job(Job::Measure),
            2 => ui.storage_job(Job::Dups(false)),
            _ => ui.storage_job(Job::Garbage),
        });
        if tab != 2 {
            header.append(&go);
        }
        header.set_margin_bottom(16);
        self.body.append(&header);
        let tabs = h(8);
        for (i, label) in ["游戏目录", "空间统计", "通用去重", "仓库清理"]
            .iter()
            .enumerate()
        {
            let b = btn("", label, if tab == i { "chosen" } else { "flat" }, 0);
            let ui = self.clone();
            b.connect_clicked(move |_| {
                ui.drives.section.set(i);
                if !ui.drives.scanning.get() {
                    ui.drives.msg.take();
                }
                ui.reset()
            });
            tabs.append(&b)
        }
        tabs.set_margin_bottom(13);
        self.body.append(&tabs);
        let msg = self.drives.msg.borrow();
        if !msg.is_empty() {
            let l = wrapped(
                &msg,
                if msg.starts_with("未完成") {
                    "error"
                } else {
                    "status"
                },
            );
            l.set_margin_bottom(12);
            self.body.append(&l)
        }
        if tab == 0 {
            self.root_cards(db)
        }
        if tab == 2 {
            self.duplicates_page(db, q);
            return;
        }
        if tab == 3 {
            self.cleanup_page();
            return;
        }
        let data = self.drives.usage.borrow();
        if tab == 1 {
            if let Some(u) = data.as_ref() {
                self.body.append(&metrics([
                    ("游戏目录", size(u.games.values().flatten().sum())),
                    (
                        "星屿管理数据",
                        size(u.stores.iter().filter_map(|(_, r)| r.as_ref().ok()).sum()),
                    ),
                    (
                        "无法统计",
                        format!("{} 款", u.games.values().filter(|r| r.is_err()).count()),
                    ),
                ]));
                let card = panel();
                let col = inner(&card);
                for (name, count) in &u.stores {
                    let line = h(10);
                    line.append(&txt(name, "sub"));
                    line.append(&space());
                    line.append(&txt(
                        &count
                            .as_ref()
                            .map(|v| size(*v))
                            .unwrap_or_else(|_| "不可用".into()),
                        "muted",
                    ));
                    col.append(&line)
                }
                self.body.append(&card);
            }
            self.body.append(&wrapped("按文件逻辑大小统计当前版本。磁盘压缩、共享块和快照会影响实际占用。请点击「统计空间」刷新。","muted"))
        }
        let mut games = db
            .games
            .iter()
            .filter(|g| {
                format!("{} {}", g.display_title(), g.exe.display())
                    .to_lowercase()
                    .contains(q)
            })
            .collect::<Vec<_>>();
        if let Some(u) = data.as_ref() {
            games.sort_by_key(|g| {
                std::cmp::Reverse(u.games.get(&g.id).and_then(|r| r.as_ref().ok()))
            })
        }
        let label = txt(&format!("游戏位置   ·   {}", games.len()), "h2");
        label.set_margin_top(11);
        label.set_margin_bottom(12);
        self.body.append(&label);
        for g in games {
            let p = panel();
            let line = h(12);
            margins(&line, 14, 10);
            let pic = art(Some(g), 44, false);
            pic.set_size_request(64, 44);
            pic.add_css_class("save-cover");
            line.append(&pic);
            let col = v(5);
            col.set_hexpand(true);
            col.append(&game_heading(g, "h3"));
            let path = g.exe.parent().unwrap_or(&g.exe);
            let name = one(&short_path(path), "small");
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            name.set_tooltip_text(Some(&path.to_string_lossy()));
            col.append(&name);
            line.append(&col);
            if let Some(n) = data.as_ref().and_then(|v| v.games.get(&g.id)) {
                line.append(&txt(
                    &n.as_ref()
                        .map(|s| size(*s))
                        .unwrap_or_else(|_| "不可用".into()),
                    "status",
                ))
            }
            let move_game = btn("", "迁移…", "", 0);
            let ui = self.clone();
            let target = g.clone();
            move_game.set_sensitive(!self.drives.scanning.get());
            move_game.connect_clicked(move |_| ui.move_dialog(&target));
            line.append(&move_game);
            p.append(&line);
            self.body.append(&p)
        }
    }
    fn root_cards(self: &App, db: &Library) {
        let info = self.drives.roots.borrow();
        if db.config.roots.is_empty() {
            let p = panel();
            let col = inner(&p);
            col.append(&txt("把不同硬盘上的游戏放在一起管理", "h2"));
            col.append(&wrapped("添加存放多个游戏的总目录。星屿会提示新出现的文件夹或压缩包。已有游戏也可以迁移到这里。","muted"));
            self.body.append(&p)
        }
        for r in &db.config.roots {
            let card = panel();
            let col = inner(&card);
            let head = h(10);
            head.append(&icon("folder", 22, 1));
            let name = one(&short_path(&r.path), "h3");
            name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            name.set_tooltip_text(Some(&r.path.to_string_lossy()));
            head.append(&name);
            let count = db
                .games
                .iter()
                .filter(|g| g.exe.starts_with(&r.path))
                .count();
            head.append(&txt(&format!("{count} 款"), "muted"));
            let entry = info.get(&r.id);
            let online = matches!(entry, Some(Ok(_)));
            head.append(&txt(
                if online {
                    "在线"
                } else if entry.is_none() {
                    "检查中"
                } else {
                    "离线"
                },
                if online { "status" } else { "muted" },
            ));
            col.append(&head);
            match entry {
                Some(Ok(v)) => {
                    col.append(&bar(1. - v.free as f64 / v.total.max(1) as f64));
                    let stats = h(6);
                    stats.append(&txt(
                        &format!("可用 {}   /   共 {}", size(v.free), size(v.total)),
                        "muted",
                    ));
                    if !v.new.is_empty() {
                        stats.append(&space());
                        stats.append(&txt(&format!("{} 项待导入", v.new.len()), "status"))
                    }
                    col.append(&stats);
                    if !v.new.is_empty() {
                        let l = one(
                            &v.new
                                .iter()
                                .take(5)
                                .filter_map(|p| p.file_name()?.to_str())
                                .collect::<Vec<_>>()
                                .join("   ·   "),
                            "small",
                        );
                        col.append(&l)
                    }
                }
                Some(Err(msg)) => col.append(&wrapped(msg, "muted")),
                None => {}
            }
            let actions = h(9);
            let check = gtk::Switch::new();
            check.set_valign(Align::Center);
            check.set_tooltip_text(Some("监控目录"));
            check.set_sensitive(!self.storing.get());
            check.set_active(r.watch);
            let ui = self.clone();
            let id = r.id;
            check.connect_active_notify(move |b| {
                if ui.update(|db| {
                    if let Some(r) = db.config.roots.iter_mut().find(|r| r.id == id) {
                        r.watch = b.is_active()
                    }
                }) {
                    ui.bind_roots()
                }
            });
            actions.append(&check);
            actions.append(&txt("监控目录", "muted"));
            actions.append(&space());
            let forget = btn("", "取消登记", "flat", 0);
            forget.set_tooltip_text(Some("只移除登记，游戏、目录及原标记保留。"));
            let ui = self.clone();
            forget.connect_clicked(move |_| {
                if ui.update(|db| db.config.roots.retain(|r| r.id != id)) {
                    ui.bind_roots();
                    ui.render()
                }
            });
            forget.set_sensitive(!self.storing.get());
            actions.append(&forget);
            let open = btn("", "打开目录", "", 0);
            let path = r.path.clone();
            let ui = self.clone();
            open.set_sensitive(online);
            open.connect_clicked(move |_| {
                if let Err(e) = dialogs::reveal(&path) {
                    ui.notify(&e)
                }
            });
            actions.append(&open);
            let add = btn("", "批量导入", "chosen", 1);
            let root = r.clone();
            let ui = self.clone();
            add.set_sensitive(online);
            add.connect_clicked(move |_| {
                if let Err(e) = root.check() {
                    ui.notify(&e);
                    return;
                }
                ui.scan_source(root.path.clone(), false)
            });
            actions.append(&add);
            col.append(&actions);
            self.body.append(&card)
        }
    }
    fn cleanup_page(self: &App) {
        self.body.append(&wrapped(
            "只清理未引用的清单和对象。游戏、运行器和存档不参与。",
            "muted",
        ));
        let plan = self.drives.orphan.borrow();
        let Some(p) = plan.as_ref() else { return };
        let count = p.files.len();
        self.body.append(&metrics([
            ("无引用清单", p.manifests.to_string()),
            ("无引用对象", (count - p.manifests).to_string()),
            ("预计可清理", size(p.bytes)),
        ]));
        let button = btn("", "清理仓库…", "danger", 0);
        button.set_sensitive(count > 0 && !self.drives.scanning.get());
        let ui = self.clone();
        button.connect_clicked(move |_| {
            if let Some(p) = ui.drives.orphan.borrow().clone() {
                ui.confirm_cleanup(Job::Clean(p))
            }
        });
        self.body.append(&button);
        self.cleanup_files(p, 0);
    }
    // A cleanup plan can contain many thousands of individual files.
    // Append to this preview in place without rebuilding the whole page.
    fn cleanup_files(self: &App, plan: &clean::Plan, start: usize) {
        const BATCH: usize = 24;
        for (path, _) in plan.files.iter().skip(start).take(BATCH) {
            let card = panel();
            let label = wrapped(&path.display().to_string(), "small");
            label.set_selectable(true);
            margins(&label, 14, 10);
            card.append(&label);
            self.body.append(&card)
        }
        let next = start + BATCH;
        if next < plan.files.len() {
            let more = btn("", "显示更多文件", "", 0);
            let ui = self.clone();
            more.connect_clicked(move |b| {
                if let Some(plan) = ui.drives.orphan.borrow().as_ref() {
                    ui.body.remove(b);
                    ui.cleanup_files(plan, next);
                }
            });
            self.body.append(&more);
        }
    }
}

impl Ui {
    fn migrate_launcher(self: &App) {
        let (w, body, foot, error) = window(&self.win, "迁移星屿数据", 550);
        body.append(&wrapped(
            &format!("当前目录    {}", short_path(&self.root)),
            "muted",
        ));
        let (row, folder) = input(
            "目标硬盘上的现有文件夹",
            "",
            "将创建独立的 Starisle-Data 子目录",
            Some(true),
        );
        body.append(&row);
        body.append(&wrapped("复制游戏库、运行器、前缀、组件、日志和数据目录内的备份及游戏。其他位置的游戏和外部备份保留在原处。旧数据保留作为迁移前副本。","sub"));
        body.append(&wrapped("成功后星屿会退出。请重新打开以使用新位置。之后需保持目标硬盘在线，原目录的定位文件也要保留。","status"));
        let go = buttons(&foot, "复制并切换位置");
        let ui = self.clone();
        go.connect_clicked(move |b| {
            if ui.file_busy() || ui.runtimes.downloading() || ui.updater.busy.get() {
                complain(&error, "请先关闭游戏，暂停下载并等待文件任务结束。");
                return;
            }
            let target = PathBuf::from(folder.text().trim());
            if !target.is_absolute() || !target.is_dir() {
                complain(&error, "请选择绝对路径的现有文件夹。");
                return;
            }
            let dst = target.join("Starisle-Data");
            if dst.exists() {
                complain(&error, "目标文件夹已有 Starisle-Data。请选择其他位置。");
                return;
            }
            if !ui.update(|_| {}) {
                return;
            }
            let dialog = parent(b);
            dialog.set_sensitive(false);
            dialog.connect_close_request(|_| glib::Propagation::Stop);
            ui.storing.set(true);
            error.set_css_classes(&["status"]);
            complain(&error, "正在复制并逐文件校验，请勿移除硬盘…");
            let ui = ui.clone();
            let hold = ui.win.application().unwrap().hold();
            glib::spawn_future_local(async move {
                let _hold = hold;
                let result =
                    gio::spawn_blocking(move || storage::data::migrate_locked(&anchor(), &dst))
                        .await
                        .unwrap_or_else(|_| Err("迁移中断，请检查目标位置。".into()));
                dialog.destroy();
                match result {
                    Ok(_) => ui.win.application().unwrap().quit(),
                    Err(e) => {
                        ui.storing.set(false);
                        ui.problem("数据迁移未完成", &e)
                    }
                }
            });
        });
        w.present()
    }
}
