use super::*;
use crate::runtimes::manage::{self, usage::Size, Plan};
use crate::ui::{
    activity::last,
    dialogs::{buttons, complain, parent, window},
    space::size as human,
};

struct Toolbar {
    pick: glib::WeakRef<Button>,
    remove: glib::WeakRef<Button>,
    count: glib::WeakRef<Label>,
    available: usize,
    boxes: Vec<glib::WeakRef<gtk::ToggleButton>>,
}
#[derive(Default)]
pub(super) struct Manager {
    tools: RefCell<Option<Toolbar>>,
    pub(super) filter: Cell<usize>,
    checked: RefCell<HashSet<PathBuf>>,
    sizes: RefCell<HashMap<PathBuf, Res<Size>>>,
    measuring: Cell<bool>,
    generation: Cell<u64>,
    feedback: RefCell<Option<(String, bool)>>,
}
impl Manager {
    fn refresh_selection(&self) {
        let tools = self.tools.borrow();
        let Some(bar) = tools.as_ref() else { return };
        let paths = self.checked.borrow();
        let all = !paths.is_empty() && paths.len() == bar.available;
        if let Some(pick) = bar.pick.upgrade() {
            pick.set_label(if all {
                "取消全选"
            } else {
                "全选可卸载项"
            });
        }
        if let Some(remove) = bar.remove.upgrade() {
            remove.set_sensitive(!paths.is_empty())
        }
        if let Some(count) = bar.count.upgrade() {
            count.set_text(&if paths.is_empty() {
                String::new()
            } else {
                format!("已选 {} 项 · {}", paths.len(), self.total(&paths))
            });
        }
    }
    pub(super) fn clear(&self) {
        self.checked.borrow_mut().clear()
    }
    pub(super) fn invalidate(&self) {
        self.sizes.borrow_mut().clear();
        self.generation.set(self.generation.get().wrapping_add(1))
    }
    fn total(&self, paths: &HashSet<PathBuf>) -> String {
        let cache = self.sizes.borrow();
        let mut total = 0u64;
        let mut unknown = 0;
        for path in paths {
            if let Some(Ok(s)) = cache.get(path) {
                total = total.saturating_add(s.bytes)
            } else {
                unknown += 1
            }
        }
        if unknown == 0 {
            human(total)
        } else if unknown == paths.len() {
            "大小待定".into()
        } else {
            format!("至少 {}", human(total))
        }
    }
}
const DAYS: [u64; 4] = [30, 60, 90, 180];

impl Ui {
    pub(in crate::ui) fn observe_versions(&self) {
        let items = inventory::discover(&self.root, &self.lib.borrow());
        let missing = items.iter().any(|x| {
            x.path.to_str().is_some() && !self.lib.borrow().runtime_history.contains_key(&x.path)
        });
        if missing {
            self.update(|db| {
                manage::observe(db, &items, now());
            });
        }
    }
    fn measure_versions(self: &App, local: &[Local]) {
        let mgr = &self.runtimes.manager;
        if mgr.measuring.get() {
            return;
        }
        let todo: Vec<_> = local
            .iter()
            .filter(|v| !mgr.sizes.borrow().contains_key(&v.path))
            .cloned()
            .collect();
        if todo.is_empty() {
            return;
        }
        let generation = mgr.generation.get();
        mgr.measuring.set(true);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || {
                todo.into_iter()
                    .map(|v| {
                        let size = v.measure();
                        (v.path, size)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
            let Some(ui) = weak.upgrade() else { return };
            let mgr = &ui.runtimes.manager;
            mgr.measuring.set(false);
            if let Ok(sizes) = result {
                if mgr.generation.get() == generation {
                    mgr.sizes.borrow_mut().extend(sizes);
                }
                if ui.tab.get() == PAGE && ui.runtimes.section.get() == Section::Installed {
                    ui.runtime_finished()
                }
            } else {
                ui.notify("统计运行环境大小失败，请刷新本机。")
            }
        });
    }
    pub(super) fn version_size(&self, row: &Row, item: &Local, db: &Library) {
        let col = v(3);
        col.set_valign(Align::Center);
        let sizes = self.runtimes.manager.sizes.borrow();
        let (size, hint) = match sizes.get(&item.path) {
            None => ("统计中…".to_string(), "后台读取占用空间".into()),
            Some(Err(e)) => ("无法统计".to_string(), e.clone()),
            Some(Ok(s)) if s.entry_only => (
                format!("入口 {}", human(s.bytes)),
                "此版本无法确定独立安装目录，仅统计入口文件。".into(),
            ),
            Some(Ok(s)) => (
                human(s.bytes),
                "已分配的磁盘空间。同一版本的硬链接只算一次，共享块可能重复计入。".into(),
            ),
        };
        let n = txt(&size, "h3");
        n.set_xalign(1.);
        n.set_tooltip_text(Some(&hint));
        col.append(&n);
        let hist = db.runtime_history.get(&item.path);
        let (date, tip) = match hist {
            Some(h) if h.last_used > 0 => {
                let date = last(h.last_used);
                let days = now().saturating_sub(h.last_used) / 86400;
                (
                    if days == 0 {
                        "24 小时内".into()
                    } else {
                        format!("{days} 天前")
                    },
                    format!("上次使用  {date}"),
                )
            }
            Some(h) => (
                "无使用记录".to_string(),
                format!("首次检测  {}", last(h.first_seen)),
            ),
            None => ("无使用记录".to_string(), "尚未记录启动".into()),
        };
        let when = txt(&date, "small");
        when.set_xalign(1.);
        when.set_tooltip_text(Some(&tip));
        col.append(&when);
        row.append(&col)
    }
    pub(super) fn version_select(self: &App, row: &Row, item: &Local, live: bool) {
        let check = gtk::ToggleButton::new();
        check.add_css_class("version-select");
        check.set_valign(Align::Center);
        let enabled = item.owned.is_some() && !live;
        check.set_sensitive(enabled);
        check.set_active(enabled && self.runtimes.manager.checked.borrow().contains(&item.path));
        check.set_label(if check.is_active() { "✓" } else { "" });
        check.update_property(&[gtk::accessible::Property::Label(&format!(
            "选择 {}",
            item.label
        ))]);
        if !enabled {
            check.set_tooltip_text(Some(if live {
                "游戏正在运行，退出后才可卸载"
            } else {
                "由外部管理"
            }));
        }
        if enabled {
            if let Some(bar) = self.runtimes.manager.tools.borrow_mut().as_mut() {
                bar.boxes.push(check.downgrade())
            }
        }
        let path = item.path.clone();
        let ui = self.clone();
        check.connect_toggled(move |b| {
            b.set_label(if b.is_active() { "✓" } else { "" });
            let manager = &ui.runtimes.manager;
            if b.is_active() {
                manager.checked.borrow_mut().insert(path.clone());
            } else {
                manager.checked.borrow_mut().remove(&path);
            }
            manager.refresh_selection();
        });
        row.append(&check)
    }
    pub(super) fn version_tools(
        self: &App,
        db: &Library,
        local: &[Local],
        defaults: &Choice,
        query: &str,
    ) -> HashSet<PathBuf> {
        self.measure_versions(local);
        let manager = &self.runtimes.manager;
        let filter = manager.filter.get();
        let mut listed = HashSet::new();
        let mut available = HashSet::new();
        let live = self.runtimes.live.borrow();
        for item in local {
            let matches = format!(
                "{} {} {} {}",
                item.label,
                item.source,
                item.path.display(),
                item.family.title()
            )
            .to_lowercase()
            .contains(query);
            if !matches {
                continue;
            }
            let usage = item.usage(db, defaults, &live);
            let history = db.runtime_history.get(&item.path);
            let visible = match filter {
                0 => true,
                1 => item.owned.is_some() && !usage.blocked(),
                2 => {
                    item.owned.is_some()
                        && usage.running == 0
                        && history.is_none_or(|h| h.last_used == 0)
                }
                _ => {
                    item.owned.is_some()
                        && usage.running == 0
                        && history.is_some_and(|h| h.idle(DAYS[filter - 3], now()))
                }
            };
            if !visible {
                continue;
            }
            listed.insert(item.path.clone());
            if item.owned.is_some() && usage.running == 0 {
                available.insert(item.path.clone());
            }
        }
        let bar = h(8);
        bar.set_margin_top(9);
        let filter_box = gtk::DropDown::from_strings(&[
            "全部版本",
            "无引用",
            "无使用记录",
            "30 天未用",
            "60 天未用",
            "90 天未用",
            "180 天未用",
        ]);
        filter_box.set_selected(filter as u32);
        filter_box.set_tooltip_text(Some("清理筛选只列出由星屿管理且未运行的版本。"));
        let ui = self.clone();
        filter_box.connect_selected_notify(move |d| {
            if d.selected() > 6 {
                return;
            }
            let mgr = &ui.runtimes.manager;
            mgr.filter.set(d.selected() as usize);
            mgr.clear();
            ui.runtimes.expanded.take();
            let ui = ui.clone();
            glib::idle_add_local_once(move || ui.runtime_changed());
        });
        bar.append(&filter_box);
        manager
            .checked
            .borrow_mut()
            .retain(|p| available.contains(p));
        let pick = Button::new();
        pick.add_css_class("flat");
        pick.set_valign(Align::Center);
        pick.set_sensitive(!available.is_empty());
        let ui = self.clone();
        pick.connect_clicked(move |_| {
            let mgr = &ui.runtimes.manager;
            let tools = mgr.tools.borrow();
            let Some(t) = tools.as_ref() else { return };
            let select = mgr.checked.borrow().len() != t.available;
            for b in t.boxes.iter().filter_map(|b| b.upgrade()) {
                b.set_active(select)
            }
        });
        bar.append(&pick);
        bar.append(&space());
        let count = txt("", "status");
        bar.append(&count);
        let remove = action("批量卸载…", "danger");
        manager.tools.replace(Some(Toolbar {
            pick: pick.downgrade(),
            remove: remove.downgrade(),
            count: count.downgrade(),
            available: available.len(),
            boxes: vec![],
        }));
        manager.refresh_selection();
        let ui = self.clone();
        remove.connect_clicked(move |_| {
            let selected = ui.runtimes.manager.checked.borrow().clone();
            ui.confirm_uninstall(selected)
        });
        bar.append(&remove);
        self.body.append(&bar);
        if let Some((text, ok)) = manager.feedback.borrow().as_ref() {
            let note = wrapped(text, if *ok { "status" } else { "error" });
            note.set_selectable(true);
            note.set_margin_top(10);
            self.body.append(&note)
        }
        listed
    }

    pub(super) fn confirm_uninstall(self: &App, selected: HashSet<PathBuf>) {
        if self.storing.get() || self.busy.get() {
            self.notify("请等待当前文件操作完成。");
            return;
        }
        let plan = Plan::preview(
            &self.root,
            &self.lib.borrow(),
            &self.runtimes.live.borrow(),
            &selected,
        );
        let plan = match plan {
            Ok(p) => p,
            Err(e) => {
                self.notify(&e);
                return;
            }
        };
        let (w, body, foot, error) = window(&self.win, "确认卸载运行环境", 640);
        let total = self.runtimes.manager.total(&selected);
        body.append(&txt(
            &format!("将移至回收站 · {} 个版本 · {total}", selected.len()),
            "h2",
        ));
        let mut choices = vec![];
        let mut blocked = false;
        for group in &plan.groups {
            let f = group.family;
            let col = area(V, 7, "card");
            let inner = v(8);
            margins(&inner, 15, 13);
            col.append(&inner);
            inner.append(&txt(f.title(), "h2"));
            for v in plan.items.iter().filter(|v| v.item.family == f) {
                let name = wrapped(&format!("{}   ·   {}", v.item.label, v.item.source), "sub");
                name.set_tooltip_text(Some(&v.item.path.display().to_string()));
                inner.append(&name);
            }
            if group.default {
                inner.append(&wrapped(
                    "同步更换全局默认版本，跟随默认设置的游戏会一同切换。",
                    "status",
                ))
            }
            for (title, rows) in [
                ("关联游戏", &group.games),
                ("历史版本", &group.history),
                ("将清除的上次成功记录", &group.last_good),
            ] {
                if !rows.is_empty() {
                    let info = wrapped(
                        &format!("{title}  {}  ·  {}", rows.len(), rows.join("、")),
                        "muted",
                    );
                    inner.append(&info)
                }
            }
            if group.needs_target {
                if group.targets.is_empty() {
                    blocked = true;
                    inner.append(&wrapped(
                        &format!(
                            "找不到可替代的 {}。请保留或先安装另一个同类版本。",
                            f.title()
                        ),
                        "error",
                    ));
                } else {
                    let mut names = vec![format!("选择替代的 {} 版本", f.title())];
                    for (i, v) in group.targets.iter().enumerate() {
                        names.push(format!("{}. {}  ·  {}", i + 1, v.label, v.source))
                    }
                    let refs: Vec<_> = names.iter().map(String::as_str).collect();
                    let list = gtk::DropDown::from_strings(&refs);
                    list.set_factory(Some(&version_factory(false)));
                    list.set_list_factory(Some(&version_factory(true)));
                    inner.append(&list);
                    let path = wrapped("", "small");
                    path.set_visible(false);
                    inner.append(&path);
                    let paths: Vec<_> = group.targets.iter().map(|v| v.path.clone()).collect();
                    list.connect_selected_notify(move |d| {
                        let p = d
                            .selected()
                            .checked_sub(1)
                            .and_then(|n| paths.get(n as usize));
                        path.set_visible(p.is_some());
                        if let Some(p) = p {
                            path.set_text(&crate::ui::disks::short_path(p))
                        }
                    });
                    choices.push((f, list));
                }
            } else if group.last_good.is_empty() {
                inner.append(&txt("没有关联游戏或设置", "muted"))
            }
            body.append(&col);
        }
        body.append(&wrapped("确认后先保存新设置，再把旧版本移至回收站。实际释放空间取决于共享块与回收站清理情况。切换后的兼容性需重新验证。","small"));
        let ok = buttons(
            &foot,
            if choices.is_empty() {
                "确认卸载"
            } else {
                "确认切换并卸载"
            },
        );
        ok.remove_css_class("primary");
        ok.add_css_class("danger");
        ok.set_sensitive(!blocked);
        let ui = self.clone();
        ok.connect_clicked(move |b| {
            if ui.storing.get() || ui.busy.get() {
                complain(&error, "请等待当前文件任务完成。");
                return;
            }
            let mut dest = HashMap::new();
            for (f, d) in &choices {
                let Some(v) = d.selected().checked_sub(1).and_then(|n| {
                    plan.groups
                        .iter()
                        .find(|g| g.family == *f)?
                        .targets
                        .get(n as usize)
                }) else {
                    complain(&error, &format!("请选择 {} 替代版本。", f.title()));
                    return;
                };
                dest.insert(*f, v.path.clone());
            }
            let result = plan.commit(
                &ui.root,
                &ui.lib.borrow(),
                &ui.runtimes.live.borrow(),
                &dest,
            );
            match result {
                Err(e) => complain(&error, &e),
                Ok(db) => {
                    ui.lib.replace(db);
                    let dialog = parent(b);
                    dialog.set_sensitive(false);
                    dialog.connect_close_request(|_| glib::Propagation::Stop);
                    error.set_css_classes(&["status"]);
                    complain(&error, "已保存设置，正在移至回收站…");
                    ui.trash_versions(plan.clone(), dialog);
                }
            }
        });
        w.present()
    }

    fn trash_versions(self: &App, plan: Plan, dialog: gtk::Window) {
        self.storing.set(true);
        let ui = self.clone();
        let root = self.root.clone();
        let hold = self.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let result = gio::spawn_blocking(move || {
                let mut removed = vec![];
                let mut errors = vec![];
                for v in plan.items {
                    match v.trash(&root) {
                        Ok(()) => removed.push(v.item.path),
                        Err(e) => errors.push(format!("{} · {e}", v.item.label)),
                    }
                }
                (removed, errors)
            })
            .await;
            ui.storing.set(false);
            dialog.destroy();
            let manager = &ui.runtimes.manager;
            manager.clear();
            manager.invalidate();
            ui.runtimes.expanded.take();
            ui.runtimes.imported.take();
            let (msg, ok) = match result {
                Ok((removed, mut errors)) => {
                    if !removed.is_empty()
                        && !ui.update(|db| {
                            for p in &removed {
                                db.runtime_history.remove(p);
                            }
                        })
                    {
                        errors.push("更新使用记录失败。".into());
                    }
                    let summary = format!("已移至回收站 {} 个版本。", removed.len());
                    if errors.is_empty() {
                        (summary, true)
                    } else {
                        (
                            format!(
                                "{summary}切换设置已保存。请核对以下项目\n{}",
                                errors.join("\n")
                            ),
                            false,
                        )
                    }
                }
                Err(_) => (
                    "设置已保存，卸载意外停止，请检查本机版本和回收站。".into(),
                    false,
                ),
            };
            manager.feedback.replace(Some((msg, ok)));
            ui.render();
        });
    }
}
