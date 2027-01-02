//! Who watches a stream: their faces side by side, and everybody by name on hover, as in the
//! header of Discord's call. Your own stream has them on its picture.

use super::{paint_avatar, paint_text_emoji};
use crate::app::RustCord;
use crate::i18n::trf;
use crate::style::{bold_font, icon, icon_font, medium, rgb};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, Sense, Ui, WidgetType};

/// As many faces as Discord's header shows; with more people the last is a number.
const FACES: usize = 5;
pub(super) const FACE: f32 = 24.0;
/// A face lies 2 px over the one before it.
const STEP: f32 = FACE - 2.0;
/// So many names fit the list on hover.
const NAMES: usize = 12;
/// A picture lower than this has room for the number only.
const FACES_FROM: f32 = 130.0;

/// How many of `n` people show their face, and how many are in the number after them.
fn faces(n: usize) -> (usize, usize) {
    match n {
        ..=FACES => (n, 0),
        _ => (FACES - 1, n - (FACES - 1)),
    }
}

pub(super) fn faces_width(n: usize) -> f32 {
    if n == 0 {
        0.0
    } else {
        n.min(FACES) as f32 * STEP + FACE - STEP
    }
}

/// The room what [`RustCord::viewers_on_picture`] paints takes, off the right edge.
pub(super) fn room_on_picture(picture: Rect, n: usize) -> f32 {
    match n {
        0 => 0.0,
        _ if picture.height() >= FACES_FROM => 12.0 + 16.0 + faces_width(n),
        _ => 12.0 + 16.0 + 20.0 + 9.0 * n.to_string().len() as f32,
    }
}

impl RustCord {
    /// The faces of `viewers`, the last one ending at `right`. Returns where they begin.
    pub(super) fn viewer_faces(&self, ui: &mut Ui, id: egui::Id, channel: Id, viewers: &[Id], right: f32, cy: f32) -> f32 {
        if viewers.is_empty() {
            return right;
        }
        let area = Rect::from_min_max(pos2(right - faces_width(viewers.len()), cy - FACE / 2.0), pos2(right, cy + FACE / 2.0));
        self.face_row(ui, area, viewers, Color32::BLACK, (rgb(0x313338), rgb(0xb5bac1)));
        self.viewer_names(ui, id, area, channel, viewers);
        area.left()
    }

    /// The faces of `people` side by side in `area` ([`faces_width`] wide), on a ground of
    /// `behind`. With more than fit, the last one is a number (`more`: its circle and itself).
    pub(super) fn face_row(&self, ui: &Ui, area: Rect, people: &[Id], behind: Color32, more: (Color32, Color32)) {
        let (shown, left) = faces(people.len());
        let place = |i: usize| Rect::from_min_size(area.min + vec2(i as f32 * STEP, 0.0), vec2(FACE, FACE));
        for (i, id) in people.iter().take(shown).enumerate() {
            let face = place(i);
            if i > 0 {
                ui.painter().circle_filled(face.center(), FACE / 2.0 + 1.5, behind);
            }
            self.face(ui, face, *id);
        }
        if left > 0 {
            let at = place(shown).center();
            ui.painter().circle_filled(at, FACE / 2.0 + 1.5, behind);
            ui.painter().circle_filled(at, FACE / 2.0, more.0);
            ui.painter().text(at, Align2::CENTER_CENTER, format!("+{left}"), bold_font(11.0), more.1);
        }
    }

    /// The viewers of your own stream in the bottom right corner of its `picture`: their
    /// faces, or an eye and the number where that is all there's room for.
    pub(crate) fn viewers_on_picture(&self, ui: &mut Ui, picture: Rect, channel: Id, viewers: &[Id]) {
        if viewers.is_empty() {
            return;
        }
        let width = room_on_picture(picture, viewers.len()) - 12.0;
        let back = Rect::from_min_size(picture.right_bottom() - vec2(12.0 + width, 44.0), vec2(width, 32.0));
        ui.painter().rect_filled(back, 8.0, super::call::TAG_BG);
        let id = egui::Id::new(("own_stream_viewers", picture.height() >= FACES_FROM));
        if picture.height() >= FACES_FROM {
            self.viewer_faces(ui, id, channel, viewers, back.right() - 8.0, back.center().y);
            return;
        }
        let p = ui.painter();
        p.text(pos2(back.left() + 16.0, back.center().y), Align2::CENTER_CENTER, icon::EYE, icon_font(16.0), Color32::WHITE);
        p.text(pos2(back.left() + 28.0, back.center().y), Align2::LEFT_CENTER, viewers.len().to_string(), medium(14.0), Color32::WHITE);
        self.viewer_names(ui, id, back, channel, viewers);
    }

    pub(super) fn face(&self, ui: &Ui, at: Rect, id: Id) {
        let user = self.store.users.get(&id);
        paint_avatar(ui, at, user.map(|u| u.avatar_or_default(48)), user.map_or("?", |u| u.display_name()));
    }

    /// Pointing at `area` lists the viewers by name.
    fn viewer_names(&self, ui: &mut Ui, id: egui::Id, area: Rect, channel: Id, viewers: &[Id]) {
        let title = trf("Spectators - {n}", &[("n", &viewers.len())]);
        let resp = ui.interact(area, id, Sense::hover());
        super::a11y(&resp, WidgetType::Label, &title);
        resp.on_hover_ui(|ui| {
            let t = &self.theme;
            let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.set_width(184.0);
            ui.label(egui::RichText::new(title).font(medium(14.0)).color(t.text_normal));
            for id in viewers.iter().take(NAMES) {
                let (row, _) = ui.allocate_exact_size(vec2(184.0, 28.0), Sense::hover());
                self.face(ui, Rect::from_min_size(row.min + vec2(0.0, 2.0), vec2(FACE, FACE)), *id);
                if let Some(user) = self.store.users.get(id) {
                    let name = self.store.name_in(guild, Some(channel), user);
                    let clip = ui.painter_at(row);
                    paint_text_emoji(ui, &clip, pos2(row.left() + 32.0, row.center().y), &name, FontId::proportional(14.0), t.text_normal);
                }
            }
            if let Some(more) = viewers.len().checked_sub(NAMES + 1) {
                ui.label(egui::RichText::new(trf("+ {n} more", &[("n", &(more + 1))])).size(13.0).color(t.text_muted));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_face_makes_room_for_a_number() {
        assert_eq!(faces(1), (1, 0));
        assert_eq!(faces(5), (5, 0));
        // Four faces and "+2", as wide as five faces.
        assert_eq!(faces(6), (4, 2));
        assert_eq!(faces_width(6), faces_width(5));
        assert_eq!(faces_width(0), 0.0);
        assert_eq!(faces_width(1), FACE);
    }
}
