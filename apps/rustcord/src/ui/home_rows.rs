//! The rows above your direct messages: Message Requests, Nitro, Shop and Quests. Each can be
//! hidden, in Settings → Appearance → Layout or with a right click on one of them or on Friends.
//! (Their pages stay among the commands of the Quick Switcher.)

use super::guild_menu::{draw_menu, sub_path_id, Row};
use crate::app::RustCord;
use eframe::egui::{self, Id, Key, Pos2, Response};

/// The rows that show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HomeRows {
    pub requests: bool,
    pub nitro: bool,
    pub shop: bool,
    pub quests: bool,
}

impl Default for HomeRows {
    fn default() -> Self {
        Self { requests: true, nitro: true, shop: true, quests: true }
    }
}

impl HomeRows {
    /// Each row's name, and whether it shows.
    pub(super) fn each(&mut self) -> [(&'static str, &mut bool); 4] {
        [("Message Requests", &mut self.requests), ("Nitro", &mut self.nitro), ("Shop", &mut self.shop), ("Quests", &mut self.quests)]
    }
}

fn menu_id() -> Id {
    Id::new("home_rows_menu")
}

/// A right click on one of the rows opens the menu for all of them.
pub(super) fn on_right_click(row: &Response) {
    if let Some(at) = row.interact_pointer_pos().filter(|_| row.secondary_clicked()) {
        let opened = row.ctx.cumulative_pass_nr();
        row.ctx.data_mut(|d| {
            d.insert_temp(menu_id(), (at, opened));
            d.remove::<Vec<usize>>(sub_path_id());
        });
    }
}

impl RustCord {
    /// That menu, while it's open: a check for every row. It stays open until you click beside it.
    pub(super) fn home_rows_menu(&mut self, ctx: &egui::Context) {
        let Some((at, opened)) = ctx.data(|d| d.get_temp::<(Pos2, u64)>(menu_id())) else { return };
        let mut rows = self.prefs.home_rows;
        let checks: Vec<_> = rows.each().into_iter().enumerate().map(|(act, (label, on))| Row::Check { glyph: None, label: label.into(), on: *on, act }).collect();
        let (mut picked, mut rects) = (None, Vec::new());
        draw_menu(ctx, &self.theme.clone(), menu_id(), at, &checks, 0, &mut picked, &mut rects);
        if let Some(row) = picked {
            let shown: &mut bool = rows.each()[row].1;
            *shown = !*shown;
            self.prefs.home_rows = rows;
            self.save_prefs();
            ctx.request_repaint();
        }
        let outside = ctx.cumulative_pass_nr() > opened + 1
            && ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !rects.iter().any(|r| r.contains(p))));
        if outside || ctx.input(|i| i.key_pressed(Key::Escape)) {
            ctx.data_mut(|d| d.remove::<(Pos2, u64)>(menu_id()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::HomeRows;

    #[test]
    fn a_row_shows_until_it_is_hidden() {
        let mut rows: HomeRows = serde_json::from_str(r#"{"shop":false}"#).unwrap();
        assert_eq!(rows.each().map(|(name, on)| (name, *on)), [("Message Requests", true), ("Nitro", true), ("Shop", false), ("Quests", true)]);
    }
}
