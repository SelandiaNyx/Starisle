use crate::{icons, import, launch, model::*, services};
use gtk::{
    gdk,
    gdk_pixbuf::Pixbuf,
    gio, glib,
    prelude::*,
    Align, Box as Row, Button, Label, Orientation,
    Orientation::{Horizontal as H, Vertical as V},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant},
};
mod activity;
mod center;
mod dialogs;
mod disks;
mod insights;
mod runtime_ui;
mod save_ui;
mod space;
mod stop;
mod tray;
mod uninstall;
mod updater;
mod updates;
pub use updater::restart_path;
const TABS: [(&str, &str); 6] = [
    ("all", "全部游戏"),
    ("heart", "我的收藏"),
    ("history", "最近玩过"),
    ("linux", "Linux 原生"),
    ("wine", "Wine"),
    ("proton", "Proton"),
];
type App = Rc<Ui>;
pub struct Ui {
    win: gtk::ApplicationWindow,
    body: Row,
    side: Row,
    search: gtk::SearchEntry,
    sc: gtk::ScrolledWindow,
    toast: Label,
    msg: Rc<Cell<u64>>,
    lib: RefCell<Library>,
    root: PathBuf,
    tab: Cell<usize>,
    active: RefCell<String>,
    running: RefCell<HashSet<String>>,
    starting: RefCell<HashSet<String>>,
    sessions: RefCell<std::collections::HashMap<String, Rc<stop::Active>>>,
    busy: Cell<bool>,
    storing: Cell<bool>,
    tray: tray::Hub,
    updater: updater::Hub,
    runtimes: runtime_ui::Hub,
    saves: save_ui::Hub,
    drives: disks::Hub,
    facet: RefCell<Option<(bool, String)>>,
    checking: Cell<bool>,
    reports: RefCell<Option<Vec<crate::sharing::Report>>>,
    component_space: Cell<crate::storage::ComponentSpace>,
    indexing: Cell<bool>,
    refreshing_versions: Cell<bool>,
    rescan: Cell<bool>,
}
fn area(o: Orientation, s: i32, css: &str) -> Row {
    let w = Row::new(o, s);
    if !css.is_empty() {
        w.add_css_class(css)
    }
    w
}
fn h(s: i32) -> Row {
    area(H, s, "")
}
fn v(s: i32) -> Row {
    area(V, s, "")
}
fn space() -> Row {
    let w = h(0);
    w.set_hexpand(true);
    w
}
fn margins(w: &impl IsA<gtk::Widget>, x: i32, y: i32) {
    w.set_margin_start(x);
    w.set_margin_end(x);
    w.set_margin_top(y);
    w.set_margin_bottom(y)
}
fn txt(t: &str, c: &str) -> Label {
    let l = Label::new(Some(t));
    l.set_xalign(0.0);
    if !c.is_empty() {
        l.add_css_class(c)
    }
    l
}
fn one(t: &str, c: &str) -> Label {
    let l = txt(t, c);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_max_width_chars(1);
    l.set_hexpand(true);
    l
}
fn game_heading(g: &Game, style: &str) -> Row {
    let large = style == "display";
    let line = h(if large { 12 } else { 6 });
    line.set_hexpand(true);
    let (base, version) = g.display_parts();
    let title = txt(&base, style);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_max_width_chars(if large { 42 } else { 36 });
    line.append(&title);
    if let Some(value) = version {
        let badge = txt(
            &value,
            if large {
                "release-large"
            } else {
                "release-number"
            },
        );
        badge.set_valign(Align::Center);
        badge.set_ellipsize(gtk::pango::EllipsizeMode::End);
        badge.set_max_width_chars(if large { 23 } else { 14 });
        line.append(&badge);
    }
    line.set_tooltip_text(Some(&format!(
        "{}\n{}",
        g.display_title(),
        g.version_note()
    )));
    line
}
fn wrapped(t: &str, c: &str) -> Label {
    let l = txt(t, c);
    l.set_wrap(true);
    l.set_max_width_chars(52);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l
}
fn sep() -> gtk::Separator {
    gtk::Separator::new(H)
}
fn texture(bytes: &'static [u8]) -> gdk::Texture {
    gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes)).expect("Invalid embedded artwork")
}
thread_local! {
static SPRITE:Pixbuf=Pixbuf::from_read(std::io::Cursor::new(include_bytes!("../assets/icons.png").as_slice())).unwrap();
static SCENES:[gdk::Texture;5]=[texture(include_bytes!("../assets/scene0.png")),texture(include_bytes!("../assets/scene1.png")),texture(include_bytes!("../assets/scene2.png")),texture(include_bytes!("../assets/scene3.png")),texture(include_bytes!("../assets/scene4.png"))];
static THUMBS:[gdk::Texture;5]=[texture(include_bytes!("../assets/thumb0.png")),texture(include_bytes!("../assets/thumb1.png")),texture(include_bytes!("../assets/thumb2.png")),texture(include_bytes!("../assets/thumb3.png")),texture(include_bytes!("../assets/thumb4.png"))];
}
fn icon(n: &str, size: i32, c: i32) -> gtk::Image {
    let pos = icons::NAMES.iter().position(|&v| v == n).unwrap();
    let img = SPRITE.with(|sheet| {
        gtk::Image::from_paintable(Some(&gdk::Texture::for_pixbuf(&sheet.new_subpixbuf(
            pos as i32 * 64,
            c * 64,
            64,
            64,
        ))))
    });
    img.set_pixel_size(size);
    img
}
fn btn(n: &str, title: &str, css: &str, col: i32) -> Button {
    let b = Button::new();
    let row = h(8);
    row.set_halign(Align::Center);
    row.set_valign(Align::Center);
    if !n.is_empty() {
        row.append(&icon(n, 18, col))
    }
    if !title.is_empty() {
        row.append(&txt(title, ""))
    }
    b.set_child(Some(&row));
    if !css.is_empty() {
        b.add_css_class(css)
    }
    b
}
fn tool(n: &str, tip: &str, col: i32) -> Button {
    let b = btn(n, "", "flat", col);
    b.set_tooltip_text(Some(tip));
    b.update_property(&[gtk::accessible::Property::Label(tip)]);
    b
}
fn clear(w: &Row) {
    while let Some(item) = w.first_child() {
        w.remove(&item)
    }
}
fn meets(g: &Game, idx: usize) -> bool {
    match idx {
        1 => g.favorite,
        2 => g.last_play > 0,
        3 => g.runner == Runner::Native,
        4 => g.runner == Runner::Wine,
        5 => g.runner == Runner::Proton,
        _ => true,
    }
}
fn art(g: Option<&Game>, height: i32, hero: bool) -> gtk::Overlay {
    let ov = gtk::Overlay::new();
    ov.set_overflow(gtk::Overflow::Hidden);
    let base = v(0);
    base.set_size_request(1, height);
    ov.set_child(Some(&base));
    // Keep the full library affordable: decode thumbnails at card or row size.
    let thumb_size = if height > 60 { 560 } else { 208 };
    let mut cover = None;
    if let Some(game) = g {
        if !game.cover.as_os_str().is_empty() {
            let sz = if hero { 1440 } else { thumb_size };
            cover = Pixbuf::from_file_at_scale(&game.cover, sz, sz, true)
                .ok()
                .map(|p| gdk::Texture::for_pixbuf(&p));
        }
    }
    let ic = g.filter(|_| cover.is_none()).and_then(|g| {
        let cached = crate::catalog::icon_path(&crate::storage::data::icon_base(), g);
        if cached.exists() {
            let size = if hero {
                320
            } else {
                2 * (height - 22).clamp(38, 88)
            };
            Pixbuf::from_file_at_scale(cached, size, size, true).ok()
        } else {
            None
        }
    });
    if ic.is_none() && cover.is_none() {
        if let Some(dir) = g.and_then(|game| game.exe.parent()) {
            let sz = if hero { 1024 } else { thumb_size };
            cover = [
                "cover.jpg",
                "cover.png",
                "header.jpg",
                "banner.png",
                "poster.jpg",
                "cover.webp",
            ]
            .iter()
            .map(|n| dir.join(n))
            .filter(|p| p.is_file() && !p.is_symlink())
            .find_map(|p| Pixbuf::from_file_at_scale(p, sz, sz, true).ok())
            .map(|p| gdk::Texture::for_pixbuf(&p));
        }
    }
    let shade = hero && g.is_some();
    let tex = cover.unwrap_or_else(|| {
        let textures = if hero { &SCENES } else { &THUMBS };
        textures.with(|s| {
            let index = if let Some(g) = g {
                g.title
                    .chars()
                    .fold(0usize, |h, c| h.wrapping_mul(31).wrapping_add(c as usize))
                    % 5
            } else {
                0
            };
            s[index].clone()
        })
    });
    let img = gtk::Picture::for_paintable(&tex);
    img.set_content_fit(gtk::ContentFit::Cover);
    img.set_can_shrink(true);
    ov.add_overlay(&img);
    if shade {
        let sh = area(V, 0, "shade");
        ov.add_overlay(&sh)
    }
    if let Some(icon) = ic {
        let image = gtk::Image::from_paintable(Some(&gdk::Texture::for_pixbuf(&icon)));
        image.set_valign(Align::Center);
        image.set_halign(if hero { Align::End } else { Align::Center });
        image.set_pixel_size(if hero {
            132
        } else {
            (height - 22).clamp(38, 88)
        });
        if hero {
            image.set_margin_end(75)
        }
        image.add_css_class("exeart");
        ov.add_overlay(&image);
    }
    ov
}
fn duration(n: u64) -> String {
    if n < 60 {
        format!("{n} 秒")
    } else if n < 3600 {
        format!("{} 分钟", n / 60)
    } else {
        format!("{} 小时 {} 分钟", n / 3600, n % 3600 / 60)
    }
}
impl Ui {
    pub fn new(app: &gtk::Application, root: PathBuf, db: Library) -> App {
        let win = gtk::ApplicationWindow::builder()
            .application(app)
            .title("星屿 · Starisle")
            .default_width(1220)
            .default_height(786)
            .build();
        win.set_size_request(880, 590);
        win.add_css_class("star");
        let body = v(0);
        margins(&body, 30, 26);
        let side = area(V, 4, "sidebar");
        side.set_width_request(204);
        side.set_hexpand(false);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("搜索游戏或引擎"));
        search.set_width_request(285);
        search.set_valign(Align::Center);
        let toast = wrapped("", "toast");
        toast.set_visible(false);
        toast.set_halign(Align::Center);
        toast.set_valign(Align::End);
        toast.set_margin_bottom(24);
        let sc = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .vexpand(true)
            .child(&body)
            .build();
        let ui = Rc::new(Self {
            win,
            body,
            side,
            search,
            sc,
            toast,
            msg: Rc::new(Cell::new(0)),
            lib: RefCell::new(db),
            root,
            tab: Cell::new(0),
            active: RefCell::default(),
            running: RefCell::default(),
            starting: RefCell::default(),
            sessions: RefCell::default(),
            busy: Cell::new(false),
            checking: Cell::new(false),
            storing: Cell::new(false),
            tray: Default::default(),
            updater: Default::default(),
            runtimes: runtime_ui::Hub::default(),
            saves: Default::default(),
            drives: Default::default(),
            facet: Default::default(),
            reports: RefCell::new(None),
            component_space: Cell::default(),
            indexing: Cell::new(false),
            refreshing_versions: Cell::new(false),
            rescan: Cell::new(false),
        });
        let weak = Rc::downgrade(&ui);
        ui.win.connect_close_request(move |_| {
            if let Some(ui) = weak.upgrade() {
                if ui.tray.ready.get() && !ui.lib.borrow().config.exit_on_close {
                    ui.win.set_visible(false);
                    return glib::Propagation::Stop;
                }
                if ui.updater.busy.get() {
                    ui.notify("星屿正在检查或安装更新，请稍后再关闭。");
                    return glib::Propagation::Stop;
                }
            }
            if let Some(ui) = weak.upgrade().filter(|ui| !ui.running.borrow().is_empty()) {
                ui.notify("游戏运行中，已最小化启动器以继续计时。");
                ui.win.minimize();
                return glib::Propagation::Stop;
            }
            if let Some(ui) = weak.upgrade().filter(|ui| ui.runtimes.downloading()) {
                ui.notify("运行环境正在下载或安装，已最小化。可在「运行环境」中管理任务。");
                ui.win.minimize();
                return glib::Propagation::Stop;
            }
            if let Some(ui) = weak.upgrade().filter(|ui| ui.saves.busy()) {
                ui.notify("正在处理存档，已最小化。请等待完成后再关闭。");
                ui.win.minimize();
                return glib::Propagation::Stop;
            }
            if let Some(ui) = weak.upgrade().filter(|ui| ui.storing.get()) {
                ui.notify("正在处理文件，完成后可关闭。");
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        ui.build();
        ui.observe_versions();
        ui.watch_roots();
        ui.configure_tray();
        ui.schedule_update_check();
        match std::env::var("STARISLE_PAGE").as_deref() {
            Ok("updates") => ui.open_tool(updater::PAGE),
            Ok("disks") => ui.open_tool(10),
            Ok("stats") => ui.open_tool(11),
            _ => {}
        }
        ui.refresh_versions();
        ui.extract_games(false);
        if std::env::var_os("STARISLE_PAGE").is_some_and(|p| p == "sharing") {
            ui.open_sharing()
        }
        if std::env::var_os("STARISLE_PAGE").is_some_and(|p| p == "runtimes") {
            ui.open_runtimes()
        }
        if std::env::var_os("STARISLE_PAGE").is_some_and(|p| p == "saves") {
            ui.open_saves()
        }
        ui
    }
    // Shared and archived editions also contain independent release metadata.
    // Merge by installation id and path so a concurrent edit is never replaced.
    fn refresh_versions(self: &App) {
        let games = self.lib.borrow().games.clone();
        if games.is_empty() || self.refreshing_versions.replace(true) {
            return;
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let changes = gio::spawn_blocking(move || {
                let mut changes = std::collections::HashMap::new();
                for g in games
                    .iter()
                    .flat_map(|g| std::iter::once(g).chain(&g.previous))
                {
                    if !g.exe.is_file() {
                        continue;
                    }
                    let found = crate::game_version::detect(g);
                    if g.game_version != found {
                        changes.insert(g.id.clone(), (g.exe.clone(), found));
                    }
                }
                changes
            })
            .await;
            ui.refreshing_versions.set(false);
            let Ok(changes) = changes else { return };
            if changes.is_empty() || !ui.win.is_visible() {
                return;
            }
            let apply = |g: &mut Game| {
                if let Some((path, value)) = changes.get(&g.id) {
                    if *path == g.exe {
                        g.game_version = value.clone()
                    }
                }
            };
            if ui.update(|db| {
                for game in &mut db.games {
                    apply(game);
                    game.previous.iter_mut().for_each(&apply);
                }
            }) {
                ui.render()
            }
        });
    }
    fn build(self: &App) {
        let bar = area(H, 0, "bar");
        bar.set_height_request(72);
        let brand = h(11);
        brand.set_width_request(204);
        brand.set_valign(Align::Center);
        let logo =
            gtk::Image::from_paintable(Some(&texture(include_bytes!("../assets/starisle.png"))));
        logo.set_pixel_size(38);
        logo.set_margin_start(24);
        brand.append(&logo);
        let type_ = v(0);
        type_.append(&txt("星屿", "logo"));
        type_.append(&txt("STARISLE", "wordmark"));
        brand.append(&type_);
        bar.append(&brand);
        self.search.set_margin_start(30);
        bar.append(&self.search);
        bar.append(&space());
        let import = btn("plus", "导入游戏", "primary", 2);
        import.set_valign(Align::Center);
        import.set_margin_end(22);
        bar.append(&import);
        let controls = gtk::WindowControls::new(gtk::PackType::End);
        controls.set_decoration_layout(Some(":minimize,maximize,close"));
        controls.set_margin_end(12);
        bar.append(&controls);
        let handle = gtk::WindowHandle::new();
        handle.set_child(Some(&bar));
        self.win.set_titlebar(Some(&handle));
        let ov = gtk::Overlay::new();
        let main = h(0);
        let side_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .width_request(204)
            .child(&self.side)
            .build();
        main.append(&side_scroll);
        main.append(&self.sc);
        ov.set_child(Some(&main));
        ov.add_overlay(&self.toast);
        self.win.set_child(Some(&ov));
        let ui = self.clone();
        import.connect_clicked(move |_| ui.import_menu());
        let ui = self.clone();
        self.search.connect_search_changed(move |_| ui.reset());
        let ui = self.clone();
        self.search.connect_stop_search(move |s| {
            s.set_text("");
            gtk::prelude::GtkWindowExt::set_focus(&ui.win, None::<&gtk::Widget>)
        });
        let keys = gtk::EventControllerKey::new();
        let ui = self.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                if key == gdk::Key::f {
                    ui.search.grab_focus();
                    return glib::Propagation::Stop;
                }
                if key == gdk::Key::o {
                    ui.import_menu();
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.win.add_controller(keys);
        let drop = gtk::DropTarget::new(gio::File::static_type(), gdk::DragAction::COPY);
        let ui = self.clone();
        drop.connect_drop(move |_, val, _, _| {
            if let Some(p) = val.get::<gio::File>().ok().and_then(|f| f.path()) {
                ui.inspect(p);
                true
            } else {
                false
            }
        });
        self.win.add_controller(drop);
        self.render();
        self.win.present()
    }
    fn notify(&self, t: &str) {
        let n = self.msg.get() + 1;
        self.msg.set(n);
        self.toast.set_text(t);
        self.toast.set_visible(true);
        let l = self.toast.clone();
        let current = self.msg.clone();
        glib::timeout_add_local_once(Duration::from_secs(5), move || {
            if current.get() == n {
                l.set_visible(false)
            }
        });
    }
    fn update(&self, apply: impl FnOnce(&mut Library)) -> bool {
        let mut tmp = self.lib.borrow().clone();
        apply(&mut tmp);
        if let Err(e) = tmp.save(&self.root) {
            self.notify(&format!("保存失败，{e}"));
            return false;
        }
        self.lib.replace(tmp);
        true
    }
    fn reset(self: &App) {
        self.sc.vadjustment().set_value(0.);
        self.render()
    }
    fn sidebar(self: &App, db: &Library) {
        clear(&self.side);
        let nav = v(2);
        margins(&nav, 14, 7);
        nav.set_vexpand(true);
        for (i, (ic, label)) in TABS.iter().enumerate() {
            if i == 0 || i == 3 {
                let head = txt(if i == 0 { "游戏库" } else { "启动方式" }, "sideheading");
                if i == 3 {
                    head.set_margin_top(7)
                }
                nav.append(&head)
            }
            let selected = i == self.tab.get();
            let b = Button::new();
            b.add_css_class("nav");
            if selected {
                b.add_css_class("selected")
            }
            let row = h(12);
            row.append(&icon(
                ic,
                19,
                if selected {
                    1
                } else {
                    match i {
                        3 => 1,
                        4 => 3,
                        5 => 4,
                        _ => 0,
                    }
                },
            ));
            row.append(&txt(label, ""));
            row.append(&space());
            row.append(&txt(
                &db.games.iter().filter(|g| meets(g, i)).count().to_string(),
                "count",
            ));
            b.set_child(Some(&row));
            let ui = self.clone();
            b.connect_clicked(move |_| {
                ui.tab.set(i);
                ui.facet.take();
                ui.active.borrow_mut().clear();
                ui.search.set_text("");
                ui.reset()
            });
            nav.append(&b)
        }
        let label = txt("工具", "sideheading");
        label.set_margin_top(7);
        nav.append(&label);
        let center = Button::new();
        center.add_css_class("nav");
        if self.tab.get() == 6 {
            center.add_css_class("selected")
        }
        let line = h(12);
        line.append(&icon(
            "archive",
            19,
            if self.tab.get() == 6 { 1 } else { 0 },
        ));
        line.append(&txt("组件管理中心", ""));
        line.append(&space());
        if self.indexing.get() {
            let spin = gtk::Spinner::new();
            spin.start();
            line.append(&spin);
        }
        center.set_child(Some(&line));
        let ui = self.clone();
        center.connect_clicked(move |_| {
            ui.tab.set(6);
            ui.search.set_text("");
            ui.reset()
        });
        nav.append(&center);
        let share = Button::new();
        share.add_css_class("nav");
        let active = self.tab.get() == 7;
        if active {
            share.add_css_class("selected")
        }
        let line = h(12);
        line.append(&icon("folder", 19, if active { 1 } else { 0 }));
        line.append(&txt("文件共享", ""));
        line.append(&space());
        if self.checking.get() || self.storing.get() {
            let spin = gtk::Spinner::new();
            spin.start();
            line.append(&spin)
        }
        share.set_child(Some(&line));
        let ui = self.clone();
        share.connect_clicked(move |_| ui.open_sharing());
        nav.append(&share);
        nav.append(&self.runtime_nav());
        nav.append(&self.save_nav());
        self.extra_navigation(&nav);
        let bottom = v(10);
        bottom.set_valign(Align::End);
        bottom.set_vexpand(true);
        bottom.append(&sep());
        bottom.append(&self.software_button(&db.config));
        let settings = Button::new();
        settings.add_css_class("nav");
        let row = h(11);
        row.append(&icon("settings", 19, 0));
        row.append(&txt("启动器设置", ""));
        row.append(&space());
        settings.set_child(Some(&row));
        let ui = self.clone();
        settings.connect_clicked(move |_| ui.settings());
        bottom.append(&settings);
        nav.append(&bottom);
        self.side.append(&nav);
    }
    fn render(self: &App) {
        let db = self.lib.borrow();
        let query = self.search.text().trim().to_lowercase();
        self.sidebar(&db);
        clear(&self.body);
        self.runtimes.detach();
        self.search
            .set_placeholder_text(Some(if self.tab.get() == save_ui::PAGE {
                "搜索游戏、引擎或存档位置"
            } else if self.tab.get() == runtime_ui::PAGE {
                "搜索运行环境、版本或来源"
            } else if self.tab.get() == 7 {
                "搜索游戏或引擎"
            } else if self.tab.get() == 6 {
                "搜索组件、版本或游戏"
            } else {
                "搜索游戏、引擎、标签或合集"
            }));
        self.search.set_sensitive(self.tab.get() != updater::PAGE);
        if self.tab.get() == updater::PAGE {
            self.software_page(&db);
            return;
        }
        if self.tab.get() == 10 {
            self.disks_page(&db, &query);
            return;
        }
        if self.tab.get() == 11 {
            self.stats_page(&db, &query);
            return;
        }
        if self.tab.get() == save_ui::PAGE {
            self.save_page(&db, &query);
            return;
        }
        if self.tab.get() == runtime_ui::PAGE {
            self.runtime_page(&db, &query);
            return;
        }
        if self.tab.get() == 7 {
            self.storage_page(&db, &query);
            return;
        }
        if self.tab.get() == 6 {
            self.center(&db, &query);
            return;
        }
        if self.facet.borrow().as_ref().is_some_and(|(set, name)| {
            !db.games.iter().any(|g| {
                if *set {
                    g.collections.contains(name)
                } else {
                    g.tags.contains(name)
                }
            })
        }) {
            self.facet.take();
        }
        let mut games: Vec<&Game> = db
            .games
            .iter()
            .rev()
            .filter(|g| {
                meets(g, self.tab.get())
                    && self.facet.borrow().as_ref().is_none_or(|(set, value)| {
                        if *set {
                            g.collections.contains(value)
                        } else {
                            g.tags.contains(value)
                        }
                    })
                    && (query.is_empty()
                        || g.title.to_lowercase().contains(&query)
                        || g.display_title().to_lowercase().contains(&query)
                        || g.tags
                            .iter()
                            .chain(&g.collections)
                            .any(|s| s.to_lowercase().contains(&query))
                        || g.engine.to_lowercase().contains(&query))
            })
            .collect();
        if self.tab.get() == 2 || db.order == 2 {
            games.sort_by_key(|g| std::cmp::Reverse(g.last_play))
        } else if db.order == 3 {
            games.sort_by_key(|g| std::cmp::Reverse(g.seconds))
        } else if db.order == 1 {
            games.sort_by_cached_key(|g| g.title.to_lowercase())
        }
        if games.is_empty() && db.games.is_empty() && self.tab.get() == 0 && query.is_empty() {
            self.welcome();
            return;
        }
        if let Some(first) = games
            .iter()
            .find(|g| g.id == *self.active.borrow())
            .or_else(|| games.first())
        {
            self.hero(Some(first))
        }
        let head = h(12);
        head.set_margin_bottom(17);
        let name = if !query.is_empty() {
            "搜索结果"
        } else {
            TABS[self.tab.get()].1
        };
        head.append(&txt(name, "h1"));
        head.append(&txt(&games.len().to_string(), "tag"));
        head.append(&space());
        if !games.is_empty() {
            let remove = btn("", "批量删除", "", 0);
            remove.set_tooltip_text(Some("从当前列表选择游戏，可只移出游戏库"));
            let ui = self.clone();
            let ids: Vec<_> = games.iter().map(|g| g.id.clone()).collect();
            remove.connect_clicked(move |_| ui.pick_removals(&ids));
            head.append(&remove);
        }
        self.filter_facet(&db, &head);
        if self.tab.get() != 2 {
            let order =
                gtk::DropDown::from_strings(&["最近导入", "名称排序", "最近游玩", "游玩时长"]);
            order.set_selected(db.order.min(3));
            let ui = self.clone();
            order.connect_selected_notify(move |order| {
                if ui.update(|db| db.order = order.selected()) {
                    ui.reset()
                }
            });
            head.append(&order);
        }
        for (n, tip, list) in [("all", "网格视图", false), ("list", "列表视图", true)] {
            let b = tool(n, tip, if list == db.list { 1 } else { 0 });
            if list == db.list {
                b.remove_css_class("flat");
                b.add_css_class("chosen")
            }
            let ui = self.clone();
            b.connect_clicked(move |_| {
                if ui.update(|db| db.list = list) {
                    ui.render()
                }
            });
            head.append(&b)
        }
        self.body.append(&head);
        if games.is_empty() {
            let pane = v(14);
            margins(&pane, 0, 85);
            pane.set_halign(Align::Center);
            pane.append(&icon("empty", 54, 0));
            let (title, info) = if !query.is_empty() {
                ("没有匹配的游戏", "换个关键词，或切换到全部游戏。")
            } else {
                match self.tab.get() {
                    1 => ("还没有收藏", "点击游戏上的爱心，随时从这里找到它。"),
                    2 => ("还没有游玩记录", "启动游戏后，最近游玩记录会显示在这里。"),
                    _ => (
                        "这个分类中还没有游戏",
                        "导入游戏后，可以在游戏设置中更改启动方式。",
                    ),
                }
            };
            for (t, c) in [(title, "h2"), (info, "muted")] {
                let l = txt(t, c);
                l.set_halign(Align::Center);
                pane.append(&l)
            }
            self.body.append(&pane);
            return;
        }
        if db.list {
            for g in games {
                let item = self.list_row(g);
                item.set_margin_bottom(9);
                self.body.append(&item)
            }
        } else {
            let flow = gtk::FlowBox::new();
            flow.set_homogeneous(true);
            flow.set_selection_mode(gtk::SelectionMode::None);
            flow.set_column_spacing(17);
            flow.set_row_spacing(17);
            flow.set_min_children_per_line(1);
            flow.set_max_children_per_line(7);
            flow.set_valign(Align::Start);
            for g in games {
                flow.append(&self.card(g))
            }
            self.body.append(&flow)
        }
    }
    fn welcome(self: &App) {
        self.hero(None);
        let section = txt("添加第一款游戏", "h1");
        section.set_margin_bottom(18);
        self.body.append(&section);
        let row = h(16);
        row.set_homogeneous(true);
        for (i, (name, title, detail, c, cl)) in [
            ("folder", "批量导入目录", "识别多层目录和压缩包", 1, "tile"),
            ("file", "选择启动文件", "添加 EXE 或本地程序", 4, "blue"),
            ("archive", "导入压缩包", "支持 ZIP、7z、RAR", 3, "purple"),
        ]
        .iter()
        .enumerate()
        {
            let card = Button::new();
            card.add_css_class("action");
            let stack = v(5);
            let r = h(5);
            let ico = area(H, 0, "tile");
            ico.add_css_class(cl);
            ico.append(&icon(name, 24, *c));
            r.append(&ico);
            r.append(&space());
            let arrow = icon("arrow", 17, 0);
            arrow.set_valign(Align::Start);
            r.append(&arrow);
            r.set_margin_bottom(12);
            stack.append(&r);
            stack.append(&txt(title, "h2"));
            stack.append(&wrapped(detail, "muted"));
            card.set_child(Some(&stack));
            let ui = self.clone();
            card.connect_clicked(move |_| ui.pick_source(i));
            row.append(&card);
        }
        self.body.append(&row);
        let hint = h(12);
        margins(&hint, 0, 28);
        hint.set_halign(Align::Center);
        hint.append(&txt("也可以将文件或文件夹直接拖到窗口中", "muted"));
        self.body.append(&hint);
    }
    fn hero(self: &App, g: Option<&Game>) {
        let ov = art(g, if g.is_none() { 282 } else { 226 }, true);
        ov.add_css_class("hero");
        ov.set_margin_bottom(27);
        let content = v(8);
        content.set_valign(Align::Center);
        margins(&content, 34, 5);
        let actions = h(10);
        actions.set_margin_top(15);
        if let Some(g) = g {
            if g.cover.as_os_str().is_empty() && crate::catalog::icon_path(&self.root, g).is_file()
            {
                content.set_margin_end(228);
            }
            let playing = self.running.borrow().contains(&g.id);
            let starting = self.starting.borrow().contains(&g.id);
            let status = if starting {
                "准备运行环境"
            } else if self.stopping(&g.id) {
                "正在停止"
            } else if playing {
                "正在运行"
            } else if g.last_play > 0 {
                "已游玩"
            } else {
                "已入库"
            };
            content.append(&txt(status, "kicker"));
            content.append(&game_heading(g, "display"));
            let mut details = vec![g.runner.name().to_owned()];
            if !g.engine.is_empty() {
                details.push(g.engine.clone())
            }
            if g.last_play > 0 && !playing {
                details.push(duration(g.seconds));
                details.push(format!("上次 {}", activity::last(g.last_play)))
            }
            content.append(&one(&details.join("    ·    "), "sub"));
            actions.append(&self.game_action(g, false));
            let settings = btn("tune", "游戏设置", "", 6);
            let ui = self.clone();
            let g = g.clone();
            settings.connect_clicked(move |_| ui.edit(g.clone(), false, None));
            actions.append(&settings);
        } else {
            content.append(&txt("本地游戏库", "kicker"));
            content.append(&txt("欢迎来到星屿", "display"));
            content.append(&txt("一个游戏库，随时切换 Linux、Wine 和 Proton。", "sub"));
            let add = btn("folder", "批量导入目录", "primary", 2);
            let ui = self.clone();
            add.connect_clicked(move |_| ui.pick_source(0));
            actions.append(&add);
        }
        content.append(&actions);
        ov.add_overlay(&content);
        self.body.append(&ov);
    }
    fn favorite(self: &App, g: &Game) -> Button {
        let b = tool(
            "heart",
            if g.favorite {
                "取消收藏"
            } else {
                "加入收藏"
            },
            if g.favorite { 5 } else { 6 },
        );
        let ui = self.clone();
        let id = g.id.clone();
        b.connect_clicked(move |_| {
            if ui.update(|db| {
                if let Some(g) = db.games.iter_mut().find(|g| g.id == id) {
                    g.favorite = !g.favorite
                }
            }) {
                ui.render()
            }
        });
        b
    }
    fn select(self: &App, b: &Button, g: &Game) {
        let ui = self.clone();
        let id = g.id.clone();
        b.set_tooltip_text(Some(&format!("查看 {}", g.display_title())));
        b.connect_clicked(move |_| {
            ui.active.replace(id.clone());
            ui.sc.vadjustment().set_value(0.);
            ui.render()
        });
    }
    fn card(self: &App, g: &Game) -> Row {
        let card = area(V, 0, "card");
        card.set_width_request(203);
        card.set_overflow(gtk::Overflow::Hidden);
        if *self.active.borrow() == g.id {
            card.add_css_class("on")
        }
        let ov = gtk::Overlay::new();
        let b = Button::new();
        b.add_css_class("poster");
        b.set_child(Some(&art(Some(g), 126, false)));
        self.select(&b, g);
        ov.set_child(Some(&b));
        let fav = self.favorite(g);
        fav.add_css_class("shot");
        fav.set_halign(Align::End);
        fav.set_valign(Align::Start);
        margins(&fav, 9, 9);
        ov.add_overlay(&fav);
        card.append(&ov);
        let meta = h(3);
        margins(&meta, 11, 10);
        let detail = Button::new();
        detail.add_css_class("cardbtn");
        let text = v(3);
        text.append(&game_heading(g, "h3"));
        let l = one(g.runner.name(), "small");
        l.add_css_class(g.runner.slug());
        text.append(&l);
        detail.set_child(Some(&text));
        detail.set_hexpand(true);
        self.select(&detail, g);
        meta.append(&detail);
        meta.append(&self.game_action(g, true));
        meta.append(&self.gear(g));
        card.append(&meta);
        card
    }
    fn gear(self: &App, g: &Game) -> Button {
        let b = tool("tune", "游戏设置", 0);
        let ui = self.clone();
        let game = g.clone();
        b.connect_clicked(move |_| ui.edit(game.clone(), false, None));
        b
    }
    fn list_row(self: &App, g: &Game) -> Row {
        let row = area(H, 0, "card");
        let box_ = h(11);
        margins(&box_, 12, 10);
        row.append(&box_);
        let b = Button::new();
        b.add_css_class("cardbtn");
        let pic = art(Some(g), 52, false);
        pic.set_width_request(94);
        b.set_child(Some(&pic));
        self.select(&b, g);
        box_.append(&b);
        let details = v(4);
        details.set_valign(Align::Center);
        details.append(&game_heading(g, "h3"));
        let detail = if g.last_play > 0 {
            format!(
                "{}   ·   {}   ·   上次 {}",
                if g.engine.is_empty() {
                    g.runner.name()
                } else {
                    &g.engine
                },
                duration(g.seconds),
                activity::last(g.last_play)
            )
        } else {
            g.engine.clone()
        };
        details.append(&one(&detail, "small"));
        box_.append(&details);
        let r = txt(g.runner.name(), "muted");
        r.add_css_class(g.runner.slug());
        r.set_width_request(85);
        box_.append(&r);
        box_.append(&self.favorite(g));
        box_.append(&self.game_action(g, true));
        box_.append(&self.gear(g));
        row
    }
    fn play(self: &App, id: &str) {
        if self.saves.locked(id) {
            self.notify("此游戏正在处理存档，请稍后启动。");
            return;
        }
        if self.storing.get() || self.running.borrow().contains(id) {
            return;
        }
        let Some(game) = self.lib.borrow().games.iter().find(|g| g.id == id).cloned() else {
            return;
        };
        if self.prefix_stopping(&game) {
            self.notify("正在停止使用同一前缀的游戏，请稍后启动。");
            return;
        }
        self.running.borrow_mut().insert(game.id.clone());
        self.starting.borrow_mut().insert(game.id.clone());
        self.active.replace(id.into());
        self.render();
        let cfg = self.lib.borrow().config.clone();
        use crate::runtimes::inventory::Choice;
        let actual = Choice::for_game(&game, &Choice::defaults(&cfg));
        self.runtimes
            .live
            .borrow_mut()
            .insert(game.id.clone(), actual.clone());
        let root = self.root.clone();
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let mut target = game.clone();
            actual.apply(&mut target);
            let result = gio::spawn_blocking(move || {
                launch::start(
                    &target,
                    &cfg,
                    &root,
                    &crate::catalog::Vault(root.clone()),
                    &services::Local,
                )
            })
            .await
            .unwrap_or_else(|_| Err("运行器任务意外停止。".into()));
            ui.starting.borrow_mut().remove(&game.id);
            match result {
                Ok((child, lease)) => ui.monitor(game, child, lease),
                Err(e) => {
                    ui.runtimes.live.borrow_mut().remove(&game.id);
                    ui.running.borrow_mut().remove(&game.id);
                    ui.render();
                    ui.launch_problem(&game, &e);
                }
            }
        });
    }
    fn monitor(
        self: &App,
        game: Game,
        mut child: std::process::Child,
        mut lease: services::Prepared,
    ) {
        if let Some(control) = lease.control.take() {
            self.sessions.borrow_mut().insert(
                game.id.clone(),
                Rc::new(stop::Active::new(&self.root, &game, control)),
            );
        }
        let id = &game.id;
        let then = Instant::now();
        let actual = self
            .runtimes
            .live
            .borrow()
            .get(id)
            .cloned()
            .filter(|c| c.runner != Runner::Native);
        let local = actual
            .as_ref()
            .map(|_| crate::runtimes::inventory::discover(&self.root, &self.lib.borrow()));
        self.update(|db| {
            if let (Some(items), Some(c)) = (&local, &actual) {
                crate::runtimes::manage::record(db, items, c, now())
            }
            if let Some(g) = db.games.iter_mut().find(|g| &g.id == id) {
                g.last_play = now();
                g.sessions = g.sessions.saturating_add(1)
            }
        });
        self.render();
        let ui = self.clone();
        let mut counted = 0;
        let mut next_save = 15 * 60;
        glib::timeout_add_local(Duration::from_millis(550), move || {
            let _keep = &lease;
            let status = child.try_wait();
            if matches!(status, Ok(None)) {
                ui.check_stop_timeout(&game.id);
            }
            let stopped = ui
                .sessions
                .borrow()
                .get(&game.id)
                .is_some_and(|s| s.requested());
            let success = matches!(&status,Ok(Some(code)) if code.success());
            match status {
                Ok(None) => {
                    let elapsed = then.elapsed().as_secs();
                    if elapsed >= next_save && !ui.stopping(&game.id) {
                        next_save = elapsed + 15 * 60;
                        ui.auto_save(&game, crate::saves::Reason::Timed);
                    }
                    if elapsed >= counted + 30
                        && ui.update(|db| {
                            if let Some(g) = db.games.iter_mut().find(|g| g.id == game.id) {
                                g.seconds = g.seconds.saturating_add(elapsed - counted)
                            }
                        })
                    {
                        counted = elapsed;
                    }
                    return glib::ControlFlow::Continue;
                }
                Ok(Some(s)) if s.success() || stopped => {}
                _ => ui.launch_problem(
                    &game,
                    &format!(
                        "可在游戏设置中查看启动日志。\n{}",
                        launch::log_path(&ui.root, &game).display()
                    ),
                ),
            }
            ui.running.borrow_mut().remove(&game.id);
            ui.sessions.borrow_mut().remove(&game.id);
            let last_good = ui
                .runtimes
                .live
                .borrow_mut()
                .remove(&game.id)
                .filter(|c| !stopped && success && c.available());
            ui.update(|db| {
                if let Some(g) = db.games.iter_mut().find(|g| g.id == game.id) {
                    if g.exe == game.exe && last_good.is_some() {
                        g.last_good = last_good
                    }
                    g.seconds = g.seconds.saturating_add(then.elapsed().as_secs() - counted)
                }
            });
            ui.auto_save(&game, crate::saves::Reason::Exit);
            ui.render();
            if stopped {
                ui.notify(&format!("已停止「{}」", game.display_title()));
            }
            glib::ControlFlow::Break
        });
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires GTK display and isolated D-Bus session"]
fn library_shows_all_matching_games() {
    gtk::init().unwrap();
    let app = gtk::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let mut db = Library::default();
    db.config.disable_tray = true;
    let ui = Ui::new(&app, root.clone(), db);
    // Populate after startup so this test doesn't schedule scans or write a library.
    ui.lib.borrow_mut().games = (0..73)
        .map(|i| {
            let mut game = Game::create(
                root.join(format!("{i}/start")),
                format!("Game {i:02}"),
                String::new(),
                Runner::Native,
            );
            game.favorite = i % 2 == 0;
            if i < 49 {
                game.tags.push("featured".into());
            }
            game
        })
        .collect();
    for list in [false, true] {
        ui.lib.borrow_mut().list = list;
        for (tab, query, expected) in [
            (0, "", 73),
            (1, "", 37),
            (0, "featured", 49),
            (0, "Game 00", 1),
        ] {
            ui.tab.set(tab);
            ui.search.set_text(query);
            ui.reset();
            let actual = if list {
                // The header and selected game precede the individual rows.
                ui.body.observe_children().n_items() - 2
            } else {
                ui.body
                    .last_child()
                    .unwrap()
                    .downcast::<gtk::FlowBox>()
                    .unwrap()
                    .observe_children()
                    .n_items()
            };
            assert_eq!(actual, expected, "list={list} tab={tab} query={query}");
        }
    }
    ui.win.close();
}
