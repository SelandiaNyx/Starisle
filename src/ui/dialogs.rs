use super::*;
mod collections;
mod inner;
mod password;
use crate::runtimes::{
    inventory::{self, Local},
    Family,
};
use crate::{
    archive,
    storage::{managed, Root},
};
use std::sync::mpsc;
type Packed = Option<archive::Staging>;
enum ImportLocation {
    Ask,
    Resolved(Option<Root>, bool),
}

pub(super) fn sharing_choice(body: &Row, enabled: bool) -> gtk::CheckButton {
    let choice = gtk::CheckButton::with_label("导入后自动共享文件");
    choice.set_active(enabled);
    let note = wrapped(
        "仅处理本次入库的游戏。校验后将可共享组件替换为占位文件，需通过星屿启动，可随时恢复。同盘重复文件自动去重，深度扫描需手动运行。",
        "small",
    );
    choice
        .bind_property("active", &note, "visible")
        .sync_create()
        .build();
    let box_ = v(4);
    box_.append(&choice);
    box_.append(&note);
    body.append(&box_);
    choice
}

pub(super) fn import_notice(body: &Row, games: &[Game]) {
    if games.iter().any(|g| g.package_member.is_some()) {
        body.append(&wrapped(
            "同一合集共用存放位置。只导入部分游戏时保留原包。",
            "status",
        ));
    }
    let mut targets = games
        .iter()
        .map(|g| g.incoming.as_ref().map(|s| s.target()));
    let first = targets.next().flatten();
    if targets.any(|v| v != first) {
        body.append(&wrapped("本批游戏按各自选择的位置存放。指定了目录的游戏入库后，将删除完整导入的原压缩包或移动整个源文件夹。","status"));
        return;
    }
    let Some(target) = first else {
        return;
    };
    let game = games.first().filter(|_| games.len() == 1);
    let dest = target.path.display();
    let message = match game.and_then(|g|g.incoming.as_ref().map(|s| (&s.path, g.origin.is_some()))) {
        Some((src, true)) => format!(
            "解压到 {dest}\n入库成功后将删除完整导入的原压缩包 {}", src.display()
        ),
        Some((src, false)) if src.starts_with(&target.path) => {
            "游戏已在存放目录内，将直接入库。".to_owned()
        }
        Some((src, false)) => format!(
            "将整个文件夹移动到 {dest}\n请确认以下文件夹只存放这款游戏，所有文件都会一起移动。\n{}",
            src.display()
        ),
        None => format!(
            "游戏存放目录    {dest}\n入库成功后将删除完整导入的原压缩包，并移动所选游戏的整个文件夹。已在目录内的游戏就地添加。"
        ),
    };
    let label = wrapped(&message, "status");
    label.set_selectable(true);
    label.set_focusable(false);
    body.append(&label);
}
pub(super) fn parent(b: &Button) -> gtk::Window {
    b.root().unwrap().downcast::<gtk::Window>().unwrap()
}
pub(super) fn window(
    parent: &impl IsA<gtk::Window>,
    title: &str,
    width: i32,
) -> (gtk::Window, Row, Row, Label) {
    let w = gtk::Window::builder()
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .title(title)
        .default_width(width)
        .build();
    w.add_css_class("panel");
    let head = h(6);
    margins(&head, 21, 11);
    head.append(&txt(title, "paneltitle"));
    head.append(&space());
    let x = Button::from_icon_name("window-close-symbolic");
    x.add_css_class("flat");
    x.connect_clicked(|b| self::parent(b).close());
    head.append(&x);
    let handle = gtk::WindowHandle::new();
    handle.set_child(Some(&head));
    w.set_titlebar(Some(&handle));
    let host = v(0);
    let base = v(13);
    margins(&base, 24, 15);
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(454)
        .vexpand(true)
        .child(&base)
        .build();
    host.append(&scroll);
    let error = wrapped("", "error");
    margins(&error, 24, 5);
    error.set_visible(false);
    host.append(&error);
    let foot = h(10);
    margins(&foot, 24, 15);
    host.append(&foot);
    w.set_child(Some(&host));
    let key = gtk::EventControllerKey::new();
    let weak = w.downgrade();
    key.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape {
            if let Some(w) = weak.upgrade() {
                w.close()
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    w.add_controller(key);
    (w, base, foot, error)
}
pub(super) fn complain(label: &Label, msg: &str) {
    label.set_text(msg);
    label.set_visible(true)
}
pub(super) fn buttons(foot: &Row, ok: &str) -> Button {
    foot.append(&space());
    let cancel = btn("", "取消", "", 0);
    cancel.connect_clicked(|b| parent(b).close());
    foot.append(&cancel);
    let b = btn("", ok, "primary", 2);
    foot.append(&b);
    b
}
pub(super) fn input(
    title: &str,
    value: &str,
    hint: &str,
    picker: Option<bool>,
) -> (Row, gtk::Entry) {
    let f = v(6);
    let entry = gtk::Entry::new();
    entry.set_text(value);
    entry.set_hexpand(true);
    entry.set_placeholder_text(Some(hint));
    entry.set_tooltip_text(Some(hint));
    let l = txt(title, "h3");
    l.set_mnemonic_widget(Some(&entry));
    f.append(&l);
    let r = h(8);
    r.append(&entry);
    if let Some(folder) = picker {
        let b = tool("folder", "浏览", 0);
        let target = entry.clone();
        let title = title.to_owned();
        b.connect_clicked(move |b| {
            let target = target.clone();
            let dialog = gtk::FileDialog::builder().title(&title).build();
            let p = PathBuf::from(target.text().as_str());
            if p.is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(&p)))
            } else if p.is_file() {
                dialog.set_initial_file(Some(&gio::File::for_path(&p)))
            }
            let done = move |response: Result<gio::File, glib::Error>| {
                if let Some(path) = response.ok().and_then(|f| f.path()) {
                    target.set_text(&path.to_string_lossy())
                }
            };
            if folder {
                dialog.select_folder(Some(&parent(b)), gio::Cancellable::NONE, done)
            } else {
                dialog.open(Some(&parent(b)), gio::Cancellable::NONE, done)
            }
        });
        r.append(&b)
    }
    f.append(&r);
    (f, entry)
}
fn val(e: &gtk::Entry) -> String {
    e.text().trim().to_string()
}
fn version_picker(parent: &Row, entry: &gtk::Entry, local: &[Local], family: Family, global: bool) {
    let versions = local
        .iter()
        .filter(|v| v.family == family)
        .cloned()
        .collect::<Vec<_>>();
    if versions.is_empty() {
        return;
    }
    let labels = [
        format!("选择已安装的 {} 版本", family.title()),
        if global {
            "自动查找".into()
        } else {
            "跟随启动器默认设置".into()
        },
    ]
    .into_iter()
    .chain(
        versions
            .iter()
            .map(|v| format!("{}    ·    {}", v.label, v.source)),
    )
    .collect::<Vec<_>>();
    let dd = gtk::DropDown::from_strings(&labels.iter().map(String::as_str).collect::<Vec<_>>());
    let target = entry.clone();
    dd.connect_selected_notify(move |d| {
        match d.selected() {
            0 => return,
            1 => target.set_text(""),
            n => {
                if let Some(version) = versions.get(n as usize - 2) {
                    target.set_text(&version.path.to_string_lossy())
                }
            }
        }
        d.set_selected(0)
    });
    parent.append(&dd)
}
fn status(entry: &gtk::Entry, name: &'static str) -> Label {
    let label = wrapped("", "muted");
    let msg = label.clone();
    let refresh = move |e: &gtk::Entry| {
        let bin = val(e);
        if let Some(p) = launch::find(if bin.is_empty() { name } else { &bin }) {
            msg.set_text(&format!("已找到 {}", p.display()));
            msg.set_css_classes(&["status"]);
        } else {
            msg.set_text(&format!("未检测到 {name}，可手动指定。"));
            msg.set_css_classes(&["muted"]);
        }
    };
    refresh(entry);
    entry.connect_changed(refresh);
    label
}
pub(super) fn reveal(path: &Path) -> Res<()> {
    let uri = gio::File::for_path(path).uri();
    gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>).map_err(err)
}

impl Ui {
    pub(crate) fn problem(self: &App, title: &str, msg: &str) {
        let (w, body, foot, _) = window(&self.win, title, 475);
        let l = wrapped(msg, "sub");
        l.set_selectable(true);
        body.append(&l);
        foot.append(&space());
        let ok = btn("", "知道了", "primary", 2);
        ok.connect_clicked(|b| parent(b).close());
        foot.append(&ok);
        w.present();
    }
    fn destination_field(&self, body: &Row) -> gtk::Entry {
        let db = self.lib.borrow();
        let hint = db.config.game_dir.as_ref().map_or_else(
            || "默认保留来源".to_owned(),
            |r| format!("默认使用 {}", r.path.display()),
        );
        let (row, entry) = input("本次存放目录", "", "留空使用默认设置", Some(true));
        body.append(&row);
        let note = wrapped("", "small");
        body.append(&note);
        let cfg = db.config.clone();
        let legacy = if cfg.game_dir.is_none() {
            format!("，压缩包解压到 {}", cfg.archives(&self.root).display())
        } else {
            String::new()
        };
        let refresh = move |e: &gtk::Entry| {
            let custom = !val(e).is_empty();
            let text = if custom {
                "仅本次生效，不会修改默认目录。".to_string()
            } else {
                format!("{hint}{legacy}。")
            };
            if custom || cfg.game_dir.is_some() {
                note.set_text(&format!("{text}入库成功后将移动游戏文件夹或删除原压缩包。"));
            } else {
                note.set_text(&text);
            }
            e.set_icon_from_icon_name(
                gtk::EntryIconPosition::Secondary,
                custom.then_some("edit-clear-symbolic"),
            );
        };
        refresh(&entry);
        entry.connect_changed(refresh);
        entry.connect_icon_release(|e, _| e.set_text(""));
        entry
    }
    fn import_target(&self, entry: &gtk::Entry) -> Res<Option<Root>> {
        let db = self.lib.borrow();
        let path = val(entry);
        let target = if path.is_empty() {
            db.config.game_dir.clone()
        } else {
            managed::select(Path::new(&path), &self.root, &db)?
        };
        if let Some(t) = &target {
            t.check()?;
        }
        Ok(target)
    }
    pub(super) fn import_menu(self: &App) {
        if self.busy.get() {
            self.notify("正在扫描，请稍候。");
            return;
        }
        let (w, body, foot, error) = window(&self.win, "导入游戏", 536);
        foot.set_visible(false);
        body.set_spacing(7);
        let folder = self.destination_field(&body);
        folder.set_placeholder_text(Some("留空使用默认设置，可临时选择其他硬盘"));
        let sharing = sharing_choice(&body, false);
        for (i, (ic, title, info, col)) in [
            (
                "folder",
                "批量导入目录",
                "扫描各游戏目录和压缩包的前三层，可拆分合集",
                1,
            ),
            (
                "file",
                "选择启动文件",
                "直接添加 Windows 或 Linux 主程序",
                4,
            ),
            (
                "archive",
                "从压缩包导入",
                "支持 ZIP、7z、RAR，加密包和内层压缩包",
                3,
            ),
            (
                "history",
                "导入单个目录或更新游戏",
                "自动查找前三层的启动文件，可识别合集或更新",
                1,
            ),
        ]
        .iter()
        .enumerate()
        {
            let b = Button::new();
            let r = h(15);
            margins(&r, 5, 3);
            r.append(&icon(ic, 25, *col));
            let desc = v(3);
            desc.append(&txt(title, "h2"));
            desc.append(&wrapped(info, "muted"));
            r.append(&desc);
            r.append(&space());
            r.append(&icon("arrow", 17, 0));
            b.set_child(Some(&r));
            let ui = self.clone();
            let folder = folder.clone();
            let sharing = sharing.clone();
            let error = error.clone();
            b.connect_clicked(move |b| match ui.import_target(&folder) {
                Ok(target) => {
                    parent(b).close();
                    ui.choose_source(i, ImportLocation::Resolved(target, sharing.is_active()));
                }
                Err(e) => complain(&error, &e),
            });
            body.append(&b)
        }
        w.present();
    }
    pub(super) fn pick_source(self: &App, i: usize) {
        self.choose_source(i, ImportLocation::Ask)
    }
    fn choose_source(self: &App, i: usize, destination: ImportLocation) {
        if self.busy.get() {
            self.notify("已有导入任务正在进行。");
            return;
        }
        let d = gtk::FileDialog::builder()
            .title(
                [
                    "选择存放游戏的上级目录",
                    "选择启动文件",
                    "选择游戏压缩包",
                    "选择游戏目录",
                ][i],
            )
            .accept_label("选择")
            .build();
        if i == 2 {
            let f = gtk::FileFilter::new();
            f.set_name(Some("ZIP、7z 或 RAR 压缩包"));
            f.add_suffix("zip");
            f.add_suffix("7z");
            f.add_suffix("rar");
            let filters = gio::ListStore::new::<gtk::FileFilter>();
            filters.append(&f);
            d.set_filters(Some(&filters));
            d.set_default_filter(Some(&f))
        }
        let ui = self.clone();
        let cb = move |choice: Result<gio::File, glib::Error>| match choice {
            Ok(f) => {
                if let Some(p) = f.path() {
                    if let ImportLocation::Resolved(target, auto_share) = destination {
                        ui.scan_at(p, i != 0, target, auto_share)
                    } else {
                        ui.scan_source(p, i != 0)
                    }
                } else {
                    ui.notify("请选择本地硬盘上的文件。")
                }
            }
            Err(e)
                if e.matches(gtk::DialogError::Dismissed)
                    || e.matches(gtk::DialogError::Cancelled) => {}
            Err(e) => ui.problem("选择失败", &e.to_string()),
        };
        if i == 0 || i == 3 {
            d.select_folder(Some(&self.win), gio::Cancellable::NONE, cb)
        } else {
            d.open(Some(&self.win), gio::Cancellable::NONE, cb)
        }
    }
    pub(crate) fn inspect(self: &App, p: PathBuf) {
        self.scan_source(p, true)
    }
    // Drag/drop, command-line opens, watched roots and empty-library shortcuts
    // bypass the import menu. Resolve their destination before any unpacking.
    pub(super) fn scan_source(self: &App, p: PathBuf, allow_game_dir: bool) {
        if self.storing.get() || self.busy.get() {
            self.notify("请等待文件任务完成。");
            return;
        }
        let (w, body, foot, error) = window(&self.win, "选择导入位置", 525);
        w.set_default_height(418);
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        body.append(&wrapped(&name, "h2"));
        let folder = self.destination_field(&body);
        let sharing = sharing_choice(&body, false);
        let go = buttons(&foot, "继续导入");
        w.set_default_widget(Some(&go));
        folder.set_activates_default(true);
        let ui = self.clone();
        go.connect_clicked(move |b| match ui.import_target(&folder) {
            Ok(target) => {
                parent(b).close();
                ui.scan_at(p.clone(), allow_game_dir, target, sharing.is_active())
            }
            Err(e) => complain(&error, &e),
        });
        w.present();
    }
    fn scan_at(
        self: &App,
        p: PathBuf,
        allow_game_dir: bool,
        target: Option<Root>,
        auto_share: bool,
    ) {
        if self.storing.get() || self.busy.replace(true) {
            self.notify("已有导入任务正在进行。");
            return;
        }
        let (tx, rx) = mpsc::channel();
        let existing = self
            .lib
            .borrow()
            .games
            .iter()
            .flat_map(|g| std::iter::once(g).chain(&g.previous))
            .flat_map(|g| {
                std::iter::once((g.exe.clone(), g.origin.clone()))
                    .chain(g.install_dir.iter().map(|p| (p.join(".installed"), None)))
                    .chain(
                        g.past_dirs
                            .iter()
                            .filter(|_| !allow_game_dir)
                            .map(|p| (p.join(".previous-copy"), None)),
                    )
            })
            .collect::<Vec<_>>();
        let base = target.as_ref().map_or_else(
            || self.lib.borrow().config.archives(&self.root),
            |r| r.path.clone(),
        );
        let (progress, body, foot, _) = window(&self.win, "正在导入", 480);
        foot.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        spinner.set_size_request(30, 30);
        body.append(&spinner);
        let l = wrapped(
            &format!(
                "正在读取 {}\n关闭此窗口将放弃本次结果。",
                p.file_name().unwrap_or_default().to_string_lossy()
            ),
            "muted",
        );
        l.set_halign(Align::Center);
        body.append(&l);
        progress.present();
        let hold = self.win.application().unwrap().hold();
        let mut passwords = archive::Passwords::default();
        password::attach(&mut passwords, &progress, p.is_dir());
        std::thread::spawn(move || {
            let _ = tx.send(import::scan_with(
                &p,
                &base,
                &existing,
                allow_game_dir,
                passwords,
                target.as_ref(),
            ));
        });
        let ui = self.clone();
        glib::timeout_add_local(Duration::from_millis(85), move || {
            let _hold = &hold;
            // A file-open at startup can finish before the old library has
            // its file versions. Compare once both sides are available.
            if ui.refreshing_versions.get() && progress.is_visible() {
                return glib::ControlFlow::Continue;
            }
            let res = match rx.try_recv() {
                Ok(r) => r,
                Err(mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
                Err(_) => Err("扫描任务已中止。".into()),
            };
            ui.busy.set(false);
            if !progress.is_visible() {
                return glib::ControlFlow::Break;
            }
            progress.close();
            match res {
                Ok(mut pending) => {
                    pending.auto_share = auto_share;
                    if pending.bundles.is_empty() {
                        ui.scanned(pending)
                    } else {
                        ui.choose_inner(pending)
                    }
                }
                Err(msg) => ui.problem("导入提示", &msg),
            }
            glib::ControlFlow::Break
        });
    }
    fn scanned(self: &App, mut pending: import::Pending) {
        if self.lib.borrow().config.prefer_wine {
            for g in pending
                .groups
                .iter_mut()
                .flat_map(|group| &mut group.choices)
            {
                if g.runner == Runner::Proton {
                    g.runner = Runner::Wine
                }
            }
        }
        if !pending.batch && !pending.groups[0].multiple() {
            let game = pending.groups[0].choices.pop().unwrap();
            self.route(
                vec![game],
                pending.stage.into_iter().collect(),
                super::updates::Mode::Single,
                pending.auto_share,
            );
        } else {
            self.review_groups(pending)
        }
    }
    fn finish_import(
        self: &App,
        items: Vec<Game>,
        stage: &RefCell<Packed>,
        auto_share: bool,
    ) -> bool {
        self.route(
            items,
            stage.take().into_iter().collect(),
            super::updates::Mode::Selected,
            auto_share,
        );
        true
    }
    fn confirm(self: &App, pending: import::Pending) {
        let (w, body, foot, error) = window(
            &self.win,
            if pending.batch {
                "批量导入游戏"
            } else {
                "选择启动文件"
            },
            792,
        );
        let groups = Rc::new(pending.groups);
        let count = groups.len();
        let per_game = pending.batch && pending.stage.is_none();
        let has_inner = !pending.prepared.is_empty();
        let prepared = Rc::new(RefCell::new(pending.prepared));
        let on_close = prepared.clone();
        w.connect_close_request(move |_| {
            on_close.take();
            glib::Propagation::Proceed
        });
        let split_pack = groups.iter().any(|g| g.choices[0].package_member.is_some());
        if has_inner {
            body.append(&wrapped("内层包只解压选中的游戏，同一外层包共用存放位置。只选部分、跳过项目或外层另有文件时会保留原包。","status"));
        } else if split_pack {
            body.append(&wrapped(
                "同一合集包共用存放目录，只完整解压一次。仅导入部分游戏时会保留原包。",
                "status",
            ));
        }
        if has_inner && count == 1 {
            if let Some(src) = &groups[0].choices[0].incoming {
                let g = &groups[0];
                let partial = g.choices[0]
                    .package_member
                    .as_ref()
                    .is_some_and(|(_, count)| *count > 1)
                    || prepared.borrow().get(&g.source).is_some_and(|p| p.extras());
                let action = if partial {
                    "将保留外层原包。"
                } else {
                    "入库后删除外层原包。"
                };
                body.append(&wrapped(
                    &format!("存放到 {}。{action}", src.target().path.display()),
                    "status",
                ));
            } else {
                body.append(&wrapped("未指定存放目录时保留外层原包。", "small"));
            }
        } else if count == 1 {
            import_notice(&body, &groups[0].choices[..1]);
        } else if let Some(src) = &groups[0].choices[0].incoming {
            body.append(&wrapped(
                &format!(
                    "本批存放到 {}。入库后移动所选文件夹或删除完整导入的原包。",
                    src.target().path.display()
                ),
                "status",
            ));
        } else {
            body.append(&wrapped("本批默认保留来源。", "small"));
        }
        let multiple = groups.iter().filter(|g| g.multiple()).count();
        let packs = groups
            .iter()
            .filter(|g| g.packed())
            .map(|g| &g.source)
            .collect::<HashSet<_>>()
            .len();
        let folders = groups.iter().filter(|g| !g.packed()).count();
        let sharing = sharing_choice(&body, pending.auto_share);
        let stage = RefCell::new(pending.stage);
        let passwords = RefCell::new(pending.passwords);
        let line = h(10);
        line.append(&txt(&format!("{count} 款游戏"), "h2"));
        line.append(&txt(
            &format!(
                "{} 个目录   ·   {packs} 个压缩包   ·   跳过 {} 项",
                folders, pending.skipped
            ),
            "muted",
        ));
        body.append(&line);
        if !pending.errors.is_empty() {
            let fold = gtk::Expander::new(Some(&format!(
                "查看 {} 个无法读取的项目",
                pending.errors.len()
            )));
            fold.set_child(Some(&wrapped(&pending.errors.join("\n"), "error")));
            body.append(&fold);
        }
        let tools = h(8);
        let all = btn("", "全选", "", 0);
        let singles = btn("", "仅选单启动项", "", 0);
        let none = btn("", "清空选择", "", 0);
        let proton = btn("", "Windows 统一用 Proton", "", 0);
        let individual = gtk::CheckButton::with_label("逐款设置目录");
        let mut overrides = vec![];
        let mut shared_folders = std::collections::HashMap::new();
        if pending.batch {
            tools.append(&all);
            if multiple > 0 && multiple < count {
                tools.append(&singles)
            }
            tools.append(&none);
            if per_game {
                tools.append(&individual);
            }
            tools.append(&space());
            tools.append(&proton);
            body.append(&tools);
            let note = wrapped(
                "留空跟随本批设置。指定位置后，入库成功将移动所选游戏文件夹或删除完整导入的原包。",
                "status",
            );
            individual
                .bind_property("active", &note, "visible")
                .sync_create()
                .build();
            body.append(&note);
        }
        let status = txt("", "muted");
        foot.append(&status);
        let save = buttons(&foot, "导入所选");
        let force_proton = Rc::new(Cell::new(false));
        let mut rows = vec![];
        for (index, group) in groups.iter().enumerate() {
            if index == 0 && multiple > 0 {
                body.append(&txt(
                    &format!("请选择启动文件   ·   {multiple} 款"),
                    "status",
                ))
            } else if index == multiple && pending.batch {
                body.append(&txt(
                    &format!("已识别单个启动文件   ·   {} 款", count - multiple),
                    "muted",
                ))
            }
            let panel = area(H, 12, "panelrow");
            let check = gtk::CheckButton::new();
            check.set_active(true);
            if pending.batch {
                panel.append(&check)
            }
            let col = v(7);
            col.set_hexpand(true);
            let name_row = h(9);
            let title = gtk::Entry::new();
            title.set_text(group.title());
            title.set_hexpand(true);
            title.set_tooltip_text(Some(&group.source.to_string_lossy()));
            name_row.append(&title);
            let game_version = txt("", "release-number");
            game_version.set_valign(Align::Center);
            game_version.set_max_width_chars(16);
            game_version.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name_row.append(&game_version);
            let set_version = move |g: Option<&Game>| {
                if let Some(g) = g {
                    if let Some(ref release) = g.game_version {
                        let (_, mark) = crate::game_version::title_parts(&g.title);
                        if mark.as_deref() == Some(&release.value) {
                            game_version.set_visible(false);
                            return;
                        }
                        let prefix = if mark.is_some() { "文件 V" } else { "V" };
                        game_version.set_text(&format!("{prefix}{}", release.value));
                        game_version.set_tooltip_text(Some(&g.version_note()));
                        game_version.set_visible(true);
                        return;
                    }
                }
                game_version.set_visible(false)
            };
            let inner_path = prepared
                .borrow()
                .get(&group.source)
                .and_then(|b| b.member(&group.choices[0]))
                .map(Path::to_path_buf);
            let kind = txt(
                if inner_path.is_some() {
                    "内层包"
                } else if group.packed() {
                    "压缩包"
                } else {
                    "目录"
                },
                "tag",
            );
            kind.set_valign(Align::Center);
            name_row.append(&kind);
            col.append(&name_row);
            if let Some(path) = inner_path {
                let chain = format!(
                    "{}  ›  {}",
                    group
                        .source
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    path.display()
                );
                let item = one(&chain, "small");
                item.set_tooltip_text(Some(&chain));
                col.append(&item);
            }
            let runner = gtk::DropDown::from_strings(&["Linux 原生", "Wine", "Proton"]);
            runner.set_valign(Align::Center);
            let engine = txt("", "small");
            engine.set_valign(Align::Center);
            engine.set_width_chars(13);
            let multi = group.multiple();
            let default = &group.choices[0];
            let mut selector = None;
            if multi {
                let mut names = vec![format!("请选择启动文件（{} 个）", group.choices.len())];
                names.extend(group.choices.iter().map(|g| group.label(g)));
                let choice = gtk::DropDown::from_strings(
                    &names.iter().map(String::as_str).collect::<Vec<_>>(),
                );
                let factory = gtk::SignalListItemFactory::new();
                factory.connect_setup(|_, item| {
                    let label = one("", "");
                    label.set_max_width_chars(38);
                    label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                    item.downcast_ref::<gtk::ListItem>()
                        .unwrap()
                        .set_child(Some(&label));
                });
                factory.connect_bind(|_, item| {
                    let row = item.downcast_ref::<gtk::ListItem>().unwrap();
                    let value = row.item().and_downcast::<gtk::StringObject>().unwrap();
                    let label = row.child().and_downcast::<Label>().unwrap();
                    label.set_text(&value.string());
                    label.set_tooltip_text(Some(&value.string()));
                });
                choice.set_factory(Some(&factory));
                choice.set_list_factory(Some(&factory));
                choice.set_hexpand(true);
                choice.set_selected(0);
                let rs = runner.clone();
                let hint = engine.clone();
                let groups = groups.clone();
                let force = force_proton.clone();
                let sync = move |dd: &gtk::DropDown| {
                    let preferred = |r| {
                        if force.get() && r != Runner::Native {
                            Runner::Proton
                        } else {
                            r
                        }
                    };
                    if let Some(g) = dd
                        .selected()
                        .checked_sub(1)
                        .and_then(|i| groups[index].choices.get(i as usize))
                    {
                        set_version(Some(g));
                        hint.set_text(&g.engine);
                        hint.remove_css_class("status");
                        rs.set_selected(preferred(g.runner) as u32);
                        rs.set_opacity(1.0);
                        rs.set_sensitive(true);
                        dd.set_tooltip_text(Some(&groups[index].label(g)));
                    } else {
                        set_version(None);
                        hint.set_text("待选择");
                        hint.add_css_class("status");
                        let first = groups[index].choices[0].runner;
                        let same = groups[index].choices.iter().all(|g| g.runner == first);
                        rs.set_selected(preferred(first) as u32);
                        rs.set_opacity(if same { 1.0 } else { 0.0 });
                        rs.set_sensitive(false);
                        dd.set_tooltip_text(None)
                    }
                };
                sync(&choice);
                choice.connect_selected_notify(sync);
                col.append(&choice);
                selector = Some(choice);
            } else {
                set_version(Some(default));
                let filename = group.label(default);
                let path = one(&filename, "small");
                path.set_tooltip_text(Some(&default.exe.to_string_lossy()));
                col.append(&path);
                engine.set_text(&default.engine);
                runner.set_selected(default.runner as u32);
            }
            if per_game {
                let shared = default.package_member.is_some();
                let (row, folder) = input(
                    if shared {
                        "本包存放目录（同步到同包游戏）"
                    } else {
                        "本款存放目录"
                    },
                    "",
                    "留空跟随本批设置",
                    Some(true),
                );
                if shared {
                    let buffer = shared_folders
                        .entry(group.source.clone())
                        .or_insert_with(|| folder.buffer());
                    folder.set_buffer(buffer);
                }
                individual
                    .bind_property("active", &row, "visible")
                    .sync_create()
                    .build();
                col.append(&row);
                overrides.push(folder);
            }
            panel.append(&col);
            panel.append(&engine);
            panel.append(&runner);
            body.append(&panel);
            rows.push((check, title, selector, runner));
        }
        let rows = Rc::new(rows);
        let refresh = {
            let rows = Rc::downgrade(&rows);
            let save = save.downgrade();
            let status = status.clone();
            Rc::new(move || {
                let (Some(rows), Some(save)) = (rows.upgrade(), save.upgrade()) else {
                    return;
                };
                let mut n = 0;
                let mut missing = 0;
                for (c, _, dropdown, _) in rows.iter() {
                    if c.is_active() {
                        n += 1;
                        if dropdown.as_ref().is_some_and(|dd| dd.selected() == 0) {
                            missing += 1
                        }
                    }
                }
                if missing == 0 {
                    status.set_text(&format!("已选 {n} 款"))
                } else {
                    status.set_text(&format!("已选 {n} 款   ·   还需选择 {missing} 个启动文件"))
                }
                save.set_sensitive(n > 0 && missing == 0);
            })
        };
        refresh();
        let changing = Rc::new(Cell::new(false));
        for (c, _, dropdown, _) in rows.iter() {
            let f = refresh.clone();
            let flag = changing.clone();
            c.connect_toggled(move |_| {
                if !flag.get() {
                    f()
                }
            });
            if let Some(dd) = dropdown {
                let f = refresh.clone();
                dd.connect_selected_notify(move |_| f());
            }
        }
        for (button, which) in [(all, 0), (none, 1), (singles, 2)] {
            let rows = rows.clone();
            let refresh = refresh.clone();
            let changing = changing.clone();
            button.connect_clicked(move |_| {
                changing.set(true);
                for (c, _, dd, _) in rows.iter() {
                    c.set_active(which == 0 || which == 2 && dd.is_none())
                }
                changing.set(false);
                refresh()
            });
        }
        {
            let groups = groups.clone();
            let rows = rows.clone();
            proton.connect_clicked(move |_| {
                force_proton.set(true);
                for (group, (_, _, dd, runner)) in groups.iter().zip(rows.iter()) {
                    let idx = dd
                        .as_ref()
                        .and_then(|d| d.selected().checked_sub(1))
                        .map(|i| i as usize);
                    if group.choices.iter().all(|g| g.runner != Runner::Native)
                        || group.choose(idx).is_ok_and(|g| g.runner != Runner::Native)
                    {
                        runner.set_selected(2)
                    }
                }
            });
        }
        let ui = self.clone();
        save.connect_clicked(move |b| {
            let mut chosen = vec![];
            for (index, (group, (c, title, dd, runner))) in
                groups.iter().zip(rows.iter()).enumerate()
            {
                if !c.is_active() {
                    continue;
                }
                let idx = dd
                    .as_ref()
                    .and_then(|d| d.selected().checked_sub(1))
                    .map(|i| i as usize);
                let mut game = match group.choose(idx) {
                    Ok(g) => g,
                    Err(e) => {
                        complain(&error, &e);
                        return;
                    }
                };
                game.title = val(title);
                if game.title.is_empty() {
                    complain(&error, "请填写所选游戏的名称。");
                    return;
                }
                let Some(r) = [Runner::Native, Runner::Wine, Runner::Proton]
                    .get(runner.selected() as usize)
                    .copied()
                else {
                    complain(&error, "请选择启动方式。");
                    return;
                };
                game.runner = r;
                if per_game && individual.is_active() {
                    let path = val(&overrides[index]);
                    if !path.is_empty() {
                        let result = managed::select(Path::new(&path), &ui.root, &ui.lib.borrow())
                            .and_then(|r| r.ok_or_else(|| "请选择存放目录。".into()))
                            .and_then(|target| group.set_destination(&mut game, &target));
                        if let Err(e) = result {
                            complain(&error, &format!("{} · {e}", game.title));
                            return;
                        }
                    }
                }
                chosen.push(game)
            }
            if chosen.is_empty() {
                complain(&error, "请至少选择一款游戏。");
                return;
            }
            if per_game && chosen.iter().any(|g| g.origin.is_some()) {
                if ui.busy.get() {
                    complain(&error, "已有导入正在进行。");
                    return;
                }
                let ready = prepared.take();
                parent(b).close();
                ui.import_selected(chosen, passwords.take(), ready, sharing.is_active());
                return;
            }
            if ui.finish_import(chosen, &stage, sharing.is_active()) {
                parent(b).close()
            } else {
                complain(&error, "无法保存游戏库。")
            }
        });
        w.present();
    }
    fn import_selected(
        self: &App,
        chosen: Vec<Game>,
        mut passwords: archive::Passwords,
        prepared: import::inner::Ready,
        auto_share: bool,
    ) {
        self.busy.set(true);
        let (w, body, foot, _) = window(&self.win, "正在批量导入", 480);
        foot.set_visible(false);
        let spinner = gtk::Spinner::new();
        spinner.start();
        body.append(&spinner);
        body.append(&wrapped(
            "正在解压所选压缩包。关闭窗口会放弃本次导入，后台任务结束后会清理临时文件。",
            "muted",
        ));
        w.present();
        let ui = self.clone();
        let base = self.lib.borrow().config.archives(&self.root);
        let hold = self.win.application().unwrap().hold();
        password::attach(&mut passwords, &w, true);
        glib::spawn_future_local(async move {
            let _hold = hold;
            let res = gio::spawn_blocking(move || {
                import::expand_ready(chosen, &base, passwords, prepared)
            })
            .await;
            ui.busy.set(false);
            if !w.is_visible() {
                return;
            }
            w.close();
            let Ok(out) = res else {
                ui.problem("批量导入失败", "解压任务中止。");
                return;
            };
            let added = out.games.len();
            if added > 0 {
                ui.route(
                    out.games,
                    out.stages,
                    super::updates::Mode::Selected,
                    auto_share,
                )
            }
            if !out.errors.is_empty() {
                ui.problem(
                    &format!("已读取 {added} 款游戏，部分项目未导入"),
                    &out.errors.join("\n"),
                )
            }
        });
    }
    pub(super) fn settings(self: &App) {
        let (w, body, foot, error) = window(&self.win, "启动器设置", 580);
        let cfg = self.lib.borrow().config.clone();
        let current = cfg
            .game_dir
            .as_ref()
            .and_then(|r| r.path.to_str())
            .unwrap_or_default();
        let (row, games) = input(
            "默认游戏存放目录",
            current,
            "留空时保留原位置和压缩包",
            Some(true),
        );
        body.append(&row);
        let note=wrapped(
            "导入时可临时换目录。指定位置后，入库成功会移动整个游戏文件夹或删除原包。已有游戏可在「硬盘与空间」一键迁移。",
            "muted",
        );
        body.append(&note);
        body.append(&sep());
        let (tray, hide, automatic) = self.desktop_settings(&body, &cfg);
        body.append(&sep());
        body.append(&wrapped("这里设置默认值。单款游戏的设置优先。", "muted"));
        let default_runner = gtk::DropDown::from_strings(&["Proton", "Wine"]);
        default_runner.set_selected(cfg.prefer_wine as u32);
        body.append(&txt("新导入 Windows 游戏的默认启动方式", "h3"));
        body.append(&default_runner);
        let (row, wine) = input("Wine 程序", &cfg.wine, "自动查找 wine", Some(false));
        body.append(&row);
        let local = inventory::discover(&self.root, &self.lib.borrow());
        version_picker(&body, &wine, &local, Family::Wine, true);
        body.append(&status(&wine, "wine"));
        let (row, umu) = input("Proton 启动工具", &cfg.umu, "自动查找 umu-run", Some(false));
        body.append(&row);
        version_picker(&body, &umu, &local, Family::Umu, true);
        body.append(&status(&umu, "umu-run"));
        let (row, proton) = input(
            "Proton 版本或目录",
            &cfg.proton,
            "自动选择本机版本，找不到时由 UMU 管理",
            Some(true),
        );
        body.append(&row);
        version_picker(&body, &proton, &local, Family::Proton, true);
        body.append(&sep());
        let (row, archives) = input(
            "压缩包解压位置",
            &cfg.archive_dir.to_string_lossy(),
            &self.root.join("imports").to_string_lossy(),
            Some(true),
        );
        body.append(&row);
        let refresh = move |e: &gtk::Entry| {
            let enabled = !val(e).is_empty();
            row.set_sensitive(!enabled);
            if enabled {
                e.set_icon_from_icon_name(
                    gtk::EntryIconPosition::Secondary,
                    Some("edit-clear-symbolic"),
                );
                e.set_secondary_icon_tooltip_text(Some("清空并恢复原位导入"));
                note.add_css_class("status");
            } else {
                e.set_icon_from_icon_name(gtk::EntryIconPosition::Secondary, None);
                note.remove_css_class("status");
            }
        };
        refresh(&games);
        games.connect_changed(refresh);
        games.connect_icon_release(|e, _| e.set_text(""));
        let path = wrapped(
            &format!("游戏库与日志保存在 {}", self.root.display()),
            "small",
        );
        path.set_selectable(true);
        body.append(&path);
        let save = buttons(&foot, "保存设置");
        let ui = self.clone();
        save.connect_clicked(move |b| {
            let archive_dir = PathBuf::from(val(&archives));
            if !archive_dir.as_os_str().is_empty()
                && (!archive_dir.is_absolute() || archive_dir.is_file())
            {
                complain(&error, "请选择有效的绝对目录。");
                return;
            }
            let game_dir = match crate::storage::managed::select(
                Path::new(&val(&games)),
                &ui.root,
                &ui.lib.borrow(),
            ) {
                Ok(dir) => dir,
                Err(e) => {
                    complain(&error, &e);
                    return;
                }
            };
            let cfg = Config {
                game_dir,
                disable_tray: !tray.is_active(),
                exit_on_close: !hide.is_active(),
                check_launcher_updates: automatic.is_active(),
                prefer_wine: default_runner.selected() == 1,
                wine: val(&wine),
                umu: val(&umu),
                proton: val(&proton),
                archive_dir,
                ..ui.lib.borrow().config.clone()
            };
            if ui.update(|db| db.config = cfg) {
                parent(b).close();
                ui.configure_tray();
                ui.schedule_update_check();
                if matches!(ui.tab.get(), super::runtime_ui::PAGE | super::updater::PAGE) {
                    ui.render()
                }
                ui.notify("启动器设置已保存")
            }
        });
        w.present();
    }
    pub(super) fn edit(self: &App, game: Game, new: bool, stage: Packed) {
        self.edit_at(game, new, stage, "general")
    }
    pub(super) fn edit_import(self: &App, game: Game, stage: Packed, auto_share: bool) {
        self.edit_form(game, true, stage, "general", auto_share)
    }
    pub(super) fn edit_at(self: &App, game: Game, new: bool, stage: Packed, tab: &str) {
        self.edit_form(game, new, stage, tab, false)
    }
    fn edit_form(self: &App, game: Game, new: bool, stage: Packed, tab: &str, auto_share: bool) {
        if self.storing.get() {
            self.notify("正在处理文件，请完成后再修改游戏设置。");
            return;
        }
        let (w, body, foot, error) =
            window(&self.win, if new { "添加游戏" } else { "游戏设置" }, 610);
        let tabs = gtk::Stack::new();
        tabs.set_vhomogeneous(false);
        let base = v(10);
        let launch_tab = v(12);
        let screen = v(12);
        let packs = v(12);
        for (pane, key, heading) in [
            (&base, "general", "基本信息"),
            (&launch_tab, "runner", "运行参数"),
            (&screen, "screen", "显示设置"),
            (&packs, "components", "组件"),
        ] {
            pane.set_margin_top(6);
            let pane_scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(pane)
                .build();
            pane.set_margin_end(8);
            tabs.add_titled(&pane_scroll, Some(key), heading);
        }
        if !new {
            let activity = v(12);
            activity.set_margin_top(6);
            activity.set_margin_end(8);
            self.activity(&game, &activity);
            let scroll = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&activity)
                .build();
            tabs.add_titled(&scroll, Some("activity"), "记录与版本");
        }
        tabs.set_height_request(364);
        tabs.set_visible_child_name(tab);
        let switch = gtk::StackSwitcher::new();
        switch.set_stack(Some(&tabs));
        switch.set_hexpand(true);
        body.append(&switch);
        body.append(&tabs);
        let (mode, preset, width, height) = display_controls(&game, &screen);
        let shared = crate::sharing::managed(&self.root, &game);
        let archived_shared = game
            .previous
            .iter()
            .any(|p| crate::sharing::managed(&self.root, p));
        if shared {
            packs.append(&wrapped(
                "这款游戏正在共享文件。可从独立目录导入新版。原地更新、移动或移出前请先恢复原件。",
                "status",
            ))
        }
        let component_choices = super::center::component_controls(&self.root, &game, &packs);
        let body = base.clone();
        let archive = Rc::new(RefCell::new(stage));
        let (row, title) = input("游戏名称", &game.title, "输入游戏名称", None);
        let sharing = if new {
            sharing_choice(&body, auto_share)
        } else {
            gtk::CheckButton::new()
        };
        if new && !self.lib.borrow().games.is_empty() {
            let manual = btn("history", "指定旧版…", "", 1);
            let target = game.clone();
            let chosen_title = title.clone();
            let app = self.clone();
            let packed = archive.clone();
            let sharing = sharing.clone();
            manual.connect_clicked(move |b| {
                let mut target = target.clone();
                let custom = val(&chosen_title);
                if !custom.is_empty() {
                    target.title = custom;
                }
                parent(b).close();
                app.route(
                    vec![target],
                    packed.take().into_iter().collect(),
                    super::updates::Mode::Manual,
                    sharing.is_active(),
                );
            });
            foot.append(&manual);
        }
        let cfg = self.lib.borrow().config.clone();
        if new {
            import_notice(&body, std::slice::from_ref(&game));
        }
        body.append(&row);
        let note = wrapped(
            &format!("游戏版本    {}", game.version_note()),
            if game.game_version.is_some() {
                "status"
            } else {
                "muted"
            },
        );
        note.set_selectable(true);
        body.append(&note);
        let (r, tags) = input(
            "分类标签",
            &game.tags.join("，"),
            "例如 角色扮演，中文，待通关",
            None,
        );
        body.append(&r);
        let (r, collections) = input(
            "游戏合集",
            &game.collections.join("，"),
            "可加入多个合集，用逗号分隔",
            None,
        );
        body.append(&r);
        let (row, exe) = input(
            "启动文件",
            &game.exe.to_string_lossy(),
            "主程序的绝对路径",
            Some(false),
        );
        row.set_sensitive(!(shared || new && game.incoming.is_some() && game.origin.is_some()));
        body.append(&row);
        if !game.engine.is_empty() {
            body.append(&txt(&format!("识别到 {}", game.engine), "status"))
        }
        let picker = gtk::DropDown::from_strings(&["Linux 原生", "Wine", "Proton"]);
        picker.set_selected(game.runner as u32);
        let pick_row = h(14);
        pick_row.append(&txt("启动方式", "h3"));
        picker.set_hexpand(true);
        pick_row.append(&picker);
        body.append(&pick_row);
        let body = launch_tab.clone();
        let pick = Rc::new(Cell::new(game.runner));
        let desc = wrapped("", "muted");
        body.append(&desc);
        let winebox = v(10);
        let probox = v(10);
        let (row, wine) = input(
            "Wine 程序",
            &game.wine,
            if cfg.wine.is_empty() {
                "使用默认 wine"
            } else {
                &cfg.wine
            },
            Some(false),
        );
        winebox.append(&row);
        let local = inventory::discover(&self.root, &self.lib.borrow());
        version_picker(&winebox, &wine, &local, Family::Wine, false);
        body.append(&winebox);
        let (row, umu) = input(
            "UMU 程序",
            &game.umu,
            if cfg.umu.is_empty() {
                "使用默认 umu-run"
            } else {
                &cfg.umu
            },
            Some(false),
        );
        probox.append(&row);
        version_picker(&probox, &umu, &local, Family::Umu, false);
        let (row, proton) = input(
            "Proton 版本或目录",
            &game.proton,
            if cfg.proton.is_empty() {
                "优先使用本机已安装版本"
            } else {
                &cfg.proton
            },
            Some(true),
        );
        probox.append(&row);
        version_picker(&probox, &proton, &local, Family::Proton, false);
        body.append(&probox);
        let (prefixbox, prefix) = input(
            "Wine 前缀目录",
            &game.prefix.to_string_lossy(),
            "留空时由启动器为本游戏单独创建",
            Some(true),
        );
        body.append(&prefixbox);
        let refresh = Rc::new(move |r: Runner| {
            desc.set_text(match r {
                Runner::Native => "直接运行 Linux 程序或启动脚本。",
                Runner::Wine => "通过 Wine 运行 Windows 游戏，默认使用独立前缀。",
                Runner::Proton => {
                    "通过 umu-run 启动。首次运行时 UMU 可能会下载 Proton 和运行环境。"
                }
            });
            winebox.set_visible(r == Runner::Wine);
            probox.set_visible(r == Runner::Proton);
            prefixbox.set_visible(r != Runner::Native)
        });
        refresh(game.runner);
        let selected = pick.clone();
        let label = txt(game.runner.name(), "h2");
        launch_tab.prepend(&label);
        picker.connect_selected_notify(move |p| {
            let r = [Runner::Native, Runner::Wine, Runner::Proton][p.selected() as usize];
            selected.set(r);
            label.set_text(r.name());
            refresh(r);
        });
        if let Some(last) = game.last_good.clone() {
            let restore = btn("history", "恢复上次成功的运行环境", "", 1);
            let path = if last.runner == Runner::Wine {
                &last.wine
            } else {
                &last.proton
            };
            let valid = last.available();
            restore.set_sensitive(valid);
            let note = if valid {
                format!("{} · {}，保存后生效", last.runner.name(), path)
            } else {
                "上次使用的程序已不可用，请先安装相应版本。".into()
            };
            restore.set_tooltip_text(Some(&note));
            let choice = picker.clone();
            let px = proton.clone();
            let w = wine.clone();
            let um = umu.clone();
            restore.connect_clicked(move |b| {
                choice.set_selected(last.runner as u32);
                match last.runner {
                    Runner::Wine => w.set_text(&last.wine),
                    Runner::Proton => {
                        px.set_text(&last.proton);
                        um.set_text(&last.umu)
                    }
                    _ => {}
                }
                b.set_label("已填入上次成功的版本，保存后生效")
            });
            launch_tab.insert_child_after(&restore, launch_tab.first_child().as_ref());
        }
        let (row, args) = input(
            "启动参数",
            &game.args,
            "可选，含空格的参数可用引号包裹",
            None,
        );
        body.append(&row);
        let (row, cwd) = input(
            "工作目录",
            &game.workdir.to_string_lossy(),
            "默认为启动文件所在目录",
            Some(true),
        );
        body.append(&row);
        let body = base.clone();
        let (row, cover) = input(
            "游戏封面",
            &game.cover.to_string_lossy(),
            "留空自动使用启动程序图标",
            Some(false),
        );
        body.append(&row);
        let clear = btn("", "恢复自动封面", "", 0);
        let target = cover.clone();
        clear.connect_clicked(move |_| target.set_text(""));
        clear.set_halign(Align::Start);
        let tools = h(10);
        tools.append(&clear);
        body.append(&tools);
        if !new {
            for (title, p) in [
                (
                    "打开游戏目录",
                    game.exe.parent().unwrap_or(Path::new("/")).to_path_buf(),
                ),
                ("查看启动日志", launch::log_path(&self.root, &game)),
            ] {
                let b = btn("", title, "", 0);
                b.set_sensitive(p.exists());
                let warning = error.clone();
                b.connect_clicked(move |_| {
                    if let Err(e) = reveal(&p) {
                        complain(&warning, &e)
                    }
                });
                tools.append(&b)
            }
            let rm = btn("", "移出游戏库", "danger", 0);
            rm.set_sensitive(
                !shared
                    && !archived_shared
                    && !self.running.borrow().contains(&game.id)
                    && !self.saves.locked(&game.id),
            );
            if shared || archived_shared {
                rm.set_tooltip_text(Some(
                    "当前或历史版本正在共享文件，请切换到相应版本并先恢复原件",
                ))
            }
            let g = game.clone();
            let ui = self.clone();
            rm.connect_clicked(move |b| ui.remove(&parent(b), g.clone()));
            foot.append(&rm);
        }
        let b = buttons(
            &foot,
            if new {
                if game.incoming.is_some() && game.origin.is_some() {
                    "导入并删除原包"
                } else if game.incoming.as_ref().is_some_and(|s| !s.in_place()) {
                    "移动并添加"
                } else {
                    "添加到游戏库"
                }
            } else {
                "保存更改"
            },
        );
        let ui = self.clone();
        b.connect_clicked(move |b| {
            if ui.storing.get() {
                complain(&error, "请等待文件任务完成。");
                return;
            }
            if !new && ui.saves.locked(&game.id) {
                complain(&error, "请等待此游戏的存档任务完成。");
                return;
            }
            let mut g = game.clone();
            g.title = val(&title);
            g.tags = super::insights::labels(&val(&tags));
            g.collections = super::insights::labels(&val(&collections));
            g.exe = PathBuf::from(val(&exe));
            g.runner = pick.get();
            use crate::display::Mode;
            g.display.mode = [
                Mode::Default,
                Mode::Windowed,
                Mode::Fullscreen,
                Mode::Borderless,
            ][mode.selected() as usize];
            width.update();
            height.update();
            g.display.resolution = match preset.selected() {
                0 => None,
                10 => Some([width.value_as_int() as u32, height.value_as_int() as u32]),
                n => Some(SIZES[n as usize - 1]),
            };
            g.integration.components = component_choices
                .iter()
                .filter_map(|c| c.selected())
                .collect();
            g.args = val(&args);
            g.cover = PathBuf::from(val(&cover));
            g.workdir = PathBuf::from(val(&cwd));
            g.prefix = PathBuf::from(val(&prefix));
            g.wine = val(&wine);
            g.umu = val(&umu);
            g.proton = val(&proton);
            if g.title.is_empty() {
                complain(&error, "请输入游戏名称。");
                return;
            }
            if !g.exe.is_absolute() || ((new || g.exe != game.exe) && !g.exe.is_file()) {
                complain(&error, "请选择存在的启动文件。");
                return;
            }
            if new && game.incoming.is_some() && g.exe.parent() != game.exe.parent() {
                complain(
                    &error,
                    "自动移动时只能切换同目录的启动文件。要更换目录，请重新导入。",
                );
                return;
            }
            if g.exe != game.exe && shared {
                complain(&error, "请先恢复共享的文件。");
                return;
            }
            if g.exe != game.exe {
                if let Some(other) = import::candidate(&g.exe, true) {
                    g.game_version = other.game_version;
                    g.engine = other.engine
                }
                if g.exe.parent() != game.exe.parent() {
                    g.save_dir = None;
                    g.install_dir = None;
                }
                g.last_good = None;
                g.origin = None;
                g.package_member = None;
                g.integration = Default::default();
            }
            if ui
                .lib
                .borrow()
                .games
                .iter()
                .flat_map(|x| std::iter::once(x).chain(&x.previous))
                .any(|x| x.id != g.id && (x.exe.parent() == g.exe.parent() || (new && g.same(x))))
            {
                complain(
                    &error,
                    "该游戏目录或压缩包已入库，请在原游戏的设置里切换启动文件。",
                );
                return;
            }
            if shlex::split(&g.args).is_none() {
                complain(&error, "启动参数的引号不匹配。");
                return;
            }
            for p in [&g.workdir, &g.prefix, &g.cover] {
                if !p.as_os_str().is_empty() && !p.is_absolute() {
                    complain(&error, "目录和封面需要填写绝对路径。");
                    return;
                }
            }
            if !g.cover.as_os_str().is_empty()
                && g.cover != game.cover
                && Pixbuf::from_file_at_scale(&g.cover, 64, 64, true).is_err()
            {
                complain(&error, "无法读取这张封面，请更换图片。");
                return;
            }
            let ok = if new {
                ui.finish_import(vec![g], &archive, sharing.is_active())
            } else {
                let success = ui.update(|db| {
                    if let Some(old) = db.games.iter_mut().find(|x| x.id == g.id) {
                        g.seconds = old.seconds;
                        g.last_play = old.last_play;
                        g.sessions = old.sessions;
                        g.previous = std::mem::take(&mut old.previous);
                        if old.exe == g.exe {
                            g.last_good = old.last_good.clone();
                            g.game_version = old.game_version.clone();
                            g.integration.detected = old.integration.detected.clone();
                            g.integration.scanned = old.integration.scanned;
                        }
                        *old = g;
                    }
                });
                if success {
                    ui.render();
                    ui.extract_games(false);
                    ui.notify("游戏设置已保存")
                }
                success
            };
            if ok {
                parent(b).close()
            } else {
                complain(&error, "保存失败，请检查数据目录。")
            }
        });
        w.present();
    }
    fn remove(self: &App, dialog: &gtk::Window, game: Game) {
        let (w, body, foot, _) = window(dialog, "移出游戏库", 454);
        body.append(&wrapped(
            &format!(
                "要将「{}」从游戏库移出吗？游戏文件、存档和前缀目录都会保留。",
                game.title
            ),
            "sub",
        ));
        let ok = buttons(&foot, "确认移出");
        ok.remove_css_class("primary");
        ok.add_css_class("danger");
        let ui = self.clone();
        let dialog = dialog.downgrade();
        ok.connect_clicked(move |b| {
            if ui.update(|lib| lib.games.retain(|g| g.id != game.id)) {
                parent(b).close();
                if let Some(d) = dialog.upgrade() {
                    d.close()
                }
                ui.render();
                ui.notify("已从游戏库移出")
            }
        });
        w.present();
    }
}

fn display_controls(
    g: &Game,
    body: &Row,
) -> (
    gtk::DropDown,
    gtk::DropDown,
    gtk::SpinButton,
    gtk::SpinButton,
) {
    let mode = gtk::DropDown::from_strings(&["跟随游戏", "窗口化", "全屏", "无边框全屏"]);
    mode.set_selected(g.display.mode as u32);
    body.append(&txt("显示模式", "h3"));
    body.append(&mode);
    let preset = gtk::DropDown::from_strings(&[
        "跟随游戏",
        "1280 × 720",
        "1280 × 800",
        "1366 × 768",
        "1600 × 900",
        "1920 × 1080",
        "1920 × 1200",
        "2560 × 1440",
        "3440 × 1440",
        "3840 × 2160",
        "自定义",
    ]);
    let dims = h(10);
    let width = gtk::SpinButton::with_range(320., 16384., 1.);
    let height = gtk::SpinButton::with_range(200., 16384., 1.);
    for ctl in [&width, &height] {
        ctl.set_hexpand(true);
        ctl.set_numeric(true);
    }
    dims.append(&txt("宽度", "muted"));
    dims.append(&width);
    dims.append(&txt("×", "small"));
    dims.append(&txt("高度", "muted"));
    dims.append(&height);
    let [w, h] = g.display.resolution.unwrap_or([1920, 1080]);
    width.set_value(w.into());
    height.set_value(h.into());
    let index = match g.display.resolution {
        None => 0,
        Some(d) => SIZES
            .iter()
            .position(|i| *i == d)
            .map(|i| 1 + i as u32)
            .unwrap_or(10),
    };
    preset.set_selected(index);
    body.append(&txt("分辨率", "h3"));
    body.append(&preset);
    body.append(&dims);
    dims.set_visible(index == 10);
    let x = width.clone();
    let y = height.clone();
    preset.connect_selected_notify(move |p| {
        dims.set_visible(p.selected() == 10);
        if (1..=9).contains(&p.selected()) {
            let [w, h] = SIZES[p.selected() as usize - 1];
            x.set_value(w.into());
            y.set_value(h.into());
        }
    });
    let info=match g.engine.as_str(){
        "Unity"=>"使用 Unity 启动参数。部分游戏会自行覆盖窗口模式，独占全屏取决于运行环境。",
        "RPG Maker MV"|"RPG Maker MZ"=>"通过临时 NW.js 配置更改窗口，不修改游戏原文件。自定义全屏分辨率需要 gamescope。游戏内部画面比例可能保持不变。",
        _=>"自定义显示设置通过 gamescope 生效。游戏内部渲染分辨率由游戏决定。"
    };
    body.append(&wrapped(info, "muted"));
    (mode, preset, width, height)
}
const SIZES: [[u32; 2]; 9] = [
    [1280, 720],
    [1280, 800],
    [1366, 768],
    [1600, 900],
    [1920, 1080],
    [1920, 1200],
    [2560, 1440],
    [3440, 1440],
    [3840, 2160],
];
