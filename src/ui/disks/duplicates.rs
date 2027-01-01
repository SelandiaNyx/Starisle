use super::*;
use crate::ui::space::change;

impl Ui {
    pub(in crate::ui) fn duplicates_page(self: &App, db: &Library, q: &str) {
        let busy = self.drives.scanning.get()
            || self.storing.get()
            || self.indexing.get()
            || self.busy.get();
        let tools = h(10);
        let heading = v(4);
        heading.append(&txt("扫描相同内容", "h2"));
        heading.append(&one("可在后台扫描，确认前不会修改文件。", "muted"));
        tools.append(&heading);
        tools.append(&space());
        for (deep, label, style) in [
            (false, "扫描整文件", "chosen"),
            (true, "深度扫描", "primary"),
        ] {
            let b = btn("", label, style, 1);
            b.set_sensitive(!busy && !db.games.is_empty());
            let ui = self.clone();
            b.connect_clicked(move |_| ui.storage_job(Job::Dups(deep)));
            tools.append(&b)
        }
        tools.set_margin_bottom(12);
        self.body.append(&tools);
        if let Some(pr) = self.drives.progress.borrow().clone() {
            let line = h(10);
            let spin = gtk::Spinner::new();
            spin.start();
            line.append(&spin);
            let label = one("正在准备…", "status");
            line.append(&label);
            line.append(&space());
            if !self.storing.get() {
                let cancel = btn("", "取消扫描", "flat", 0);
                let p = pr.clone();
                cancel.connect_clicked(move |b| {
                    p.cancel();
                    b.set_sensitive(false)
                });
                line.append(&cancel)
            }
            line.set_margin_bottom(14);
            self.body.append(&line);
            let weak = label.downgrade();
            glib::timeout_add_local(Duration::from_millis(300), move || {
                let Some(label) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let msg = pr.message();
                if !msg.is_empty() {
                    label.set_text(&msg)
                }
                glib::ControlFlow::Continue
            });
        } else if self.tab.get() == 7 && !self.drives.msg.borrow().is_empty() {
            let msg = wrapped(&self.drives.msg.borrow(), "status");
            msg.set_margin_bottom(12);
            self.body.append(&msg);
        }
        if let Some(prev) = &db.config.last_dedup {
            self.body.append(&metrics([
                ("上次处理", size(prev.processed)),
                ("已验证共享", size(prev.verified)),
                ("磁盘可用空间变化", change(prev.change)),
            ]));
            let text=wrapped("已验证共享按相同区段的逻辑大小统计。可用空间变化为操作前后的实测差值，受压缩、快照和其他写入影响。","small");
            text.set_margin_bottom(12);
            self.body.append(&text);
        }
        let Some(plan) = self.drives.duplicate.borrow().clone() else {
            let card = panel();
            let col = inner(&card);
            for (title,note) in [
                ("整文件  ·  适合先扫一次","扫描已入库的安装目录，比较至少 4 KiB 的完整文件。包括图片、音频、字体、运行库和外层资源。"),
                ("深度扫描  ·  包含整文件","继续按 1 MiB 比较不同文件里的相同片段，可发现不同位置的重复内容。会读取大量数据，适合硬盘空闲时运行。"),
                ("保留原件和独立写入能力","跳过存档目录、常见缓存、链接和已共享的目标区段。只在支持数据块共享的同一文件系统上执行。")
            ]{col.append(&txt(title,"h3"));col.append(&wrapped(note,"muted"))}
            self.body.append(&card);
            return;
        };
        let p = &plan;
        self.body.append(&metrics([
            ("整文件可去重", size(p.bytes() - p.blocks())),
            (
                "相同片段",
                if p.deep {
                    size(p.blocks())
                } else {
                    "未扫描".into()
                },
            ),
            ("已共享区段", size(p.shared)),
        ]));
        let note=wrapped(&format!("检查 {} 个文件   ·   跨盘整文件 {}   ·   已被其他引用保护 {}   ·   跳过 {} 项\n统计按文件内容计算，已共享部分不再计入可去重量。",p.scanned,size(p.cross),size(p.protected),p.skipped),"small");
        note.set_margin_bottom(12);
        self.body.append(&note);
        if p.pairs.is_empty() {
            self.body
                .append(&wrapped("本次没有需要处理的同盘重复内容。", "status"));
            return;
        }
        let mut games = Vec::new();
        let totals = p.by_game();
        for game in &db.games {
            if let Some(&n) = totals.get(game.id.as_str()) {
                if format!("{} {}", game.display_title(), game.engine)
                    .to_lowercase()
                    .contains(q)
                {
                    games.push((game, n));
                }
            }
        }
        games.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let tools = h(8);
        let all = btn("", "全选", "chosen", 0);
        tools.append(&all);
        let amount = one("请选择目标游戏", "muted");
        tools.append(&amount);
        tools.append(&space());
        let review = btn("", "查看并确认", "primary", 1);
        review.set_sensitive(false);
        tools.append(&review);
        tools.set_margin_bottom(12);
        self.body.append(&tools);
        let mut picks = vec![];
        let state = Rc::new(Cell::new((0usize, 0u64)));
        let count = games.len();
        if count == 0 {
            self.body.append(&txt("没有匹配的目标游戏", "muted"));
        }
        for (game, n) in games {
            let card = panel();
            let col = inner(&card);
            let line = h(10);
            let check = gtk::CheckButton::new();
            line.append(&check);
            let name = one(&game.display_title(), "h3");
            name.set_tooltip_text(Some(&game.exe.to_string_lossy()));
            line.append(&name);
            line.append(&space());
            line.append(&txt(&size(n), "status"));
            col.append(&line);
            let fold = gtk::Expander::new(Some("查看来源、目标和区段"));
            let data = plan.clone();
            let id = game.id.clone();
            fold.connect_expanded_notify(move |fold| {
                if !fold.is_expanded() || fold.child().is_some() {
                    return;
                }
                fold.set_child(Some(&details(data.clone(), &id)));
            });
            col.append(&fold);
            self.body.append(&card);
            let state = state.clone();
            let label = amount.clone();
            let go = review.downgrade();
            let toggle = all.downgrade();
            check.connect_toggled(move |c| {
                let (i, v) = state.get();
                let (i, v) = if c.is_active() {
                    (i + 1, v + n)
                } else {
                    (i - 1, v - n)
                };
                state.set((i, v));
                label.set_text(&format!("已选 {i} 款   ·   {}", size(v)));
                if let Some(b) = go.upgrade() {
                    b.set_sensitive(i > 0 && !busy)
                }
                if let Some(b) = toggle.upgrade() {
                    b.set_label(if i == count { "取消全选" } else { "全选" })
                }
            });
            picks.push((game.id.clone(), check));
        }
        let checks = picks.iter().map(|(_, c)| c.clone()).collect::<Vec<_>>();
        all.connect_clicked(move |_| {
            let on = checks.iter().any(|c| !c.is_active());
            for c in &checks {
                c.set_active(on)
            }
        });
        let ui = self.clone();
        review.connect_clicked(move |_| {
            let ids: HashSet<_> = picks
                .iter()
                .filter(|(_, c)| c.is_active())
                .map(|(id, _)| id.as_str())
                .collect();
            let mut p = (*plan).clone();
            p.pairs.retain(|v| ids.contains(v.game()));
            if !p.pairs.is_empty() {
                ui.confirm_cleanup(Job::Dedup(p))
            }
        });
    }
}

// Bound each Pango layout even with thousands of matching images per title.
fn details(plan: Arc<dedup::Plan>, id: &str) -> Row {
    use std::fmt::Write;
    let rows: Vec<_> = plan
        .pairs
        .iter()
        .enumerate()
        .filter_map(|(i, p)| (p.game() == id).then_some(i))
        .collect();
    let panel = v(6);
    let toolbar = h(8);
    let previous = btn("", "上一页", "flat", 0);
    let next = btn("", "下一页", "flat", 0);
    let caption = txt("", "muted");
    toolbar.append(&caption);
    toolbar.append(&space());
    toolbar.append(&previous);
    toolbar.append(&next);
    panel.append(&toolbar);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_propagate_natural_height(true);
    scroll.set_max_content_height(260);
    let label = wrapped("", "small");
    label.set_selectable(true);
    scroll.set_child(Some(&label));
    panel.append(&scroll);
    const PAGE_SIZE: usize = 20;
    let pages = rows.len().div_ceil(PAGE_SIZE).max(1);
    let pos = Cell::new(0usize);
    let back = previous.downgrade();
    let forward = next.downgrade();
    let show = Rc::new(move |delta: isize| {
        let page = pos.get().saturating_add_signed(delta).min(pages - 1);
        pos.set(page);
        let mut list = String::new();
        for &i in rows.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE) {
            let pair = &plan.pairs[i];
            let (a, b) = pair.paths();
            let (i, j) = pair.offsets();
            let _ = writeln!(
                list,
                "{}   ·   {}   ·   偏移 {} → {}\n来源   {}\n目标   {}\n",
                if pair.block { "数据块" } else { "整文件" },
                size(pair.len),
                size(i),
                size(j),
                short_path(a),
                short_path(b)
            );
        }
        caption.set_text(&format!(
            "{} 个区段   ·   第 {} / {pages} 页",
            rows.len(),
            page + 1
        ));
        label.set_text(list.trim());
        scroll.vadjustment().set_value(0.);
        if let Some(b) = back.upgrade() {
            b.set_sensitive(page > 0)
        }
        if let Some(b) = forward.upgrade() {
            b.set_sensitive(page + 1 < pages)
        }
    });
    show(0);
    for (b, delta) in [(previous, -1), (next, 1)] {
        b.set_visible(pages > 1);
        let show = show.clone();
        b.connect_clicked(move |_| show(delta));
    }
    panel
}
