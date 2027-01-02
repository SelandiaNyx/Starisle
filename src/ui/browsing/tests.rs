use super::*;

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
    check_browsing(&ui);
    ui.win.close();
}

// Exercise real GTK layout and a disposable native game, including the
// asynchronous running-state changes on startup and exit.
fn check_browsing(ui: &App) {
    use std::fs;
    fn wait_for(mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        let ctx = glib::MainContext::default();
        loop {
            while ctx.iteration(false) {}
            if condition() {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(8), "GTK timeout");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn settle() {
        let start = Instant::now();
        wait_for(|| start.elapsed() > Duration::from_millis(280));
    }
    fn button(w: &gtk::Widget, tip: &str) -> Option<Button> {
        if w.tooltip_text().as_deref() == Some(tip) && !w.has_css_class("primary") {
            return w.clone().downcast().ok();
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            if let Some(b) = button(&c, tip) {
                return Some(b);
            }
            child = c.next_sibling();
        }
        None
    }
    fn find_button(w: &gtk::Widget, title: &str) -> Option<Button> {
        if w.downcast_ref::<Label>().is_some_and(|l| l.text() == title) {
            return w.ancestor(Button::static_type())?.downcast().ok();
        }
        let mut child = w.first_child();
        while let Some(c) = child {
            if let Some(b) = find_button(&c, title) {
                return Some(b);
            }
            child = c.next_sibling();
        }
        None
    }
    let adj = ui.sc.vadjustment();
    let at = |y: f64, step: &str| {
        settle();
        eprintln!("{step}: {} / {y}", adj.value());
        assert!(
            (adj.value() - y).abs() < 1.,
            "{step}: {} != {y}",
            adj.value()
        );
    };
    let click = |tip: &str| {
        let b = button(ui.body.upcast_ref(), tip).unwrap_or_else(|| panic!("missing {tip}"));
        b.grab_focus();
        b.emit_clicked();
    };
    let (id, exe) = {
        let mut db = ui.lib.borrow_mut();
        db.saves.schedule = crate::saves::Schedule::Manual;
        let game = &mut db.games[0];
        game.exe.set_extension("sh");
        (game.id.clone(), game.exe.clone())
    };
    let done = exe.with_file_name("done");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::write(
        &exe,
        "#!/bin/bash\nfor i in {1..180}; do test -e done && break; sleep .05; done\n",
    )
    .unwrap();
    for list in [false, true] {
        ui.search.set_text("");
        ui.tab.set(0);
        ui.lib.borrow_mut().list = list;
        ui.reset();
        settle();
        let y = adj.upper() - adj.page_size();
        assert!(y > 500.);
        adj.set_value(y);
        settle();
        click("查看 Game 00");
        at(y, "select");
        let tile = ui.browser.borrow().tiles[&id].row.clone();
        for (tip, expected) in [("取消收藏", false), ("加入收藏", true)] {
            button(tile.upcast_ref(), tip).unwrap().emit_clicked();
            assert_eq!(ui.lib.borrow().games[0].favorite, expected);
            at(y, "toggle favorite");
        }
        assert_eq!(*ui.active.borrow(), id);
        let shortcut = button(ui.win.upcast_ref(), "查看顶部详情").unwrap();
        assert!(shortcut.is_visible());
        shortcut.emit_clicked();
        at(0., "view details");
        assert_eq!(shortcut.tooltip_text().as_deref(), Some("返回浏览位置"));
        shortcut.emit_clicked();
        at(y, "back to game");
        click("启动游戏 · Game 00");
        wait_for(|| !ui.starting.borrow().contains(&id) && ui.running.borrow().contains(&id));
        at(y, "running");
        let latest = (y * 0.47).round();
        adj.set_value(latest);
        settle();
        fs::write(&done, []).unwrap();
        wait_for(|| !ui.running.borrow().contains(&id));
        at(latest, "exit after scrolling");
        fs::remove_file(&done).unwrap();
        ui.render();
        at(latest, "background refresh");
        ui.search.set_text("Game 00");
        wait_for(|| adj.upper() <= adj.page_size());
        at(0., "narrow search");
        ui.search.set_text("");
        at(latest, "clear search");
        ui.open_tool(11);
        settle();
        ui.tab.set(0);
        ui.reset();
        at(latest, "return from statistics");
        ui.tab.set(1);
        ui.reset();
        settle();
        adj.set_value(340.);
        ui.tab.set(0);
        ui.reset();
        at(latest, "return from favorites");
        ui.tab.set(1);
        ui.reset();
        at(340., "favorites position");
        // Starting the last game moves it to the top under recent-play order.
        // The viewport must stay down the list even if that game moved.
        ui.tab.set(0);
        {
            let mut db = ui.lib.borrow_mut();
            db.order = 2;
            db.games[0].last_play = 0;
        }
        ui.reset();
        settle();
        adj.set_value(y);
        settle();
        click("启动游戏 · Game 00");
        wait_for(|| !ui.starting.borrow().contains(&id) && ui.running.borrow().contains(&id));
        at(y, "recent sort on launch");
        if ui.sessions.borrow().contains_key(&id) {
            button(ui.body.upcast_ref(), "停止游戏 · Game 00")
                .unwrap()
                .emit_clicked();
            let dialog = gtk::Window::list_toplevels()
                .into_iter()
                .filter_map(|w| w.downcast::<gtk::Window>().ok())
                .find(|w| w.title().as_deref() == Some("停止游戏"))
                .unwrap();
            find_button(dialog.upcast_ref(), "立即强制结束")
                .unwrap()
                .emit_clicked();
        } else {
            fs::write(&done, []).unwrap();
        }
        wait_for(|| !ui.running.borrow().contains(&id));
        at(y, "recent sort on stop");
        if done.exists() {
            fs::remove_file(&done).unwrap();
        }
        ui.lib.borrow_mut().order = 0;
    }
    fs::remove_dir_all(&ui.root).unwrap();
}
