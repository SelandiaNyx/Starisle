use super::*;

impl Ui {
    pub(super) fn review_groups(self: &App, pending: import::Pending) {
        let candidates = pending
            .groups
            .iter()
            .enumerate()
            .filter(|(_, group)| !pending.prepared.contains_key(&group.source))
            .filter_map(|(i, group)| {
                let branches = group.branches();
                (!branches.is_empty()).then_some((i, group, branches))
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return self.confirm(pending);
        }
        let (w, body, foot, error) = window(&self.win, "发现多个游戏目录", 620);
        body.append(&wrapped(
            "多语言或不同版本可保留为一款，再选启动程序。系列合集可按目录拆分。",
            "muted",
        ));
        let mut choices = Vec::new();
        let mut packed = false;
        let mut folders = false;
        for (index, group, branches) in candidates {
            packed |= group.packed();
            folders |= !group.packed();
            let panel = area(V, 10, "panelrow");
            let head = h(10);
            let label = one(group.title(), "h2");
            label.set_hexpand(true);
            label.set_tooltip_text(Some(&group.source.to_string_lossy()));
            head.append(&label);
            head.append(&txt(
                if group.packed() {
                    "压缩包"
                } else {
                    "文件夹"
                },
                "tag",
            ));
            panel.append(&head);
            let mut paths = Vec::new();
            for (dir, indices) in &branches {
                let path = group.label(&group.choices[indices[0]]);
                paths.push(if indices.len() == 1 {
                    path
                } else {
                    format!("{}/   ·   {} 个启动程序", dir.display(), indices.len())
                });
            }
            let shown = paths.len().min(4);
            panel.append(&wrapped(&paths[..shown].join("\n"), "small"));
            if shown < paths.len() {
                let more =
                    gtk::Expander::new(Some(&format!("查看其余 {} 个目录", paths.len() - shown)));
                more.set_child(Some(&wrapped(&paths[shown..].join("\n"), "small")));
                panel.append(&more);
            }
            let row = h(22);
            let single = gtk::CheckButton::with_label("作为一款游戏");
            let split =
                gtk::CheckButton::with_label(&format!("按子目录拆成 {} 款", branches.len()));
            split.set_group(Some(&single));
            single.set_active(true);
            row.append(&single);
            row.append(&split);
            panel.append(&row);
            body.append(&panel);
            choices.push((index, split));
        }
        body.append(&wrapped(
            "拆分后，可在下一步逐款勾选、改名和选择启动程序。导入的游戏会加入同名合集。",
            "muted",
        ));
        if folders {
            body.append(&wrapped(
                "拆分并移动时只移动选中的子目录。如果游戏依赖外层文件，请保留为一款。",
                "small",
            ));
        }
        if packed {
            body.append(&wrapped(
                "同一压缩包只解压一次，保留完整目录结构。只选部分游戏时会保留原包。",
                "small",
            ));
        }
        let go = buttons(&foot, "下一步");
        let ui = self.clone();
        let pending = RefCell::new(Some(pending));
        go.connect_clicked(move |b| {
            let selected = choices
                .iter()
                .filter_map(|(i, t)| t.is_active().then_some(*i))
                .collect();
            let Some(mut data) = pending.take() else {
                return;
            };
            if let Err(e) = data.split(&selected) {
                pending.replace(Some(data));
                complain(&error, &e);
                return;
            }
            parent(b).close();
            ui.confirm(data);
        });
        w.present();
    }
}
