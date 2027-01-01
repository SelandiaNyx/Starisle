use super::*;
use crate::{catalog, services::ComponentPin};
use std::collections::HashMap;

pub(super) fn short(id: &str) -> &str {
    id.get(..8).unwrap_or("未识别")
}
fn size(n: u64) -> String {
    if n < 1048576 {
        format!("{:.1} KiB", n as f64 / 1024.)
    } else {
        format!("{:.1} MiB", n as f64 / 1048576.)
    }
}
impl Ui {
    pub(super) fn extract_games(self: &App, force: bool) {
        if self.storing.get() {
            return;
        }
        if self.indexing.replace(true) {
            self.rescan.set(true);
            return;
        }
        let targets: Vec<_> = self
            .lib
            .borrow()
            .games
            .iter()
            .filter(|g| {
                (force
                    || !g.integration.scanned
                    || (g.integration.detected.is_empty()
                        && g.integration.probe_revision < crate::import::engines::REVISION))
                    && !crate::sharing::managed(&self.root, g)
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            self.indexing.set(false);
            return;
        }
        let ui = self.clone();
        if self.tab.get() == 6 {
            self.render()
        }
        let hold = self.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _keep = hold;
            let mut fail = vec![];
            let mut count = 0;
            for chunk in targets.chunks(12) {
                let mut done = vec![];
                for g in chunk {
                    let root = ui.root.clone();
                    let mut game = g.clone();
                    let result = gio::spawn_blocking(move || {
                        catalog::index(&root, &mut game)?;
                        Ok::<_, String>((game.integration, game.engine))
                    })
                    .await
                    .unwrap_or_else(|_| Err("读取资源失败".into()));
                    match result {
                        Ok((pins, engine)) => {
                            count += pins.detected.len();
                            done.push((&g.id, &g.exe, pins, engine))
                        }
                        Err(e) => fail.push(format!("{} · {e}", g.title)),
                    }
                }
                if !done.is_empty()
                    && !ui.update(|db| {
                        for (id, path, pins, engine) in done {
                            if let Some(g) =
                                db.games.iter_mut().find(|v| &v.id == id && &v.exe == path)
                            {
                                g.engine = engine;
                                g.integration.probe_revision = pins.probe_revision;
                                g.integration.detected = pins.detected;
                                g.integration.scanned = pins.scanned;
                            }
                        }
                    })
                {
                    fail.push("游戏库写入失败，请检查数据目录和可用空间".into());
                    break;
                }
            }
            ui.indexing.set(false);
            ui.render();
            if ui.tab.get() == 7 {
                ui.start_check();
            }
            if !fail.is_empty() {
                ui.problem(
                    "部分游戏未能读取",
                    &format!("共 {} 款，可在组件中心重新扫描。\n{}", fail.len(), fail[0]),
                )
            } else if force || count > 0 {
                ui.notify(&format!(
                    "已检查 {} 款游戏，识别到 {count} 个组件",
                    targets.len()
                ));
            }
            if ui.rescan.replace(false) {
                ui.extract_games(false)
            }
        });
    }
    pub(super) fn center(self: &App, db: &Library, query: &str) {
        let head = h(12);
        head.append(&txt("组件管理中心", "h1"));
        head.append(&space());
        let open = btn("folder", "打开仓库", "", 0);
        let dir = catalog::root(&self.root);
        let ui = self.clone();
        open.connect_clicked(move |_| {
            if let Err(e) = std::fs::create_dir_all(&dir)
                .map_err(err)
                .and_then(|_| dialogs::reveal(&dir))
            {
                ui.problem("无法打开目录", &e)
            }
        });
        head.append(&open);
        let scan = btn("", "重新扫描", "primary", 2);
        scan.set_sensitive(!self.indexing.get() && !db.games.is_empty());
        let ui = self.clone();
        scan.connect_clicked(move |_| {
            ui.refresh_versions();
            ui.extract_games(true)
        });
        head.append(&scan);
        self.body.append(&head);
        let catalog = catalog::list(&self.root);
        let mut objects = HashMap::new();
        let mut sum = 0;
        for (_, m) in &catalog {
            for f in m.files.values() {
                sum += f.size;
                objects.insert(f.hash.clone(), f.size);
            }
        }
        let total = objects.values().copied().sum::<u64>();
        let stats = h(12);
        stats.set_homogeneous(true);
        margins(&stats, 0, 20);
        for (i, (name, val)) in [
            ("组件版本", catalog.len().to_string()),
            ("独立文件", objects.len().to_string()),
            ("仓库文件大小", size(total)),
            ("仓库内去重", size(sum - total)),
        ]
        .into_iter()
        .enumerate()
        {
            let item = area(V, 5, "well");
            let inset = v(5);
            margins(&inset, 16, 12);
            inset.append(&txt(name, "muted"));
            let num = txt(&val, "h1");
            if i == 0 {
                num.add_css_class("linux")
            }
            inset.append(&num);
            item.append(&inset);
            stats.append(&item)
        }
        self.body.append(&stats);
        let hint = if self.indexing.get() {
            "正在读取版本、图标和组件文件…"
        } else {
            "仅复制组件，保留原件。切换版本请打开「游戏设置 → 组件」。"
        };
        let label = txt(
            hint,
            if self.indexing.get() {
                "status"
            } else {
                "muted"
            },
        );
        label.set_margin_bottom(18);
        self.body.append(&label);
        let mut shown = 0;
        for (pin, m) in catalog {
            let source: Vec<_> = db
                .games
                .iter()
                .filter(|g| {
                    g.integration
                        .detected
                        .iter()
                        .any(|c| c.manifest_id == pin.manifest_id)
                })
                .collect();
            let users: Vec<_> = db
                .games
                .iter()
                .filter(|g| {
                    g.integration
                        .components
                        .iter()
                        .any(|c| c.manifest_id == pin.manifest_id)
                })
                .collect();
            if !format!(
                "{} {} {}",
                pin.name,
                pin.version,
                source
                    .iter()
                    .chain(users.iter())
                    .map(|g| g.display_title())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
            .to_lowercase()
            .contains(query)
            {
                continue;
            }
            shown += 1;
            let container = area(V, 0, "well");
            container.set_margin_bottom(12);
            let inside = v(12);
            margins(&inside, 19, 16);
            let row = h(14);
            let iconbox = area(V, 0, "tile");
            iconbox.set_valign(Align::Center);
            let c = match pin.name.as_str() {
                "NW.js" => 4,
                "Unity Player" => 3,
                _ => 1,
            };
            iconbox.add_css_class(if c == 4 {
                "blue"
            } else if c == 3 {
                "purple"
            } else {
                "tile"
            });
            iconbox.append(&icon(if c == 4 { "linux" } else { "archive" }, 24, c));
            row.append(&iconbox);
            let text = v(5);
            let name = h(10);
            name.append(&txt(&pin.name, "h2"));
            name.append(&txt(&pin.version, "tag"));
            text.append(&name);
            text.append(&txt(
                &format!(
                    "{} {}    ·    {} 个文件    ·    {}    ·    {}",
                    pin.platform,
                    pin.arch,
                    m.files.len(),
                    size(m.files.values().map(|b| b.size).sum()),
                    short(&pin.manifest_id)
                ),
                "muted",
            ));
            row.append(&text);
            row.append(&space());
            let b = btn("", "校验", "", 0);
            b.set_valign(Align::Center);
            let id = pin.manifest_id.clone();
            let ui = self.clone();
            b.connect_clicked(move |b| {
                b.set_sensitive(false);
                let b = b.clone();
                let ui = ui.clone();
                let id = id.clone();
                let root = ui.root.clone();
                glib::spawn_future_local(async move {
                    let result = gio::spawn_blocking(move || catalog::verify(&root, &id)).await;
                    b.set_sensitive(true);
                    match result {
                        Ok(Ok(m)) => ui.notify(&format!("校验通过，共 {} 个文件", m.files.len())),
                        Ok(Err(e)) => ui.problem("校验失败", &e),
                        _ => ui.notify("校验失败"),
                    }
                });
            });
            row.append(&b);
            inside.append(&row);
            let fold = gtk::Expander::new(Some(&format!(
                "来源游戏 {}    ·    已选用 {}    ·    查看文件",
                source.len(),
                users.len()
            )));
            let detail = v(8);
            detail.set_margin_top(10);
            let mut names = HashSet::new();
            for g in source.iter().chain(users.iter()) {
                if !names.insert(&g.id) {
                    continue;
                }
                let name = btn("tune", &g.display_title(), "", 0);
                let ui = self.clone();
                let game = (*g).clone();
                name.set_halign(Align::Start);
                name.connect_clicked(move |_| ui.edit_at(game.clone(), false, None, "components"));
                detail.append(&name);
            }
            let loaded = Cell::new(false);
            fold.connect_expanded_notify(move |fold| {
                if !fold.is_expanded() || loaded.replace(true) {
                    return;
                }
                for (path, blob) in &m.files {
                    let f = h(8);
                    f.append(&one(
                        if path == "@player" {
                            "NW.js 启动程序"
                        } else {
                            path
                        },
                        "muted",
                    ));
                    f.append(&txt(&size(blob.size), "small"));
                    f.append(&txt(short(&blob.hash), "small"));
                    detail.append(&f)
                }
                fold.set_child(Some(&detail));
            });
            inside.append(&fold);
            container.append(&inside);
            self.body.append(&container)
        }
        if shown == 0 {
            let t = if !query.is_empty() {
                "没有匹配的组件"
            } else if self.indexing.get() {
                "识别完成后，组件会自动显示在这里。"
            } else {
                "导入 Unity、RPG Maker、Electron 等游戏后，可在这里查看识别到的组件。"
            };
            let l = wrapped(t, "muted");
            l.set_margin_top(56);
            l.set_halign(Align::Center);
            self.body.append(&l);
        }
    }
}
pub(super) struct Pick {
    pick: gtk::DropDown,
    options: Vec<Option<ComponentPin>>,
}
impl Pick {
    pub fn selected(&self) -> Option<ComponentPin> {
        self.options
            .get(self.pick.selected() as usize)
            .cloned()
            .flatten()
    }
}
pub(super) fn component_controls(root: &Path, g: &Game, box_: &Row) -> Vec<Pick> {
    let mut picks = vec![];
    let available = catalog::list(root);
    let mut names = HashSet::new();
    for current in g
        .integration
        .detected
        .iter()
        .chain(&g.integration.components)
    {
        if !names.insert(&current.name) {
            continue;
        }
        let chosen = g
            .integration
            .components
            .iter()
            .find(|c| c.name == current.name);
        let mut options = vec![None];
        let detected = g
            .integration
            .detected
            .iter()
            .any(|c| c.name == current.name);
        let mut labels = vec![if detected {
            format!(
                "{} · {}",
                if crate::sharing::managed(root, g) {
                    "原版（已共享）"
                } else {
                    "游戏自带"
                },
                current.version
            )
        } else {
            "使用游戏原目录".into()
        }];
        let mut selected = 0;
        let src = available
            .iter()
            .find(|(pin, _)| detected && pin.manifest_id == current.manifest_id);
        for (pin, m) in &available {
            if !src.is_some_and(|(_, orig)| orig.compatible(m)) {
                continue;
            }
            if chosen.is_some_and(|v| v.manifest_id == pin.manifest_id) {
                selected = options.len() as u32
            }
            options.push(Some(pin.clone()));
            let label = if pin.manifest_id == current.manifest_id {
                "仓库（与自带相同）"
            } else {
                "仓库"
            };
            labels.push(format!(
                "{label} · {} · {} {} · {}",
                pin.version,
                pin.platform,
                pin.arch,
                short(&pin.manifest_id)
            ))
        }
        if let Some(c) = chosen.filter(|_| selected == 0) {
            selected = options.len() as u32;
            options.push(Some(c.clone()));
            labels.push(format!("不可用 · {} · 请重新选择", c.version));
        }
        let pick =
            gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
        pick.set_selected(selected);
        let row = v(8);
        row.append(&txt(&current.name, "h2"));
        row.append(&pick);
        box_.append(&row);
        picks.push(Pick { pick, options })
    }
    let hint = if picks.is_empty() {
        "导入后自动识别 Unity 或 RPG Maker 的运行库。未显示组件时，可在组件管理中心重新扫描。"
    } else {
        "只列出同类型、同平台、同架构且文件布局相同的版本。其他游戏的组件可能包含定制代码，请只选用可信版本。切换后如有异常，可随时改回游戏自带。"
    };
    box_.append(&wrapped(hint, "muted"));
    picks
}
