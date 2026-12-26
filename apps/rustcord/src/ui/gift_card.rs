//! A gift's card under its message and the window that opens it, as Discord
//! web draws them (read 2026-12-24).
//!
//! The card (module 336032): the box it comes in, moving (or its picture in
//! the store), beside what `gifts::card` says about it; 660 × 173 where
//! there's room, else 240 × 300 with the box on top; grey bars while the gift
//! is looked up.
//!
//! The window (module 935263): the closed box and who it's from, then what
//! was in it with the giver's note, confetti and their sound, and the button
//! that claims it. The boxes are Discord's own animations, fetched from
//! Discord like its stickers; a style RustCord doesn't know gets the standard
//! box, as on web.

use super::chat::UiAction;
use super::invite_card::{button, button_width, Look};
use crate::app::RustCord;
use crate::backend::Command;
use crate::gifts::{self, Card, Part, Press, State, Step, Viewer, Window};
use crate::style::{bold_font, icon, icon_font, medium, overlay, Theme};
use discord::model::{Id, Message};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Label, Rect, RichText, Rounding, Sense, Stroke, Ui};
use std::sync::atomic::Ordering;
use std::time::Instant;

/// The card beside or under its picture (web's `embedHorizontal` and
/// `embedVertical`).
const WIDE: egui::Vec2 = vec2(660.0, 173.0);
const TALL: egui::Vec2 = vec2(240.0, 300.0);
/// The window's width (web's small modal).
const WINDOW: f32 = 440.0;
/// How long the confetti flies.
const CONFETTI_SECS: f32 = 4.0;

// ---- the boxes ------------------------------------------------------------------

/// What a box is doing.
#[derive(Clone, Copy, PartialEq)]
enum Moving {
    /// Closed, waiting.
    Idle,
    /// Bursting open.
    Opening,
    /// Open.
    Open,
}

/// Discord's standard box.
const STANDARD: u8 = 4;

/// A box's animation: its address, its size and how long it runs (ms).
fn animation(style: u8, moving: Moving) -> (String, egui::Vec2, u64) {
    let content = |hash: &str| format!("https://cdn.discordapp.com/assets/content/{hash}.lottiejson");
    // (Discord ships these inside its web client's scripts.)
    let script = |hash: &str| format!("https://discord.com/assets/{hash}.js");
    let pick = |idle: &str, opening: (&str, u64), open: &str| match moving {
        Moving::Idle => (script(idle), 0),
        Moving::Opening => (script(opening.0), opening.1),
        Moving::Open => (script(open), 0),
    };
    let ((url, ms), size) = match style {
        1 => (pick("8975c831dc7e670d", ("8975c831dc7e670d", 3300), "8975c831dc7e670d"), vec2(200.0, 200.0)),
        2 => (pick("3baeb687e24f5536", ("3baeb687e24f5536", 3167), "3baeb687e24f5536"), vec2(200.0, 200.0)),
        3 => (pick("4a4633776e366e57", ("4a4633776e366e57", 3533), "4a4633776e366e57"), vec2(200.0, 200.0)),
        5 => (pick("708ef2109dc5a392", ("ea7518ecd32e0bb1", 3000), "fec262acf1b677c3"), vec2(900.0, 600.0)),
        6 => (pick("db19026c13a926a1", ("9999049363e58e72", 2167), "04d28f46b6140656"), vec2(900.0, 600.0)),
        7 => (pick("708a88182a600695", ("205f74a85235c796", 3458), "0ba27a24d87cb84b"), vec2(900.0, 600.0)),
        8 => (pick("073f9440589eda1c", ("615605a8a60a4654", 3000), "400db4d5df22ffe2"), vec2(900.0, 700.0)),
        9 => (pick("84302481f5b8c74f", ("10901728352954cc", 3000), "0c4a536063f21273"), vec2(900.0, 600.0)),
        10 => (pick("d406a39ee77b1bb7", ("ad9048e0b4aac410", 2167), "2d6b3940f01ffc1b"), vec2(900.0, 600.0)),
        11 => (pick("320cb28c08660575", ("311591622a25398c", 3417), "73df20147d3ce577"), vec2(900.0, 600.0)),
        12 => (pick("0a0dc973c5b3440b", ("bc0c28c7582b27ef", 2667), "0a0dc973c5b3440b"), vec2(900.0, 600.0)),
        _ => {
            let file = match moving {
                Moving::Idle => (content("c1363a4c21c7694c37c11fd80a6b2a78caa1632059dbbadb88c08e1fc5501fbc"), 0),
                Moving::Opening => (content("556e525d68b4e85f1105c4a01e8f112cf2f3ad4272e51c78a28e22b26f120820"), 3000),
                Moving::Open => (content("13050a4f904230e1617429a7f6f42ab959e81a99c099d4542eb43af9beb612d2"), 0),
            };
            (file, vec2(900.0, 700.0))
        }
    };
    (url, size, ms)
}

/// The box styles Discord draws on their own winter background (`Wx`).
fn wintry(style: u8) -> bool {
    matches!(style, 1..=3)
}

/// Draw a box `width` points wide with its bottom left corner at `at`.
/// `since`: when it burst open, for `Moving::Opening` (it goes on to the open
/// box by itself). A box whose animation can't be had is the standard one,
/// and without that one a gift icon.
fn paint_box(ui: &Ui, t: &Theme, at: egui::Pos2, width: f32, style: u8, moving: Moving, since: f64) {
    let ctx = ui.ctx();
    let px = (width * ctx.pixels_per_point()).round().clamp(16.0, 512.0) as u32;
    let play = super::animating() && ui.is_rect_visible(Rect::from_min_size(pos2(at.x, at.y - width), vec2(width, width)));
    let now = ui.input(|i| i.time);
    let frame = |style: u8| {
        let (url, size, ms) = animation(style, moving);
        let gone = crate::video::failed(&crate::video::lottie_key(&url, px, !play));
        let uri = if moving == Moving::Opening && play {
            let at = ((now - since).max(0.0) * 1000.0) as u64;
            let open = crate::video::current_frame(ctx, &crate::video::lottie_key(&animation(style, Moving::Open).0, px, false), true);
            let opening = (at < ms || open.is_none()).then(|| crate::video::frame_at(ctx, &crate::video::lottie_key(&url, px, false), at, false)).flatten();
            // (Not there yet: the closed box a moment longer.)
            opening.or(open).or_else(|| crate::video::current_frame(ctx, &crate::video::lottie_key(&animation(style, Moving::Idle).0, px, true), true))
        } else {
            let moving = play.then(|| crate::video::current_frame(ctx, &crate::video::lottie_key(&url, px, false), true)).flatten();
            moving.or_else(|| crate::video::current_frame(ctx, &crate::video::lottie_key(&url, px, true), true))
        };
        (uri, size, gone)
    };
    let mut drawn = frame(style);
    if drawn.2 && style != STANDARD {
        drawn = frame(STANDARD);
    }
    let (uri, size, gone) = drawn;
    let height = width * size.y / size.x;
    let rect = Rect::from_min_size(pos2(at.x, at.y - height), vec2(width, height));
    match uri {
        // The frames are square, with the picture along the top.
        Some(uri) => egui::Image::new(uri).show_loading_spinner(false).uv(Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, size.y / size.x))).paint_at(ui, rect),
        None if gone => gift_icon(ui, t, rect),
        None => {}
    }
}

/// Have what comes after the closed box at hand before it is opened.
fn prepare_opening(ui: &Ui, width: f32, style: u8) {
    if super::animating() {
        let ctx = ui.ctx();
        let px = (width * ctx.pixels_per_point()).round().clamp(16.0, 512.0) as u32;
        let key = |moving| crate::video::lottie_key(&animation(style, moving).0, px, false);
        crate::video::frame_at(ctx, &key(Moving::Opening), 0, false);
        crate::video::current_frame(ctx, &key(Moving::Open), true);
    }
}

fn gift_icon(ui: &Ui, t: &Theme, rect: Rect) {
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::GIFT, icon_font((rect.height() * 0.4).clamp(24.0, 64.0)), t.text_muted);
}

/// The winter background's three blues, left to right (102.85°).
fn winter(ui: &Ui, rect: Rect) {
    let stops = [(0.0, Color32::from_rgb(0x26, 0x56, 0x9e)), (0.46, Color32::from_rgb(0x35, 0x84, 0xd5)), (1.0, Color32::from_rgb(0x5d, 0xba, 0xce))];
    let mut mesh = egui::Mesh::default();
    // The slant: the bottom is a little further along than the top.
    let slant = rect.height() * 0.228;
    for (k, c) in stops {
        let x = rect.left() + rect.width() * k;
        mesh.colored_vertex(pos2((x + slant * k).min(rect.right()), rect.top()), c);
        mesh.colored_vertex(pos2((x - slant * (1.0 - k)).max(rect.left()), rect.bottom()), c);
    }
    for i in [0, 2] {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 3, i + 2);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

// ---- the card -----------------------------------------------------------------------

/// The card's frame and where its picture and text go in `room` points.
fn layout(room: f32) -> (egui::Vec2, bool) {
    if room >= WIDE.x {
        (WIDE, true)
    } else {
        (vec2(TALL.x.min(room), TALL.y), false)
    }
}

fn places(rect: Rect, wide: bool) -> (Rect, Rect) {
    let inner = rect.shrink(5.0);
    if wide {
        let picture = Rect::from_min_max(pos2(inner.right() - 305.0, inner.top()), inner.max);
        (picture, Rect::from_min_max(inner.min, pos2(picture.left(), inner.bottom())).shrink(12.0))
    } else {
        let picture = Rect::from_min_size(inner.min, vec2(inner.width(), 128.0));
        (picture, Rect::from_min_max(pos2(inner.left(), picture.bottom()), inner.max).shrink(12.0))
    }
}

/// The card while its gift is looked up: grey bars, a light passing over them.
fn skeleton(ui: &Ui, t: &Theme, rect: Rect, wide: bool) {
    let (picture, words) = places(rect, wide);
    ui.painter().rect_filled(picture, 4.0, t.bg_tertiary);
    let light = if super::animating() {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
        (ui.input(|i| i.time) * std::f64::consts::TAU / 2.0).sin() as f32 * 0.5 + 0.5
    } else {
        0.5
    };
    let fill = overlay(0.08 + 0.05 * light);
    for (y, w, h, r) in [(0.0, 130.0, 20.0, 5.0), (30.0, 254.0, 20.0, 5.0), (60.0, 190.0, 20.0, 5.0), (102.0, 66.0, 32.0, 8.0)] {
        ui.painter().rect_filled(Rect::from_min_size(words.min + vec2(0.0, y), vec2(f32::min(w, words.width()), h)), r, fill);
    }
}

/// `body` from the top of `rect`; true when "Verify your account" was clicked.
fn sentence(ui: &mut Ui, t: &Theme, rect: Rect, body: &[Part], size: f32, color: Color32, centred: bool) -> bool {
    let mut verify = false;
    let mut place = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    place.set_clip_rect(place.clip_rect().intersect(rect.expand(2.0)));
    if centred {
        // (One run after another can't be centred: strong or not, it is one text.)
        let mut job = egui::text::LayoutJob { wrap: egui::text::TextWrapping::wrap_at_width(rect.width()), halign: egui::Align::Center, ..Default::default() };
        for part in body {
            let (s, font) = match part {
                Part::Strong(s) => (s, medium(size)),
                Part::Plain(s) | Part::Verify(s) => (s, FontId::proportional(size)),
            };
            job.append(s, 0.0, egui::TextFormat::simple(font, color));
        }
        let g = place.fonts(|f| f.layout_job(job));
        place.painter().galley(pos2(rect.center().x, rect.top()), g, color);
        return false;
    }
    place.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 2.0);
        for part in body {
            match part {
                Part::Plain(s) => {
                    ui.label(RichText::new(s).size(size).color(color));
                }
                Part::Strong(s) => {
                    ui.label(RichText::new(s).font(medium(size)).color(t.header_primary));
                }
                Part::Verify(s) => {
                    let r = ui.add(Label::new(RichText::new(s).size(size).color(t.text_link)).selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    super::a11y(&r, egui::WidgetType::Link, s.clone());
                    if r.hovered() {
                        ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 1.0, Stroke::new(1.0_f32, t.text_link));
                    }
                    verify |= r.clicked();
                }
            }
        }
    });
    verify
}

impl RustCord {
    /// Each frame: ask for the gifts of the open channel's messages (and the
    /// thread's beside it), one at a time.
    pub fn gifts_tick(&mut self, ctx: &egui::Context) {
        let channels = (self.current_channel, self.thread_panel);
        let lists = [channels.0, channels.1].into_iter().flatten().filter_map(|c| self.store.messages.get(&c));
        self.gifts.watch(channels, self.store.me_id(), lists.flat_map(|cm| cm.list.iter()));
        let (send, wake) = self.gifts.due(Instant::now());
        if let Some((code, agreement)) = send {
            self.backend.send(Command::LookupGift { code, agreement });
        }
        if let Some(wait) = wake {
            ctx.request_repaint_after(wait);
        }
    }

    pub fn gift_looked_up(&mut self, code: &str, answer: gifts::Answer) {
        // (Without the code: it is worth money.)
        match &answer {
            Ok((status, _)) if !(200..=299).contains(status) => log::info!("gift: a lookup was answered {status}"),
            Err(e) => log::warn!("gift: a lookup got no answer: {e}"),
            Ok(_) => {}
        }
        self.gifts.looked_up(code, answer, Instant::now());
    }

    /// You, as gifts see you.
    fn gift_viewer(&self) -> Viewer {
        let me = self.store.me.as_ref();
        Viewer {
            id: self.store.me_id(),
            name: me.map(|u| crate::streamer::name(u).into_owned()).unwrap_or_default(),
            // (Discord only leaves it out for accounts that aren't yours.)
            verified: me.and_then(|u| u.verified).unwrap_or(true),
            nitro: me.and_then(|u| u.premium_type).is_some_and(|p| p > 0),
        }
    }

    /// The cards for a message's gifts, under its text.
    pub(super) fn gift_cards(&self, ui: &mut Ui, m: &Message, actions: &mut Vec<UiAction>) {
        let Some(codes) = self.gifts.of(m) else { return };
        for code in codes.iter() {
            ui.add_space(4.0);
            self.gift_card(ui, m, code, actions);
        }
    }

    fn gift_card(&self, ui: &mut Ui, m: &Message, code: &str, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let (size, wide) = layout(ui.available_width());
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        if !ui.is_rect_visible(rect) {
            return;
        }
        ui.painter().rect(rect, 8.0, t.surface_high, Stroke::new(1.0_f32, t.border_subtle));
        let state = self.gifts.state(code);
        let gift = self.gifts.gift(code);
        let giver = gift.and_then(|g| g.giver.as_ref()).map(|u| crate::streamer::username(u).into_owned());
        let Some(Card { title, body, label, press, notes }) = gifts::card(state, m, &self.gift_viewer(), giver, chrono::Utc::now().timestamp()) else {
            return skeleton(ui, t, rect, wide);
        };
        let (picture, words) = places(rect, wide);
        // Its box or its picture; a dead link has neither, and all the room for its words.
        let shown = matches!(state, State::Found(_)) && press != Press::Inventory && !(press == Press::Off && gift.is_some_and(|g| g.expired(chrono::Utc::now().timestamp())));
        let words = if shown || !wide { words } else { Rect::from_min_max(words.min, pos2(rect.right() - 17.0, words.bottom())) };
        match gift.filter(|_| shown) {
            Some(g) => {
                let clip = ui.painter().clip_rect().intersect(picture);
                let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(picture));
                inside.set_clip_rect(clip);
                match g.style {
                    Some(s) if wintry(s) => {
                        winter(&inside, picture);
                        let w = picture.height() * 1.1;
                        paint_box(&inside, t, pos2(picture.right() + 8.0 - w, picture.bottom() + if wide { 24.0 } else { 18.0 }), w, s, if g.redeemed { Moving::Open } else { Moving::Idle }, 0.0);
                    }
                    Some(s) => {
                        let (left, up, w) = if wide { (36.0, 24.0, 234.0) } else { (28.0, 6.0, 174.0) };
                        paint_box(&inside, t, pos2(picture.left() + left, picture.bottom() - up), w, s, if g.redeemed { Moving::Open } else { Moving::Idle }, 0.0);
                    }
                    None => {
                        inside.painter().rect_filled(picture, 4.0, t.bg_tertiary);
                        match &g.picture {
                            Some(url) => super::paint_cover(&inside, picture, url, Rounding::same(4.0)),
                            None => gift_icon(&inside, t, picture),
                        }
                    }
                }
            }
            None if wide => {}
            None => {
                ui.painter().rect_filled(picture, 4.0, t.bg_tertiary);
                gift_icon(ui, t, picture);
            }
        }
        // Title, text, then the button's row along the bottom.
        let g = ui.painter().layout(title, bold_font(18.0), t.header_primary, words.width());
        let below = words.top() + g.size().y + 8.0;
        ui.painter().galley(words.min, g, t.header_primary);
        let row = Rect::from_min_max(pos2(words.left(), words.bottom() - 32.0), words.max);
        if sentence(ui, t, Rect::from_min_max(pos2(words.left(), below), pos2(words.right(), row.top() - 8.0)), &body, 15.0, t.text_normal, false) {
            actions.push(UiAction::Gift { code: code.to_string(), press: None, msg: m.id, channel: m.channel_id });
        }
        let b = Rect::from_min_size(row.min, vec2(button_width(ui, &label), 32.0));
        let claiming = self.gifts.claiming.contains_key(code);
        let r = button(ui, t, b, egui::Id::new(("gift", m.id, code)), &label, Look::Brand, press != Press::Off, claiming);
        super::a11y(&r, egui::WidgetType::Button, label);
        if r.clicked() {
            actions.push(UiAction::Gift { code: code.to_string(), press: Some(press), msg: m.id, channel: m.channel_id });
        }
        let with = self.store.channels.get(&m.channel_id).filter(|c| c.kind == discord::model::channel_kind::DM).and_then(|c| c.recipients.first()).map(|u| u.id);
        let offered = self.demo || self.store.apex.on("2026-10-dm-gift-back-button");
        if offered && gifts::gift_back(&m.author, self.store.me_id(), with, self.store.blocked(m.author.id), state) {
            let label = crate::i18n::tr("Gift Back").to_string();
            let b = Rect::from_min_size(pos2(b.right() + 8.0, row.top()), vec2(button_width(ui, &label), 32.0));
            let r = button(ui, t, b, egui::Id::new(("gift_back", m.id, code)), &label, Look::Brand, true, false);
            super::a11y(&r, egui::WidgetType::Button, label);
            if r.clicked() {
                actions.push(UiAction::Gift { code: code.to_string(), press: Some(Press::Back), msg: m.id, channel: m.channel_id });
            }
        }
        let mut y = row.bottom();
        for note in notes.iter().rev() {
            let g = ui.painter().layout_no_wrap(note.clone(), FontId::proportional(12.0), t.text_muted);
            y -= g.size().y;
            ui.painter().galley(pos2(row.right() - g.size().x, y), g, t.text_muted);
        }
    }

    /// A card's button, or "Verify your account" in its text (`None`).
    pub(super) fn gift_pressed(&mut self, code: String, press: Option<Press>, msg: Id, channel: Id) {
        let ctx = self.ctx.clone();
        let mut settings = |tab| {
            self.settings_open = true;
            self.settings_tab = tab;
        };
        match press {
            None => settings(crate::app::SettingsTab::Account),
            Some(Press::Inventory) => settings(crate::app::SettingsTab::GiftInventory),
            Some(Press::Promotion) => self.open_checkout(crate::checkout_view::Page::Promotion { code }),
            Some(Press::Retry) => self.gifts.retry(&code),
            Some(Press::Back) => self.open_checkout(super::nitro::gift_checkout()),
            Some(Press::Open) => {
                let m = self.store.messages.get(&channel).and_then(|cm| cm.list.iter().find(|m| m.id == msg));
                // Only a gift message has a note; another's text is the link itself.
                let note = m.filter(|m| m.kind == gifts::CUSTOM_GIFT).map(|m| m.content.clone());
                let info = m.and_then(|m| m.gift_info.as_deref());
                self.gifts.window = Some(Window {
                    code,
                    channel: Some(channel),
                    note,
                    emoji: info.and_then(|i| i.emoji.clone()),
                    sound: info.and_then(|i| i.sound.as_ref()).and_then(|s| s.id).filter(|id| id.0 != 0),
                    since: ctx.input(|i| i.time),
                    ..Default::default()
                });
            }
            Some(Press::Off) => {}
        }
    }

    /// Claim the window's gift: only its button gets here.
    fn claim_gift(&mut self, captcha: Option<discord::model::CaptchaAnswer>) {
        let Some(w) = &self.gifts.window else { return };
        let (code, channel) = (w.code.clone(), w.channel);
        self.gifts.claiming.insert(code.clone(), captcha.is_some());
        log::info!("gift: claiming one");
        self.backend.send(Command::ClaimGift { code, channel, captcha });
    }

    /// The captcha for claiming was solved.
    pub(crate) fn gift_captcha_solved(&mut self, captcha: discord::model::CaptchaAnswer) {
        self.claim_gift(Some(captcha));
    }

    /// Or closed: the gift is still there to claim.
    pub(crate) fn gift_captcha_closed(&mut self, code: &str) {
        self.gifts.claiming.remove(code);
    }

    pub fn gift_claimed(&mut self, code: &str, answer: gifts::Answer) {
        let solved = self.gifts.claiming.get(code).copied().unwrap_or(false);
        let challenge = match &answer {
            Ok((400..=499, body)) => crate::captcha_view::Challenge::from_error(&body.to_string()),
            _ => None,
        };
        // (One captcha: a second in a row means Discord didn't take the first.)
        if let (Some(challenge), false, true) = (&challenge, solved, self.captcha.is_none()) {
            log::info!("captcha: Discord wants one to claim a gift");
            self.captcha = Some(crate::app::CaptchaPrompt {
                msg: Default::default(),
                friend: None,
                friend_stranger: false,
                friend_name: None,
                server: None,
                profile_save: false,
                api: None,
                gift: Some(code.to_string()),
                challenge: challenge.clone(),
                view: None,
                rect: None,
                error: None,
            });
            return;
        }
        let answer = if challenge.is_some() { Err(crate::i18n::tr("Discord didn't accept the captcha. Try again.").to_string()) } else { answer };
        let classic = self.store.me.as_ref().and_then(|u| u.premium_type) == Some(1);
        match self.gifts.claimed(code, answer, classic) {
            Ok(()) => log::info!("gift: claimed"),
            Err(e) => {
                log::warn!("gift: not claimed: {e}");
                // The window was closed meanwhile: say it anyway.
                if self.gifts.window.as_ref().is_none_or(|w| w.code != code) {
                    self.toast(e, true);
                }
            }
        }
    }

    /// The window that opens a gift.
    pub fn gift_window_ui(&mut self, ctx: &egui::Context) {
        match self.gifts.take_opening() {
            Some(Ok(code)) => self.gifts.window = Some(Window { code, since: ctx.input(|i| i.time), ..Default::default() }),
            Some(Err(e)) => self.toast(crate::i18n::tr(e), true),
            None => {}
        }
        let Some(win) = self.gifts.window.clone() else { return };
        let Some(gift) = self.gifts.gift(&win.code).cloned() else {
            // Revoked while it was open (or claimed too late): Discord's words for it.
            match &win.failed {
                Some(e) => {
                    let e = e.clone();
                    self.gifts.window = None;
                    self.toast(e, true);
                }
                None => self.gifts.window = None,
            }
            return;
        };
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        let now = ctx.input(|i| i.time);
        let claiming = self.gifts.claiming.contains_key(&win.code);
        let step = win.step(&gift, claiming);
        let age = now - win.since;
        let fade = (age / 0.15).clamp(0.0, 1.0) as f32;
        if fade < 1.0 {
            ctx.request_repaint();
        }
        // (The captcha takes the keys while it is open.)
        let mut close = self.captcha.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let backdrop = egui::Area::new(egui::Id::new("gift_window_dim")).order(egui::Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            ui.set_opacity(fade);
            let (_, r) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(178));
            r.clicked()
        });
        let mut pressed = false;
        let body = egui::Area::new(egui::Id::new("gift_window")).order(egui::Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.ctx().move_to_top(ui.layer_id());
            ui.set_opacity(fade);
            egui::Frame::none().fill(t.surface_high).rounding(12.0).stroke(Stroke::new(1.0_f32, super::modal_border(&t))).shadow(egui::epaint::Shadow { offset: vec2(0.0, 12.0), blur: 24.0, spread: 0.0, color: Color32::from_black_alpha(61) }).inner_margin(24.0).show(ui, |ui| {
                ui.set_width(WINDOW - 48.0);
                ui.spacing_mut().item_spacing.y = 8.0;
                pressed = self.gift_window_body(ui, &t, &win, &gift, step, claiming);
            });
            // Discord's ✕.
            let r = ui.min_rect();
            let x = Rect::from_min_size(pos2(r.right() - 40.0, r.top() + 12.0), vec2(28.0, 28.0));
            let xr = ui.interact(x, egui::Id::new("gift_window_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            super::a11y(&xr, egui::WidgetType::Button, crate::i18n::tr("Close"));
            super::paint_icon(ui.painter(), x.shrink(6.0), icon::CLOSE, if xr.hovered() { t.interactive_hover } else { t.interactive_normal });
            close |= xr.clicked();
        });
        if let Some(at) = win.unboxed.filter(|_| step != Step::Failed) {
            confetti(ctx, body.response.rect, (now - at) as f32, win.emoji.as_ref());
        }
        let outside = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| !body.response.rect.contains(p));
        close |= backdrop.inner && outside && age > 0.2;
        if pressed {
            match step {
                Step::Box => {
                    if let Some(w) = &mut self.gifts.window {
                        w.unboxed = Some(now);
                    }
                    if let Some(sound) = win.sound {
                        self.play_sound(sound, 1.0);
                    }
                }
                Step::Confirm => self.claim_gift(None),
                Step::Done | Step::Failed => close = true,
            }
        }
        if close && !self.gifts.claiming.contains_key(&win.code) {
            self.gifts.window = None;
        }
    }

    /// True when its button was pressed.
    fn gift_window_body(&self, ui: &mut Ui, t: &Theme, win: &Window, gift: &gifts::Gift, step: Step, claiming: bool) -> bool {
        let me = self.gift_viewer().name;
        let giver = gift.giver.as_ref().map(|u| crate::streamer::name(u).into_owned());
        let words = gifts::words(step, gift, win, &me, giver.as_deref());
        let w = ui.available_width();
        // The box, or the picture of what's in it.
        let style = gift.style.or(win.note.is_some().then_some(STANDARD)).filter(|_| step != Step::Failed);
        let picture = gift.picture.as_ref().filter(|_| style.is_none() && step != Step::Failed);
        let heading = |ui: &mut Ui| {
            for (i, line) in words.heading.iter().enumerate() {
                let (font, color) = if i == 0 { (bold_font(20.0), t.header_primary) } else { (medium(16.0), t.text_normal) };
                let mut job = egui::text::LayoutJob::simple(line.clone(), font, color, w - 56.0);
                job.halign = egui::Align::Center;
                let g = ui.fonts(|f| f.layout_job(job));
                let (r, _) = ui.allocate_exact_size(vec2(w, g.size().y), Sense::hover());
                ui.painter().galley(pos2(r.center().x, r.top()), g, color);
            }
        };
        if let Some(url) = picture {
            let (r, _) = ui.allocate_exact_size(vec2(w, 200.0), Sense::hover());
            ui.painter().rect_filled(r, 8.0, t.bg_tertiary);
            super::paint_cover(ui, r, url, Rounding::same(8.0));
            ui.add_space(4.0);
        }
        heading(ui);
        if let Some(s) = style {
            let height = 236.0;
            let (r, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
            let (_, size, _) = animation(s, Moving::Idle);
            let width = (height * size.x / size.y).min(w);
            let moving = match (win.unboxed, win.boxed(gift)) {
                (Some(_), _) => Moving::Opening,
                (None, true) => Moving::Idle,
                (None, false) => Moving::Open,
            };
            paint_box(ui, t, pos2(r.center().x - width / 2.0, r.bottom()), width, s, moving, win.unboxed.unwrap_or(0.0));
            if moving == Moving::Idle {
                prepare_opening(ui, width, s);
            }
        }
        if !words.body.is_empty() {
            let text: String = words.body.iter().map(|p| match p { Part::Plain(s) | Part::Strong(s) | Part::Verify(s) => s.as_str() }).collect();
            let h = ui.painter().layout(text, medium(15.0), t.text_normal, w).size().y;
            let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            sentence(ui, t, r, &words.body, 15.0, t.text_normal, true);
        }
        // The giver's note, once the box is open.
        let own = gift.giver.as_ref().map(|u| u.id) == self.store.me_id();
        if let Some(note) = win.note.as_deref().filter(|n| step == Step::Confirm && !n.is_empty() && !own) {
            egui::Frame::none().fill(overlay(0.06)).rounding(8.0).inner_margin(12.0).show(ui, |ui| {
                ui.set_width(w - 24.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                if let Some(name) = &giver {
                    ui.label(RichText::new(crate::i18n::trf("From: {sender}", &[("sender", name)])).size(13.0).color(t.text_muted));
                }
                ui.label(RichText::new(note).font(medium(16.0)).color(t.header_primary));
            });
        }
        ui.add_space(8.0);
        let (b, _) = ui.allocate_exact_size(vec2(w, 40.0), Sense::hover());
        let r = button(ui, t, b, egui::Id::new(("gift_window", step as u8)), &words.button, Look::Brand, true, claiming);
        super::a11y(&r, egui::WidgetType::Button, words.button.clone());
        r.clicked()
    }
}

/// Confetti (or the giver's emoji) bursting from the window, `at` seconds in.
fn confetti(ctx: &egui::Context, window: Rect, at: f32, emoji: Option<&discord::model::ReactionEmoji>) {
    if !(0.0..CONFETTI_SECS).contains(&at) || super::REDUCED_MOTION.load(Ordering::Relaxed) {
        return;
    }
    ctx.request_repaint();
    let picture = emoji.and_then(|e| super::emoji_image(e.id, e.name.as_deref(), false));
    const COLOURS: [Color32; 6] =
        [Color32::from_rgb(0x58, 0x65, 0xf2), Color32::from_rgb(0x57, 0xf2, 0x87), Color32::from_rgb(0xfe, 0xe7, 0x5c), Color32::from_rgb(0xeb, 0x45, 0x9e), Color32::from_rgb(0xff, 0x73, 0xfa), Color32::from_rgb(0x00, 0xb0, 0xf4)];
    egui::Area::new(egui::Id::new("gift_confetti")).order(egui::Order::Foreground).fixed_pos(ctx.screen_rect().min).interactable(false).show(ctx, |ui| {
        ui.ctx().move_to_top(ui.layer_id());
        ui.set_opacity(((CONFETTI_SECS - at) / 1.0).clamp(0.0, 1.0));
        for i in 0..90u32 {
            let [x, y, spin, size] = scatter(i);
            let speed = vec2((x - 0.5) * 900.0, -(350.0 + y * 550.0));
            // Slowed by the air, then falling.
            let drag = (1.0 - (-1.6 * at).exp()) / 1.6;
            let p = pos2(window.center().x, window.top() + window.height() * 0.45) + speed * drag + vec2((at * 3.0 + spin * 6.0).sin() * 12.0, 260.0 * at * at * 0.5);
            match &picture {
                Some(uri) => egui::Image::new(uri).show_loading_spinner(false).paint_at(ui, Rect::from_center_size(p, vec2(14.0, 14.0) + vec2(12.0, 12.0) * size)),
                None => {
                    let (w, h) = (4.0 + 5.0 * size, 7.0 + 6.0 * size);
                    // It tumbles: turning, and thinner as it shows its edge.
                    let rot = egui::emath::Rot2::from_angle(spin * std::f32::consts::TAU + at * (2.0 + 6.0 * spin));
                    let thin = (at * (4.0 + 5.0 * x)).cos().abs().max(0.15);
                    let corner = |a: f32, b: f32| p + rot * vec2(a * w * 0.5, b * h * 0.5 * thin);
                    ui.painter().add(egui::Shape::convex_polygon(vec![corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)], COLOURS[i as usize % COLOURS.len()], Stroke::NONE));
                }
            }
        }
    });
}

/// Four numbers in 0..1 for piece `i`, the same every frame.
fn scatter(i: u32) -> [f32; 4] {
    let mut x = (i + 1).wrapping_mul(0x9e37_79b9);
    std::array::from_fn(|_| {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (x >> 8) as f32 / 16_777_216.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_box_has_its_animations_and_unknown_ones_the_standard() {
        for style in 1..=12 {
            for moving in [Moving::Idle, Moving::Opening, Moving::Open] {
                let (url, size, ms) = animation(style, moving);
                assert!(url.starts_with("https://discord.com/assets/") || url.starts_with("https://cdn.discordapp.com/assets/content/"), "{style}: {url}");
                assert!(size.x >= size.y, "{style}: a square frame holds it along the top");
                assert_eq!(ms > 0, moving == Moving::Opening, "{style}: only bursting open has an end");
            }
        }
        assert_eq!(animation(200, Moving::Idle), animation(STANDARD, Moving::Idle));
    }

    #[test]
    fn the_card_fits_its_room() {
        for room in [100.0, 239.0, 240.0, 659.0, 660.0, 1200.0] {
            let (size, wide) = layout(room);
            assert!(size.x <= room, "{room}");
            let rect = Rect::from_min_size(pos2(0.0, 0.0), size);
            let (picture, words) = places(rect, wide);
            assert!(rect.contains_rect(picture) && rect.contains_rect(words), "{room}");
            assert!(!picture.intersects(words), "{room}: the text isn't over the picture");
        }
        assert!(!layout(659.0).1 && layout(660.0).1);
    }

    #[test]
    fn confetti_spreads_and_stays_put_between_frames() {
        let all: Vec<_> = (0..90).map(scatter).collect();
        assert!(all.iter().flatten().all(|v| (0.0..1.0).contains(v)));
        let left = all.iter().filter(|p| p[0] < 0.5).count();
        assert!((25..=65).contains(&left), "both ways: {left} of 90 to the left");
        assert_eq!(scatter(7), scatter(7));
    }
}
