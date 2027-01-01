use super::*;
use dialogs::{buttons, complain, parent, reveal, window};
pub(super) fn last(ts: u64) -> String {
    if ts == 0 {
        return "尚未启动".into();
    }
    glib::DateTime::from_unix_local(ts as i64)
        .and_then(|d| d.format("%Y-%m-%d %H:%M"))
        .map(|t| t.to_string())
        .unwrap_or_else(|_| "时间未知".into())
}
impl Ui {
    pub(super) fn activity(self: &App, g: &Game, pane: &Row) {
        let summary = area(H, 20, "card");
        let inner = h(25);
        margins(&inner, 14, 13);
        for (label, value) in [
            ("累计游玩", duration(g.seconds)),
            ("上次启动", last(g.last_play)),
            ("启动次数 · 自 0.4 起", format!("{} 次", g.sessions)),
        ] {
            let cell = v(5);
            cell.set_hexpand(true);
            cell.append(&txt(label, "small"));
            cell.append(&txt(&value, "h3"));
            inner.append(&cell)
        }
        summary.append(&inner);
        pane.append(&summary);
        let header = h(10);
        header.append(&txt("启动日志", "h2"));
        header.append(&space());
        let diag = btn("", "启动诊断", "chosen", 0);
        let ui = self.clone();
        let target = g.clone();
        diag.connect_clicked(move |b| ui.diagnose(&target, &parent(b)));
        header.append(&diag);
        let file = launch::log_path(&self.root, g);
        let copy = btn("", "复制路径", "", 0);
        let path = file.clone();
        copy.connect_clicked(move |b| {
            b.clipboard().set_text(&path.to_string_lossy());
            b.set_label("已复制")
        });
        header.append(&copy);
        let folder = btn("folder", "打开目录", "", 1);
        let path = self.root.join("logs");
        folder.set_sensitive(path.is_dir());
        let notice = wrapped("日志可能含用户名和本机路径。分享前请检查。", "small");
        let l = notice.clone();
        folder.connect_clicked(move |_| {
            if let Err(e) = reveal(&path) {
                l.set_text(&e)
            }
        });
        header.append(&folder);
        let export = btn("", "导出日志…", "", 0);
        export.set_sensitive(file.is_file());
        let text = notice.clone();
        let src = file.clone();
        export.connect_clicked(move |b| {
            let info = text.clone();
            let src = gio::File::for_path(&src);
            let d = gtk::FileDialog::builder()
                .title("导出启动日志")
                .initial_name("starisle-launch.log")
                .build();
            d.save(Some(&parent(b)), gio::Cancellable::NONE, move |result| {
                if let Ok(dest) = result {
                    if src.equal(&dest) {
                        info.set_text("已选择当前日志路径。");
                        return;
                    }
                    glib::spawn_future_local(async move {
                        let (done, _progress) = src.copy_future(
                            &dest,
                            gio::FileCopyFlags::OVERWRITE,
                            glib::Priority::DEFAULT,
                        );
                        match done.await {
                            Ok(()) => info.set_text("日志已导出。"),
                            Err(e) => info.set_text(&e.to_string()),
                        }
                    });
                }
            });
        });
        header.append(&export);
        pane.append(&header);
        let p = wrapped(&file.to_string_lossy(), "muted");
        p.set_selectable(true);
        pane.append(&p);
        pane.append(&notice);
        pane.append(&sep());
        pane.append(&txt("版本记录", "h2"));
        if g.previous.is_empty() {
            pane.append(&wrapped(
                "还没有其他版本。拖入新版目录或压缩包，确认更新后可在这里切回。",
                "muted",
            ))
        }
        for (index, prev) in g.previous.iter().enumerate() {
            let line = h(10);
            let label = v(5);
            label.append(&game_heading(prev, "h3"));
            let path = one(&prev.exe.display().to_string(), "small");
            path.set_tooltip_text(Some(&prev.exe.display().to_string()));
            label.append(&path);
            line.append(&label);
            let pick = btn("history", "切换版本", "", 1);
            pick.set_sensitive(!self.running.borrow().contains(&g.id));
            let ui = self.clone();
            let id = g.id.clone();
            let title = prev.display_title();
            pick.connect_clicked(move|b|{
                let editor=parent(b);
                let (w,body,foot,error)=window(&editor,"切换游戏版本",475);
                body.append(&wrapped(&format!("切换到「{title}」？将使用这个版本的目录、存档和设置。当前版本仍可切回，游玩统计继续累计。共用的前缀会保持现状。"),"sub"));
                let ok=buttons(&foot,"确认切换");
                let ui=ui.clone();let id=id.clone();let editor=editor.downgrade();
                ok.connect_clicked(move|b|{
                    if ui.running.borrow().contains(&id)||ui.saves.locked(&id)||ui.storing.get(){complain(&error,"请先关闭游戏并等待文件任务结束。");return}
                    let Some(mut current)=ui.lib.borrow().games.iter().find(|g|g.id==id).cloned()else{return};
                    if let Err(e)=crate::upgrade::switch(&mut current,index){complain(&error,&e);return}
                    let next=current.id.clone();
                    if ui.update(|db|{if let Some(g)=db.games.iter_mut().find(|g|g.id==id){*g=current}}){
                        parent(b).close();if let Some(w)=editor.upgrade(){w.close()}
                        ui.active.replace(next);ui.reports.take();ui.drives.invalidate_plan();ui.tab.set(0);ui.search.set_text("");ui.reset();ui.extract_games(false);ui.notify("已切换版本")
                    }
                });
                w.present()
            });
            line.append(&pick);
            pane.append(&line);
        }
    }
}
