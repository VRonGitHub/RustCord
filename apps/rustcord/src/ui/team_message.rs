//! The RustCord team's message (see `crate::team_message`): an orange bar across the top, in the
//! place of Discord's notices, and, on the PC that can send one, Settings → Team Messages.

use super::button::{Alert, Button};
use super::select::{self, Select};
use super::settings::{heading, note, subheading, COMMUNITY_INVITE};
use super::voice_notice::{button_size, notice_button, notice_dismiss, notice_row, Nagbar, BUTTON_GAP, HEIGHT};
use crate::app::{RustCord, Screen};
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::invites::{self, State};
use crate::style::{bold_font, medium, rgba, Theme};
use crate::team_message::send::{stay, Invite, Progress, TIMES};
use crate::team_message::{check, now, Refused, MAX_CHARS};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, pos2, vec2, Align, Color32, FontId, Frame, Layout, Margin, Order, Response, RichText, Stroke, TextEdit, TextFormat, TopBottomPanel, Ui};
use std::time::{Duration, Instant};

/// The orange of RustCord's logo.
const ORANGE: Color32 = Color32::from_rgb(0xf7, 0x4c, 0x00);
/// The text's tallest: the longest message in the narrowest window needs fewer.
const MAX_ROWS: usize = 10;
/// How long nothing is typed before a link is looked up.
const TYPING: Duration = Duration::from_secs(1);

/// The bar with `text`, as tall as the text needs, and "Join Server" beside it with `button`.
///
/// RustCord puts "RustCord team message:" in front itself. The text is painted as it is: nothing
/// looks for links, mentions, markdown or emoji in it, and it can't be clicked.
fn bar(ctx: &egui::Context, t: &Theme, text: &str, button: bool) -> Nagbar {
    let format = |font_id| TextFormat { font_id, color: Color32::WHITE, ..Default::default() };
    let mut job = LayoutJob::default();
    job.append(tr("RustCord team message:"), 0.0, format(bold_font(14.0)));
    job.append(text, 6.0, format(medium(14.0)));
    job.halign = Align::Center;
    let button = button.then(|| ctx.fonts(|f| f.layout_no_wrap(tr("Join Server").to_owned(), medium(14.0), Color32::WHITE)));
    let beside = button.as_ref().map_or(0.0, |label| BUTTON_GAP + button_size(label).x);
    // (As far from the left edge as the ✕ keeps it from the right one.)
    job.wrap = TextWrapping { max_width: (ctx.available_rect().width() - 80.0 - beside).max(80.0), max_rows: MAX_ROWS, ..Default::default() };
    let spoken = job.text.clone();
    let text = ctx.fonts(|f| f.layout_job(job));
    let height = HEIGHT.max(text.size().y + 20.0);
    let panel = TopBottomPanel::top("team_message").exact_height(height).show_separator_line(false).frame(Frame::none().fill(ORANGE));
    panel
        .show(ctx, |ui| {
            let row = notice_row(ui, t);
            let said = ui.interact(row, egui::Id::new("team_message_text"), egui::Sense::hover());
            super::a11y(&said, egui::WidgetType::Label, &spoken);
            let (middle, width) = (row.center() - vec2(beside / 2.0, 0.0), text.size().x);
            ui.painter().galley(pos2(middle.x, middle.y - text.size().y / 2.0), text, Color32::WHITE);
            let at = middle + vec2(width / 2.0 + BUTTON_GAP, 0.0);
            let action = button.is_some_and(|label| notice_button(ui, egui::Id::new("team_message_join"), at, label, Color32::WHITE, rgba(255, 255, 255, 40)));
            Nagbar { action, dismiss: notice_dismiss(ui, "team_message", row, Color32::WHITE) }
        })
        .inner
}

/// One of the page's lines: what it's about, then `contents`.
fn row(ui: &mut Ui, t: &Theme, about: &str, contents: impl FnOnce(&mut Ui)) {
    // (As high as a dropdown, for the words to be in line with it.)
    ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        ui.label(RichText::new(tr(about)).size(16.0).color(t.text_normal));
        contents(ui);
    });
}

/// The field beside a dropdown for what isn't in it.
fn field(ui: &mut Ui, t: &Theme, id: &str, text: &mut String, hint: &str, longest: usize) -> Response {
    let frame = Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::symmetric(12.0, 9.0));
    frame
        .show(ui, |ui| {
            let edit = TextEdit::singleline(text).id(egui::Id::new(id)).frame(false).margin(Margin::ZERO).desired_width(ui.available_width().min(210.0)).char_limit(longest);
            ui.add(edit.hint_text(RichText::new(hint).color(t.text_muted)).font(FontId::proportional(16.0)).text_color(t.text_normal))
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
        if let Some((text, invite)) = &self.team_test {
            let answer = bar(ctx, &t, text, invite.is_some());
            if answer.action || answer.dismiss {
                let invite = self.team_test.take().and_then(|(_, invite)| invite);
                self.team_message_join(invite.filter(|_| answer.action));
            }
            return true;
        }
        let Some(m) = newest.filter(|_| free) else { return false };
        if !self.prefs.team_messages || m.text.is_empty() || m.sent <= self.prefs.team_message_closed || now() >= m.until {
            return false;
        }
        let answer = bar(ctx, &t, &m.text, m.invite.is_some());
        // (Once its button was used, it has done its work.)
        if answer.action || answer.dismiss {
            self.prefs.team_message_closed = m.sent;
            self.save_prefs();
            self.team_message_join(m.invite.clone().filter(|_| answer.action));
        }
        // (Gone when its time is up, not with the next thing that moves.)
        ctx.request_repaint_after(Duration::from_secs(m.until.saturating_sub(now()) + 1));
        true
    }

    /// "Join Server" was clicked: to the server, or to the question whether you want to join it.
    fn team_message_join(&mut self, invite: Option<String>) {
        if let Some(invite) = invite {
            log::info!("team message: its button was used");
            self.follow_invite(invite, None);
        }
    }

    /// "Show it for": a time from the list, or one typed after "Custom". How long that is, in
    /// seconds; None while it isn't a time a message can have.
    fn team_message_time(&mut self, ui: &mut Ui, t: &Theme) -> Option<u64> {
        let chosen = &mut self.prefs.team_message_for;
        let before = chosen.clone();
        // (Remembered: "1 hour" typed on the way to "1 hour 30 minutes" is still typed.)
        let custom = self.team_desk.custom || !TIMES.contains(&chosen.as_str());
        row(ui, t, "Show it for", |ui| {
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
                field(ui, t, "team_message_time", chosen, tr("2 hours 30 minutes"), 40);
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

    /// "Invite link": the server the message's "Join Server" button leads to, RustCord's own or
    /// that of a link. The invite and its server's name, once Discord has said that it works;
    /// an error while it can't be sent like this.
    fn team_message_invite(&mut self, ui: &mut Ui, t: &Theme) -> Result<Option<(String, String)>, ()> {
        let desk = &mut self.team_desk;
        let name = |invite: &Invite| match invite {
            Invite::None => tr("None"),
            Invite::Community => tr("Join the RustCord community"),
            Invite::Typed => tr("Custom"),
        };
        row(ui, t, "Invite link", |ui| {
            Select::from_id_salt("team_message_invite").width(280.0).height(200.0).selected_text(name(&desk.invite)).show_ui(ui, |ui| {
                for invite in [Invite::None, Invite::Community, Invite::Typed] {
                    if select::option(ui, desk.invite == invite, name(&invite)).clicked() {
                        if invite == Invite::Typed {
                            ui.memory_mut(|m| m.request_focus(egui::Id::new("team_message_link")));
                        }
                        desk.invite = invite;
                    }
                }
            });
            if desk.invite == Invite::Typed && field(ui, t, "team_message_link", &mut desk.invite_link, "https://discord.gg/hTKzmak", 200).changed() {
                desk.typed = Some(Instant::now());
            }
        });
        let invite = match desk.invite {
            Invite::None => return Ok(None),
            Invite::Community => Some(COMMUNITY_INVITE.to_string()),
            Invite::Typed if desk.invite_link.trim().is_empty() => return Err(()),
            Invite::Typed => invites::invite_of_link(desk.invite_link.trim()).or_else(|| discord::http::invite_code(&desk.invite_link)),
        };
        let typing = desk.typed.and_then(|at| TYPING.checked_sub(at.elapsed())).filter(|_| desk.invite == Invite::Typed);
        // (Every invite in a message is for somebody else to join a server: a group's or a
        // friend's is none.)
        let state = invite.as_deref().map(|key| self.invites.resolver.state(key));
        let server = match state {
            Some(Some(State::Resolved(i))) => i.guild.as_ref().map(|g| (g.name.clone(), i.members)),
            _ => None,
        };
        let wrong = match state {
            None => Some("Invalid Invite"),
            Some(Some(State::Resolved(_))) if server.is_none() => Some("Invalid Invite"),
            Some(Some(State::Error { transient: true, .. })) => Some("An error occurred, please try again."),
            Some(Some(State::Expired | State::Banned | State::Error { .. })) => Some("The invite link is invalid or has expired."),
            _ => None,
        };
        match (typing, state, &invite) {
            (Some(wait), ..) => ui.ctx().request_repaint_after(wait),
            // As for a clicked link: asked once, and the answer is kept.
            (None, Some(None), Some(key)) => {
                if let Some(path) = invites::lookup_path(key).filter(|_| self.invites.resolver.start_direct(key)) {
                    self.backend.send(Command::LookupInvite { key: key.clone(), path, card: false });
                }
            }
            _ => {}
        }
        let (under, color) = match (&server, wrong) {
            (Some((name, Some(members))), _) => (format!("{}: {name} ({})", tr("Join Server"), super::invite_card::members_text(*members)), t.text_muted),
            (Some((name, None)), _) => (format!("{}: {name}", tr("Join Server")), t.text_muted),
            (None, Some(wrong)) if typing.is_none() => (tr(wrong).to_string(), t.danger),
            _ => ("\u{2026}".into(), t.text_muted),
        };
        ui.label(RichText::new(under).size(13.0).color(color));
        server.zip(invite).map(|((name, _), key)| Some((key, name))).ok_or(())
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
        ui.add_space(12.0);
        let invite = self.team_message_invite(ui, t);
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let ready = refused.is_none() && invite.is_ok();
            self.team_desk.confirm |= Button::primary("Send").enabled(ready && time.is_some() && !sending).show(ui, t).clicked();
            if Button::secondary("Test").enabled(ready).show(ui, t).on_hover_text(tr("Shows the bar here, and to nobody else")).clicked() {
                self.team_test = Some((text.clone(), invite.clone().ok().flatten().map(|(key, _)| key)));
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
            if let Some(invite) = &m.invite {
                ui.label(RichText::new(format!("{}: discord.gg/{invite}", tr("Join Server"))).size(13.0).color(t.text_muted));
            }
            ui.label(RichText::new(trf("Until {time}", &[("time", &when(m.until))])).size(13.0).color(t.text_muted));
            ui.add_space(8.0);
            if Button::secondary("Take Back").enabled(!sending).show(ui, t).clicked() {
                self.team_desk.send("", None, 0, &self.team_messages, ui.ctx());
            }
        }

        if self.team_desk.confirm {
            let ends = time.map(|s| trf("Until {time}", &[("time", &when(now() + s))])).unwrap_or_default();
            let button = invite.iter().flatten().map(|(_, server)| format!("{}: {server}\n", tr("Join Server"))).collect::<String>();
            let whole = format!("{text}\n\n{button}{ends}");
            let alert = Alert::new("team_message_send", tr("Send this to everyone?"), Button::primary("Send")).order(Order::Tooltip).subtitle(&whole);
            let answer = alert.show(ui.ctx(), t, |_| {});
            if let (true, Some(time), None, Ok(invite)) = (answer.confirm, time, &refused, invite) {
                self.team_desk.send(&text, invite.map(|(key, _)| key), time, &self.team_messages, ui.ctx());
            }
            if answer.confirm || answer.cancel {
                self.team_desk.confirm = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, Context, Event, FullOutput, Id, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape};

    /// One frame of a window `size` big with the bar in it.
    fn frame(ctx: &Context, size: egui::Vec2, text: &str, button: bool, events: Vec<Event>) -> (Nagbar, FullOutput) {
        let mut answer = Nagbar::default();
        let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), events, ..Default::default() };
        let output = ctx.run(input, |ctx| {
            answer = bar(ctx, &Theme::default(), text, button);
            CentralPanel::default().show(ctx, |_| {});
        });
        (answer, output)
    }

    fn context() -> Context {
        let ctx = Context::default();
        crate::style::install_fonts(&ctx);
        ctx
    }

    /// Where the bar's words are, without the button's.
    fn words(output: &FullOutput) -> Rect {
        let texts = output.shapes.iter().filter_map(|s| if let Shape::Text(t) = &s.shape { Some(t) } else { None });
        texts.max_by_key(|t| t.galley.text().len()).unwrap().visual_bounding_rect()
    }

    #[test]
    fn the_button_has_its_place_beside_the_text() {
        for (width, text) in [(1900.0, "Hello!"), (900.0, "Hello!"), (1200.0, &"word ".repeat(56)), (480.0, &"word ".repeat(56))] {
            let ctx = context();
            let show = |button| {
                frame(&ctx, vec2(width, 600.0), text, button, vec![]);
                frame(&ctx, vec2(width, 600.0), text, button, vec![]).1
            };
            let alone = words(&show(false));
            assert!((alone.center().x - width / 2.0).abs() < 2.0, "{width}: {alone:?}");
            assert!(ctx.read_response(Id::new("team_message_join")).is_none());
            let words = words(&show(true));
            let button = ctx.read_response(Id::new("team_message_join")).unwrap().rect;
            let close = ctx.read_response(Id::new(("team_message", "dismiss"))).unwrap().rect;
            assert!(words.left() > 0.0 && words.right() < button.left() && button.right() < close.left(), "{width}: {words:?}, {button:?}, {close:?}");
            assert!((words.center().y - button.center().y).abs() < 3.0, "{width}: {words:?}, {button:?}");
        }
    }

    #[test]
    fn a_click_on_the_button_is_no_click_on_the_cross() {
        let ctx = context();
        let size = vec2(1200.0, 600.0);
        let click = |id: Id| {
            frame(&ctx, size, "Hello!", true, vec![]);
            let pos = ctx.read_response(id).unwrap().rect.center();
            let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            frame(&ctx, size, "Hello!", true, vec![Event::PointerMoved(pos), press(true)]);
            let answer = frame(&ctx, size, "Hello!", true, vec![press(false)]).0;
            (answer.action, answer.dismiss)
        };
        frame(&ctx, size, "Hello!", true, vec![]);
        assert_eq!(click(Id::new("team_message_join")), (true, false));
        assert_eq!(click(Id::new(("team_message", "dismiss"))), (false, true));
    }
}
