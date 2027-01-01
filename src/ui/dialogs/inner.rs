use super::*;
use crate::import::inner::Selection;

struct Pick {
    enabled: gtk::CheckButton,
    split: gtk::CheckButton,
    packages: Vec<(gtk::CheckButton, gtk::CheckButton)>,
}
impl Pick {
    fn selected(&self) -> Res<Selection> {
        let indices: Vec<_> = self
            .packages
            .iter()
            .enumerate()
            .filter_map(|(i, (radio, check))| {
                let item = if self.split.is_active() { check } else { radio };
                (self.enabled.is_active() && item.is_active()).then_some(i)
            })
            .collect();
        if indices.is_empty() && self.enabled.is_active() {
            return Err("请至少选择一个内层包。".into());
        }
        Ok(Selection {
            split: self.split.is_active(),
            indices,
        })
    }
}
impl Ui {
    pub(super) fn choose_inner(self: &App, pending: import::Pending) {
        let (w, body, foot, error) = window(&self.win, "发现内层压缩包", 660);
        body.append(&wrapped("同一款游戏的不同版本可以选一个包，沿用外层名称。系列合集可以拆分，按内层包命名并加入同名合集。","muted"));
        let mut controls = Vec::new();
        for bundle in &pending.bundles {
            let panel = area(V, 12, "panelrow");
            let head = h(9);
            let enabled = gtk::CheckButton::new();
            enabled.set_active(true);
            if pending.batch {
                head.append(&enabled);
            }
            let name = one(
                &bundle
                    .file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy(),
                "h2",
            );
            name.set_hexpand(true);
            name.set_tooltip_text(Some(&bundle.file.to_string_lossy()));
            head.append(&name);
            let n = bundle.members.len();
            head.append(&txt(&format!("{n} 个内层包"), "tag"));
            panel.append(&head);
            let choices = v(9);
            let single = gtk::CheckButton::with_label("作为一款游戏");
            let split = gtk::CheckButton::with_label(&format!("按内层包拆成 {n} 款"));
            split.set_group(Some(&single));
            single.set_active(true);
            if n > 1 {
                let row = h(20);
                row.append(&single);
                row.append(&split);
                choices.append(&row);
                choices.append(&sep());
            }
            let mut packages = Vec::<(gtk::CheckButton, gtk::CheckButton)>::new();
            for path in &bundle.members {
                let item = |mode: &gtk::CheckButton| {
                    let button = gtk::CheckButton::new();
                    let label = one(&path.to_string_lossy(), "");
                    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                    button.set_child(Some(&label));
                    button.set_tooltip_text(Some(&path.to_string_lossy()));
                    mode.bind_property("active", &button, "visible")
                        .sync_create()
                        .build();
                    choices.append(&button);
                    button
                };
                let radio = item(&single);
                let check = item(&split);
                if let Some((first, _)) = packages.first() {
                    radio.set_group(Some(first));
                } else {
                    radio.set_active(true);
                }
                if n == 1 {
                    radio.set_sensitive(false);
                }
                check.set_active(true);
                packages.push((radio, check));
            }
            if bundle.extras {
                choices.append(&wrapped("外层还有其他文件，本次将保留外层原包。", "status"));
            }
            enabled
                .bind_property("active", &choices, "sensitive")
                .sync_create()
                .build();
            panel.append(&choices);
            body.append(&panel);
            controls.push(Pick {
                enabled,
                split,
                packages,
            });
        }
        body.append(&wrapped("下一步会将外层包临时解压一次，读取所选游戏的启动文件。取消时清理临时文件，未选中的内层包不会安装。","small"));
        let go = buttons(&foot, "读取启动文件");
        let ui = self.clone();
        let pending = RefCell::new(Some(pending));
        go.connect_clicked(move |b| {
            if ui.busy.get() || ui.storing.get() {
                complain(&error, "请等待正在进行的文件任务完成。");
                return;
            }
            let picked = match controls.iter().map(Pick::selected).collect::<Res<Vec<_>>>() {
                Ok(s) => s,
                Err(e) => {
                    complain(&error, &e);
                    return;
                }
            };
            if picked.iter().all(|s| s.indices.is_empty())
                && pending
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.groups.is_empty())
            {
                complain(&error, "请至少选择一个压缩包。");
                return;
            }
            let Some(data) = pending.take() else { return };
            parent(b).close();
            ui.open_inner(data, picked);
        });
        w.present();
    }

    fn open_inner(self: &App, mut pending: import::Pending, selected: Vec<Selection>) {
        self.busy.set(true);
        let (w, body, foot, _) = window(&self.win, "正在读取内层包", 470);
        foot.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        body.append(&spinner);
        body.append(&wrapped(
            "正在展开外层包并查找启动程序。关闭窗口可放弃本次导入，后台任务结束后会清理临时文件。",
            "muted",
        ));
        w.present();
        password::attach(&mut pending.passwords, &w, true);
        let hold = self.win.application().unwrap().hold();
        let ui = self.clone();
        let base = self.lib.borrow().config.archives(&self.root);
        glib::spawn_future_local(async move {
            let _hold = hold;
            let result = gio::spawn_blocking(move || pending.open_bundles(selected, &base)).await;
            ui.busy.set(false);
            if !w.is_visible() {
                return;
            }
            w.close();
            match result {
                Ok(Ok(data)) => ui.scanned(data),
                Ok(Err(e)) => ui.problem("内层包读取提示", &e),
                Err(_) => ui.problem("无法读取内层包", "读取任务已中止。"),
            }
        });
    }
}
