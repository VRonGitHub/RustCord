//! Settings → RAM Leaderboard: the people who run RustCord with the least
//! memory, the first three on a podium in gold, silver and bronze, and the
//! window that asks before you're on it (see `ram_board.rs`).

use std::borrow::Cow;
use std::time::{Duration, Instant};

use super::button::{Alert, Button, Size};
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::ram_board::{self, Ask, Board, List, Own, Person, Place, System, Told, ENOUGH};
use crate::style::{bold_font, medium, overlay, Theme};
use discord::model::Id;
use eframe::egui::{self, epaint::Shadow, epaint::TextShape, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2};

/// How long the list on screen is good. (The site makes a new one every ten
/// minutes.)
const FRESH: Duration = Duration::from_secs(5 * 60);
const MINUTE: Duration = Duration::from_secs(60);
/// After a report that didn't get through.
const PAUSE: Duration = Duration::from_secs(60 * 60);
/// Discord's two answers on the way to joining.
const LOOK: &str = "ram:look";
const AGREE: &str = "ram:agree";

/// Gold, silver and bronze: where the light falls, the metal, its shade.
const MEDALS: [[Color32; 3]; 3] = [
    [Color32::from_rgb(0xFF, 0xF1, 0xA8), Color32::from_rgb(0xFF, 0xC4, 0x2E), Color32::from_rgb(0xD0, 0x86, 0x0B)],
    [Color32::from_rgb(0xFF, 0xFF, 0xFF), Color32::from_rgb(0xBF, 0xCA, 0xD8), Color32::from_rgb(0x7C, 0x8A, 0x9B)],
    [Color32::from_rgb(0xFF, 0xD3, 0xAE), Color32::from_rgb(0xE0, 0x88, 0x4A), Color32::from_rgb(0x9C, 0x54, 0x24)],
];

/// How far joining is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Joining {
    /// The window asks.
    Asking,
    /// Discord is asked to confirm the account.
    Discord,
    /// rustcord.app takes its answer.
    Site,
}

/// The page and what goes on behind it.
#[derive(Default)]
pub struct RamBoard {
    board: Option<Board>,
    asked: Option<Instant>,
    failed: bool,
    /// The list picked (this system's at first), and whether it's the one
    /// with averages below 10 MB on it too.
    system: Option<System>,
    any: bool,
    joining: Option<Joining>,
    /// "Leave" asks, and then waits for the site.
    leaving: Option<bool>,
    /// The site doesn't know you any more.
    dropped: bool,
    measured: Option<Instant>,
    paused: Option<Instant>,
    /// When the last report went out (Unix seconds).
    reported: u64,
}

impl RustCord {
    /// This account, if it's on the leaderboard.
    fn ram_board_me(&self) -> Option<&Own> {
        let me = self.store.me_id()?;
        self.prefs.ram_board.iter().find(|own| own.id == me)
    }

    /// You with your record, once one went out.
    fn ram_board_you(&self, any: bool) -> Option<Person> {
        let own = self.ram_board_me().filter(|own| own.sent > 0)?;
        Some(Person::you(self.store.me.as_ref()?, own.record(any)?))
    }

    /// A system's list, with you where your record belongs.
    fn ram_board_list(&self, system: System, any: bool) -> Option<Cow<'_, List>> {
        let list = self.ram_board.board.as_ref()?.of(system, any);
        let you = self.ram_board_you(any).filter(|_| system == System::HERE);
        Some(you.map_or(Cow::Borrowed(list), |you| list.with_you(you)))
    }

    /// Every frame: once a minute, while you're on the leaderboard and
    /// RustCord's window is open, it's measured.
    pub fn ram_board_tick(&mut self, ctx: &egui::Context) {
        self.ram_board_joining();
        let Some(me) = self.ram_board_me().map(|own| own.id) else { return };
        // (The first minute after a start isn't a usual one.)
        let last = *self.ram_board.measured.get_or_insert_with(Instant::now);
        if last.elapsed() < MINUTE || self.do_not_track() {
            return;
        }
        if self.is_out_of_sight(ctx) || crate::hibernate::active() {
            // (A record set just before doesn't wait until the window is back.)
            self.ram_board_report(me);
            return;
        }
        self.ram_board.measured = Some(Instant::now());
        self.backend.send(Command::RamBoard(Ask::Measure { me }));
    }

    /// Your record goes out if it's due.
    fn ram_board_report(&mut self, me: Id) {
        if self.ram_board.paused.is_some_and(|at| at.elapsed() < PAUSE) {
            return;
        }
        let now = crate::app::now_ms() / 1000;
        let Some((mb, low)) = self.ram_board_me().filter(|own| own.id == me && own.due(now)).and_then(Own::records) else { return };
        self.ram_board.paused = Some(Instant::now());
        self.ram_board.reported = now;
        self.backend.send(Command::RamBoard(Ask::Report { me, mb, low }));
    }

    pub fn ram_board_told(&mut self, told: Told) {
        match told {
            Told::Board(Ok(board)) => {
                self.ram_board.failed = false;
                self.ram_board.board = Some(board);
            }
            Told::Board(Err(e)) => {
                log::warn!("ram board: {e}");
                self.ram_board.failed = true;
            }
            Told::Measured(me, mb) => {
                let Some(own) = self.prefs.ram_board.iter_mut().find(|own| own.id == me) else { return };
                let before = (own.record(false), own.record(true));
                own.add(mb, crate::app::now_ms() / 1000);
                if own.minutes % 10 == 0 || (own.record(false), own.record(true)) != before {
                    self.save_prefs();
                }
                self.ram_board_report(me);
            }
            Told::Reported(me, Ok(true)) => {
                if let Some(own) = self.prefs.ram_board.iter_mut().find(|own| own.id == me) {
                    // (Not now: a record set since then hasn't gone out.)
                    own.sent = self.ram_board.reported;
                }
                self.ram_board.paused = None;
                self.save_prefs();
            }
            Told::Reported(_, Err(e)) => log::warn!("ram board: the record didn't get through: {e}"),
            Told::Reported(me, Ok(false)) | Told::Left(me, Ok(false)) => {
                self.ram_board.leaving = None;
                self.ram_board.dropped = true;
                self.ram_board_forget(me);
            }
            Told::Joined(me, Ok(())) => {
                self.ram_board = RamBoard { board: self.ram_board.board.take(), asked: self.ram_board.asked, system: self.ram_board.system, any: self.ram_board.any, ..Default::default() };
                self.prefs.ram_board.retain(|own| own.id != me);
                self.prefs.ram_board.push(Own::new(me));
                self.save_prefs();
                self.toast_success(tr("You joined the RAM Leaderboard."));
            }
            Told::Joined(_, Err(e)) => self.ram_board_not_joined(&e),
            Told::Left(me, Ok(true)) => {
                self.ram_board.leaving = None;
                self.ram_board_forget(me);
                self.toast_success(tr("You left the RAM Leaderboard."));
            }
            Told::Left(_, Err(e)) => {
                self.ram_board.leaving = None;
                log::warn!("ram board: not left: {e}");
                self.toast(tr("Couldn't leave the leaderboard. Try again later."), true);
            }
        }
    }

    /// `me` isn't on it (any more), on this PC and in the lists on screen.
    fn ram_board_forget(&mut self, me: Id) {
        self.prefs.ram_board.retain(|own| own.id != me);
        self.save_prefs();
        if let Some(board) = &mut self.ram_board.board {
            board.forget(System::HERE, me);
        }
    }

    fn ram_board_not_joined(&mut self, error: &str) {
        self.ram_board.joining = None;
        self.toast(trf("Couldn't join the leaderboard: {error}", &[("error", &error)]), true);
    }

    /// Discord's answer to "Join" goes on to rustcord.app.
    fn ram_board_joining(&mut self) {
        if self.ram_board.joining != Some(Joining::Discord) {
            return;
        }
        let Some(answer) = self.api_take(AGREE) else { return };
        match (answer.as_ref().map(ram_board::code_in), self.store.me_id()) {
            (Ok(Some(code)), Some(me)) => {
                self.ram_board.joining = Some(Joining::Site);
                self.backend.send(Command::RamBoard(Ask::Join { me, code }));
            }
            (Err(e), _) => {
                let e = e.clone();
                self.ram_board_not_joined(&e);
            }
            _ => self.ram_board_not_joined(tr("Discord didn't confirm your account")),
        }
    }

    /// The page.
    pub(super) fn ram_board_tab(&mut self, ui: &mut Ui, t: &Theme) {
        if self.ram_board.asked.is_none_or(|at| at.elapsed() >= FRESH) {
            self.ram_board.asked = Some(Instant::now());
            self.backend.send(Command::RamBoard(Ask::Board));
        }
        ui.label(RichText::new(tr("RAM Leaderboard")).font(bold_font(20.0)).color(t.header_primary));
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(tr("Who runs RustCord with the least memory. Only people who join are on it.")).size(14.0).color(t.text_muted)).wrap());
        ui.add_space(16.0);
        self.ram_board_own(ui, t);
        ui.add_space(28.0);

        let system = self.ram_board.system.unwrap_or(System::HERE);
        if let Some(i) = super::server_settings::tabs(ui, t, &System::ALL.map(System::name), system as usize) {
            self.ram_board.system = Some(System::ALL[i]);
        }
        ui.add_space(16.0);
        self.ram_board_category(ui, t);
        ui.add_space(16.0);
        let any = self.ram_board.any;
        let me = self.ram_board_me().filter(|_| system == System::HERE).map(|own| own.id);
        let mut again = false;
        match self.ram_board_list(system, any) {
            Some(list) => {
                podium(ui, t, &list, me);
                ui.add_space(16.0);
                rows(ui, t, &list, me);
                if let Some(you) = self.ram_board_you(any).filter(|you| me == Some(you.id)) {
                    if let Some(place @ Place::About(_)) = list.place(you.id, you.mb) {
                        ui.add_space(8.0);
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_H), Sense::hover());
                        row(ui, t, r, &said(place), &you, true, 0.0);
                    }
                }
            }
            None if self.ram_board.failed => {
                ui.label(RichText::new(tr("Couldn't load the leaderboard.")).size(14.0).color(t.text_muted));
                ui.add_space(8.0);
                again = Button::secondary("Try again").size(Size::Sm).show(ui, t).clicked();
            }
            None => super::chat_placeholder::tiles(ui, t.text_normal, vec2(ui.available_width(), ROW_H), 4.0, 8, 8.0),
        }
        if again {
            self.ram_board.failed = false;
            self.ram_board.asked = None;
        }
        ui.add_space(20.0);
        let how = tr("Everybody is listed with their record: the lowest their average has ever been. The average goes over the last hours with RustCord's window open, counted like Memory in the Process Viewer. Each system counts memory differently, so each has its own list.");
        ui.add(egui::Label::new(RichText::new(how).size(12.0).color(t.text_muted)).wrap());
        self.ram_board_windows(ui.ctx(), t);
    }

    /// Which averages count, and the dropdown for that.
    fn ram_board_category(&mut self, ui: &mut Ui, t: &Theme) {
        const W: f32 = 190.0;
        let any = &mut self.ram_board.any;
        let names = ["10 MB and up", "Any number"].map(tr);
        let note = if *any { "Every average counts here, also those below 10 MB." } else { "Averages below 10 MB don't count in this list. Pick “Any number” to see them too." };
        let width = (ui.available_width() - W - 16.0).max(80.0);
        let note = ui.painter().layout(tr(note).to_string(), FontId::proportional(14.0), t.text_normal, width);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), note.size().y.max(40.0)), Sense::hover());
        ui.painter().galley(pos2(r.left(), r.center().y - note.size().y / 2.0), note, t.text_normal);
        let field = Rect::from_center_size(pos2(r.right() - W / 2.0, r.center().y), vec2(W, 40.0));
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(field));
        crate::ui::select::Select::from_id_salt("ram_board_category").width(W).selected_text(names[usize::from(*any)]).show_ui(&mut ui, |ui| {
            for (value, name) in [false, true].into_iter().zip(names) {
                crate::ui::select::option_value(ui, any, value, name);
            }
        });
    }

    /// Whether you're on it, your record, and the button to change that.
    fn ram_board_own(&mut self, ui: &mut Ui, t: &Theme) {
        let Some(user) = self.store.me.clone() else { return };
        let (joined, saved) = (self.ram_board_me().is_some(), self.ram_board_me().cloned().unwrap_or_else(|| Own::new(user.id)));
        let any = self.ram_board.any;
        let (record, place, people) = {
            let list = self.ram_board_list(System::HERE, any);
            let list = list.as_deref();
            // (The one on the list can be from another PC.)
            let listed = list.and_then(|list| list.top.iter().find(|p| p.id == user.id)).map(|p| p.mb);
            let record = saved.record(any).map(|record| record.mb).into_iter().chain(listed).min_by(f32::total_cmp);
            let place = list.filter(|_| saved.sent > 0).and_then(|list| list.place(user.id, record?));
            (record, place, list.map_or(0, |list| list.people))
        };
        let average = trf("Your average: {mb}", &[("mb", &shown_mb(saved.mb))]);
        let (title, text) = if !joined {
            let text = if self.ram_board.dropped { "Another PC with this account took your place, or it ran out after a month. Join again to be on the list." } else { "RustCord measures and sends nothing for this until you join." };
            // (The account can be on another system's list.)
            (tr("This PC isn't on the leaderboard").to_string(), tr(text).to_string())
        } else if self.do_not_track() {
            (tr("Paused").to_string(), tr("The DoNotTrack plugin is on, so RustCord doesn't send your average.").to_string())
        } else if saved.minutes < ENOUGH {
            (tr("Measuring your memory").to_string(), trf("{n} of {all} minutes. It counts while RustCord's window is open.", &[("n", &saved.minutes), ("all", &ENOUGH)]))
        } else if let Some(record) = record {
            let text = match place {
                Some(place) => trf("{place} of {people} on {system}", &[("place", &said(place)), ("people", &people), ("system", &System::HERE.name())]),
                None => tr("You're on the list within a few minutes.").to_string(),
            };
            (trf("Your record: {mb}", &[("mb", &shown_mb(record))]), format!("{text} · {average}"))
        } else {
            (average, tr("Averages below 10 MB only count under “Any number”.").to_string())
        };
        let measuring = (joined && saved.minutes < ENOUGH).then(|| saved.minutes as f32 / ENOUGH as f32);

        let button = if joined { Button::secondary("Leave") } else { Button::primary("Join") };
        let button_w = button.measure(ui);
        let width = ui.available_width();
        let text_w = width - 16.0 - 48.0 - 14.0 - 16.0 - button_w - 16.0;
        let text = ui.painter().layout(text, FontId::proportional(14.0), t.text_muted, text_w.max(80.0));
        let height = (20.0 + 4.0 + text.size().y + if measuring.is_some() { 12.0 } else { 0.0 }).max(48.0) + 32.0;
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter().rect(r, 8.0, overlay(0.06), Stroke::new(1.0_f32, t.border_subtle));
        super::paint_avatar(ui, Rect::from_center_size(pos2(r.left() + 16.0 + 24.0, r.center().y), Vec2::splat(48.0)), Some(super::avatar_uri(&user, 96, false)), user.display_name());
        let left = r.left() + 16.0 + 48.0 + 14.0;
        super::settings::text_line(ui, left, r.top() + 26.0, &title, medium(16.0), t.header_primary, text_w);
        let bottom = r.top() + 40.0 + text.size().y;
        ui.painter().galley(pos2(left, r.top() + 40.0), text, t.text_muted);
        if let Some(done) = measuring {
            let track = Rect::from_min_size(pos2(left, bottom + 8.0), vec2(text_w.clamp(80.0, 260.0), 4.0));
            ui.painter().rect_filled(track, 2.0, overlay(0.12));
            ui.painter().rect_filled(track.with_max_x(track.left() + track.width() * done), 2.0, t.accent);
        }
        let at = Rect::from_min_size(pos2(r.right() - 16.0 - button_w, r.center().y - Size::Md.height() / 2.0), vec2(button_w, Size::Md.height()));
        if button.put(ui, t, at).clicked() {
            if joined {
                self.ram_board.leaving = Some(false);
            } else {
                self.ram_board.joining = Some(Joining::Asking);
                // (As Discord's own window does when it opens.)
                self.api_results.remove(AGREE);
                self.api(LOOK, reqwest::Method::GET, format!("{}&integration_type=0", authorize()), None);
            }
        }
    }

    /// The windows that ask, before joining and before leaving.
    fn ram_board_windows(&mut self, ctx: &egui::Context, t: &Theme) {
        if let Some(step) = self.ram_board.joining {
            let busy = step != Joining::Asking || !matches!(self.api_result(LOOK), Some(Ok(_)));
            if let Some(Err(e)) = self.api_result(LOOK).filter(|_| step == Joining::Asking) {
                let e = e.clone();
                self.api_results.remove(LOOK);
                self.ram_board_not_joined(&e);
                return;
            }
            let seen = [tr("Your Discord name and profile picture").to_string(), trf("Your lowest average memory use, when it was recorded, and that you're on {system}", &[("system", &System::HERE.name())])];
            let answer = Alert::new("ram_join", tr("Join the RAM Leaderboard?"), Button::primary("Join").loading(busy)).order(egui::Order::Tooltip).show(ctx, t, |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                let line = |ui: &mut Ui, text: &str| ui.add(egui::Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
                line(ui, tr("Everybody who opens this page then sees:"));
                for text in &seen {
                    ui.horizontal_top(|ui| {
                        ui.add_space(8.0);
                        let (dot, _) = ui.allocate_exact_size(vec2(6.0, 20.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.0, t.accent);
                        line(ui, text);
                    });
                }
                line(ui, tr("That also shows them, and Discord, that you use RustCord."));
                ui.add_space(4.0);
                let kept = tr("rustcord.app keeps these and your user ID. Nothing else is sent, and leaving deletes it all.");
                ui.add(egui::Label::new(RichText::new(kept).size(14.0).color(t.text_muted)).wrap());
            });
            if answer.confirm && !busy {
                self.ram_board.joining = Some(Joining::Discord);
                let body = self.authorize_body(None, "0");
                self.api(AGREE, reqwest::Method::POST, authorize(), Some(body));
            } else if answer.cancel && step == Joining::Asking {
                self.ram_board.joining = None;
            }
        }
        if let Some(busy) = self.ram_board.leaving {
            let answer = Alert::new("ram_leave", tr("Leave the RAM Leaderboard?"), Button::critical("Leave").loading(busy))
                .subtitle(tr("Your name, picture and average are deleted from rustcord.app."))
                .order(egui::Order::Tooltip)
                .show(ctx, t, |_| {});
            match (answer.confirm && !busy, self.store.me_id()) {
                (true, Some(me)) => {
                    self.ram_board.leaving = Some(true);
                    self.backend.send(Command::RamBoard(Ask::Leave { me }));
                }
                _ if answer.cancel && !busy => self.ram_board.leaving = None,
                _ => {}
            }
        }
    }
}

/// Discord's page that confirms who you are to RustCord's application.
fn authorize() -> String {
    let back: String = url::form_urlencoded::byte_serialize(ram_board::CALLBACK.as_bytes()).collect();
    format!("/oauth2/authorize?client_id={}&response_type=code&redirect_uri={back}&scope=identify", ram_board::APPLICATION)
}

fn said(place: Place) -> String {
    match place {
        Place::At(n) => format!("#{n}"),
        Place::About(n) => format!("~ #{n}"),
    }
}

fn shown_mb(mb: f32) -> String {
    if mb >= 100.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{mb:.1} MB")
    }
}

/// A name that isn't shown (an address, say) still has its place.
fn name_of(person: &Person) -> &str {
    if person.name.is_empty() {
        tr("Someone")
    } else {
        &person.name
    }
}

/// When somebody's record was set, shown `at` a point (by that corner or side of it) while
/// the pointer is on their `place`. It covers nobody else's.
fn when(ui: &Ui, t: &Theme, place: Rect, at: (Pos2, Align2), person: &Person) {
    let (point, side) = at;
    let Some(day) = crate::dates::local(person.at).filter(|_| person.at > 0) else { return };
    let id = ui.id().with(("ram_when", person.id.0));
    if !ui.interact(place, id, Sense::hover()).hovered() {
        return;
    }
    let date = crate::dates::format(&day, crate::dates::Format::LongDateTime);
    let text = RichText::new(trf("Recorded: {date}", &[("date", &date)])).color(t.text_normal);
    egui::Area::new(id.with("tip"))
        .order(egui::Order::Tooltip)
        .pivot(side)
        .fixed_pos(point)
        .constrain(true)
        .interactable(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| ui.add(egui::Label::new(text).extend()));
        });
}

/// The first three: the best in the middle, a step higher.
fn podium(ui: &mut Ui, t: &Theme, list: &List, me: Option<Id>) {
    const GAP: f32 = 12.0;
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 262.0), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    // The glow breathes, slowly.
    let glow = if super::animating() && ui.input(|i| i.focused) {
        ui.ctx().request_repaint_after(Duration::from_millis(50));
        0.85 + 0.15 * (ui.input(|i| i.time) * std::f64::consts::TAU / 4.0).sin() as f32
    } else {
        1.0
    };
    let w = (r.width() - 2.0 * GAP) / 3.0;
    for (place, column) in [(1, 0), (2, 2), (0, 1)] {
        let height = [250.0, 222.0, 202.0][place];
        let card = Rect::from_min_size(pos2(r.left() + (w + GAP) * column as f32, r.bottom() - height), vec2(w, height));
        step(ui, t, card, place, list.top.get(place), me, glow);
    }
}

/// One of the three.
fn step(ui: &Ui, t: &Theme, card: Rect, place: usize, person: Option<&Person>, me: Option<Id>, glow: f32) {
    let [shine, metal, shade] = MEDALS[place];
    let p = ui.painter();
    let lit = if person.is_some() { glow } else { 0.0 };
    // Its own light falls on the wall behind, and onto the card from above.
    if lit > 0.0 {
        let light = Shadow { offset: Vec2::ZERO, blur: if place == 0 { 34.0 } else { 20.0 }, spread: 0.0, color: metal.gamma_multiply(if place == 0 { 0.30 } else { 0.16 } * lit) };
        p.add(light.as_shape(card, 16.0));
    }
    p.rect_filled(card, 16.0, t.bg_primary);
    let strength = if person.is_none() { 0.05 } else if t.light { 0.45 } else { 0.30 };
    super::gradient::shaded(p, card, 16.0, 10, 14, |q| {
        let (x, y) = ((q.x - card.center().x) / card.width(), (q.y - card.top()) / card.height());
        metal.gamma_multiply(strength * (1.0 - (x * x * 1.6 + y * y).sqrt()).clamp(0.12, 1.0))
    });
    let yours = person.is_some_and(|p| Some(p.id) == me);
    p.rect_stroke(card.shrink(0.75), 15.25, Stroke::new(1.5_f32, if yours { metal } else { metal.gamma_multiply(if person.is_some() { 0.5 } else { 0.2 }) }));

    let radius = [42.0_f32, 34.0, 30.0][place].min(card.width() * 0.2);
    let middle = pos2(card.center().x, card.top() + [44.0, 24.0, 22.0][place] + radius);
    let rank_at = pos2(card.center().x, middle.y + radius + [32.0, 28.0, 26.0][place]);
    let rank = format!("#{}", place + 1);
    let Some(person) = person else {
        p.circle_stroke(middle, radius, Stroke::new(1.5_f32, metal.gamma_multiply(0.35)));
        p.text(rank_at, Align2::CENTER_CENTER, rank, bold_font([40.0, 33.0, 29.0][place]), metal.gamma_multiply(0.45));
        p.text(rank_at + vec2(0.0, 34.0), Align2::CENTER_CENTER, tr("Nobody yet"), FontId::proportional(14.0), t.text_muted);
        return;
    };
    // The picture, in a ring of the metal that glows.
    let halo = Shadow { offset: Vec2::ZERO, blur: radius * 0.8, spread: 3.0, color: metal.gamma_multiply(0.6 * lit) };
    p.add(halo.as_shape(Rect::from_center_size(middle, Vec2::splat(2.0 * radius)), radius));
    ring(p, middle, radius + 3.5, [shine, metal, shade]);
    p.circle_filled(middle, radius + 0.5, t.bg_primary);
    let picture = person.picture(super::cdn_size(2.0 * radius * ui.ctx().pixels_per_point()));
    super::paint_avatar(ui, Rect::from_center_size(middle, Vec2::splat(2.0 * radius)), Some(picture), name_of(person));
    if place == 0 {
        let crown = middle - vec2(0.0, radius + 17.0);
        let color = if t.light { metal.lerp_to_gamma(shade, 0.6) } else { metal };
        let shape = p.layout_no_wrap(crate::style::icon::CROWN.to_string(), crate::style::icon_font(26.0), color);
        around(p, crown - shape.size() / 2.0, &shape, metal, lit);
        p.galley(crown - shape.size() / 2.0, shape, color);
    }
    glowing(p, rank_at, &rank, [40.0, 33.0, 29.0][place], MEDALS[place], lit, t.light);

    let room = card.width() - 20.0;
    let name = super::elide_text_emoji(ui, name_of(person), &medium(16.0), room).into_owned();
    let name_w = super::text_emoji_width(ui, &name, &medium(16.0));
    super::paint_text_emoji(ui, p, pos2(card.center().x - name_w / 2.0, card.bottom() - 54.0), &name, medium(16.0), t.header_primary);
    when(ui, t, card, (card.center_top() - vec2(0.0, 6.0), Align2::CENTER_BOTTOM), person);
    p.text(pos2(card.center().x, card.bottom() - 28.0), Align2::CENTER_CENTER, shown_mb(person.mb), bold_font(if place == 0 { 18.0 } else { 16.0 }), t.header_primary);
}

/// The glow of a line of text at `at`: a soft light behind it, and rings of
/// faint copies that follow the letters.
fn around(p: &egui::Painter, at: Pos2, text: &std::sync::Arc<egui::Galley>, color: Color32, glow: f32) {
    let size = text.size();
    let behind = Rect::from_center_size(at + size / 2.0, vec2(size.x.max(size.y), size.y * 0.85));
    let soft = Shadow { offset: Vec2::ZERO, blur: behind.height(), spread: 0.0, color: color.gamma_multiply(0.42 * glow) };
    p.add(soft.as_shape(behind, behind.height() / 2.0));
    for (ring, faint) in [0.085_f32, 0.055, 0.03].into_iter().enumerate() {
        for i in 0..12 {
            let angle = (i as f32 + ring as f32 * 0.5) / 12.0 * std::f32::consts::TAU;
            p.galley_with_override_text_color(at + Vec2::angled(angle) * (ring as f32 + 1.0), text.clone(), color.gamma_multiply(faint * glow));
        }
    }
}

/// `text` cast in metal, lit from above, with the metal's glow around it.
fn glowing(p: &egui::Painter, middle: Pos2, text: &str, size: f32, [shine, metal, shade]: [Color32; 3], glow: f32, light: bool) {
    let galley = p.layout_no_wrap(text.to_owned(), bold_font(size), metal);
    let (at, height) = (middle - galley.size() / 2.0, galley.size().y.max(1.0));
    around(p, at, &galley, metal, glow);
    // (On a light theme the shine would be lost on the page.)
    let (top, bottom) = if light { (metal, shade.lerp_to_gamma(Color32::BLACK, 0.25)) } else { (shine, shade) };
    let cast = super::mask_fill(p, &galley, |q| {
        let y = ((q.y / height - 0.2) / 0.6).clamp(0.0, 1.0);
        if y < 0.5 {
            top.lerp_to_gamma(metal, y * 2.0)
        } else {
            metal.lerp_to_gamma(bottom, y * 2.0 - 1.0)
        }
    });
    p.add(TextShape::new(at, cast, metal));
}

/// A disc of metal that catches the light twice around, as a coin's rim does.
fn ring(p: &egui::Painter, middle: Pos2, radius: f32, [shine, metal, shade]: [Color32; 3]) {
    const PARTS: u32 = 64;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(middle, metal);
    for i in 0..=PARTS {
        let angle = i as f32 / PARTS as f32 * std::f32::consts::TAU;
        let light = (2.0 * (angle + 0.9)).cos();
        let color = if light > 0.0 { metal.lerp_to_gamma(shine, light) } else { metal.lerp_to_gamma(shade, -light) };
        mesh.colored_vertex(middle + radius * egui::Vec2::angled(angle), color);
        if i > 0 {
            mesh.add_triangle(0, i, i + 1);
        }
    }
    p.add(mesh);
    // (The mesh's own edge isn't smoothed.)
    p.circle_stroke(middle, radius, Stroke::new(1.0_f32, metal));
}

const ROW_H: f32 = 48.0;
const ROW_GAP: f32 = 4.0;

/// From #4 on. Only the rows in view are drawn, so only their pictures load.
fn rows(ui: &mut Ui, t: &Theme, list: &List, me: Option<Id>) {
    let rest = list.top.get(3..).unwrap_or_default();
    if rest.is_empty() {
        return;
    }
    let most = rest.last().map_or(1.0, |p| p.mb).max(1.0);
    let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), rest.len() as f32 * (ROW_H + ROW_GAP) - ROW_GAP), Sense::hover());
    let clip = ui.clip_rect();
    for (i, person) in rest.iter().enumerate() {
        let r = Rect::from_min_size(all.min + vec2(0.0, i as f32 * (ROW_H + ROW_GAP)), vec2(all.width(), ROW_H));
        if r.bottom() > clip.top() && r.top() < clip.bottom() {
            row(ui, t, r, &format!("#{}", i + 4), person, Some(person.id) == me, person.mb / most);
        }
    }
}

/// `bar`: its memory next to the list's most (0: no bar).
fn row(ui: &Ui, t: &Theme, r: Rect, rank: &str, person: &Person, yours: bool, bar: f32) {
    let p = ui.painter();
    p.rect_filled(r, 8.0, if yours { t.accent.gamma_multiply(0.18) } else { overlay(0.04) });
    if yours {
        p.rect_stroke(r.shrink(0.5), 7.5, Stroke::new(1.0_f32, t.accent.gamma_multiply(0.7)));
    }
    let rank_w = 64.0;
    p.text(pos2(r.left() + rank_w / 2.0, r.center().y), Align2::CENTER_CENTER, rank, bold_font(15.0), if yours { t.header_primary } else { t.text_muted });
    let picture = person.picture(super::cdn_size(32.0 * ui.ctx().pixels_per_point()));
    super::paint_avatar(ui, Rect::from_center_size(pos2(r.left() + rank_w + 16.0, r.center().y), Vec2::splat(32.0)), Some(picture), name_of(person));
    let mb = p.text(pos2(r.right() - 16.0, r.center().y), Align2::RIGHT_CENTER, shown_mb(person.mb), medium(15.0), t.header_primary);
    let mut right = mb.left().min(r.right() - 90.0) - 16.0;
    if bar > 0.0 && r.width() > 460.0 {
        let track = Rect::from_min_max(pos2(right - 120.0, r.center().y - 3.0), pos2(right, r.center().y + 3.0));
        p.rect_filled(track, 3.0, overlay(0.08));
        p.rect_filled(track.with_max_x(track.left() + (track.width() * bar.min(1.0)).max(6.0)), 3.0, t.accent.gamma_multiply(0.8));
        right = track.left() - 16.0;
    }
    let left = r.left() + rank_w + 16.0 + 16.0 + 12.0;
    let name = super::elide_text_emoji(ui, name_of(person), &medium(16.0), (right - left).max(20.0)).into_owned();
    let name = super::paint_text_emoji(ui, p, pos2(left, r.center().y), &name, medium(16.0), t.header_primary);
    when(ui, t, r, (name.right_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER), person);
}
