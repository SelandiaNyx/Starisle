use super::*;
use std::os::unix::{fs::MetadataExt, net::UnixStream};

pub(super) struct Active {
    control: UnixStream,
    prefix: Option<PathBuf>,
    custom: bool,
    stopping: Cell<Option<Instant>>,
    requested: Cell<bool>,
}

fn prefix(root: &Path, g: &Game) -> Option<PathBuf> {
    (g.runner != Runner::Native).then(|| launch::prefix(root, g))
}

fn same(a: &Path, b: &Path) -> bool {
    a == b
        || matches!((a.metadata(),b.metadata()),(Ok(x),Ok(y)) if (x.dev(),x.ino())==(y.dev(),y.ino()))
}

impl Active {
    pub(super) fn new(root: &Path, game: &Game, control: UnixStream) -> Self {
        Self {
            control,
            prefix: prefix(root, game),
            custom: !game.prefix.as_os_str().is_empty(),
            stopping: Cell::default(),
            requested: Cell::default(),
        }
    }
    pub(super) fn requested(&self) -> bool {
        self.requested.get()
    }
    fn uses(&self, path: &Path) -> bool {
        self.prefix.as_ref().is_some_and(|p| same(path, p))
    }
}

impl Ui {
    pub(super) fn stopping(&self, id: &str) -> bool {
        self.sessions
            .borrow()
            .get(id)
            .is_some_and(|s| s.stopping.get().is_some())
    }
    pub(super) fn prefix_stopping(&self, g: &Game) -> bool {
        prefix(&self.root, g).is_some_and(|p| {
            self.sessions
                .borrow()
                .values()
                .any(|s| s.stopping.get().is_some() && s.uses(&p))
        })
    }
    fn protect_prefix(&self, id: &str, active: &Active) -> bool {
        let Some(p) = active.prefix.as_deref() else {
            return false;
        };
        active.custom
            || self
                .sessions
                .borrow()
                .iter()
                .any(|(key, s)| key != id && s.uses(p))
            || self.lib.borrow().games.iter().any(|g| {
                g.id != id
                    && self.starting.borrow().contains(&g.id)
                    && prefix(&self.root, g).is_some_and(|q| same(p, &q))
            })
    }
    pub(super) fn check_stop_timeout(self: &App, id: &str) {
        let sessions = self.sessions.borrow();
        if let Some(s) = sessions.get(id) {
            if s.stopping
                .get()
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(11))
            {
                s.stopping.set(None);
                s.requested.set(false);
                drop(sessions);
                self.refresh_game(id, false);
                self.notify("仍有进程未退出，已保留运行状态。可重试停止或检查运行前缀。");
            }
        }
    }

    pub(super) fn game_action(self: &App, g: &Game, compact: bool) -> Button {
        let button = Button::new();
        self.paint_action(&button, g, compact);
        let ui = self.clone();
        let id = g.id.clone();
        let title = g.display_title();
        button.connect_clicked(move |_| {
            let active = ui.sessions.borrow().get(&id).cloned();
            if let Some(session) = active {
                ui.ask_stop(&id, &title, &session);
            } else {
                ui.play(&id);
            }
        });
        button
    }

    pub(super) fn paint_action(&self, button: &Button, g: &Game, compact: bool) {
        let stop = self.sessions.borrow().contains_key(&g.id);
        let waiting = self.starting.borrow().contains(&g.id);
        let stopping = self.stopping(&g.id);
        let text = if waiting {
            "启动中"
        } else if stopping {
            "正在停止"
        } else if stop {
            "停止游戏"
        } else {
            "启动游戏"
        };
        let row = h(8);
        row.set_halign(Align::Center);
        row.set_valign(Align::Center);
        let style = match (stop, compact) {
            (true, true) => "stop-icon",
            (true, false) => "danger",
            (false, true) => "flat",
            (false, false) => "primary",
        };
        if waiting || stopping {
            let spin = gtk::Spinner::new();
            spin.set_size_request(18, 18);
            spin.start();
            row.append(&spin);
        } else if stop {
            let symbol = gtk::Image::from_icon_name("media-playback-stop-symbolic");
            symbol.set_pixel_size(18);
            row.append(&symbol);
        } else {
            row.append(&icon("play", 18, if compact { 1 } else { 2 }));
        }
        if !compact {
            row.append(&txt(text, ""));
        }
        button.set_child(Some(&row));
        button.set_css_classes(&[style]);
        button.set_sensitive(!waiting && !stopping);
        button.set_tooltip_text(Some(&format!("{} · {}", text, g.display_title())));
        button.update_property(&[gtk::accessible::Property::Label(text)]);
    }

    fn ask_stop(self: &App, id: &str, title: &str, session: &Rc<Active>) {
        let (w, body, foot, _) = dialogs::window(&self.win, "停止游戏", 484);
        body.append(&wrapped(&format!("停止「{title}」？"), "h2"));
        body.append(&wrapped(
            "先请求游戏退出，3 秒后仍无响应会强制结束。未保存的进度可能丢失。",
            "sub",
        ));
        if self.protect_prefix(id, session) {
            body.append(&wrapped(
                "检测到自定义或共用前缀。仅处理本次启动中可确认的游戏进程，保留前缀后台服务。",
                "status",
            ));
        }
        body.append(&wrapped(
            "游戏退出后将结算时长，并按存档管理中心的设置处理备份。",
            "small",
        ));
        let cancel = btn("", "取消", "", 0);
        cancel.connect_clicked(|b| dialogs::parent(b).close());
        foot.append(&cancel);
        foot.append(&space());
        for (force, label, style) in [
            (true, "立即强制结束", "danger"),
            (false, "停止游戏", "primary"),
        ] {
            let action = btn("", label, style, 0);
            let id = id.to_owned();
            let ui = self.clone();
            let expected = Rc::downgrade(session);
            action.connect_clicked(move |b| {
                dialogs::parent(b).close();
                let current = ui.sessions.borrow().get(&id).cloned();
                let Some(session) =
                    current.filter(|s| expected.upgrade().is_some_and(|old| Rc::ptr_eq(&old, s)))
                else {
                    ui.notify("本次游戏已经退出。");
                    return;
                };
                if session.stopping.get().is_some() {
                    return;
                }
                let shared = ui.protect_prefix(&id, &session);
                match launch::session::request(&session.control, force, shared) {
                    Ok(()) => {
                        session.stopping.set(Some(Instant::now()));
                        session.requested.set(true);
                        ui.refresh_game(&id, false);
                    }
                    Err(_) => ui.notify("进程已退出或无法接收停止请求，正在检查状态。"),
                }
            });
            foot.append(&action);
        }
        w.present();
    }
}
