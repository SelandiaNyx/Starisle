//! A session StatusNotifierItem and DBusMenu on a private connection.
//! Disconnecting removes just this item, without disturbing GApplication.
use super::*;
use glib::{variant::ObjectPath, Variant};
use std::{collections::BTreeMap, rc::Weak};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCH_PATH: &str = "/StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const ENTRIES: &[(i32, &str)] = &[
    (1, "显示星屿"),
    (2, "隐藏到托盘"),
    (3, "运行环境"),
    (4, "存档管理中心"),
    (5, "软件更新"),
    (6, "退出星屿"),
];
const XML: &str = r#"<node>
<interface name="org.kde.StatusNotifierItem">
<property name="Category" type="s" access="read"/>
<property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="IconName" type="s" access="read"/>
<property name="IconPixmap" type="a(iiay)" access="read"/>
<property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
<property name="Menu" type="o" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/>
<method name="Activate"><arg type="i"/><arg type="i"/></method>
<method name="SecondaryActivate"><arg type="i"/><arg type="i"/></method>
<method name="ContextMenu"><arg type="i"/><arg type="i"/></method>
<method name="Scroll"><arg type="i"/><arg type="s"/></method>
</interface>
<interface name="com.canonical.dbusmenu">
<property name="Version" type="u" access="read"/>
<property name="TextDirection" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="IconThemePath" type="as" access="read"/>
<method name="GetLayout"><arg type="i"/><arg type="i"/><arg type="as"/><arg type="u" direction="out"/><arg type="(ia{sv}av)" direction="out"/></method>
<method name="GetGroupProperties"><arg type="ai"/><arg type="as"/><arg type="a(ia{sv})" direction="out"/></method>
<method name="GetProperty"><arg type="i"/><arg type="s"/><arg type="v" direction="out"/></method>
<method name="Event"><arg type="i"/><arg type="s"/><arg type="v"/><arg type="u"/></method>
<method name="EventGroup"><arg type="a(isvu)"/><arg type="ai" direction="out"/></method>
<method name="AboutToShow"><arg type="i"/><arg type="b" direction="out"/></method>
<method name="AboutToShowGroup"><arg type="ai"/><arg type="ai" direction="out"/><arg type="ai" direction="out"/></method>
</interface></node>"#;
type Props = BTreeMap<String, Variant>;
fn properties(id: i32) -> Props {
    let mut props = Props::new();
    if id == 0 {
        props.insert("children-display".into(), "submenu".to_variant());
    } else if let Some((_, label)) = ENTRIES.iter().find(|e| e.0 == id) {
        props.insert("label".into(), label.to_variant());
        props.insert("enabled".into(), true.to_variant());
        props.insert("visible".into(), true.to_variant());
    }
    props
}
fn layout(id: i32, depth: i32) -> Variant {
    let mut children = vec![];
    if id == 0 && depth != 0 {
        for &(key, _) in ENTRIES {
            children.push((key, properties(key), Vec::<Variant>::new()).to_variant());
        }
    }
    (1u32, (id, properties(id), children)).to_variant()
}
type Pixmaps = Vec<(i32, i32, Vec<u8>)>;
fn icons() -> Pixmaps {
    let Ok(raw) = Pixbuf::from_read(std::io::Cursor::new(
        include_bytes!("../../assets/starisle.png").as_slice(),
    )) else {
        return vec![];
    };
    [22, 32, 48]
        .into_iter()
        .filter_map(|n| {
            let icon = raw.scale_simple(n, n, gtk::gdk_pixbuf::InterpType::Bilinear)?;
            let stride = icon.rowstride() as usize;
            let channels = icon.n_channels() as usize;
            let pix = icon.read_pixel_bytes();
            let mut bytes = Vec::new();
            for y in 0..n as usize {
                for x in 0..n as usize {
                    let p = &pix[y * stride + x * channels..];
                    bytes.extend_from_slice(&[
                        if channels == 4 { p[3] } else { 255 },
                        p[0],
                        p[1],
                        p[2],
                    ]);
                }
            }
            Some((n, n, bytes))
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Hub {
    pub(super) ready: Cell<bool>,
    enabled: Cell<bool>,
    registered: Cell<bool>,
    generation: Cell<u64>,
    serial: Cell<u64>,
    handle: RefCell<Option<Handle>>,
}
struct Handle {
    bus: gio::DBusConnection,
    watcher: Option<gio::WatcherId>,
    _signals: Vec<gio::SignalSubscription>,
}
impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(id) = self.watcher.take() {
            gio::bus_unwatch_name(id)
        }
        self.bus.close(gio::Cancellable::NONE, |_| {});
    }
}
fn dispatch(weak: &Weak<Ui>, id: i32) {
    let weak = weak.clone();
    glib::idle_add_local_once(move || {
        let Some(ui) = weak.upgrade() else { return };
        if !ui.tray.enabled.get() {
            return;
        }
        for top in gtk::Window::list_toplevels() {
            if let Ok(w) = top.downcast::<gtk::Window>() {
                if w.is_visible() && w.is_modal() {
                    w.present();
                    return;
                }
            }
        }
        if id == 2 && ui.tray.ready.get() {
            ui.win.set_visible(false);
            return;
        }
        if id == 6 && !ui.file_busy() && !ui.runtimes.downloading() && !ui.updater.busy.get() {
            if let Some(app) = ui.win.application() {
                app.quit()
            }
            return;
        }
        ui.show_window();
        match id {
            3 => ui.open_runtimes(),
            4 => ui.open_saves(),
            5 => ui.open_tool(updater::PAGE),
            6 => ui.notify("游戏或后台任务仍在运行，请完成后再退出。"),
            _ => {}
        }
    });
}
fn register(bus: &gio::DBusConnection, app: Weak<Ui>) -> Res<()> {
    let info = gio::DBusNodeInfo::for_xml(XML).map_err(err)?;
    let item = info
        .lookup_interface("org.kde.StatusNotifierItem")
        .ok_or("缺少托盘接口")?;
    let menu = info
        .lookup_interface("com.canonical.dbusmenu")
        .ok_or("缺少菜单接口")?;
    let weak = app.clone();
    let pix = icons().to_variant();
    bus.register_object(ITEM, &item)
        .property(move |_, _, _, _, prop| match prop {
            "Category" => "ApplicationStatus".to_variant(),
            "Id" => "starisle".to_variant(),
            "Title" => "星屿".to_variant(),
            "Status" => "Active".to_variant(),
            "IconName" => "io.starisle.Launcher".to_variant(),
            "IconPixmap" => pix.clone(),
            "ToolTip" => (
                "io.starisle.Launcher",
                Pixmaps::new(),
                "星屿",
                concat!("Starisle ", env!("CARGO_PKG_VERSION")),
            )
                .to_variant(),
            "Menu" => ObjectPath::try_from(MENU).unwrap().to_variant(),
            "ItemIsMenu" => false.to_variant(),
            _ => "".to_variant(),
        })
        .method_call(move |_, _, _, _, name, _, call| {
            call.return_value(None);
            if name == "Activate" {
                let visible = weak
                    .upgrade()
                    .is_some_and(|ui| ui.win.is_visible() && ui.win.is_active());
                dispatch(&weak, if visible { 2 } else { 1 })
            } else if name != "Scroll" {
                dispatch(&weak, 1)
            }
        })
        .build()
        .map_err(err)?;
    bus.register_object(MENU, &menu)
        .property(|_, _, _, _, name| match name {
            "Version" => 3u32.to_variant(),
            "TextDirection" => "ltr".to_variant(),
            "IconThemePath" => Vec::<String>::new().to_variant(),
            _ => "normal".to_variant(),
        })
        .method_call(move |_, _, _, _, name, p, call| {
            let reply = match name {
                "GetLayout" => layout(p.child_get(0), p.child_get(1)),
                "GetGroupProperties" => {
                    let mut ids = p.child_get::<Vec<i32>>(0);
                    if ids.is_empty() {
                        ids.extend(ENTRIES.iter().map(|x| x.0))
                    }
                    (ids.into_iter()
                        .map(|id| (id, properties(id)))
                        .collect::<Vec<_>>(),)
                        .to_variant()
                }
                "GetProperty" => {
                    let Some(value) = properties(p.child_get(0)).remove(&p.child_get::<String>(1))
                    else {
                        call.return_dbus_error(
                            "com.canonical.dbusmenu.Error.UnknownProperty",
                            "Unknown property",
                        );
                        return;
                    };
                    (value,).to_variant()
                }
                "Event" => {
                    if p.child_get::<String>(1) == "clicked" {
                        dispatch(&app, p.child_get(0))
                    }
                    ().to_variant()
                }
                "EventGroup" => {
                    for (id, event, _, _) in p.child_get::<Vec<(i32, String, Variant, u32)>>(0) {
                        if event == "clicked" {
                            dispatch(&app, id)
                        }
                    }
                    (Vec::<i32>::new(),).to_variant()
                }
                "AboutToShow" => (false,).to_variant(),
                _ => (Vec::<i32>::new(), Vec::<i32>::new()).to_variant(),
            };
            call.return_value(Some(&reply))
        })
        .build()
        .map_err(err)?;
    Ok(())
}
fn status(ui: &App, ready: bool) {
    ui.tray.ready.set(ready);
    if !ready && !ui.win.is_visible() {
        ui.show_window()
    }
}
fn watch(bus: gio::DBusConnection, ui: &App, generation: u64) -> Handle {
    let app = Rc::downgrade(ui);
    let gone = app.clone();
    let watcher = gio::bus_watch_name_on_connection(
        &bus,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        move |bus, _, owner| {
            let Some(ui) = app.upgrade() else { return };
            let serial = ui.tray.serial.get() + 1;
            ui.tray.serial.set(serial);
            let owner = owner.to_string();
            glib::spawn_future_local(async move {
                let reg = bus
                    .call_future(
                        Some(&owner),
                        WATCH_PATH,
                        WATCHER,
                        "RegisterStatusNotifierItem",
                        Some(&(ITEM,).to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        3500,
                    )
                    .await;
                if ui.tray.serial.get() != serial || ui.tray.generation.get() != generation {
                    return;
                }
                if reg.is_err() {
                    status(&ui, false);
                    return;
                }
                ui.tray.registered.set(true);
                let host = bus
                    .call_future(
                        Some(&owner),
                        WATCH_PATH,
                        "org.freedesktop.DBus.Properties",
                        "Get",
                        Some(&(WATCHER, "IsStatusNotifierHostRegistered").to_variant()),
                        None,
                        gio::DBusCallFlags::NONE,
                        3500,
                    )
                    .await;
                if ui.tray.serial.get() == serial && ui.tray.generation.get() == generation {
                    status(
                        &ui,
                        host.is_ok_and(|x| {
                            x.get::<(Variant,)>().and_then(|(v,)| v.get::<bool>()) == Some(true)
                        }),
                    )
                }
            });
        },
        move |_, _| {
            if let Some(ui) = gone
                .upgrade()
                .filter(|ui| ui.tray.generation.get() == generation)
            {
                ui.tray.registered.set(false);
                ui.tray.serial.set(ui.tray.serial.get() + 1);
                status(&ui, false)
            }
        },
    );
    let mut signals = vec![];
    for (signal, ready) in [
        ("StatusNotifierHostRegistered", true),
        ("StatusNotifierHostUnregistered", false),
    ] {
        let weak = Rc::downgrade(ui);
        signals.push(bus.subscribe_to_signal(
            Some(WATCHER),
            Some(WATCHER),
            Some(signal),
            Some(WATCH_PATH),
            None,
            gio::DBusSignalFlags::NONE,
            move |_| {
                if let Some(ui) = weak
                    .upgrade()
                    .filter(|ui| ui.tray.generation.get() == generation)
                {
                    status(&ui, ready && ui.tray.registered.get())
                }
            },
        ))
    }
    Handle {
        bus,
        watcher: Some(watcher),
        _signals: signals,
    }
}

impl Ui {
    pub fn show_window(&self) {
        self.win.unminimize();
        self.win.present()
    }
    pub(super) fn configure_tray(self: &App) {
        let enable = !self.lib.borrow().config.disable_tray;
        if self.tray.enabled.replace(enable) == enable {
            return;
        }
        let generation = self.tray.generation.get() + 1;
        self.tray.generation.set(generation);
        self.tray.handle.take();
        self.tray.registered.set(false);
        status(self, false);
        if !enable {
            return;
        }
        let ui = self.clone();
        glib::spawn_future_local(async move {
            let result = async {
                let addr = gio::dbus_address_get_for_bus_sync(
                    gio::BusType::Session,
                    gio::Cancellable::NONE,
                )
                .map_err(err)?;
                let bus = gio::DBusConnection::for_address_future(
                    &addr,
                    gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                        | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                    None,
                )
                .await
                .map_err(err)?;
                bus.set_exit_on_close(false);
                register(&bus, Rc::downgrade(&ui))?;
                Ok::<_, String>(bus)
            }
            .await;
            if ui.tray.generation.get() != generation {
                return;
            }
            match result {
                Ok(bus) => {
                    ui.tray.handle.replace(Some(watch(bus, &ui, generation)));
                }
                Err(_) => {
                    ui.tray.enabled.set(false);
                    status(&ui, false)
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_signatures_and_pixmap_are_valid() {
        let xml = gio::DBusNodeInfo::for_xml(XML).unwrap();
        assert!(xml.lookup_interface("com.canonical.dbusmenu").is_some());
        let menu = layout(0, -1);
        assert_eq!(menu.type_().as_str(), "(u(ia{sv}av))");
        assert_eq!(
            menu.child_value(1).child_value(2).n_children(),
            ENTRIES.len()
        );
        for (w, h, data) in icons() {
            assert_eq!(data.len(), (w * h * 4) as usize)
        }
    }
}
