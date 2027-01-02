//! Keep the current library viewport independent of the selected or running game.
use super::*;
use std::collections::HashMap;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq)]
struct View {
    tab: usize,
    order: u32,
    list: bool,
    query: String,
    facet: Option<(bool, String)>,
}

struct Tile {
    row: Row,
    action: Button,
    details: Option<Label>,
}

#[derive(Default)]
pub(super) struct Browser {
    view: Option<View>,
    // Only unfiltered categories are remembered between visits. Never persist
    // searches or scroll offsets to the game database.
    offsets: HashMap<(usize, u32, bool), f64>,
    pending: Option<f64>,
    return_to: Option<f64>,
    shortcut: Button,
    tiles: HashMap<String, Tile>,
    hero: Option<(String, gtk::Overlay)>,
}

impl View {
    fn key(&self) -> Option<(usize, u32, bool)> {
        (self.tab < TABS.len() && self.query.is_empty() && self.facet.is_none())
            .then_some((self.tab, self.order, self.list))
    }
}

impl Ui {
    pub(super) fn track_viewport(self: &App) {
        let weak = Rc::downgrade(self);
        self.sc.vadjustment().connect_changed(move |adj| {
            let Some(ui) = weak.upgrade() else { return };
            // Returning from a shorter page can only restore the offset after
            // GTK allocates the library and publishes its new scroll range.
            let pending = ui.browser.borrow_mut().pending.take();
            if let Some(value) = pending {
                adj.set_value(value);
            }
        });
    }

    pub(super) fn begin_page(&self, db: &Library, query: &str, reset: bool) {
        let tab = self.tab.get();
        let next = View {
            tab,
            order: if tab == 2 { 2 } else { db.order },
            list: db.list,
            query: query.to_owned(),
            facet: self.facet.borrow().clone(),
        };
        let adj = self.sc.vadjustment();
        let mut state = self.browser.borrow_mut();
        let current = state.pending.take().unwrap_or_else(|| adj.value());
        let previous = state.view.take();
        if let Some(key) = previous.as_ref().and_then(View::key) {
            state.offsets.insert(key, current);
        }
        let same = previous.as_ref() == Some(&next);
        let value = if same {
            if reset {
                0.
            } else {
                current
            }
        } else {
            next.key()
                .and_then(|key| state.offsets.get(&key).copied())
                .unwrap_or(0.)
        };
        if !same || reset {
            state.return_to = None;
        }
        state.view = Some(next);
        state.tiles.clear();
        state.hero = None;
        if value > adj.upper() - adj.page_size() {
            state.pending = Some(value);
        }
        drop(state);
        if (adj.value() - value).abs() > 0.01 {
            adj.set_value(value);
        }
        self.update_shortcut();
    }

    pub(super) fn browse_shortcut(self: &App) -> Button {
        let button = self.browser.borrow().shortcut.clone();
        button.set_visible(false);
        button.set_valign(Align::Center);
        button.set_margin_end(12);
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            let Some(ui) = weak.upgrade() else { return };
            let adj = ui.sc.vadjustment();
            let target = {
                let mut state = ui.browser.borrow_mut();
                if let Some(y) = state.return_to.take() {
                    y
                } else {
                    state.return_to = Some(adj.value());
                    0.
                }
            };
            adj.set_value(target);
        });
        let weak = Rc::downgrade(self);
        self.sc.vadjustment().connect_value_changed(move |_| {
            if let Some(ui) = weak.upgrade() {
                ui.update_shortcut();
            }
        });
        button
    }

    fn update_shortcut(&self) {
        let y = self.sc.vadjustment().value();
        let mut state = self.browser.borrow_mut();
        if y > 0. {
            state.return_to = None;
        }
        let back = state.return_to.is_some();
        let button = state.shortcut.clone();
        drop(state);
        let visible = self.tab.get() < TABS.len() && (back || y >= 200.);
        button.set_visible(visible);
        if !visible {
            return;
        }
        let (symbol, label, tip) = if back {
            ("go-down-symbolic", "返回原位", "返回浏览位置")
        } else {
            ("go-up-symbolic", "查看详情", "查看顶部详情")
        };
        if button.tooltip_text().as_deref() == Some(tip) {
            return;
        }
        let row = h(6);
        row.append(&gtk::Image::from_icon_name(symbol));
        if self.win.width() >= 1000 {
            row.append(&txt(label, ""));
        }
        button.set_child(Some(&row));
        button.set_tooltip_text(Some(tip));
        button.update_property(&[gtk::accessible::Property::Label(tip)]);
    }

    pub(super) fn register_tile(
        &self,
        g: &Game,
        row: &Row,
        action: Button,
        details: Option<Label>,
    ) {
        if *self.active.borrow() == g.id {
            row.add_css_class("on");
        }
        self.browser.borrow_mut().tiles.insert(
            g.id.clone(),
            Tile {
                row: row.clone(),
                action,
                details,
            },
        );
    }

    pub(super) fn show_hero(self: &App, game: &Game) {
        let old = self.browser.borrow_mut().hero.take();
        if let Some((_, widget)) = old {
            self.body.remove(&widget);
        }
        let widget = self.hero(Some(game));
        self.body.prepend(&widget);
        self.browser.borrow_mut().hero = Some((game.id.clone(), widget));
    }

    pub(super) fn select_game(self: &App, id: &str) {
        let previous = self.active.replace(id.to_owned());
        let state = self.browser.borrow();
        if let Some(tile) = state.tiles.get(&previous) {
            tile.row.remove_css_class("on");
        }
        let Some(tile) = state.tiles.get(id) else {
            return;
        };
        tile.row.add_css_class("on");
        let action = tile.action.clone();
        drop(state);
        if let Some(game) = self.lib.borrow().games.iter().find(|g| g.id == id) {
            self.paint_action(&action, game, true);
            self.show_hero(game);
        }
    }

    // Refresh the affected tile and header only. A time-based sort may
    // also change the position of this game, so keep those lists sorted.
    pub(super) fn refresh_game(self: &App, id: &str, metadata_changed: bool) {
        let db = self.lib.borrow();
        let tab = self.tab.get();
        if tab >= TABS.len() || (metadata_changed && (tab == 2 || matches!(db.order, 2 | 3))) {
            drop(db);
            self.render();
            return;
        }
        if metadata_changed {
            self.sidebar(&db);
        }
        let Some(game) = db.games.iter().find(|g| g.id == id) else {
            return;
        };
        let state = self.browser.borrow();
        let Some(tile) = state.tiles.get(id) else {
            return;
        };
        let action = tile.action.clone();
        let details = tile.details.clone();
        let selected = state.hero.as_ref().is_some_and(|(key, _)| key == id);
        drop(state);
        self.paint_action(&action, game, true);
        if let Some(details) = details {
            details.set_text(&Self::list_details(game));
        }
        if selected {
            self.show_hero(game);
        }
    }
}
