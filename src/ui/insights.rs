use super::*;
use dialogs::{complain, parent, window};
use std::collections::BTreeSet;
pub(super) fn labels(value: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    value
        .split([',', '，', '、', ';', '；'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && seen.insert(s.to_lowercase()))
        .map(str::to_string)
        .collect()
}
pub(super) fn panel() -> Row {
    let p = area(V, 10, "disk-block");
    p.set_margin_bottom(10);
    p
}
pub(super) fn inner(p: &Row) -> Row {
    let content = v(10);
    margins(&content, 16, 14);
    p.append(&content);
    content
}
pub(super) fn metrics<const N: usize>(pairs: [(&str, String); N]) -> Row {
    let row = h(10);
    row.set_homogeneous(true);
    for (title, value) in pairs {
        let cell = panel();
        let col = inner(&cell);
        col.append(&txt(title, "muted"));
        let n = one(&value, "metric");
        n.set_tooltip_text(Some(&value));
        col.append(&n);
        row.append(&cell)
    }
    row
}
pub(super) fn bar(f: f64) -> gtk::DrawingArea {
    let b = gtk::DrawingArea::new();
    let fraction = f.clamp(0., 1.);
    b.set_content_height(6);
    b.set_tooltip_text(Some(&format!("{:.1}%", fraction * 100.)));
    b.set_draw_func(move |_, cr, width, height| {
        let y = f64::from(height) / 2.;
        let length = (f64::from(width) - 6.).max(0.);
        cr.set_line_width(5.);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_source_rgb(0.17, 0.23, 0.31);
        cr.move_to(3., y);
        cr.line_to(3. + length, y);
        let _ = cr.stroke();
        if fraction > 0. {
            cr.set_source_rgb(0.42, 0.89, 0.78);
            cr.move_to(3., y);
            cr.line_to(3. + length * fraction, y);
            let _ = cr.stroke();
        }
    });
    b.set_hexpand(true);
    b.set_valign(Align::Center);
    b
}
fn facets(db: &Library) -> Vec<(bool, String)> {
    db.games
        .iter()
        .flat_map(|g| {
            g.collections
                .iter()
                .map(|n| (true, n.clone()))
                .chain(g.tags.iter().map(|n| (false, n.clone())))
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .rev()
        .collect()
}
impl Ui {
    pub(super) fn open_tool(self: &App, tab: usize) {
        self.tab.set(tab);
        self.search.set_text("");
        self.reset();
        if tab == 10 && !self.drives.polling.get() {
            self.refresh_roots()
        }
    }
    pub(super) fn extra_navigation(self: &App, nav: &Row) {
        for (n, ic, title) in [(10, "archive", "硬盘与空间"), (11, "list", "统计与诊断")]
        {
            let b = Button::new();
            let active = self.tab.get() == n;
            b.add_css_class("nav");
            if active {
                b.add_css_class("selected")
            }
            let line = h(12);
            line.append(&icon(ic, 19, if active { 1 } else { 0 }));
            line.append(&txt(title, ""));
            line.append(&space());
            if n == 10 && self.drives.found() > 0 {
                line.append(&txt(&self.drives.found().to_string(), "status"))
            }
            b.set_child(Some(&line));
            let ui = self.clone();
            b.connect_clicked(move |_| ui.open_tool(n));
            nav.append(&b)
        }
    }
    pub(super) fn filter_facet(self: &App, db: &Library, row: &Row) {
        let values = facets(db);
        if values.is_empty() && self.facet.borrow().is_none() {
            return;
        }
        let mut names = vec!["标签与合集".to_string()];
        for (set, name) in &values {
            let short: String = name.chars().take(9).collect();
            names.push(format!(
                "{} · {short}{}",
                if *set { "合集" } else { "标签" },
                if &short != name { "…" } else { "" }
            ))
        }
        let d = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
        let index = self
            .facet
            .borrow()
            .as_ref()
            .and_then(|f| values.iter().position(|x| x == f))
            .map_or(0, |n| n + 1);
        d.set_selected(index as u32);
        let ui = self.clone();
        d.connect_selected_notify(move |d| {
            ui.facet.replace(
                d.selected()
                    .checked_sub(1)
                    .and_then(|n| values.get(n as usize).cloned()),
            );
            let ui = ui.clone();
            glib::idle_add_local_once(move || ui.reset());
        });
        row.append(&d)
    }
    pub(super) fn stats_page(self: &App, db: &Library, q: &str) {
        let title = h(10);
        title.append(&txt("统计与诊断", "h1"));
        title.append(&space());
        let refresh = btn("history", "刷新", "", 0);
        let ui = self.clone();
        refresh.connect_clicked(move |_| ui.render());
        title.append(&refresh);
        title.set_margin_bottom(17);
        self.body.append(&title);
        let mut games = db
            .games
            .iter()
            .filter(|g| {
                format!(
                    "{} {} {} {}",
                    g.display_title(),
                    g.engine,
                    g.tags.join(" "),
                    g.collections.join(" ")
                )
                .to_lowercase()
                .contains(q)
            })
            .collect::<Vec<_>>();
        let total = games.iter().map(|g| g.seconds).sum::<u64>();
        let sessions = games.iter().map(|g| g.sessions).sum::<u64>();
        self.body.append(&metrics([
            ("游戏", format!("{} 款", games.len())),
            ("累计游玩", duration(total)),
            ("启动次数", format!("{sessions} 次")),
            (
                "玩过的游戏",
                format!("{} 款", games.iter().filter(|g| g.last_play > 0).count()),
            ),
        ]));
        let top = h(10);
        top.set_homogeneous(true);
        let left = panel();
        let col = inner(&left);
        col.append(&txt("按启动方式统计时长", "h3"));
        for r in [Runner::Proton, Runner::Wine, Runner::Native] {
            let secs = games
                .iter()
                .filter(|g| g.runner == r)
                .map(|g| g.seconds)
                .sum::<u64>();
            let line = h(8);
            line.append(&txt(r.name(), "muted"));
            line.append(&space());
            line.append(&txt(&duration(secs), "sub"));
            col.append(&line);
            col.append(&bar(secs as f64 / total.max(1) as f64));
        }
        top.append(&left);
        let recent = panel();
        let col = inner(&recent);
        col.append(&txt("最近游玩", "h3"));
        games.sort_by_key(|g| std::cmp::Reverse(g.last_play));
        if games.first().is_none_or(|g| g.last_play == 0) {
            col.append(&txt("暂无启动记录", "muted"))
        }
        for g in games.iter().filter(|g| g.last_play > 0).take(4) {
            let line = h(8);
            line.append(&one(&g.display_title(), "sub"));
            line.append(&txt(&activity::last(g.last_play), "small"));
            col.append(&line)
        }
        top.append(&recent);
        self.body.append(&top);
        let labels = facets(db);
        if !labels.is_empty() {
            let card = panel();
            let col = inner(&card);
            col.append(&txt("游戏合集与分类", "h3"));
            let flow = gtk::FlowBox::new();
            flow.set_column_spacing(7);
            flow.set_row_spacing(6);
            flow.set_selection_mode(gtk::SelectionMode::None);
            flow.set_min_children_per_line(1);
            flow.set_max_children_per_line(6);
            for (set, s) in labels {
                let n = db
                    .games
                    .iter()
                    .filter(|g| {
                        if set {
                            g.collections.contains(&s)
                        } else {
                            g.tags.contains(&s)
                        }
                    })
                    .count();
                let b = btn(
                    "",
                    &format!(
                        "{}{}  {n}",
                        if set { "合集 · " } else { "# " },
                        s.chars().take(16).collect::<String>()
                    ),
                    "chosen",
                    1,
                );
                b.set_tooltip_text(Some(&s));
                let ui = self.clone();
                b.connect_clicked(move |_| {
                    ui.tab.set(0);
                    ui.facet.replace(Some((set, s.clone())));
                    ui.search.set_text("");
                    ui.reset()
                });
                flow.insert(&b, -1)
            }
            col.append(&flow);
            self.body.append(&card)
        }
        let head = h(9);
        head.set_margin_top(12);
        head.set_margin_bottom(10);
        head.append(&txt("游玩排行", "h2"));
        head.append(&space());
        head.append(&txt("可在游戏设置中添加标签与合集", "muted"));
        self.body.append(&head);
        games.sort_by_key(|g| std::cmp::Reverse(g.seconds));
        let max = games.first().map_or(1, |g| g.seconds.max(1));
        for (i, g) in games.iter().take(self.limit.get()).enumerate() {
            let card = panel();
            let row = h(12);
            margins(&row, 14, 11);
            row.append(&txt(&format!("{:02}", i + 1), "status"));
            let pic = art(Some(g), 42, false);
            pic.set_size_request(62, 42);
            pic.add_css_class("save-cover");
            row.append(&pic);
            let col = v(6);
            col.set_hexpand(true);
            col.append(&game_heading(g, "h3"));
            col.append(&bar(g.seconds as f64 / max as f64));
            row.append(&col);
            row.append(&txt(
                &format!("{}    ·    {} 次", duration(g.seconds), g.sessions),
                "muted",
            ));
            let b = btn("", "启动诊断", "", 0);
            let ui = self.clone();
            let target = (*g).clone();
            b.connect_clicked(move |b| ui.diagnose(&target, &parent(b)));
            row.append(&b);
            row.append(&self.gear(g));
            card.append(&row);
            self.body.append(&card)
        }
        self.more(games.len())
    }
    pub(super) fn more(self: &App, len: usize) {
        if len > self.limit.get() {
            let b = btn("", "显示更多", "", 0);
            let ui = self.clone();
            b.connect_clicked(move |_| {
                ui.limit.set(ui.limit.get() + LIMIT);
                ui.render()
            });
            self.body.append(&b)
        }
    }
    pub(super) fn launch_problem(self: &App, g: &Game, msg: &str) {
        let (w, body, foot, _) = window(&self.win, "启动故障", 490);
        let l = wrapped(msg, "sub");
        l.set_selectable(true);
        body.append(&l);
        let check = dialogs::buttons(&foot, "检查启动环境");
        let ui = self.clone();
        let game = g.clone();
        check.connect_clicked(move |b| {
            parent(b).close();
            ui.diagnose(&game, ui.win.upcast_ref())
        });
        w.present()
    }
    pub(super) fn diagnose(self: &App, g: &Game, owner: &gtk::Window) {
        let (w, body, foot, error) = window(owner, "启动故障诊断", 570);
        w.set_default_height(510);
        body.append(&game_heading(g, "h2"));
        let info = wrapped("正在检查游戏、启动程序、显示设置和共享文件…", "sub");
        info.set_selectable(true);
        body.append(&info);
        body.append(&wrapped("只检查本地环境，不运行游戏。导出包包含检查摘要及系统类型，省略游戏名、用户路径、参数和原始日志。","small"));
        let save = dialogs::buttons(&foot, "导出诊断包");
        save.set_sensitive(false);
        let root = self.root.clone();
        let game = g.clone();
        let cfg = self.lib.borrow().config.clone();
        glib::spawn_future_local(async move {
            let Ok(report) =
                gio::spawn_blocking(move || crate::diagnostics::inspect(&root, &game, &cfg)).await
            else {
                complain(&error, "检查中断。");
                return;
            };
            info.set_text(&report.summary());
            save.set_sensitive(true);
            save.connect_clicked(move |b| {
                let report = report.clone();
                let error = error.clone();
                let d = gtk::FileDialog::builder()
                    .title("导出到新文件")
                    .initial_name(format!("starisle-diagnostics-{}.tar.gz", now()))
                    .build();
                d.save(Some(&parent(b)), gio::Cancellable::NONE, move |res| {
                    if let Some(file) = res.ok().and_then(|f| f.path()) {
                        glib::spawn_future_local(async move {
                            let r = gio::spawn_blocking(move || report.export(&file)).await;
                            match r {
                                Ok(Ok(())) => {
                                    error.set_css_classes(&["status"]);
                                    complain(&error, "诊断包已导出。")
                                }
                                Ok(Err(e)) => complain(&error, &e),
                                Err(_) => complain(&error, "导出失败"),
                            }
                        });
                    }
                })
            });
        });
        w.present()
    }
}
