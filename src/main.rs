mod archive;
mod catalog;
mod diagnostics;
mod display;
mod game_version;
mod icons;
mod import;
mod launch;
mod model;
mod pe;
mod runtimes;
mod saves;
mod services;
mod sharing;
mod software;
mod storage;
mod ui;
mod upgrade;
use gtk::{gio, glib, prelude::*};
fn main() -> glib::ExitCode {
    if let Some(code) = launch::session::supervise() {
        return glib::ExitCode::from(code);
    }
    if let Some(ok) = storage::data::command() {
        return if ok {
            glib::ExitCode::SUCCESS
        } else {
            glib::ExitCode::FAILURE
        };
    }
    let guard = std::cell::RefCell::new(None);
    let app = gtk::Application::builder()
        .application_id("io.starisle.Launcher")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    let state = std::rc::Rc::new(std::cell::RefCell::new(None::<std::rc::Rc<ui::Ui>>));
    let current = state.clone();
    app.connect_activate(move |app| {
        if let Some(ui) = current.borrow().as_ref() {
            ui::Ui::show_window(ui);
            return;
        }
        if let Some(w) = app.active_window() {
            w.present();
            return;
        }
        let display = gtk::gdk::Display::default().unwrap();
        if let Some(s) = gtk::Settings::default() {
            s.set_gtk_theme_name(Some("Adwaita:dark"));
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(include_str!("style.css"));
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let anchor = model::anchor();
        let result = (|| {
            let primary = storage::data::lock(&anchor)?;
            let path = storage::data::current(&anchor)?;
            let secondary = if path != anchor {
                Some(storage::data::lock(&path)?)
            } else {
                None
            };
            guard.replace(Some((primary, secondary)));
            model::Library::load(&path).map(|db| (path, db))
        })();
        match result {
            Ok((root, db)) => {
                current.replace(Some(ui::Ui::new(app, root, db)));
            }
            Err(e) => {
                let win = gtk::ApplicationWindow::builder()
                    .application(app)
                    .title("星屿 · 读取失败")
                    .default_width(480)
                    .build();
                let label = gtk::Label::new(Some(&format!(
                    "无法读取游戏库，已保留原文件。\n{}\n{e}",
                    anchor.display()
                )));
                label.set_wrap(true);
                label.set_margin_top(30);
                label.set_margin_bottom(30);
                win.set_child(Some(&label));
                win.present()
            }
        }
    });
    app.connect_open(move |app, files, _| {
        app.activate();
        if let Some(ui) = state.borrow().as_ref() {
            if files.len() == 1 {
                if let Some(path) = files[0].path() {
                    ui.inspect(path)
                } else {
                    ui.problem("无法打开", "请选择本地文件或目录。")
                }
            } else {
                ui.problem("请逐项添加", "一次选择一个文件或一个游戏总目录。")
            }
        }
    });
    let result = app.run();
    if let Some(path) = ui::restart_path() {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(path).exec();
        eprintln!("无法重新启动星屿，{error}");
        return glib::ExitCode::FAILURE;
    }
    result
}

#[cfg(test)]
mod tests;
