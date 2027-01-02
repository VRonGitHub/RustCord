//! The RustCord team's message (see `crate::team_message`): a bar across the top, in the place
//! of Discord's notices, or a question in a window, and, on the PC that can send one, Settings →
//! Team Messages.

use super::button::{Alert, Button};
use super::select::{self, Select};
use super::settings::{heading, note, subheading, toggle_row, COMMUNITY_INVITE};
use super::voice_notice::{button_size, notice_button, notice_dismiss, notice_row, Nagbar, BUTTON_GAP, HEIGHT};
use crate::app::{RustCord, Screen};
use crate::backend::Command;
use crate::features::LocalPrefs;
use crate::i18n::{tr, trf};
use crate::invites::{self, State};
use crate::store::Store;
use crate::style::{bold_font, medium, rgb, Theme};
use crate::team_message::send::{stay, Invite, Progress, TIMES};
use crate::team_message::{check, now, BarColor, Refused, TeamMessage, MAX_CHARS};
use discord::model::Id;
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{self, pos2, vec2, Align, Color32, FontId, Frame, Layout, Margin, Order, Response, RichText, Stroke, TextEdit, TextFormat, TopBottomPanel, Ui};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The text's tallest: the longest message in the narrowest window needs fewer.
const MAX_ROWS: usize = 10;
/// How long nothing is typed before a link is looked up.
const TYPING: Duration = Duration::from_secs(1);
/// How long nobody uses RustCord before a question comes up.
const QUIET: Duration = Duration::from_secs(5 * 60);
/// With no frame for this long, the window was out of sight, or in Game Mode, or the PC asleep.
/// (One comes every 4 seconds otherwise.)
const GONE: Duration = Duration::from_secs(30);
/// What the page asks by itself. (Of a question only this wording is translated.)
const COMMUNITY_QUESTION: &str = "Do you want to join the official community server?";

/// The message that is a question, on its way to its window.
#[derive(Default)]
pub struct Question {
    up: Option<Arc<TeamMessage>>,
    /// Since when nothing has stood in its way, and when that was last looked at.
    quiet: Option<(Instant, Instant)>,
}

impl Question {
    /// How long it still waits, if something is `in_the_way` right now or not.
    fn wait(&mut self, in_the_way: bool, now: Instant) -> Duration {
        let (since, looked) = self.quiet.unwrap_or((now, now));
        let since = if in_the_way || now.saturating_duration_since(looked) > GONE { now } else { since };
        self.quiet = Some((since, now));
        QUIET.saturating_sub(now.saturating_duration_since(since))
    }
}

/// An invite that works, and the server it leads to.
#[derive(Clone)]
struct Lead {
    invite: String,
    server: Id,
    name: String,
}

/// The first question went out on 2 January 2027, when most people had a version that showed it
/// as a bar: when it was sent, and the server it is about.
const FIRST_QUESTION: (u64, Id) = (1_798_851_562, Id(1578413456925663434));

/// Whoever closed that bar has answered the question. `prefs` are from a version before 0.4.68,
/// which only kept the last message you closed: with a later one, this may have been among them.
pub fn take_over_answer(prefs: &mut LocalPrefs) {
    let (sent, server) = FIRST_QUESTION;
    if prefs.team_message_closed >= sent {
        settle(prefs, server);
    }
}

/// Nothing invites you to `server` from now on, whether you said no or are in it: neither with
/// another account on this PC, nor after you leave the server. Whether that is new.
fn settle(prefs: &mut LocalPrefs, server: Id) -> bool {
    let new = !prefs.team_questions.contains(&server);
    if new {
        prefs.team_questions.push(server);
    }
    new
}

/// Whether an invitation to a server is for you: `settled` if you have had one before or were in
/// the server by then, `member` whether you're in it (None while RustCord can't be certain), and
/// `up` if it's there already.
fn invites(settled: bool, member: Option<bool>, up: bool) -> bool {
    !settled && member.map_or(up, |member| !member)
}

/// Whether you're in `server`, also while Discord can't reach it. (Looking around in one isn't
/// being in it.)
fn in_server(store: &Store, server: Id) -> bool {
    store.guilds.contains_key(&server) && !store.lurking.contains(&server) || store.unavailable_guilds.contains(&server)
}

/// The bar's background in `color`, and what can be read on it.
fn colors(color: BarColor) -> (Color32, Color32) {
    let background = match color {
        BarColor::Blurple => 0x5865f2,
        BarColor::Blue => 0x006ce7,
        BarColor::Green => 0x248046,
        BarColor::Yellow => 0xf0b232,
        // (RustCord's logo.)
        BarColor::Orange => 0xf74c00,
        BarColor::Red => 0xda373c,
        BarColor::Pink => 0xc4317f,
        BarColor::Purple => 0x9147ff,
        BarColor::Gray => 0x4e5058,
    };
    (rgb(background), if color == BarColor::Yellow { Color32::BLACK } else { Color32::WHITE })
}

/// The bar with `text`, as tall as the text needs, and "Join Server" beside it with `button`.
///
/// RustCord puts "RustCord team message:" in front itself. The text is painted as it is: nothing
/// looks for links, mentions, markdown or emoji in it, and it can't be clicked.
fn bar(ctx: &egui::Context, t: &Theme, text: &str, button: bool, color: BarColor) -> Nagbar {
    let (fill, ink) = colors(color);
    let format = |font_id| TextFormat { font_id, color: ink, ..Default::default() };
    let mut job = LayoutJob::default();
    job.append(tr("RustCord team message:"), 0.0, format(bold_font(14.0)));
    job.append(text, 6.0, format(medium(14.0)));
    job.halign = Align::Center;
    let button = button.then(|| ctx.fonts(|f| f.layout_no_wrap(tr("Join Server").to_owned(), medium(14.0), ink)));
    let beside = button.as_ref().map_or(0.0, |label| BUTTON_GAP + button_size(label).x);
    // (As far from the left edge as the ✕ keeps it from the right one.)
    job.wrap = TextWrapping { max_width: (ctx.available_rect().width() - 80.0 - beside).max(80.0), max_rows: MAX_ROWS, ..Default::default() };
    let spoken = job.text.clone();
    let text = ctx.fonts(|f| f.layout_job(job));
    let height = HEIGHT.max(text.size().y + 20.0);
    let panel = TopBottomPanel::top("team_message").exact_height(height).show_separator_line(false).frame(Frame::none().fill(fill));
    panel
        .show(ctx, |ui| {
            let row = notice_row(ui, t);
            let said = ui.interact(row, egui::Id::new("team_message_text"), egui::Sense::hover());
            super::a11y(&said, egui::WidgetType::Label, &spoken);
            let (middle, width) = (row.center() - vec2(beside / 2.0, 0.0), text.size().x);
            ui.painter().galley(pos2(middle.x, middle.y - text.size().y / 2.0), text, ink);
            let at = middle + vec2(width / 2.0 + BUTTON_GAP, 0.0);
            let action = button.is_some_and(|label| notice_button(ui, egui::Id::new("team_message_join"), at, label, ink, ink.gamma_multiply(0.16)));
            Nagbar { action, dismiss: notice_dismiss(ui, "team_message", row, ink) }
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
        // (A question has a window of its own.)
        if let Some(m) = self.team_test.clone().filter(|m| !m.question) {
            let answer = bar(ctx, &t, &m.text, m.invite.is_some(), m.color);
            if answer.action || answer.dismiss {
                self.team_test = None;
                self.team_message_join(m.invite.clone().filter(|_| answer.action));
            }
            return true;
        }
        let Some(m) = newest.filter(|m| free && !m.question) else { return false };
        if !self.prefs.team_messages || m.text.is_empty() || m.sent <= self.prefs.team_message_closed || now() >= m.until {
            return false;
        }
        // (What is up stays up while the connection drops.)
        if let Some(server) = m.server.filter(|_| m.outside) {
            let member = self.store.servers_known.then(|| in_server(&self.store, server));
            if member == Some(true) && settle(&mut self.prefs, server) {
                self.save_prefs();
            }
            if !invites(self.prefs.team_questions.contains(&server), member, self.team_bar == m.sent) {
                return false;
            }
            self.team_bar = m.sent;
        }
        let answer = bar(ctx, &t, &m.text, m.invite.is_some(), m.color);
        // (Once its button was used, it has done its work. Either way you have had the invitation,
        // also if it was one to everyone.)
        if answer.action || answer.dismiss {
            self.prefs.team_message_closed = m.sent;
            if let Some(server) = m.server {
                settle(&mut self.prefs, server);
            }
            self.save_prefs();
            self.team_message_join(m.invite.clone().filter(|_| answer.action));
        }
        // (Gone when its time is up, not with the next thing that moves.)
        ctx.request_repaint_after(Duration::from_secs(m.until.saturating_sub(now()) + 1));
        true
    }

    /// The question's window, from the next good moment until it's answered.
    pub(super) fn team_question_ui(&mut self, ctx: &egui::Context) {
        let Some(m) = self.team_question.up.clone() else {
            self.team_question.up = self.team_question_due(ctx);
            if self.team_question.up.is_some() {
                ctx.request_repaint();
            }
            return;
        };
        // (One that is only tried out was never sent.)
        if m.sent > 0 {
            // (You're in a call or in the server by now, it was taken back, or its time is up.)
            let open = self.team_messages.newest().is_some_and(|newest| newest == m) && now() < m.until && self.prefs.team_messages;
            if !open || self.in_call() || m.server.is_some_and(|server| in_server(&self.store, server)) {
                self.team_question = Question::default();
                return;
            }
            // (Nor does it lie over the window of a call that rings.)
            if self.incoming_call().is_some() {
                return;
            }
        }
        let t = self.theme.clone();
        let window = Alert::new("team_question", tr(&m.text), Button::primary("Yes")).cancel("No").subtitle(tr("From the RustCord team"));
        let answer = window.show(ctx, &t, |_| {});
        if answer.confirm || answer.cancel {
            self.team_question = Question::default();
            self.team_message_join(m.invite.clone().filter(|_| answer.confirm));
        }
    }

    /// The question that comes up now, if there is one: not for those who are in the server or
    /// have had an invitation to it before. It waits until nobody has used RustCord for [`QUIET`],
    /// with the window in sight, no call, no video and nothing else open.
    fn team_question_due(&mut self, ctx: &egui::Context) -> Option<Arc<TeamMessage>> {
        if let Some(test) = self.team_test.take_if(|m| m.question) {
            return Some(test);
        }
        let m = self.team_messages.newest().filter(|m| m.question && self.prefs.team_messages && now() < m.until)?;
        let server = m.server.filter(|server| !self.prefs.team_questions.contains(server))?;
        if !self.store.servers_known {
            self.team_question = Question::default();
            return None;
        }
        let member = in_server(&self.store, server);
        if !member {
            let video = self.video_player.as_ref().is_some_and(|p| !p.is_suspended()) || self.embed_view.as_ref().is_some_and(|v| v.playing.is_some());
            let in_the_way = self.in_call()
                || self.incoming_call().is_some()
                || video
                || self.is_out_of_sight(ctx)
                || super::shortcuts::other_dialog_up(ctx)
                // (Also what a shortcut has taken out of the events by now.)
                || ctx.input(|i| !i.raw.events.is_empty());
            let wait = self.team_question.wait(in_the_way, Instant::now());
            if !wait.is_zero() {
                ctx.request_repaint_after(wait);
                return None;
            }
        }
        // (Before it shows, so that it never comes twice, whatever happens then.)
        settle(&mut self.prefs, server);
        self.save_prefs();
        (!member).then_some(m)
    }

    /// "Join Server" or the question's "Yes" was clicked: to the server, or to the question
    /// whether you want to join it.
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

    /// "Show it as": the bar, in one of its colours, or a question in a window.
    fn team_message_shape(&mut self, ui: &mut Ui, t: &Theme) {
        let names = ["Bar at the top", "Pop-up with Yes and No"];
        let desk = &mut self.team_desk;
        row(ui, t, "Show it as", |ui| {
            Select::from_id_salt("team_message_shape").width(280.0).selected_text(names[usize::from(desk.question)]).show_ui(ui, |ui| {
                for (question, name) in [false, true].into_iter().zip(names) {
                    // (What a pop-up is there for stands in it already.)
                    if select::option_value(ui, &mut desk.question, question, name).changed() && question {
                        if desk.draft.trim().is_empty() {
                            desk.draft = COMMUNITY_QUESTION.into();
                        }
                        if desk.invite == Invite::None {
                            desk.invite = Invite::Community;
                        }
                    }
                }
            });
        });
        if desk.question {
            let about = "Everyone gets it once, even if you send it again, when they haven't used RustCord for 5 minutes and aren't in a call. Yes opens the invite. Give it a day or longer, so that it finds its moment.";
            ui.add(egui::Label::new(RichText::new(about).size(13.0).color(t.text_muted)).wrap());
            return;
        }
        ui.add_space(12.0);
        let chosen = BarColor::named(&self.prefs.team_message_color);
        let dot = |color| colors(color).0;
        let mut picked = None;
        row(ui, t, "Color", |ui| {
            let select = Select::from_id_salt("team_message_color").width(180.0).height(400.0).selected_text(chosen.name()).selected_dot(dot(chosen));
            select.show_ui(ui, |ui| {
                for color in BarColor::ALL {
                    if select::option_dot(ui, color == chosen, dot(color), color.name()).clicked() {
                        picked = Some(color);
                    }
                }
            });
        });
        if let Some(color) = picked {
            self.prefs.team_message_color = color.name().into();
            self.save_prefs();
        }
        let older = if self.team_desk.invite == Invite::None || self.team_desk.members_too {
            "Versions before 0.4.68 always show it in orange."
        } else {
            "Versions before 0.4.68 don't get it, as they can't tell who is in the server."
        };
        ui.label(RichText::new(older).size(13.0).color(t.text_muted));
    }

    /// Whom it isn't for: the people who are in the server it leads to, and those who have said no
    /// to it. A question never is, and for the bar it's a switch.
    fn team_message_outside(&mut self, ui: &mut Ui, t: &Theme) {
        let desk = &mut self.team_desk;
        if desk.invite == Invite::None {
            return;
        }
        ui.add_space(12.0);
        if desk.question {
            let about = "It isn't shown to anyone who is in this server or closed an invitation to it before. Versions before 0.4.68 don't get it, as they can't tell.";
            ui.add(egui::Label::new(RichText::new(about).size(13.0).color(t.text_muted)).wrap());
            return;
        }
        let about = "Leaves out everyone who is in this server or has closed an invitation to it before.";
        if let Some(skip) = toggle_row(ui, t, "Skip people who are in the server or said no", about, !desk.members_too) {
            desk.members_too = !skip;
        }
    }

    /// "Invite link": the server the message's "Join Server" button (or a question's "Yes") leads
    /// to, RustCord's own or that of a link, once Discord has said that it works; an error while
    /// it can't be sent like this.
    fn team_message_invite(&mut self, ui: &mut Ui, t: &Theme) -> Result<Option<Lead>, ()> {
        let desk = &mut self.team_desk;
        let name = |invite: &Invite| match invite {
            Invite::None => tr("None"),
            Invite::Community => tr("Join The Official Server"),
            Invite::Typed => tr("Custom"),
        };
        // (A question's Yes has to lead somewhere.)
        let choices = [Invite::None, Invite::Community, Invite::Typed].into_iter().skip(usize::from(desk.question));
        row(ui, t, "Invite link", |ui| {
            Select::from_id_salt("team_message_invite").width(280.0).height(200.0).selected_text(name(&desk.invite)).show_ui(ui, |ui| {
                for invite in choices {
                    if select::option(ui, desk.invite == invite, name(&invite)).clicked() {
                        if invite == Invite::Typed {
                            ui.memory_mut(|m| m.request_focus(egui::Id::new("team_message_link")));
                        }
                        desk.invite = invite;
                        desk.members_too = false;
                    }
                }
            });
            if desk.invite == Invite::Typed && field(ui, t, "team_message_link", &mut desk.invite_link, "https://discord.gg/hTKzmak", 200).changed() {
                desk.typed = Some(Instant::now());
                desk.members_too = false;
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
            Some(Some(State::Resolved(i))) => i.guild.as_ref().map(|g| (g.id, g.name.clone(), i.members)),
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
            (Some((_, name, Some(members))), _) => (format!("{}: {name} ({})", tr("Join Server"), super::invite_card::members_text(*members)), t.text_muted),
            (Some((_, name, None)), _) => (format!("{}: {name}", tr("Join Server")), t.text_muted),
            (None, Some(wrong)) if typing.is_none() => (tr(wrong).to_string(), t.danger),
            _ => ("\u{2026}".into(), t.text_muted),
        };
        ui.label(RichText::new(under).size(13.0).color(color));
        server.zip(invite).map(|((server, name, _), invite)| Some(Lead { invite, server, name })).ok_or(())
    }

    /// Settings → Team Messages, on the PC that has the key.
    pub(super) fn team_messages_tab(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Team Messages");
        note(ui, t, "Shows in everyone's RustCord, until its time is up or they close it. Plain text only: no links, no emoji.");
        let progress = self.team_desk.progress();
        let sending = progress == Progress::Sending;

        self.team_message_shape(ui, t);
        ui.add_space(12.0);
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
        let lead = self.team_message_invite(ui, t);
        self.team_message_outside(ui, t);
        ui.add_space(16.0);
        let question = self.team_desk.question;
        let skips = question || !self.team_desk.members_too;
        let message = lead.clone().ok().filter(|_| refused.is_none()).map(|lead| TeamMessage {
            text: text.clone(),
            server: lead.as_ref().map(|lead| lead.server),
            outside: skips && lead.is_some(),
            question: question && lead.is_some(),
            invite: lead.map(|lead| lead.invite),
            color: BarColor::named(&self.prefs.team_message_color),
            ..Default::default()
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            self.team_desk.confirm |= Button::primary("Send").enabled(message.is_some() && time.is_some() && !sending).show(ui, t).clicked();
            if Button::secondary("Test").enabled(message.is_some()).show(ui, t).on_hover_text(tr("Shows it here, and to nobody else")).clicked() {
                self.team_test = message.clone().map(Arc::new);
                self.settings_open = false;
            }
        });
        ui.add_space(12.0);
        let (line, color) = match progress {
            Progress::Idle => (String::new(), t.text_muted),
            Progress::Sending => (tr("Sending\u{2026} It takes a minute or two to get onto rustcord.app.").into(), t.text_muted),
            Progress::Up(true) => (tr("It's up. Everyone it's for sees it within about 5 minutes.").into(), t.toast.positive),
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
                let skips = if m.outside { ", not for people who are in it or said no" } else { "" };
                ui.label(RichText::new(format!("{}: discord.gg/{invite}{skips}", tr("Join Server"))).size(13.0).color(t.text_muted));
            }
            ui.label(RichText::new(trf("Until {time}", &[("time", &when(m.until))])).size(13.0).color(t.text_muted));
            ui.add_space(8.0);
            if Button::secondary("Take Back").enabled(!sending).show(ui, t).clicked() {
                self.team_desk.send(TeamMessage::default(), 0, &self.team_messages, ui.ctx());
            }
        }

        if self.team_desk.confirm {
            let ends = time.map(|s| trf("Until {time}", &[("time", &when(now() + s))])).unwrap_or_default();
            let whom = if skips { "Not for people who are in it or said no" } else { "Also for people who are in it or said no" };
            let button = lead.iter().flatten().map(|lead| format!("{}: {}\n{whom}\n", tr("Join Server"), lead.name)).collect::<String>();
            let whole = format!("{text}\n\n{}{button}{ends}", if question { "Pop-up with Yes and No\n" } else { "" });
            let alert = Alert::new("team_message_send", tr("Send this to everyone?"), Button::primary("Send")).order(Order::Tooltip).subtitle(&whole);
            let answer = alert.show(ui.ctx(), t, |_| {});
            if let (true, Some(time), Some(message)) = (answer.confirm, time, message) {
                self.team_desk.send(message, time, &self.team_messages, ui.ctx());
                self.team_desk.members_too = false;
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
            answer = bar(ctx, &Theme::default(), text, button, BarColor::Blurple);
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

    /// On every colour the words can be read (WCAG asks for 4.5:1, and 3:1 for the orange that
    /// every message had at first).
    #[test]
    fn the_words_stand_out_from_every_color() {
        let light = |color: Color32| {
            let c = egui::Rgba::from(color);
            0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b() + 0.05
        };
        for color in BarColor::ALL {
            let (background, ink) = colors(color);
            let (a, b) = (light(background), light(ink));
            let least = if color == BarColor::Orange { 3.0 } else { 4.5 };
            assert!(a.max(b) / a.min(b) >= least, "{color:?}: {}", a.max(b) / a.min(b));
        }
    }

    #[test]
    fn an_invitation_is_not_for_members_or_whoever_had_one() {
        assert!(invites(false, Some(false), false));
        for up in [false, true] {
            assert!(!invites(false, Some(true), up));
            assert!(!invites(true, Some(false), up));
            assert!(!invites(true, None, up));
        }
        // Not connected: one that is up stays, and none comes.
        assert!(!invites(false, None, false));
        assert!(invites(false, None, true));
    }

    #[test]
    fn rustcord_knows_which_servers_you_are_in() {
        let mut store = Store::default();
        let ready = serde_json::json!({ "user": { "id": "7", "username": "me" }, "guilds": [{ "id": "123456789012345678", "name": "Rust Lounge" }, { "id": "223456789012345678", "unavailable": true }] });
        store.load_ready(&ready);
        let (here, out, other) = (discord::model::Id(123456789012345678), discord::model::Id(223456789012345678), discord::model::Id(323456789012345678));
        assert!(in_server(&store, here));
        // Discord can't reach it at the moment: you're in it all the same.
        assert!(!store.guilds.contains_key(&out) && in_server(&store, out));
        assert!(!in_server(&store, other));
        store.lurking.insert(here);
        assert!(!in_server(&store, here));
    }

    #[test]
    fn who_closed_the_first_question_as_a_bar_has_answered_it() {
        let (sent, server) = FIRST_QUESTION;
        let taken_over = |closed, asked: &[discord::model::Id]| {
            let mut prefs = LocalPrefs { team_message_closed: closed, team_questions: asked.to_vec(), ..Default::default() };
            take_over_answer(&mut prefs);
            prefs.team_questions
        };
        assert_eq!(taken_over(sent, &[]), [server]);
        assert_eq!(taken_over(sent, &[server]), [server]);
        // (A later message, and perhaps that one before it.)
        assert_eq!(taken_over(sent + 5000, &[]), [server]);
        // (An earlier one, or none.)
        assert!(taken_over(sent - 1, &[]).is_empty());
        assert!(taken_over(0, &[]).is_empty());
    }

    #[test]
    fn a_question_waits_until_nobody_has_used_rustcord_for_five_minutes() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut question = Question::default();
        // (A frame every 4 seconds from one moment to another: how long it still waits then.)
        let mut frames = |from: u64, to: u64, in_the_way| (from..=to).step_by(4).map(|secs| question.wait(in_the_way, at(secs))).last().unwrap();
        assert_eq!(frames(0, 0, false), QUIET);
        assert_eq!(frames(4, 296, false), Duration::from_secs(4));
        // A key, or a call: from the start, once that's over.
        assert_eq!(frames(300, 300, true), QUIET);
        assert_eq!(frames(304, 4000, true), QUIET);
        assert_eq!(frames(4004, 4296, false), Duration::from_secs(4));
        // So does a while without any frame (Game Mode, say, or the notification area).
        assert_eq!(frames(9000, 9000, false), QUIET);
        assert_eq!(frames(9004, 9296, false), Duration::from_secs(4));
        assert_eq!(frames(9300, 9300, false), Duration::ZERO);
    }

    /// Enter is for the message somebody writes, not for a question that came up meanwhile.
    #[test]
    fn a_question_is_answered_with_a_click() {
        let ctx = context();
        let show = |events: Vec<Event>| {
            let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 600.0))), events, ..Default::default() };
            let mut answer = (false, false);
            let _ = ctx.run(input, |ctx| {
                let window = Alert::new("question", COMMUNITY_QUESTION, Button::primary("Yes")).cancel("No").show(ctx, &Theme::default(), |_| {});
                answer = (window.confirm, window.cancel);
            });
            answer
        };
        let key = |key| Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let click = |button: &str| {
            let pos = ctx.read_response(Id::new(("question", button))).unwrap().rect.center();
            let press = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
            show(vec![Event::PointerMoved(pos), press(true)]);
            show(vec![press(false)])
        };
        show(vec![]);
        show(vec![]);
        for other in [egui::Key::Enter, egui::Key::Space, egui::Key::Y] {
            assert_eq!(show(vec![key(other)]), (false, false), "{other:?}");
        }
        assert_eq!(click("ok"), (true, false));
        assert_eq!(click("cancel"), (false, true));
        assert_eq!(show(vec![key(egui::Key::Escape)]), (false, true));
        assert_eq!(check(COMMUNITY_QUESTION), Ok(()));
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
