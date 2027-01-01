use super::*;
use crate::{
    archive::Staging,
    upgrade::{self, Choices, Identity, LocalFile, Migration},
};
use dialogs::{buttons, complain, parent, window};

#[derive(PartialEq)]
pub(super) enum Mode {
    Single,
    Selected,
    Manual,
}
struct Review {
    index: usize,
    target: gtk::DropDown,
    options: Rc<RefCell<Options>>,
}
#[derive(Default)]
struct Options {
    keep_title: gtk::CheckButton,
    launcher: gtk::CheckButton,
    prefix: gtk::CheckButton,
    files: Vec<(gtk::CheckButton, LocalFile)>,
}
impl Options {
    fn read(&self) -> Choices {
        Choices {
            keep_title: self.keep_title.is_active(),
            launcher: self.launcher.is_active(),
            prefix: self.prefix.is_active(),
            local: self
                .files
                .iter()
                .filter(|(c, _)| c.is_active())
                .map(|(_, f)| f.clone())
                .collect(),
        }
    }
}
fn option_box(old: &Game, new: &Game, root: &Path, body: &Row) -> Options {
    let old_id = Identity::read(old);
    let new_id = Identity::read(new);
    body.append(&wrapped(
        &format!(
            "{}    →    {}      {}",
            old_id.label(),
            new_id.label(),
            new_id.warning(&old_id)
        ),
        "kicker",
    ));
    body.append(&wrapped(
        &format!(
            "版本来源    {}    →    {}",
            old_id.source(),
            new_id.source()
        ),
        "small",
    ));
    for (label, g) in [("旧版", old), ("新版", new)] {
        if let Some(v) = &g.game_version {
            if let Some(tag) = crate::game_version::title_parts(&g.title)
                .1
                .filter(|t| !t.eq_ignore_ascii_case(&v.value))
            {
                body.append(&wrapped(
                    &format!(
                        "{label}名称标注 V{tag}，文件标注 V{}。请核对后再更新。",
                        v.value
                    ),
                    "status",
                ));
            }
        }
    }
    let path = wrapped(
        &format!(
            "旧版    {}\n新版    {}",
            old.exe.display(),
            new.exe.display()
        ),
        "small",
    );
    path.set_selectable(true);
    body.append(&path);
    let mut opts = Options::default();
    let incoming = gtk::CheckButton::new();
    opts.keep_title.set_group(Some(&incoming));
    incoming.set_active(true);
    let names = area(V, 7, "panelrow");
    names.append(&txt("更新后的游戏名称", "h3"));
    for (choice, caption, title) in [
        (&incoming, "使用新版名称", &new.title),
        (&opts.keep_title, "保留旧版名称", &old.title),
    ] {
        let row = h(10);
        row.append(&txt(caption, ""));
        let text = one(title, "muted");
        text.set_hexpand(true);
        row.append(&text);
        choice.set_child(Some(&row));
        choice.set_tooltip_text(Some(title));
        names.append(choice);
    }
    names.append(&wrapped(
        "只影响游戏库名称，版本号从新版文件读取。",
        "small",
    ));
    body.append(&names);
    let mode = gtk::DropDown::from_strings(&["全部保留", "选择性保留", "都不保留"]);
    let line = h(12);
    line.append(&txt("迁移到新版", "h3"));
    line.append(&space());
    line.append(&mode);
    body.append(&line);
    let controls = v(7);
    let mut toggles = vec![];
    opts.launcher
        .set_label(Some("启动器设置 · 启动方式、参数、封面和显示"));
    controls.append(&opts.launcher);
    toggles.push(opts.launcher.clone());
    if old.runner != Runner::Native && new.runner != Runner::Native {
        opts.prefix
            .set_label(Some("沿用原前缀及启动方式 · 两版共用其中的存档和注册表"));
        opts.prefix
            .set_tooltip_text(Some(&launch::prefix(root, old).display().to_string()));
        controls.append(&opts.prefix);
        toggles.push(opts.prefix.clone());
    }
    match upgrade::files(old, new) {
        Ok(list) => {
            for (kind, label) in [(false, "本地存档"), (true, "游戏配置")] {
                let group = list.iter().filter(|f| f.config == kind).collect::<Vec<_>>();
                if group.is_empty() {
                    controls.append(&txt(&format!("{label}    未识别到文件"), "small"));
                    continue;
                }
                let details =
                    gtk::Expander::new(Some(&format!("{label}    {} 个文件", group.len())));
                let files = v(5);
                let bulk = gtk::CheckButton::with_label(&format!("选择本组全部{label}"));
                files.append(&bulk);
                let mut selections = vec![];
                for f in group {
                    let c = gtk::CheckButton::new();
                    let t = one(
                        &format!(
                            "{}{}",
                            f.path.display(),
                            if f.conflict {
                                "   ·   先备份新版同名文件再替换"
                            } else {
                                ""
                            }
                        ),
                        if f.conflict { "status" } else { "muted" },
                    );
                    c.set_child(Some(&t));
                    c.set_tooltip_text(Some(&f.path.display().to_string()));
                    files.append(&c);
                    toggles.push(c.clone());
                    selections.push(c.clone());
                    opts.files.push((c, f.clone()));
                }
                let lock = Rc::new(Cell::new(false));
                let group_checks = Rc::new(selections);
                let active = Rc::new(Cell::new(0usize));
                let total = group_checks.len();
                for c in group_checks.iter() {
                    let parent = bulk.downgrade();
                    let busy = lock.clone();
                    let count = active.clone();
                    c.connect_toggled(move |check| {
                        let n = if check.is_active() {
                            count.get() + 1
                        } else {
                            count.get().saturating_sub(1)
                        };
                        count.set(n);
                        if busy.replace(true) {
                            return;
                        }
                        if let Some(master) = parent.upgrade() {
                            master.set_inconsistent(n != 0 && n != total);
                            master.set_active(n == total);
                        }
                        busy.set(false);
                    });
                }
                bulk.connect_toggled(move |b| {
                    if lock.replace(true) {
                        return;
                    }
                    b.set_inconsistent(false);
                    for c in group_checks.iter() {
                        c.set_active(b.is_active())
                    }
                    lock.set(false);
                });
                details.set_child(Some(&files));
                controls.append(&details);
            }
            if list.iter().any(|f| f.conflict) {
                controls.append(&wrapped(
                    "同名文件默认不选。选中后会先备份新版原件到 migrations 文件夹，再用旧文件替换。",
                    "status",
                ));
                mode.set_selected(1);
            }
        }
        Err(e) => controls.append(&wrapped(
            &format!("旧版存档读取不完整，无法自动迁移本地文件。{e}"),
            "error",
        )),
    }
    for c in &toggles {
        c.set_active(true)
    }
    for (c, file) in &opts.files {
        if file.conflict {
            c.set_active(false)
        }
    }
    controls.set_sensitive(mode.selected() == 1);
    let pane = controls.clone();
    mode.connect_selected_notify(move |d| {
        pane.set_sensitive(d.selected() == 1);
        if d.selected() != 1 {
            for c in &toggles {
                c.set_active(d.selected() == 0)
            }
        }
    });
    body.append(&controls);
    opts
}
impl Ui {
    pub(super) fn route(
        self: &App,
        items: Vec<Game>,
        mut stages: Vec<Staging>,
        mode: Mode,
        auto_share: bool,
    ) {
        if items.is_empty() {
            return;
        }
        let db = self.lib.borrow();
        let identities = db.games.iter().map(Identity::read).collect::<Vec<_>>();
        let mut review = vec![];
        for (i, new) in items.iter().enumerate() {
            let new_id = Identity::read(new);
            let found = db
                .games
                .iter()
                .enumerate()
                .filter_map(|(j, g)| (new_id.matches(&identities[j]) || new.same(g)).then_some(j))
                .collect::<Vec<_>>();
            if mode == Mode::Manual || !found.is_empty() {
                review.push((i, found))
            }
        }
        if review.is_empty() {
            drop(db);
            if mode == Mode::Single {
                self.edit_import(items.into_iter().next().unwrap(), stages.pop(), auto_share)
            } else {
                self.apply_import(items, stages, vec![], auto_share)
            }
            return;
        }
        let (w, body, foot, error) = window(&self.win, "确认游戏更新", 646);
        body.append(&wrapped(&format!("共 {} 款，{} 款需要核对。更新会替换库中条目，旧目录和共享清单保留，可在「记录与版本」切回。",items.len(),review.len()),"muted"));
        dialogs::import_notice(&body, &items);
        let sharing = dialogs::sharing_choice(&body, auto_share);
        let games = Rc::new(db.games.clone());
        let mut reviews = vec![];
        for (i, found) in review {
            let g = items[i].clone();
            body.append(&sep());
            body.append(&game_heading(&g, "h2"));
            let mut labels = vec!["作为新游戏添加".to_string()];
            for (j, old) in games.iter().enumerate() {
                let mut short = old.display_title().chars().take(32).collect::<String>();
                if old.game_version.is_none()
                    && crate::game_version::title_parts(&old.title).1.is_none()
                {
                    short.push_str(&format!("   ·   {}", identities[j].label()))
                }
                labels.push(format!(
                    "{}    {}    #{}",
                    if found.contains(&j) {
                        "可能匹配"
                    } else {
                        "更新"
                    },
                    short,
                    j + 1
                ));
            }
            let target =
                gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
            target.set_enable_search(true);
            if found.len() == 1 {
                target.set_selected(found[0] as u32 + 1)
            }
            if found.len() > 1 {
                body.append(&wrapped(
                    "有多个可能的旧版，请指定要更新的条目。默认作为新游戏添加。",
                    "status",
                ))
            }
            body.append(&target);
            let group = v(9);
            body.append(&group);
            let options = Rc::new(RefCell::new(Options::default()));
            let root = self.root.clone();
            let games = games.clone();
            let state = options.clone();
            let refresh = move |d: &gtk::DropDown| {
                clear(&group);
                if let Some(old) = d
                    .selected()
                    .checked_sub(1)
                    .and_then(|n| games.get(n as usize))
                {
                    state.replace(option_box(old, &g, &root, &group));
                }
            };
            refresh(&target);
            target.connect_selected_notify(refresh);
            reviews.push(Review {
                index: i,
                target,
                options,
            });
        }
        body.append(&wrapped("不保留会让新版从头开始，不会删除旧版数据。仅迁移识别到的文件。系统目录中的原生存档由游戏自行管理。","small"));
        let ok = buttons(&foot, "确认导入");
        let ui = self.clone();
        let stages = RefCell::new(stages);
        ok.connect_clicked(move |b| {
            let mut updates = vec![];
            let mut seen = HashSet::new();
            for r in &reviews {
                if let Some(j) = r.target.selected().checked_sub(1) {
                    let Some(old) = games.get(j as usize) else {
                        return;
                    };
                    if !seen.insert(old.id.clone()) {
                        complain(&error, "同一款游戏只能更新一次，请检查所选旧版。");
                        return;
                    }
                    if ui.running.borrow().contains(&old.id) || ui.saves.locked(&old.id) {
                        complain(&error, "请先关闭要更新的游戏并等待存档任务完成。");
                        return;
                    }
                    updates.push((r.index, old.id.clone(), r.options.borrow().read()));
                }
            }
            parent(b).close();
            ui.apply_import(items.clone(), stages.take(), updates, sharing.is_active());
        });
        w.present()
    }
    async fn share_imports(
        self: &App,
        ids: HashSet<String>,
    ) -> Res<crate::sharing::automatic::Summary> {
        use crate::sharing::automatic;
        if !self.running.borrow().is_empty()
            || !self.starting.borrow().is_empty()
            || self.saves.busy()
        {
            return Err("有游戏或存档任务运行中，请稍后在「文件共享」手动处理。".into());
        }
        let base = self.root.clone();
        let db = self.lib.borrow().clone();
        let batch = gio::spawn_blocking(move || automatic::prepare(&base, &db, &ids))
            .await
            .map_err(|_| "组件读取中断")?;
        if batch.empty() {
            return Err(batch.warnings.join("\n"));
        }
        self.lib.borrow_mut().enable_sharing(&self.root)?;
        if !self.update(|db| batch.register(db)) {
            return Err("组件清单未能保存，未回收文件。".into());
        }
        let base = self.root.clone();
        let mut result = gio::spawn_blocking(move || automatic::run(&base, batch))
            .await
            .map_err(|_| "共享任务中断，请检查文件共享页。")??;
        if (result.components > 0 || result.duplicates.is_some())
            && !self.update(|db| {
                if result.components > 0 {
                    db.config.last_component_change = result.change;
                }
                if let Some(stats) = &result.duplicates {
                    db.config.last_dedup = Some(stats.clone());
                }
            })
        {
            result.warnings.push("未能保存本次空间统计。".into());
        }
        Ok(result)
    }
    fn apply_import(
        self: &App,
        mut items: Vec<Game>,
        stages: Vec<Staging>,
        updates: Vec<(usize, String, Choices)>,
        auto_share: bool,
    ) {
        let db = self.lib.borrow();
        let mut dirs = HashSet::new();
        let mut packs = std::collections::HashMap::<_, Vec<&Game>>::new();
        for g in &db.games {
            for p in std::iter::once(g).chain(&g.previous) {
                dirs.insert(p.exe.parent());
            }
            if !updates.iter().any(|(_, id, _)| id == &g.id) {
                if let Some((p, _)) = &g.origin {
                    packs.entry(p).or_default().push(g);
                }
            }
        }
        for g in &items {
            if !g.exe.is_file()
                || !dirs.insert(g.exe.parent())
                || g.origin.as_ref().is_some_and(|(p, _)| {
                    let others = packs.entry(p).or_default();
                    let duplicate = others.iter().any(|other| g.same_package(other));
                    others.push(g);
                    duplicate
                })
            {
                self.problem("无法导入","启动文件不存在，或该游戏目录、压缩包已入库。请使用独立目录更新，历史版本可在游戏设置中切换。");
                return;
            }
        }
        let mut jobs = vec![];
        for (i, id, choices) in &updates {
            let Some(old) = db.games.iter().find(|g| g.id == *id) else {
                self.notify("游戏库已变化，请重新扫描。");
                return;
            };
            jobs.push((old.clone(), *i, choices.local.clone()));
        }
        let snapshot = db.clone();
        let managed = items.iter().any(|g| g.incoming.is_some());
        drop(db);
        if self.storing.replace(true) {
            self.notify("请等待文件处理完成。");
            return;
        }
        let requested =
            auto_share.then(|| items.iter().map(|g| g.id.clone()).collect::<HashSet<_>>());
        let id = items[0].id.clone();
        let count = items.len();
        let n = updates.len();
        let ui = self.clone();
        let root = self.root.clone();
        let (w, body, foot, _) = window(&self.win, "正在保存游戏", 438);
        foot.set_visible(false);
        let progress = wrapped(
            if managed {
                "正在存放并校验游戏文件，请勿修改源文件或断开硬盘。"
            } else {
                "正在迁移所选文件并写入游戏库…"
            },
            "muted",
        );
        let row = h(12);
        let spinner = gtk::Spinner::new();
        spinner.start();
        row.append(&spinner);
        row.append(&progress);
        body.append(&row);
        let hold = self.win.application().unwrap().hold();
        w.set_deletable(false);
        w.connect_close_request(|_| glib::Propagation::Stop);
        w.present();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let r = gio::spawn_blocking(move || -> Res<_> {
                let mut placement = crate::storage::managed::Placement::prepare(
                    &root, &snapshot, &mut items, stages,
                )?;
                let mut m = Migration::default();
                for (old, index, files) in jobs {
                    let new = &items[index];
                    m.copy(&root, &old, new, &files)?;
                    placement.migrated(new, &files)?;
                }
                Ok((items, m, placement))
            })
            .await
            .unwrap_or_else(|_| Err("文件迁移意外中止".into()));
            let (items, mut m, placement) = match r {
                Ok(m) => m,
                Err(e) => {
                    w.destroy();
                    ui.storing.set(false);
                    ui.problem("导入失败，来源已保留", &e);
                    return;
                }
            };
            if !ui.update(|db| {
                for (i, new) in items.into_iter().enumerate() {
                    if let Some((_, old, choices)) = updates.iter().find(|(idx, _, _)| *idx == i) {
                        let entry = db.games.iter_mut().find(|g| g.id == *old).unwrap();
                        *entry = upgrade::replace(&ui.root, std::mem::take(entry), new, choices);
                        db.version = 4;
                    } else {
                        db.games.push(new)
                    }
                }
            }) {
                w.destroy();
                ui.storing.set(false);
                return;
            }
            m.commit();
            let cleanup = placement.commit();
            progress.set_text("游戏已入库，正在检查并清理来源…");
            let mut warnings = gio::spawn_blocking(move || cleanup.run())
                .await
                .unwrap_or_else(|_| vec!["清理任务中断，请检查原文件。".to_string()]);
            let mut message = format!("新增 {} 款游戏，更新 {n} 款", count - n);
            if let Some(ids) = requested {
                progress.set_text("已入库，正在校验组件并共享本次导入的文件…");
                match ui.share_imports(ids).await {
                    Ok(result) => {
                        let files = result.duplicates.as_ref().map_or(0, |r| r.done);
                        if result.components == 0 && files == 0 && result.warnings.is_empty() {
                            message.push_str(" · 没有可自动共享的文件");
                        } else {
                            message.push_str(&format!(
                                " · {} 款共享组件，整文件去重 {files} 处",
                                result.components
                            ));
                        }
                        warnings.extend(result.warnings);
                    }
                    Err(e) => warnings.push(format!("自动共享未完成 · {e}")),
                }
            }
            w.destroy();
            ui.storing.set(false);
            if !warnings.is_empty() {
                ui.problem("游戏已入库，部分操作未完成", &warnings.join("\n"));
            }
            ui.active.replace(id);
            ui.reports.take();
            ui.drives.invalidate_plan();
            ui.tab.set(0);
            ui.search.set_text("");
            ui.reset();
            ui.notify(&message);
            ui.extract_games(false)
        });
    }
}
