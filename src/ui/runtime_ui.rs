//! All jobs belong to the application. Rebuilding a page only drops the
//! transient views of a job. In particular no window or widget owns a download.
use super::*;
use crate::runtimes::{
    inventory::{self, Choice, Local},
    Family, Kind, Release, ALL,
};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
pub(super) const PAGE: usize = 8;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Section {
    #[default]
    Catalogue,
    Installed,
    Tasks,
}
enum Job {
    Check,
    Download {
        release: Release,
        folder: PathBuf,
        speed: RefCell<Speed>,
        stop: Arc<AtomicBool>,
    },
}
struct Speed {
    at: Instant,
    bytes: u64,
    rate: f64,
}
impl Speed {
    fn sample(&mut self, done: u64, total: u64) -> String {
        let elapsed = self.at.elapsed().as_secs_f64();
        if done < self.bytes {
            self.rate = 0.;
            self.at = Instant::now();
            self.bytes = done;
        }
        if elapsed >= 1. {
            let next = done.saturating_sub(self.bytes) as f64 / elapsed;
            self.rate = if self.rate <= 1. || next == 0. {
                next
            } else {
                self.rate * 0.65 + next * 0.35
            };
            self.at = Instant::now();
            self.bytes = done;
        }
        if done == total {
            return "正在合并分段并校验安装包…".into();
        }
        let rate = if self.rate < 1. {
            "连接中…".into()
        } else {
            let seconds = ((total - done) as f64 / self.rate).ceil() as u64;
            let time = if seconds >= 3600 {
                format!("{} 小时 {} 分", seconds / 3600, (seconds / 60) % 60)
            } else if seconds >= 60 {
                format!("{} 分 {} 秒", seconds / 60, seconds % 60)
            } else {
                format!("{seconds} 秒")
            };
            format!("{}/s   ·   约 {time}", super::space::size(self.rate as u64))
        };
        format!("{} / {}    ·    {rate}", size(done), size(total))
    }
}
struct Meter {
    bar: gtk::ProgressBar,
    caption: Label,
    pause: Button,
    details: Label,
}
#[derive(Default)]
struct Channel {
    versions: Vec<Release>,
    selected: usize,
    job: Option<Job>,
    result: Option<Res<String>>,
}
impl Channel {
    fn selection(&self) -> Option<&Release> {
        self.versions.get(self.selected)
    }
}
#[derive(Default)]
pub(super) struct Hub {
    pub(super) live: RefCell<HashMap<String, Choice>>,
    tracks: RefCell<HashMap<Kind, Channel>>,
    section: Cell<Section>,
    importing: Cell<bool>,
    imported: RefCell<Option<Res<String>>>,
    refresh_scheduled: Cell<bool>,
    expanded: RefCell<Option<PathBuf>>,
    removing: RefCell<Option<PathBuf>>,
    meters: RefCell<HashMap<Kind, Meter>>,
    badge: RefCell<Option<glib::WeakRef<Label>>>,
}
impl Hub {
    pub(super) fn detach(&self) {
        self.meters.borrow_mut().clear()
    }
    pub(super) fn downloading(&self) -> bool {
        self.importing.get()
            || self
                .tracks
                .borrow()
                .values()
                .any(|c| matches!(c.job, Some(Job::Download { .. })))
    }
    fn tick(&self) {
        let tracks = self.tracks.borrow();
        let pending = tracks.values().filter(|c| c.job.is_some()).count();
        let mut downloads = 0;
        let mut sum = 0;
        for (kind, channel) in tracks.iter() {
            let Some(job) = &channel.job else { continue };
            let Job::Download {
                release,
                folder,
                speed,
                ..
            } = job
            else {
                continue;
            };
            let done = release.downloaded(folder);
            let percent = done
                .saturating_mul(100)
                .checked_div(release.bytes)
                .unwrap_or(0)
                .min(100);
            let info = speed.borrow_mut().sample(done, release.bytes);
            downloads += 1;
            sum += percent;
            if let Some(Meter {
                bar: meter,
                caption,
                pause: button,
                details,
            }) = self.meters.borrow().get(kind)
            {
                details.set_text(&info);
                meter.set_fraction(percent as f64 / 100.);
                if percent >= 100 {
                    caption.set_text("校验与解压");
                    button.set_sensitive(false)
                } else if !button.is_sensitive() {
                    caption.set_text("正在暂停")
                } else {
                    caption.set_text(&format!("{percent}%"))
                }
            }
        }
        if let Some(b) = self.badge.borrow().as_ref().and_then(|p| p.upgrade()) {
            b.set_visible(pending > 0);
            if let Some(average) = sum.checked_div(downloads) {
                b.set_text(&format!("{average}%"));
                b.set_tooltip_text(Some(&format!("{downloads} 项下载或安装任务")))
            } else {
                b.set_text(&format!("{pending}"));
                b.set_tooltip_text(Some("检查更新中"))
            }
        }
    }
}
fn size(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / 1048576.)
}
fn stamp(name: &str, family: Family) -> Label {
    let label = txt(name, "runtime-mark");
    label.set_xalign(0.5);
    label.set_valign(Align::Center);
    label.set_size_request(42, 42);
    label.add_css_class(match family {
        Family::Proton => "proton-mark",
        Family::Wine => "wine-mark",
        Family::Umu => "umu-mark",
    });
    label
}
fn mark(k: Kind) -> Label {
    let name = match k {
        Kind::Local => "PC",
        Kind::Ge => "GE",
        Kind::UmuProton => "UM",
        Kind::Dw => "DW",
        Kind::Em => "EM",
        Kind::Cachy => "CA",
        Kind::Wineland => "WL",
        Kind::Rtsp => "RT",
        Kind::Wine => "W",
        Kind::Staging => "ST",
        Kind::WineTkg => "TK",
        Kind::WineProton => "WP",
        Kind::Umu => "U",
    };
    stamp(name, k.family())
}
fn line() -> (Row, Row) {
    let card = area(V, 0, "runtime-line");
    let row = h(12);
    margins(&row, 15, 12);
    card.append(&row);
    card.set_margin_bottom(8);
    (card, row)
}
fn action(text: &str, style: &str) -> Button {
    let b = btn("", text, style, 0);
    b.set_valign(Align::Center);
    b
}
fn heading(name: &str, detail: &str) -> Row {
    let col = v(4);
    col.set_hexpand(true);
    col.set_valign(Align::Center);
    let title = one(name, "h3");
    title.set_tooltip_text(Some(name));
    col.append(&title);
    let note = one(detail, "small");
    note.set_tooltip_text(Some(detail));
    col.append(&note);
    col
}
// The selected version fits a narrow game-library window. The opened
// list needs room for complete build identifiers and installation hints.
fn version_factory(list: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let label = txt("", "");
        if !list {
            label.set_width_chars(22);
            label.set_max_width_chars(24);
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        }
        item.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&label))
    });
    factory.connect_bind(move |_, item| {
        let li = item.downcast_ref::<gtk::ListItem>().unwrap();
        let data = li.item().and_downcast::<gtk::StringObject>().unwrap();
        let label = li.child().and_downcast::<Label>().unwrap();
        let text = data.string();
        let value = if list {
            &text[..]
        } else {
            text.split("  ·  ").next().unwrap_or_default()
        };
        label.set_text(value);
    });
    factory
}
impl Ui {
    pub(super) fn runtime_nav(self: &App) -> Button {
        let b = Button::new();
        b.add_css_class("nav");
        let active = self.tab.get() == PAGE;
        if active {
            b.add_css_class("selected")
        }
        let row = h(12);
        row.append(&icon("rocket", 19, if active { 1 } else { 0 }));
        row.append(&txt("运行环境", ""));
        row.append(&space());
        let badge = txt("", "runtime-count");
        badge.set_valign(Align::Center);
        self.runtimes.badge.replace(Some(badge.downgrade()));
        row.append(&badge);
        b.set_child(Some(&row));
        self.runtimes.tick();
        let app = self.clone();
        b.connect_clicked(move |_| app.open_runtimes());
        b
    }
    pub(super) fn open_runtimes(self: &App) {
        self.runtimes.removing.take();
        self.tab.set(PAGE);
        self.search.set_text("");
        self.reset()
    }
    fn runtime_changed(self: &App) {
        if self.tab.get() == PAGE {
            self.render()
        } else {
            self.runtimes.tick()
        }
    }
    // Coalesce bursts of network results. Keep the user's version picker
    // open when an unrelated branch finishes checking or downloading.
    fn runtime_finished(self: &App) {
        self.runtimes.tick();
        if self.tab.get() != PAGE || self.runtimes.refresh_scheduled.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(180), move || {
            let Some(ui) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if ui.tab.get() == PAGE
                && gtk::prelude::RootExt::focus(&ui.win)
                    .is_some_and(|widget| widget.ancestor(gtk::Popover::static_type()).is_some())
            {
                return glib::ControlFlow::Continue;
            }
            ui.runtimes.refresh_scheduled.set(false);
            ui.runtime_changed();
            glib::ControlFlow::Break
        });
    }
    fn select_runtime_section(self: &App, s: Section) {
        self.runtimes.section.set(s);
        self.runtimes.expanded.take();
        self.runtimes.removing.take();
        self.search.set_text("");
        self.reset()
    }
    fn check_updates(self: &App, only: Option<Kind>) {
        let mut work: HashMap<&'static str, Vec<Kind>> = HashMap::new();
        {
            let mut tracks = self.runtimes.tracks.borrow_mut();
            for k in ALL {
                if only.is_some_and(|one| one != k) {
                    continue;
                }
                let c = tracks.entry(k).or_default();
                if c.job.is_some() {
                    continue;
                }
                c.result = None;
                c.job = Some(Job::Check);
                work.entry(k.repo()).or_default().push(k);
            }
        }
        self.runtime_changed();
        for group in work.into_values() {
            let ui = self.clone();
            let kind = group[0];
            glib::spawn_future_local(async move {
                let result = gio::spawn_blocking(move || kind.fetch())
                    .await
                    .unwrap_or_else(|_| Err("检查任务已中止".into()));
                {
                    let mut tracks = ui.runtimes.tracks.borrow_mut();
                    for kind in group {
                        let c = tracks.entry(kind).or_default();
                        c.job = None;
                        match result
                            .as_ref()
                            .map_err(Clone::clone)
                            .and_then(|docs| kind.releases(docs))
                        {
                            Ok(records) => {
                                let was = c
                                    .selection()
                                    .filter(|_| c.selected != 0)
                                    .map(|r| r.label.clone());
                                c.selected = was
                                    .and_then(|last| records.iter().position(|r| r.label == last))
                                    .unwrap_or(0);
                                c.result =
                                    Some(Ok(format!("已检查 · 可选 {} 个版本", records.len())));
                                c.versions = records
                            }
                            Err(e) => c.result = Some(Err(e)),
                        }
                    }
                }
                ui.runtime_finished()
            });
        }
    }
    fn download(self: &App, kind: Kind) {
        let stop = Arc::new(AtomicBool::new(false));
        let root = self.root.clone();
        let connections = self.lib.borrow().config.download_connections;
        let (release, folder) = {
            let mut tracks = self.runtimes.tracks.borrow_mut();
            let c = tracks.entry(kind).or_default();
            if c.job.is_some() {
                return;
            }
            let Some(mut r) = c.selection().cloned() else {
                return;
            };
            if let Err(e) = r.use_source(&self.lib.borrow().config) {
                self.notify(&e);
                return;
            }
            if kind.folder(&root).join(&r.label).exists() {
                self.notify("此版本目录已存在，未重复安装。");
                return;
            }
            let path = r.progress_dir(&root);
            c.job = Some(Job::Download {
                release: r.clone(),
                folder: path.clone(),
                speed: RefCell::new(Speed {
                    at: Instant::now(),
                    bytes: r.downloaded(&path),
                    rate: 0.,
                }),
                stop: stop.clone(),
            });
            c.result = None;
            (r, path)
        };
        self.runtime_changed();
        let ui = self.clone();
        let weak = Rc::downgrade(self);
        let timer = glib::timeout_add_local(Duration::from_millis(350), move || {
            if let Some(app) = weak.upgrade() {
                app.runtimes.tick();
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
        let hold = self.win.application().unwrap().hold();
        glib::spawn_future_local(async move {
            let _hold = hold;
            let label = release.label.clone();
            let res =
                gio::spawn_blocking(move || release.install(&root, &folder, &stop, connections))
                    .await
                    .unwrap_or_else(|_| Err("安装任务异常结束。".into()));
            timer.remove();
            let result = res.map(|_| format!("已安装 {label}"));
            let msg = match &result {
                Ok(s) => s.clone(),
                Err(s) => format!(
                    "{} · {}",
                    kind.name(),
                    s.chars().take(74).collect::<String>()
                ),
            };
            {
                let mut tracks = ui.runtimes.tracks.borrow_mut();
                let c = tracks.entry(kind).or_default();
                c.job = None;
                c.result = Some(result);
            }
            ui.runtime_finished();
            ui.notify(&msg)
        });
    }
    fn default_button(self: &App, item: &Local, defaults: &Choice) -> Button {
        let active = item.is_default(defaults);
        let b = action(
            if active {
                "当前默认"
            } else {
                "设为默认"
            },
            if active { "runtime-default" } else { "" },
        );
        b.set_sensitive(!active);
        let ui = self.clone();
        let item = item.clone();
        b.connect_clicked(move |_| {
            let bin = if item.family == Family::Proton {
                item.path.join("proton")
            } else {
                item.path.clone()
            };
            if !launch::executable(&bin) {
                ui.notify("运行器不可用，请刷新本机列表。");
                return;
            }
            if ui.update(|db| {
                item.family
                    .set(&mut db.config, item.path.to_string_lossy().into_owned())
            }) {
                ui.render();
                ui.notify(&format!(
                    "{} 已设为默认，单独指定版本的游戏保持原设置。",
                    item.label
                ))
            }
        });
        b
    }
    fn download_progress(self: &App, row: &Row, card: &Row, k: Kind, job: &Job) {
        let Job::Download { release, stop, .. } = job else {
            return;
        };
        let meter = gtk::ProgressBar::new();
        meter.set_width_request(118);
        meter.set_valign(Align::Center);
        meter.add_css_class("runtime-progress");
        meter.set_tooltip_text(Some(&format!(
            "{} · {}",
            release.label,
            size(release.bytes)
        )));
        let percent = txt("0%", "status");
        percent.set_width_chars(8);
        percent.set_xalign(0.5);
        let b = action("暂停", "");
        b.set_sensitive(!stop.load(Ordering::Relaxed));
        let stop = stop.clone();
        b.connect_clicked(move |button| {
            stop.store(true, Ordering::Relaxed);
            button.set_sensitive(false)
        });
        row.append(&meter);
        row.append(&percent);
        row.append(&b);
        let details = one("连接中…", "muted");
        details.set_margin_start(70);
        details.set_margin_end(12);
        details.set_margin_bottom(12);
        card.append(&details);
        self.runtimes.meters.borrow_mut().insert(
            k,
            Meter {
                bar: meter,
                caption: percent,
                pause: b,
                details,
            },
        );
    }
    fn channel_row(self: &App, k: Kind, local: &[Local], defaults: &Choice, tasks: bool) {
        let tracks = self.runtimes.tracks.borrow();
        let empty = Channel::default();
        let c = tracks.get(&k).unwrap_or(&empty);
        let (card, row) = line();
        row.append(&mark(k));
        let subtitle = match &c.job {
            Some(Job::Check) => "正在检查发布记录…".to_string(),
            Some(Job::Download { release, .. }) => {
                format!("{}  ·  {}", release.label, size(release.bytes))
            }
            None if tasks => c
                .result
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .cloned()
                .unwrap_or_else(|| "任务未完成".into()),
            None => match c.selection() {
                Some(r) => format!(
                    "{}    ·    {}",
                    k.repo().split('/').next().unwrap_or(""),
                    size(r.bytes)
                ),
                None => k.repo().to_string(),
            },
        };
        let head = heading(k.name(), &subtitle);
        if !tasks && c.job.is_none() && c.result.as_ref().is_some_and(Result::is_ok) {
            let known = c
                .versions
                .iter()
                .position(|r| local.iter().any(|x| x.same_release(k, &r.label)));
            if let Some(pos) = known {
                let marker = txt(
                    if pos == 0 {
                        "已装最新"
                    } else {
                        "有新版本"
                    },
                    if pos == 0 { "small" } else { "status" },
                );
                marker.set_tooltip_text(Some(&format!(
                    "本机 {}\n上游 {}",
                    c.versions[pos].label, c.versions[0].label
                )));
                let title_row = h(7);
                let title = txt(k.name(), "h3");
                title.set_ellipsize(gtk::pango::EllipsizeMode::End);
                title.set_max_width_chars(17);
                title_row.append(&title);
                title_row.append(&marker);
                if let Some(first) = head.first_child() {
                    head.remove(&first)
                }
                head.prepend(&title_row);
            }
        }
        head.set_tooltip_text(Some(k.repo()));
        row.append(&head);
        match &c.job {
            Some(Job::Check) => {
                let spinner = gtk::Spinner::new();
                spinner.start();
                row.append(&spinner);
                row.append(&txt("检查中", "small"))
            }
            Some(job) => self.download_progress(&row, &card, k, job),
            None => {
                let ui = self.clone();
                let check = action(
                    if c.result.as_ref().is_some_and(Result::is_err) {
                        "重新检查"
                    } else {
                        "检查更新"
                    },
                    "",
                );
                check.connect_clicked(move |_| ui.check_updates(Some(k)));
                if let Some(release) = c.selection() {
                    let matching = local
                        .iter()
                        .find(|x| x.owned == Some(k) && x.label == release.label);
                    let external = local
                        .iter()
                        .any(|x| x.owned.is_none() && x.same_release(k, &release.label));
                    if !tasks {
                        let labels = c
                            .versions
                            .iter()
                            .enumerate()
                            .map(|(n, r)| {
                                let note = if local.iter().any(|x| x.same_release(k, &r.label)) {
                                    "  ·  已安装"
                                } else if n == 0 {
                                    "  ·  最新"
                                } else {
                                    ""
                                };
                                format!("{}{note}", r.label)
                            })
                            .collect::<Vec<_>>();
                        let dd = gtk::DropDown::from_strings(
                            &labels.iter().map(String::as_str).collect::<Vec<_>>(),
                        );
                        dd.set_valign(Align::Center);
                        dd.set_selected(c.selected as u32);
                        dd.set_tooltip_text(Some(&format!(
                            "选择版本 · {}\n{}",
                            release.label,
                            k.repo()
                        )));
                        dd.set_factory(Some(&version_factory(false)));
                        dd.set_list_factory(Some(&version_factory(true)));
                        let ui = self.clone();
                        dd.connect_selected_notify(move |d| {
                            let n = d.selected() as usize;
                            {
                                let mut tracks = ui.runtimes.tracks.borrow_mut();
                                let c = tracks.entry(k).or_default();
                                if n >= c.versions.len() || n == c.selected {
                                    return;
                                }
                                c.selected = n;
                            }
                            let app = ui.clone();
                            glib::idle_add_local_once(move || app.runtime_changed());
                        });
                        row.append(&dd)
                    }
                    let cached = release.downloaded(&release.progress_dir(&self.root));
                    if cached > 0 {
                        let cache = h(8);
                        cache.set_margin_start(70);
                        cache.set_margin_end(14);
                        cache.set_margin_bottom(10);
                        cache.append(&one(
                            &format!("已下载 {} / {}", size(cached), size(release.bytes)),
                            "muted",
                        ));
                        let clear = action("清除缓存", "flat");
                        let ui = self.clone();
                        let version = release.clone();
                        clear.connect_clicked(move |_| {
                            if ui
                                .runtimes
                                .tracks
                                .borrow()
                                .get(&k)
                                .is_some_and(|c| c.job.is_some())
                            {
                                return;
                            }
                            if let Err(e) = version.discard(&ui.root) {
                                ui.notify(&e);
                                return;
                            }
                            if let Some(c) = ui.runtimes.tracks.borrow_mut().get_mut(&k) {
                                c.result = Some(Ok("下载缓存已清除".into()))
                            }
                            ui.runtime_changed()
                        });
                        cache.append(&clear);
                        card.append(&cache)
                    }
                    if let Some(item) = matching {
                        row.append(&self.default_button(item, defaults));
                    } else if tasks && c.result.as_ref().is_some_and(Result::is_ok) {
                        let go = action("查看版本", "");
                        let app = self.clone();
                        go.connect_clicked(move |_| {
                            app.select_runtime_section(Section::Catalogue);
                            app.search.set_text(k.name())
                        });
                        row.append(&go);
                    } else {
                        let install = action(
                            if cached > 0 {
                                "继续下载"
                            } else if external {
                                "另装一份"
                            } else {
                                "下载安装"
                            },
                            "chosen",
                        );
                        if external {
                            install.set_tooltip_text(Some(
                                "其他软件已有同名版本。此操作会在星屿目录单独安装。",
                            ))
                        }
                        let app = self.clone();
                        install.connect_clicked(move |_| app.download(k));
                        row.append(&install);
                    }
                    let repeat = tool("history", "重新检查此分支", 0);
                    repeat.set_valign(Align::Center);
                    let app = self.clone();
                    repeat.connect_clicked(move |_| app.check_updates(Some(k)));
                    row.append(&repeat);
                } else {
                    row.append(&check)
                }
                if let Some(Err(e)) = &c.result {
                    let msg = wrapped(
                        e,
                        if e.contains("取消") || e.contains("暂停") {
                            "muted"
                        } else {
                            "error"
                        },
                    );
                    msg.set_margin_start(70);
                    msg.set_margin_bottom(10);
                    msg.set_margin_end(14);
                    card.append(&msg)
                }
            }
        }
        self.body.append(&card);
    }
    fn local_row(self: &App, db: &Library, item: &Local, defaults: &Choice) {
        let (card, row) = line();
        let usage = item.usage(db, defaults, &self.runtimes.live.borrow());
        let expanded = self.runtimes.expanded.borrow().as_ref() == Some(&item.path);
        let mark_text = match item.family {
            Family::Proton => "P",
            Family::Wine => "W",
            Family::Umu => "U",
        };
        row.append(&stamp(mark_text, item.family));
        let detail = if usage.games.is_empty() {
            format!("{}   ·   暂无游戏使用", item.source)
        } else {
            format!(
                "{}   ·   {} 款游戏跟随默认，{} 款单独指定",
                item.source,
                usage.games.len() - usage.pinned,
                usage.pinned
            )
        };
        row.append(&heading(&item.label, &detail));
        row.append(&self.default_button(item, defaults));
        let toggle = action(if expanded { "收起" } else { "详情" }, "");
        let ui = self.clone();
        let path = item.path.clone();
        toggle.connect_clicked(move |_| {
            ui.runtimes
                .expanded
                .replace((!expanded).then(|| path.clone()));
            ui.runtimes.removing.take();
            ui.render()
        });
        row.append(&toggle);
        if expanded {
            let info = v(9);
            margins(&info, 16, 14);
            info.set_margin_top(0);
            info.append(&gtk::Separator::new(H));
            let path = wrapped(&item.path.to_string_lossy(), "sub");
            path.set_selectable(true);
            info.append(&path);
            if !usage.games.is_empty() {
                let games = wrapped(
                    &format!("使用中的游戏  ·  {}", usage.games.join("、")),
                    "muted",
                );
                games.set_selectable(true);
                info.append(&games)
            }
            if usage.protected + usage.running > 0 {
                info.append(&wrapped(
                    &format!(
                        "配置、旧版或上次成功记录引用 {} 次，当前运行 {} 个会话。",
                        usage.protected, usage.running
                    ),
                    "muted",
                ))
            }
            let options = h(10);
            let open = action("打开目录", "");
            let folder = if item.family == Family::Proton {
                item.path.as_path()
            } else {
                item.path.parent().unwrap_or(&item.path)
            }
            .to_owned();
            let ui = self.clone();
            open.connect_clicked(move |_| {
                if let Err(e) = dialogs::reveal(&folder) {
                    ui.notify(&e)
                }
            });
            options.append(&open);
            options.append(&space());
            if item.owned.is_none() {
                options.append(&txt("由外部管理", "small"))
            } else if usage.blocked() {
                options.append(&txt("仍有引用，暂不可移除", "small"))
            } else if self.runtimes.removing.borrow().as_ref() == Some(&item.path) {
                let cancel = action("取消", "");
                let ui = self.clone();
                cancel.connect_clicked(move |_| {
                    ui.runtimes.removing.take();
                    ui.render()
                });
                options.append(&cancel);
                let confirm = action("确认移至回收站", "danger");
                let ui = self.clone();
                let item = item.clone();
                confirm.connect_clicked(move |_| {
                    let result = item
                        .removable_dir(&ui.root, &ui.lib.borrow(), &ui.runtimes.live.borrow())
                        .and_then(|dir| {
                            gio::File::for_path(dir)
                                .trash(gio::Cancellable::NONE)
                                .map_err(err)
                        });
                    ui.runtimes.removing.take();
                    ui.render();
                    match result {
                        Ok(()) => ui.notify("已移至回收站。"),
                        Err(e) => ui.notify(&e),
                    }
                });
                options.append(&confirm)
            } else {
                let remove = action("移除版本", "danger");
                let ui = self.clone();
                let path = item.path.clone();
                remove.connect_clicked(move |_| {
                    ui.runtimes.removing.replace(Some(path.clone()));
                    ui.render()
                });
                options.append(&remove)
            }
            info.append(&options);
            card.append(&info)
        }
        self.body.append(&card)
    }
    pub(super) fn runtime_page(self: &App, db: &Library, query: &str) {
        let local = inventory::discover(&self.root, db);
        let defaults = Choice::defaults(&db.config);
        let section = self.runtimes.section.get();
        let tracks = self.runtimes.tracks.borrow();
        let checking = tracks.values().any(|c| matches!(c.job, Some(Job::Check)));
        let pending = tracks.values().filter(|c| c.job.is_some()).count();
        let head = h(10);
        head.append(&txt("运行环境", "h1"));
        head.append(&space());
        self.runtime_sources(&head, db);
        let refresh = action("刷新本机", "");
        let ui = self.clone();
        refresh.connect_clicked(move |_| {
            ui.render();
            ui.notify("本机运行环境已刷新。")
        });
        head.append(&refresh);
        let check = action(
            if checking {
                "检查中…"
            } else {
                "检查全部更新"
            },
            "primary",
        );
        check.set_sensitive(!checking);
        let ui = self.clone();
        check.connect_clicked(move |_| {
            if ui.runtimes.section.get() == Section::Installed {
                ui.select_runtime_section(Section::Tasks)
            }
            ui.check_updates(None)
        });
        head.append(&check);
        self.body.append(&head);
        let cards = h(12);
        cards.set_homogeneous(true);
        cards.set_margin_top(17);
        cards.set_margin_bottom(18);
        for (f, ic, color, title) in [
            (Family::Proton, "proton", 4, "默认 Proton"),
            (Family::Wine, "wine", 3, "默认 Wine"),
            (Family::Umu, "rocket", 1, "启动工具 · UMU"),
        ] {
            let card = area(V, 0, "well");
            let inner = v(6);
            margins(&inner, 14, 12);
            let line = h(7);
            line.append(&icon(ic, 17, color));
            line.append(&txt(title, "muted"));
            inner.append(&line);
            let path = defaults.get(f);
            let installed = local
                .iter()
                .find(|x| x.family == f && x.is_default(&defaults));
            let name = installed.map_or_else(
                || {
                    if f.configured(&db.config).is_empty() {
                        "未检测到"
                    } else {
                        "指定路径不可用"
                    }
                },
                |x| x.label.as_str(),
            );
            let label = one(name.trim_end_matches("-x86_64"), "h2");
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            inner.append(&label);
            if !path.is_empty() {
                card.set_tooltip_text(Some(path))
            }
            card.append(&inner);
            cards.append(&card)
        }
        self.body.append(&cards);
        let tabs = h(8);
        for (tab, text) in [
            (Section::Catalogue, "下载与更新".into()),
            (Section::Installed, format!("本机已安装  {}", local.len())),
            (
                Section::Tasks,
                if pending > 0 {
                    format!("任务  {pending}")
                } else {
                    "任务".into()
                },
            ),
        ] {
            let b = action(&text, if tab == section { "chosen" } else { "flat" });
            let ui = self.clone();
            b.connect_clicked(move |_| ui.select_runtime_section(tab));
            tabs.append(&b)
        }
        if section == Section::Catalogue {
            tabs.append(&space());
            tabs.append(&txt("每项下载", "muted"));
            let control = gtk::DropDown::from_strings(&["1 个连接", "2 个连接", "4 个连接"]);
            control.set_selected(db.config.download_connections as u32);
            control.set_tooltip_text(Some(
                "设置每个安装包的最大并行连接数。已开始的任务可暂停后继续以应用新设置。",
            ));
            let ui = self.clone();
            control.connect_selected_notify(move |d| {
                let Some(&limit) = [Connections::One, Connections::Two, Connections::Four]
                    .get(d.selected() as usize)
                else {
                    return;
                };
                let old = ui.lib.borrow().config.download_connections;
                if old != limit {
                    if ui.update(|db| db.config.download_connections = limit) {
                        ui.notify("已保存。正在下载的任务暂停再继续后生效。")
                    } else {
                        d.set_selected(old as u32)
                    }
                }
            });
            tabs.append(&control);
        }
        self.body.append(&tabs);
        if let Some(result) = self.runtimes.imported.borrow().as_ref() {
            let label = match result {
                Ok(msg) => wrapped(msg, "status"),
                Err(msg) => wrapped(msg, "error"),
            };
            label.set_margin_top(10);
            label.set_selectable(true);
            self.body.append(&label)
        }
        let intro = match section {
            Section::Catalogue => {
                "检查更新后可选择历史版本。下载在后台继续，安装后可手动设为默认。"
            }
            Section::Installed => {
                "更改默认版本只影响跟随默认设置的游戏。展开详情可查看路径和引用情况。"
            }
            Section::Tasks => "显示本次打开星屿后，各分支最近一次检查或安装的结果。",
        };
        let hint = wrapped(intro, "muted");
        hint.set_margin_top(11);
        hint.set_margin_bottom(4);
        self.body.append(&hint);
        let mut count = 0;
        if section == Section::Tasks {
            let mut jobs: Vec<_> = ALL
                .into_iter()
                .filter(|k| {
                    tracks
                        .get(k)
                        .is_some_and(|c| c.job.is_some() || c.result.is_some())
                })
                .collect();
            jobs.sort_by_key(|k| tracks[k].job.is_none());
            let spacer = v(0);
            spacer.set_height_request(12);
            self.body.append(&spacer);
            for k in jobs {
                if matches_query(k, tracks.get(&k), query) {
                    self.channel_row(k, &local, &defaults, true);
                    count += 1
                }
            }
        } else {
            for f in [Family::Proton, Family::Wine, Family::Umu] {
                let kinds: Vec<_> = ALL
                    .into_iter()
                    .filter(|k| k.family() == f && matches_query(*k, tracks.get(k), query))
                    .collect();
                let entries: Vec<_> = local
                    .iter()
                    .filter(|x| {
                        x.family == f
                            && format!(
                                "{} {} {} {}",
                                x.label,
                                x.source,
                                x.path.display(),
                                f.title()
                            )
                            .to_lowercase()
                            .contains(query)
                    })
                    .collect();
                let n = if section == Section::Installed {
                    entries.len()
                } else {
                    kinds.len()
                };
                if n == 0 {
                    continue;
                }
                count += n;
                let group = h(9);
                group.set_margin_top(14);
                group.set_margin_bottom(10);
                group.append(&txt(f.title(), "h2"));
                group.append(&txt(&n.to_string(), "count"));
                self.body.append(&group);
                if section == Section::Installed {
                    for x in entries {
                        self.local_row(db, x, &defaults)
                    }
                } else {
                    for k in kinds {
                        self.channel_row(k, &local, &defaults, false)
                    }
                }
            }
        }
        if count == 0 {
            let msg = if !query.is_empty() {
                "没有符合搜索条件的运行环境。"
            } else if section == Section::Tasks {
                "还没有任务。可以先检查全部更新。"
            } else {
                "未检测到本机环境。请在「下载与更新」中安装。"
            };
            let empty = txt(msg, "muted");
            empty.set_halign(Align::Center);
            empty.set_margin_top(54);
            self.body.append(&empty)
        }
        self.runtimes.tick()
    }
}
fn matches_query(k: Kind, c: Option<&Channel>, query: &str) -> bool {
    query.is_empty()
        || k.name().to_lowercase().contains(query)
        || k.repo().to_lowercase().contains(query)
        || c.is_some_and(|c| {
            c.versions
                .iter()
                .any(|r| r.label.to_lowercase().contains(query))
        })
}
impl Ui {
    fn runtime_sources(self: &App, head: &Row, db: &Library) {
        use crate::runtimes::offline;
        use dialogs::{buttons, complain, input, parent, window};
        let source = action(
            if db.config.mirror_enabled {
                "镜像加速"
            } else {
                "GitHub 直连"
            },
            "",
        );
        source.set_tooltip_text(Some("下载源设置"));
        let ui = self.clone();
        source.connect_clicked(move |_|{
            let (w,body,foot,error)=window(&ui.win,"下载源设置",530);
            let cfg=ui.lib.borrow().config.clone();
            let choose=gtk::DropDown::from_strings(&["GitHub 直连","自定义镜像"]);
            choose.set_selected(u32::from(cfg.mirror_enabled));
            body.append(&choose);
            let (r,link)=input("镜像加速地址",&cfg.mirror,"https://mirror.example/ 或 https://mirror.example/{url}",None);
            r.set_sensitive(cfg.mirror_enabled);
            body.append(&r);
            body.append(&wrapped("镜像只代理安装包。版本列表和校验值仍来自 GitHub。请输入可信的 HTTPS 前缀，或用 {url} 代表完整下载地址。保存后对新下载及续传生效。","muted"));
            choose.connect_selected_notify(move |d|r.set_sensitive(d.selected()==1));
            let ok=buttons(&foot,"保存下载源");
            let ui=ui.clone();
            ok.connect_clicked(move|b|{
                let enabled=choose.selected()==1;
                let prefix=link.text().trim().to_string();
                if enabled {if let Err(e)=offline::mirrored(&prefix,"https://github.com/owner/repo"){complain(&error,&e);return}}
                if ui.update(|db|{db.config.mirror_enabled=enabled;db.config.mirror=prefix}) {
                    parent(b).close();ui.render();ui.notify("下载源已保存。")
                }
            });
            w.present()
        });
        head.append(&source);
        let button = action(
            if self.runtimes.importing.get() {
                "安装中…"
            } else {
                "导入 Proton"
            },
            "chosen",
        );
        button.set_sensitive(!self.runtimes.importing.get());
        let ui = self.clone();
        button.connect_clicked(move |_|{
            let (w,body,foot,error)=window(&ui.win,"从本地安装 Proton",540);
            let (r,path)=input("运行器压缩包","","选择 .tar.gz、.tar.xz、.tar.zst 等文件",Some(false));
            body.append(&r);
            let (r,sha)=input("SHA-256 · 可选","","可粘贴发布者提供的 64 位校验值",None);
            body.append(&r);
            body.append(&wrapped("仅安装可信来源的运行器。留空时只计算摘要，无法核对来源。安装不会执行包内程序、覆盖同名版本或更改默认设置。","muted"));
            let ok=buttons(&foot,"安装到星屿");
            let ui=ui.clone();
            ok.connect_clicked(move |b|{
                let file=PathBuf::from(path.text().trim());
                if !file.is_absolute()||!file.is_file(){complain(&error,"请选择本地压缩包。");return}
                if ui.runtimes.importing.replace(true){return}
                let sha=sha.text().to_string();
                let ui=ui.clone();
                let root=ui.root.clone();
                parent(b).close();
                ui.runtimes.imported.take();
                ui.render();
                glib::spawn_future_local(async move {
                    let res=gio::spawn_blocking(move||offline::install(&root,&file,&sha)).await.unwrap_or_else(|_|Err("安装任务异常结束。".into()));
                    ui.runtimes.importing.set(false);
                    if res.is_ok() {ui.runtimes.section.set(Section::Installed);ui.notify("已安装本地 Proton，可在本机已安装中设为默认。")}
                    else {ui.notify("本地安装失败，请查看运行环境。")}
                    ui.runtimes.imported.replace(Some(res));
                    if ui.tab.get()==PAGE {ui.search.set_text("");ui.render()}
                });
            });
            w.present()
        });
        head.append(&button);
    }
}
