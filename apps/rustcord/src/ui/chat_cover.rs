//! Rencord's HideChatsOnStream: while you share your screen, a cover instead
//! of the chat, until you click Show in it, and again once you open another.
//! Nothing of a covered chat is drawn, nor its messages in the lists that hold
//! some (search results, pins, the inbox). It isn't marked as read either, and
//! its notifications go on without saying what was written.

use crate::app::RustCord;
use crate::i18n::tr;
use crate::style::{bold_font, icon, medium, Theme};
use discord::model::Id;
use eframe::egui::{pos2, vec2, Align2, CentralPanel, Frame, Label, Rect, RichText, Sense, Ui};
use rencord::plugins::hide_chats_on_stream::{CHATS, ID, STREAMER_MODE};

/// Which chats are covered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    All,
    Dms,
}

#[derive(Default)]
pub struct ChatCovers {
    /// You stream, with the plugin on.
    on: Option<Which>,
    /// Where you clicked Show, as long as the chat stays open.
    shown: Vec<Id>,
}

impl ChatCovers {
    fn follow(&mut self, on: Option<Which>, open: &[Option<Id>]) {
        self.on = on;
        self.shown.retain(|ch| on.is_some() && open.contains(&Some(*ch)));
    }

    fn covers(&self, ch: Id, dm: bool) -> bool {
        self.on.is_some_and(|which| which == Which::All || dm) && !self.shown.contains(&ch)
    }
}

impl RustCord {
    /// Once a frame.
    pub fn chat_covers_tick(&mut self) {
        let on = self.rencord.enabled(ID).and_then(|plugin| {
            let streams = self.go_live.is_some() || (self.prefs.streaming() && plugin.settings.bool(STREAMER_MODE));
            streams.then(|| if plugin.settings.text(CHATS) == "dms" { Which::Dms } else { Which::All })
        });
        // (A call in its own window has its chat there.)
        let call = self.voice.as_ref().filter(|_| self.call_popout.is_some()).map(|v| v.channel);
        let open = [self.current_channel, self.split_thread(), call, self.overlay_chat_channel()];
        self.covers.follow(on, &open);
    }

    pub fn chat_covered(&self, ch: Id) -> bool {
        self.covers.covers(ch, self.store.channels.get(&ch).is_none_or(|c| c.guild_id.is_none()))
    }

    /// "Show" was clicked for this chat.
    pub(crate) fn uncover_chat(&mut self, ch: Id) {
        self.covers.shown.push(ch);
    }

    /// The cover, in all the room the chat would have.
    pub(super) fn chat_cover_ui(&mut self, ui: &mut Ui, t: &Theme, ch: Id) {
        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(16.0)).show_inside(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 100.0).max(0.0));
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                super::paint_icon(ui.painter(), r, icon::EYE_SLASH, t.text_muted);
                ui.add_space(12.0);
                ui.add(Label::new(RichText::new(tr("Hidden while you stream")).font(bold_font(20.0)).color(t.header_primary)).wrap());
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(tr("Click Show to see this chat until you open another one.")).size(14.0).color(t.text_muted)).wrap());
                ui.add_space(16.0);
                if super::button::Button::primary("Show").show(ui, t).clicked() {
                    self.uncover_chat(ch);
                }
            });
        });
    }
}

/// What a list shows for a message of a covered chat.
pub(super) fn covered_message(ui: &mut Ui, t: &Theme) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    super::paint_icon(ui.painter(), Rect::from_center_size(pos2(row.left() + 36.0, row.center().y), vec2(24.0, 24.0)), icon::EYE_SLASH, t.text_muted);
    ui.painter().text(pos2(row.left() + 72.0, row.center().y), Align2::LEFT_CENTER, tr("Hidden while you stream"), medium(14.0), t.text_muted);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_shows_until_you_open_another() {
        let (chat, other) = (Id(1), Id(2));
        let mut covers = ChatCovers::default();
        assert!(!covers.covers(chat, true));
        covers.follow(Some(Which::All), &[Some(chat), None]);
        assert!(covers.covers(chat, true) && covers.covers(chat, false));
        covers.shown.push(chat);
        covers.follow(Some(Which::All), &[Some(chat), None]);
        assert!(!covers.covers(chat, false) && covers.covers(other, false));
        // Gone to another and back.
        covers.follow(Some(Which::All), &[Some(other), None]);
        covers.follow(Some(Which::All), &[Some(chat), None]);
        assert!(covers.covers(chat, false));
        // The stream ends: nothing is covered, and the next one starts afresh.
        covers.shown.push(chat);
        covers.follow(None, &[Some(chat), None]);
        assert!(!covers.covers(other, false));
        covers.follow(Some(Which::All), &[Some(chat), None]);
        assert!(covers.covers(chat, false));
    }

    #[test]
    fn servers_stay_open_when_only_dms_are_covered() {
        let mut covers = ChatCovers::default();
        covers.follow(Some(Which::Dms), &[]);
        assert!(covers.covers(Id(1), true) && !covers.covers(Id(2), false));
    }
}
