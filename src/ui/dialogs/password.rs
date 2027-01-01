use super::*;
use archive::{Answer, Passwords, Secret};

// The import worker can pause for input without blocking GTK. Only a weak
// reference travels back to the main context, including during a cancelled scan.
pub(super) fn attach(keys: &mut Passwords, progress: &gtk::Window, batch: bool) {
    let weak: glib::SendWeakRef<gtk::Window> = progress.downgrade().into();
    keys.listen(move |file, retry| {
        let (tx, rx) = mpsc::channel();
        let owner = weak.clone();
        let name = file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        glib::MainContext::default().spawn(async move {
            if let Some(parent) = owner.upgrade().filter(|p| p.is_visible()) {
                prompt(&parent, &name, batch, retry, tx)
            }
        });
        rx.recv().unwrap_or(Answer::Cancel)
    })
}

fn prompt(progress: &gtk::Window, name: &str, batch: bool, retry: bool, tx: mpsc::Sender<Answer>) {
    let (w, body, foot, error) = window(
        progress,
        if retry {
            "重新输入密码"
        } else {
            "压缩包密码"
        },
        494,
    );
    let title = wrapped(name, "h2");
    title.set_tooltip_text(Some(name));
    body.append(&title);
    if retry {
        body.append(&wrapped("密码未能打开这个压缩包，请重新输入。", "error"))
    }
    let info = match (batch, retry) {
        (true, true) => "可以为此包单独输入密码，或跳过此包继续导入。",
        (true, false) => "验证成功后，本次导入的其他加密包会沿用这个密码。遇到不同密码时会再询问。",
        (false, _) => "密码仅在本次导入时使用，不会保存到游戏库。",
    };
    body.append(&wrapped(info, "muted"));
    let entry = gtk::PasswordEntry::new();
    entry.set_show_peek_icon(true);
    entry.set_placeholder_text(Some("输入压缩包密码"));
    body.append(&entry);
    let answer = Rc::new(RefCell::new(None));
    if batch {
        let skip = btn("", "跳过此包", "", 0);
        let choice = answer.clone();
        skip.connect_clicked(move |b| {
            choice.replace(Some(Answer::Skip));
            parent(b).close()
        });
        foot.append(&skip)
    }
    foot.append(&space());
    let cancel = btn("", if batch { "取消导入" } else { "取消" }, "", 0);
    cancel.connect_clicked(|b| parent(b).close());
    foot.append(&cancel);
    let submit = btn("", if retry { "重试" } else { "继续" }, "primary", 2);
    foot.append(&submit);
    w.set_default_widget(Some(&submit));
    entry.set_activates_default(true);
    let choice = answer.clone();
    let field = entry.clone();
    submit.connect_clicked(move |b| match Secret::new(field.text().as_str()) {
        Ok(secret) => {
            choice.replace(Some(Answer::Use(secret)));
            field.set_text("");
            parent(b).close();
        }
        Err(msg) => complain(&error, &msg),
    });
    let owner = progress.downgrade();
    w.connect_close_request(move |_| {
        let result = answer.take().unwrap_or(Answer::Cancel);
        if matches!(result, Answer::Cancel) {
            if let Some(p) = owner.upgrade() {
                p.close()
            }
        }
        let _ = tx.send(result);
        glib::Propagation::Proceed
    });
    w.present();
    entry.grab_focus();
}
