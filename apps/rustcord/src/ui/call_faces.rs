//! Who is in your call, as small pictures between "Voice Connected" and its buttons at the
//! bottom left: everybody but you, and a Stage's speakers only. Discord's own row, which it
//! keeps behind a setting of your account (off until you turn it on).

use super::{a11y, paint_avatar};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::store::{StageRole, VoiceFlags};
use crate::style::{icon, icon_font, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Rect, Sense, Stroke, Ui, WidgetType};

/// The account setting (`debug.rtc_panel_show_voice_states`).
pub(super) const SHOWN: &[u64] = &[9, 1];

const FACE: f32 = 24.0;
/// From one face to the next, across and down.
const STEP: f32 = FACE + 4.0;
/// Between the row and what is over and under it (the buttons have some room of their own).
const ABOVE: f32 = 10.0;
const BELOW: f32 = 3.0;
/// The opened list scrolls from here on.
const MOST: f32 = 132.0;

/// How many faces fit side by side in `width`.
fn columns(width: f32) -> usize {
    (((width + STEP - FACE) / STEP).floor() as usize).max(1)
}

/// How many of `people` the one row shows: with more than fit, the last place is the button's.
fn in_one_row(people: usize, columns: usize) -> usize {
    if people > columns {
        columns.saturating_sub(1).max(1)
    } else {
        people
    }
}

/// How high `places` are, `columns` in each row.
fn height(places: usize, columns: usize) -> f32 {
    places.div_ceil(columns) as f32 * STEP - (STEP - FACE)
}

/// The mark over a face, whether it's red, and what it means. Discord's order: what a
/// moderator did comes first.
fn mark(flags: VoiceFlags, muted_by_you: bool) -> Option<(&'static str, bool, &'static str)> {
    if flags.server_deaf {
        Some((icon::DEAFENED, true, "Server Deafened"))
    } else if flags.deafened {
        Some((icon::DEAFENED, false, "Deafened"))
    } else if flags.server_mute {
        Some((icon::MIC_OFF, true, "Server Muted"))
    } else if muted_by_you {
        Some((icon::MIC_OFF, false, "Muted for me"))
    } else if flags.muted {
        Some((icon::MIC_OFF, false, "Muted"))
    } else {
        None
    }
}

impl RustCord {
    /// The call whose people are shown, if they are.
    fn faces_channel(&self) -> Option<Id> {
        let voice = self.voice.as_ref()?;
        self.account_proto.bool(SHOWN).unwrap_or(false).then_some(voice.channel)
    }

    fn has_face(&self, channel: Id, stage: bool, user: Id) -> bool {
        Some(user) != self.store.me_id() && (!stage || self.store.voice_flags_in(channel, user).stage_role() == StageRole::Speaker)
    }

    /// How much taller the row makes "Voice Connected".
    pub(super) fn call_faces_height(&self) -> f32 {
        let Some(channel) = self.faces_channel() else { return 0.0 };
        let stage = self.is_stage(channel);
        let people = self.store.voice.get(&channel).map_or(0, |all| all.iter().filter(|u| self.has_face(channel, stage, **u)).count());
        if people == 0 {
            return 0.0;
        }
        let columns = self.ctx.data(|d| d.get_temp(columns_id())).unwrap_or(7);
        let open = people > columns && self.voice.as_ref().is_some_and(|v| v.faces_open);
        ABOVE + if open { height(people + 1, columns).min(MOST) } else { FACE } + BELOW
    }

    /// The row gets this much room from now on (asked for its height before it's drawn).
    pub(super) fn call_faces_width(&self, width: f32) {
        let columns = columns(width);
        if self.voice.is_some() && self.ctx.data(|d| d.get_temp(columns_id())) != Some(columns) {
            self.ctx.data_mut(|d| d.insert_temp(columns_id(), columns));
        }
    }

    pub(crate) fn call_faces(&mut self, ui: &mut Ui, t: &Theme) {
        let Some(channel) = self.faces_channel() else { return };
        let stage = self.is_stage(channel);
        let mut people = self.store.voice_order(channel);
        people.retain(|u| self.has_face(channel, stage, *u));
        if people.is_empty() {
            return;
        }
        let columns = columns(ui.available_width());
        let more = people.len() > columns;
        let open = more && self.voice.as_ref().is_some_and(|v| v.faces_open);
        let shown = if open { people.len() } else { in_one_row(people.len(), columns) };
        let places = shown + usize::from(more);
        ui.add_space(ABOVE);
        let size = vec2(ui.available_width(), height(places, columns));
        let (area, _) = ui.allocate_exact_size(vec2(size.x, size.y.min(MOST)), Sense::hover());
        ui.add_space(BELOW);
        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let mut draw = |ui: &mut Ui| {
            let (area, _) = ui.allocate_exact_size(size, Sense::hover());
            let place = |i: usize| Rect::from_min_size(area.min + vec2((i % columns) as f32, (i / columns) as f32) * STEP, vec2(FACE, FACE));
            for (i, user) in people[..shown].iter().enumerate() {
                self.call_face(ui, t, place(i), channel, *user);
            }
            if more && self.faces_button(ui, t, place(shown), open) {
                if let Some(v) = self.voice.as_mut() {
                    v.faces_open = !open;
                }
            }
        };
        if size.y > MOST {
            super::scroll::vertical().id_salt("call_faces").max_height(MOST).show(&mut inside, draw);
        } else {
            draw(&mut inside);
        }
    }

    /// One person: who it is and how they stand on hover, their profile on a click, and
    /// their menu on a right click.
    fn call_face(&mut self, ui: &mut Ui, t: &Theme, at: Rect, channel: Id, id: Id) {
        if !ui.is_rect_visible(at) {
            return;
        }
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let user = self.store.users.get(&id);
        let name = user.map(|u| self.store.name_in(guild, Some(channel), u)).unwrap_or_default();
        let mark = mark(self.store.voice_flags_in(channel, id), self.voice_ui.locally_muted(id));
        let label = match mark {
            Some((_, _, status)) => trf("{name}, {status}", &[("name", &name), ("status", &tr(status))]),
            None => name.clone(),
        };
        let resp = ui.interact(at, egui::Id::new(("call_face", id.0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        a11y(&resp, WidgetType::Button, &label);
        paint_avatar(ui, at, user.map(|u| u.avatar_or_default(48)), if name.is_empty() { "?" } else { &name });
        let p = ui.painter();
        if let Some((glyph, red, _)) = mark {
            p.circle_filled(at.center(), FACE / 2.0, Color32::from_black_alpha(71));
            p.text(at.center(), Align2::CENTER_CENTER, glyph, icon_font(14.0), if red { t.danger } else { Color32::WHITE });
        }
        // (Inside the picture: the next one is only 4 px away.)
        if self.is_speaking(id) {
            super::speaking_ring::circle(p, at.center(), FACE / 2.0 - 2.0, 2.0, 1.0);
        }
        let resp = if label.is_empty() { resp } else { resp.on_hover_text(label) };
        if resp.secondary_clicked() {
            let at = resp.interact_pointer_pos().unwrap_or(at.center());
            self.toggle_voice_menu(super::voice_menu::VoiceMenuKind::User(id, channel), Rect::from_min_size(at, vec2(1.0, 1.0)));
        } else if resp.clicked() {
            if let Some(user) = self.store.users.get(&id).cloned() {
                self.open_profile(user, guild, pos2(ui.max_rect().right() + 16.0, at.top() - 40.0));
            }
        }
    }

    /// Everybody, or back to the one row. Whether it was clicked.
    fn faces_button(&self, ui: &mut Ui, t: &Theme, at: Rect, open: bool) -> bool {
        let label = tr(if open { "Minimize" } else { "Show All Users" });
        let resp = ui.interact(at, egui::Id::new("call_faces_more"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        a11y(&resp, WidgetType::Button, label);
        let p = ui.painter();
        if resp.hovered() {
            p.circle_filled(at.center(), FACE / 2.0, t.bg_hover);
        }
        let line = Stroke::new(1.6_f32, if resp.hovered() { t.interactive_hover } else { t.interactive_normal });
        let c = at.center();
        p.hline(c.x - 5.5..=c.x + 5.5, c.y, line);
        if !open {
            p.vline(c.x, c.y - 5.5..=c.y + 5.5, line);
        }
        resp.on_hover_text(label).clicked()
    }
}

fn columns_id() -> egui::Id {
    egui::Id::new("call_faces_columns")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_place_is_the_buttons_when_not_all_fit() {
        // (The narrowest sidebar's panel, and a wide one's.)
        assert_eq!((columns(236.0), columns(404.0), columns(3.0)), (8, 14, 1));
        assert_eq!((in_one_row(8, 8), in_one_row(9, 8), in_one_row(40, 8)), (8, 7, 7));
        assert_eq!((in_one_row(1, 1), in_one_row(5, 1)), (1, 1));
        // One row, and nine people with the button in two.
        assert_eq!((height(8, 8), height(10, 8)), (FACE, FACE + STEP));
    }

    #[test]
    fn what_a_moderator_did_shows_first() {
        let flags = |server_deaf, deafened, server_mute, muted| VoiceFlags { server_deaf, deafened, server_mute, muted, ..Default::default() };
        let what = |flags, by_you| mark(flags, by_you).map(|(_, red, text)| (red, text));
        assert_eq!(what(flags(true, true, true, true), true), Some((true, "Server Deafened")));
        assert_eq!(what(flags(false, true, true, true), true), Some((false, "Deafened")));
        assert_eq!(what(flags(false, false, true, true), true), Some((true, "Server Muted")));
        assert_eq!(what(flags(false, false, false, true), true), Some((false, "Muted for me")));
        assert_eq!(what(flags(false, false, false, true), false), Some((false, "Muted")));
        assert_eq!(what(VoiceFlags::default(), false), None);
    }
}
