//! The RustCord team's message (see `crate::team_message`): an orange bar across the top, in the
//! place of Discord's notices, and, on the PC that can send one, Settings → Team Messages.

use super::button::{Alert, Button};
use super::select::{self, Select};
use super::settings::{heading, note, subheading};
use super::voice_notice::{notice_dismiss, notice_row, HEIGHT};
use crate::app::{RustCord, Screen};
use crate::i18n::{tr, trf};
use crate::style::{bold_font, medium, Theme};
use crate::team_message::send::{stay, Progress, TIMES};
use crate::team_message::{check, now, Refused, MAX_CHARS};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, pos2, vec2, Align, Color32, FontId, Frame, Layout, Margin, Order, RichText, Stroke, TextEdit, TextFormat, TopBottomPanel, Ui};

/// The orange of RustCord's logo.
const ORANGE: Color32 = Color32::from_rgb(0xf7, 0x4c, 0x00);
/// The text's tallest: the longest message in the narrowest window needs fewer.
const MAX_ROWS: usize = 8;

/// The bar with `text`, as tall as the text needs. True when its ✕ was clicked.
///
/// RustCord puts "RustCord team message:" in front itself. The text is painted as it is: nothing
/// looks for links, mentions, markdown or emoji in it, and it can't be clicked.
fn bar(ctx: &egui::Context, t: &Theme, text: &str) -> bool {
    let format = |font_id| TextFormat { font_id, color: Color32::WHITE, ..Default::default() };
    let mut job = LayoutJob::default();
    job.append(tr("RustCord team message:"), 0.0, format(bold_font(14.0)));
    job.append(text, 6.0, format(medium(14.0)));
    job.halign = Align::Center;
    // (As far from the left edge as the ✕ keeps it from the right one.)
    job.wrap = TextWrapping { max_width: (ctx.available_rect().width() - 80.0).max(80.0), max_rows: MAX_ROWS, ..Default::default() };
    let spoken = job.text.clone();
    let text = ctx.fonts(|f| f.layout_job(job));
    let height = HEIGHT.max(text.size().y + 20.0);
    let panel = TopBottomPanel::top("team_message").exact_height(height).show_separator_line(false).frame(Frame::none().fill(ORANGE));
    panel
        .show(ctx, |ui| {
            let row = notice_row(ui, t);
            let said = ui.interact(row, egui::Id::new("team_message_text"), egui::Sense::hover());
            super::a11y(&said, egui::WidgetType::Label, &spoken);
            ui.painter().galley(pos2(row.center().x, row.center().y - text.size().y / 2.0), text, Color32::WHITE);
            notice_dismiss(ui, "team_message", row, Color32::WHITE)
        })
        .inner
}

/// A moment (seconds since 1970) as the page writes it.
fn when(at: u64) -> String {
    crate::dates::local(at as i64).map(|d| crate::dates::format(&d, crate::dates::Format::DateTime)).unwrap_or_default()
}

impl RustCord {
    /// The bar, while there's a message you haven't closed and room for it: with `free`, no
    /// other notice is up. Whether it showed.
    pub fn team_message_ui(&mut self, ctx: &egui::Context, free: bool) -> bool {
        // (Noted down before anything else, or one taken back could return after a restart.)
        let newest = self.team_messages.newest();
        if let Some(m) = newest.as_ref().filter(|m| m.sent > self.prefs.team_message_seen) {
            self.prefs.team_message_seen = m.sent;
            self.save_prefs();
        }
        if self.screen != Screen::Main {
            return false;
        }
        let t = self.theme.clone();
        if let Some(text) = &self.team_test {
            if bar(ctx, &t, text) {
                self.team_test = None;
            }
            return true;
        }
        let Some(m) = newest.filter(|_| free) else { return false };
        if !self.prefs.team_messages || m.text.is_empty() || m.sent <= self.prefs.team_message_closed || now() >= m.until {
            return false;
        }
        if bar(ctx, &t, &m.text) {
            self.prefs.team_message_closed = m.sent;
            self.save_prefs();
        }
        // (Gone when its time is up, not with the next thing that moves.)
        ctx.request_repaint_after(std::time::Duration::from_secs(m.until.saturating_sub(now()) + 1));
        true
    }

    /// "Show it for": a time from the list, or one typed after "Custom". How long that is, in
    /// seconds; None while it isn't a time a message can have.
    fn team_message_time(&mut self, ui: &mut Ui, t: &Theme) -> Option<u64> {
        let chosen = &mut self.prefs.team_message_for;
        let before = chosen.clone();
        // (Remembered: "1 hour" typed on the way to "1 hour 30 minutes" is still typed.)
        let custom = self.team_desk.custom || !TIMES.contains(&chosen.as_str());
        // (As high as the dropdown, for the words to be in line with it.)
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.label(RichText::new(tr("Show it for")).size(16.0).color(t.text_normal));
            let shown = if custom { tr("Custom") } else { tr(chosen) }.to_string();
            Select::from_id_salt("team_message_for").width(180.0).height(280.0).selected_text(shown).show_ui(ui, |ui| {
                for time in TIMES {
                    if select::option(ui, !custom && *chosen == time, tr(time)).clicked() {
                        *chosen = time.into();
                        self.team_desk.custom = false;
                    }
                }
                if select::option(ui, custom, tr("Custom")).clicked() && !custom {
                    chosen.clear();
                    self.team_desk.custom = true;
                    ui.memory_mut(|m| m.request_focus(egui::Id::new("team_message_time")));
                }
            });
            if custom {
                let field = Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::symmetric(12.0, 9.0));
                field.show(ui, |ui| {
                    let edit = TextEdit::singleline(chosen).id(egui::Id::new("team_message_time")).frame(false).margin(Margin::ZERO).desired_width(170.0).char_limit(40);
                    ui.add(edit.hint_text(RichText::new(tr("2 hours 30 minutes")).color(t.text_muted)).font(FontId::proportional(16.0)).text_color(t.text_normal));
                });
            }
        });
        let time = stay(chosen);
        let (under, color) = match time {
            Some(s) => (trf("Until {time}", &[("time", &when(now() + s))]), t.text_muted),
            None if chosen.trim().is_empty() => (tr("Type how long, like 45 minutes or 2 hours 30 minutes.").into(), t.text_muted),
            None => (tr("That can't be used: type something from 10 minutes to a week, like 45 minutes or 2 days.").into(), t.danger),
        };
        ui.label(RichText::new(under).size(13.0).color(color));
        if *chosen != before {
            self.save_prefs();
        }
        time
    }

    /// Settings → Team Messages, on the PC that has the key.
    pub(super) fn team_messages_tab(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Team Messages");
        note(ui, t, "An orange bar at the top of everyone's RustCord, until its time is up or they close it. Plain text only: no links, no emoji.");
        let progress = self.team_desk.progress();
        let sending = progress == Progress::Sending;

        let field = Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::symmetric(12.0, 10.0));
        field.show(ui, |ui| {
            let edit = TextEdit::multiline(&mut self.team_desk.draft).id(egui::Id::new("team_message_draft")).frame(false).desired_rows(3).desired_width(f32::INFINITY);
            ui.add(edit.return_key(None).char_limit(MAX_CHARS).hint_text(RichText::new(tr("What's going on?")).color(t.text_muted)).font(FontId::proportional(16.0)).text_color(t.text_normal));
        });
        // (One line: a pasted line break becomes a space.)
        let text = self.team_desk.draft.split_whitespace().collect::<Vec<_>>().join(" ");
        let refused = check(&text).err();
        let (under, color) = match &refused {
            None | Some(Refused::Empty) => (format!("{}/{MAX_CHARS}", text.chars().count()), t.text_muted),
            Some(Refused::TooLong) => (tr("That's too long.").into(), t.danger),
            Some(Refused::Address(word)) => (trf("\u{201c}{word}\u{201d} looks like a web address. Those can't be sent.", &[("word", word)]), t.danger),
            Some(Refused::Character(c)) => (trf("{c} can't be sent: only letters, digits and ordinary punctuation.", &[("c", c)]), t.danger),
        };
        ui.label(RichText::new(under).size(13.0).color(color));
        ui.add_space(12.0);
        let time = self.team_message_time(ui, t);
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.team_desk.confirm |= Button::primary("Send").enabled(refused.is_none() && time.is_some() && !sending).show(ui, t).clicked();
            if Button::secondary("Test").enabled(refused.is_none()).show(ui, t).on_hover_text(tr("Shows the bar here, and to nobody else")).clicked() {
                self.team_test = Some(text.clone());
                self.settings_open = false;
            }
        });
        ui.add_space(12.0);
        let (line, color) = match progress {
            Progress::Idle => (String::new(), t.text_muted),
            Progress::Sending => (tr("Sending\u{2026} It takes a minute or two to get onto rustcord.app.").into(), t.text_muted),
            Progress::Up(true) => (tr("It's up. Everyone who has RustCord open sees it within about 5 minutes.").into(), t.toast.positive),
            Progress::Up(false) => (tr("Taken back. It's gone everywhere within about 5 minutes.").into(), t.toast.positive),
            Progress::Failed(e) => (format!("{} {e}.", tr("Not sent.")), t.danger),
        };
        if !line.is_empty() {
            ui.add(egui::Label::new(RichText::new(line).size(14.0).color(color)).wrap());
        }

        if let Some(m) = self.team_messages.newest().filter(|m| !m.text.is_empty() && now() < m.until) {
            ui.add_space(20.0);
            subheading(ui, t, "Up now");
            ui.add(egui::Label::new(RichText::new(&m.text).size(15.0).color(t.text_normal)).wrap());
            ui.label(RichText::new(trf("Until {time}", &[("time", &when(m.until))])).size(13.0).color(t.text_muted));
            ui.add_space(8.0);
            if Button::secondary("Take Back").enabled(!sending).show(ui, t).clicked() {
                self.team_desk.send("", 0, &self.team_messages, ui.ctx());
            }
        }

        if self.team_desk.confirm {
            let ends = time.map(|s| trf("Until {time}", &[("time", &when(now() + s))])).unwrap_or_default();
            let whole = format!("{text}\n\n{ends}");
            let alert = Alert::new("team_message_send", tr("Send this to everyone?"), Button::primary("Send")).order(Order::Tooltip).subtitle(&whole);
            let answer = alert.show(ui.ctx(), t, |_| {});
            if let Some(time) = time.filter(|_| answer.confirm && refused.is_none()) {
                self.team_desk.send(&text, time, &self.team_messages, ui.ctx());
            }
            if answer.confirm || answer.cancel {
                self.team_desk.confirm = false;
            }
        }
    }
}
