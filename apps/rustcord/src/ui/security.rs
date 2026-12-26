//! Settings → My Account → Multi-Factor Authentication, as Discord's: security
//! keys, the authenticator app, SMS and backup codes, with their windows.
//!
//! Secrets and codes live only in [`Security`], which is dropped when Settings
//! closes; Discord's answers that carry them are handled at once, never kept.

use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, FontId, Frame, Id, Key, Label, Margin, Rect, RichText, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};

use super::button::Button;
use super::settings::ButtonKind;
use super::guild_menu::{dialog_over, footer};
use super::moderation::secret_box;
use super::settings::{button_row, divider, note};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;

/// Answers to this page's requests carry one of these.
pub(crate) const TAG: &str = "sec:";
const TOTP_ON: &str = "sec:totp-on";
const TOTP_OFF: &str = "sec:totp-off";
const SMS_ON: &str = "sec:sms-on";
const SMS_OFF: &str = "sec:sms-off";
const CHALLENGE: &str = "sec:challenge";
const CODES: &str = "sec:codes";
const KEY: &str = "sec:key";
/// The security keys (no secrets: an ordinary, kept answer).
const KEYS: &str = "mfa:keys";
const KEYS_PATH: &str = "/users/@me/mfa/webauthn/credentials";

/// `authenticator_types`, as Discord numbers them.
const WEBAUTHN: u64 = 1;
const TOTP: u64 = 2;
/// User flags.
const STAFF: u64 = 1;
const PARTNER: u64 = 2;
const MFA_SMS: u64 = 16;

#[derive(Default)]
pub(crate) struct Security {
    window: Option<Window>,
    /// The window's error, or the page's when no window is up.
    pub(super) error: Option<String>,
    /// Backup codes and whether each is used.
    codes: Vec<(String, bool)>,
    /// The emailed verification key that showed them, and its nonces.
    key: String,
    view_nonce: String,
    regenerate_nonce: String,
    /// The codes were downloaded from the "2FA is activated" window.
    saved: bool,
    reveal_phone: bool,
    /// The phone or account-removal window.
    pub(super) account: Option<super::account_windows::AccountWindow>,
}

impl Security {
    pub(super) fn window_open(&self) -> bool {
        self.window.is_some() || self.account.is_some()
    }
}

enum Window {
    Enable { secret: String, code: String, qr: Option<crate::qr::Code> },
    Activated,
    SkipBackup,
    RemoveTotp,
    RemoveSms { password: String },
    /// The password before backup codes, then the key Discord emails.
    CodesPassword { password: String },
    CodesKey { password: String, key: String, resent: bool },
    RenameKey { id: String, was: String, name: String },
    RemoveKey { id: String, name: String },
}

fn page_id() -> Id {
    Id::new("settings_mfa")
}

pub(super) fn page_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(page_id())).unwrap_or(false)
}

pub(super) fn set_page(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(page_id(), open));
}

fn flags(me: &Value) -> u64 {
    me["flags"].as_u64().unwrap_or(0)
}

fn has_factor(me: &Value, factor: u64) -> bool {
    me["authenticator_types"].as_array().is_some_and(|a| a.iter().any(|v| v.as_u64() == Some(factor)))
}

/// Whether an authenticator app is set up. (Without Discord's list of
/// factors, having two-factor at all can only have meant one.)
fn has_totp(me: &Value) -> bool {
    match me["authenticator_types"].is_array() {
        true => has_factor(me, TOTP),
        false => me["mfa_enabled"].as_bool() == Some(true),
    }
}

/// `me` after a factor was added or taken away.
fn set_factor(me: &mut Value, factor: u64, on: bool) {
    let mut all: Vec<u64> = me["authenticator_types"].as_array().into_iter().flatten().filter_map(Value::as_u64).filter(|f| *f != factor).collect();
    if on {
        all.push(factor);
    }
    // (SMS is a backup for the others, not two-factor by itself.)
    me["mfa_enabled"] = json!(all.contains(&TOTP) || all.contains(&WEBAUTHN));
    me["authenticator_types"] = json!(all);
}

/// Why SMS can't be turned on, in Discord's order.
fn sms_blocked(me: &Value) -> Option<&'static str> {
    if flags(me) & STAFF != 0 {
        Some("Staff cannot enable SMS authentication.")
    } else if flags(me) & PARTNER != 0 {
        Some("Partnered server owners cannot enable SMS authentication.")
    } else if me["email"].as_str().is_none_or(str::is_empty) {
        Some("You must add an email to your account to enable SMS authentication.")
    } else {
        None
    }
}

/// A new authenticator secret, as Discord's client makes and shows it: 20
/// random bytes in lowercase base32, in fours.
fn secret_text(bytes: [u8; 20]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let (mut out, mut held, mut bits) = (String::new(), 0u32, 0);
    let mut letters = 0;
    for b in bytes {
        held = held << 8 | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            if letters > 0 && letters % 4 == 0 {
                out.push(' ');
            }
            out.push(ALPHABET[(held >> bits & 31) as usize] as char);
            letters += 1;
        }
    }
    out
}

/// The secret as it is sent and put in the code: no spaces, capitals.
fn secret_key(shown: &str) -> String {
    shown.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_uppercase()
}

/// The `otpauth` address an authenticator app reads from the QR code.
fn otpauth(email: &str, secret: &str) -> String {
    // (As `encodeURI` leaves an address's usual characters.)
    let mut account = String::new();
    for b in email.bytes() {
        match b {
            b if b.is_ascii_alphanumeric() || b"-_.!~*'();/?:@&=+$,#".contains(&b) => account.push(b as char),
            b => account.push_str(&format!("%{b:02X}")),
        }
    }
    format!("otpauth://totp/Discord:{account}?secret={}&issuer=Discord", secret_key(secret))
}

fn codes_from(v: &Value) -> Vec<(String, bool)> {
    let mut codes: Vec<(String, bool)> = v["backup_codes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c["code"].as_str()?.to_string(), c["consumed"].as_bool().unwrap_or(false))))
        .collect();
    codes.sort();
    codes
}

/// "abcd-1234", as Discord shows a backup code.
fn dashed(code: &str) -> String {
    match code.char_indices().nth(4) {
        Some((at, _)) => format!("{}-{}", &code[..at], &code[at..]),
        None => code.to_string(),
    }
}

/// The text of `discord_backup_codes.txt`.
fn codes_file(codes: &[(String, bool)], heading: Option<String>) -> String {
    let lines: Vec<String> = codes.iter().map(|(c, used)| if *used { format!("* {} ({})", dashed(c), tr("used")) } else { format!("* {}", dashed(c)) }).collect();
    match heading {
        Some(h) => format!("{h}\r\n\r\n{}", lines.join("\r\n")),
        None => lines.join("\r\n"),
    }
}

/// True if written (a cancelled dialog is not).
fn save_codes(text: &str) -> Result<bool, String> {
    let Some(path) = rfd::FileDialog::new().set_title(tr("Download Backup Codes")).set_file_name("discord_backup_codes.txt").save_file() else { return Ok(false) };
    std::fs::write(path, text).map(|()| true).map_err(|e| e.to_string())
}

/// The QR code, dark on white with its quiet zone, `side` px square.
pub(super) fn paint_qr(ui: &mut Ui, code: &crate::qr::Code, side: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 4.0, Color32::WHITE);
    let ppp = ui.ctx().pixels_per_point();
    let cell = side / (code.size + 8) as f32;
    // Edges on whole pixels, so no seams show between modules.
    let at = |from: f32, i: usize| ((from + cell * (i + 4) as f32) * ppp).round() / ppp;
    for y in 0..code.size {
        for x in 0..code.size {
            if code.dark[y * code.size + x] {
                p.rect_filled(Rect::from_min_max(pos2(at(rect.left(), x), at(rect.top(), y)), pos2(at(rect.left(), x + 1), at(rect.top(), y + 1))), 0.0, Color32::BLACK);
            }
        }
    }
}

fn heading(ui: &mut Ui, t: &Theme, title: &str, desc: &str) {
    ui.label(RichText::new(tr(title)).font(crate::style::medium(16.0)).color(t.header_primary));
    if !desc.is_empty() {
        ui.add_space(4.0);
        ui.add(Label::new(RichText::new(tr(desc)).size(14.0).color(t.text_muted)).wrap());
    }
    ui.add_space(12.0);
}

fn text(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add(Label::new(RichText::new(text).size(16.0).color(t.text_normal)).wrap());
}

fn error_line(ui: &mut Ui, t: &Theme, error: &Option<String>) {
    if let Some(e) = error {
        ui.add_space(8.0);
        ui.add(Label::new(RichText::new(e).size(14.0).color(t.danger)).wrap());
    }
}

/// Cancel and the action, right-aligned: `Some(true)` for the action.
pub(super) fn answer_row(ui: &mut Ui, t: &Theme, kind: ButtonKind, action: &str, ready: bool, busy: bool) -> Option<bool> {
    let mut out = None;
    ui.add_space(24.0);
    footer(ui, |ui| {
        if Button::new(kind, action).enabled(ready && !busy).loading(busy).show(ui, t).clicked() {
            out = Some(true);
        }
        if Button::secondary("Cancel").show(ui, t).clicked() {
            out = Some(false);
        }
    });
    out
}

/// Only a code's digits, and no more than it has: pasted text can hold anything.
pub(super) fn digits(code: &mut String, most: usize) {
    code.retain(|c| c.is_ascii_digit());
    code.truncate(most);
}

/// A labelled box, focused when nothing else is, and whether Enter was
/// pressed in it.
pub(super) fn field(ui: &mut Ui, t: &Theme, id: &str, label: &str, value: &mut String, secret: bool) -> bool {
    ui.label(RichText::new(tr(label)).font(crate::style::medium(16.0)).color(t.header_primary));
    ui.add_space(8.0);
    let typed = secret_box(ui, t, Id::new(id), value, "", secret);
    // (Asked before focus is taken back, which would hide that it was lost.)
    let entered = typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if ui.memory(|m| m.focused().is_none()) {
        typed.request_focus();
    }
    entered
}

impl RustCord {
    /// Your account as Settings knows it (`GET /users/@me`, else the gateway).
    pub(super) fn own_account(&self) -> Value {
        match self.api_results.get("us:me") {
            Some(Ok(v)) => v.clone(),
            _ => self.store.me.as_ref().and_then(|u| serde_json::to_value(u).ok()).unwrap_or(Value::Null),
        }
    }

    /// Show a change Discord accepted, without asking for the account again.
    pub(super) fn patch_own_account(&mut self, change: impl FnOnce(&mut Value)) {
        let mut me = self.own_account();
        change(&mut me);
        self.api_results.insert("us:me".into(), Ok(me));
    }

    fn security_send(&mut self, tag: &str, method: Method, path: &str, body: Option<Value>) {
        self.security.error = None;
        self.api_account(tag, method, path, body);
    }

    /// A new login key in an answer (two-factor turned on or off).
    fn take_token(&mut self, v: &Value) {
        if let Some(token) = v["token"].as_str().filter(|t| !t.is_empty()) {
            self.login_with_token(token.to_string());
        }
    }

    pub(crate) fn security_answer(&mut self, tag: &str, result: Result<Value, String>) {
        let v = match result {
            Ok(v) => v,
            Err(e) => {
                self.security.error = Some(e);
                return;
            }
        };
        match tag {
            t if t.starts_with("sec:phone-") || t == "sec:remove-account" => self.account_window_answer(t, &v),
            TOTP_ON => {
                self.security.codes = codes_from(&v);
                (self.security.window, self.security.saved) = (Some(Window::Activated), false);
                self.patch_own_account(|me| set_factor(me, TOTP, true));
                self.take_token(&v);
            }
            TOTP_OFF => {
                self.security.codes.clear();
                self.security.key.clear();
                self.patch_own_account(|me| set_factor(me, TOTP, false));
                self.take_token(&v);
            }
            SMS_ON => self.patch_own_account(|me| me["flags"] = json!(flags(me) | MFA_SMS)),
            SMS_OFF => {
                self.security.window = None;
                self.patch_own_account(|me| me["flags"] = json!(flags(me) & !MFA_SMS));
            }
            CHALLENGE => {
                let (Some(view), Some(regenerate)) = (v["nonce"].as_str(), v["regenerate_nonce"].as_str()) else {
                    self.security.error = Some(tr("Uh oh, something went wrong. Please try again later.").into());
                    return;
                };
                (self.security.view_nonce, self.security.regenerate_nonce) = (view.into(), regenerate.into());
                match &mut self.security.window {
                    Some(Window::CodesPassword { password }) => {
                        let password = std::mem::take(password);
                        self.security.window = Some(Window::CodesKey { password, key: String::new(), resent: false });
                    }
                    Some(Window::CodesKey { resent, .. }) => *resent = true,
                    _ => {}
                }
            }
            CODES => {
                self.security.codes = codes_from(&v);
                if let Some(Window::CodesKey { key, .. }) = &self.security.window {
                    self.security.key = key.trim().to_string();
                    self.security.window = None;
                }
            }
            _ => {
                // A key renamed (the answer is it) or removed (the tag names it).
                if let Some(Ok(Value::Array(list))) = self.api_results.get_mut(KEYS) {
                    match tag.strip_prefix("sec:key-del:") {
                        Some(gone) => list.retain(|k| k["id"].as_str() != Some(gone)),
                        None => list.iter_mut().filter(|k| k["id"] == v["id"]).for_each(|k| *k = v.clone()),
                    }
                    let none_left = list.is_empty();
                    if none_left {
                        self.patch_own_account(|me| set_factor(me, WEBAUTHN, false));
                    }
                }
                self.security.window = None;
            }
        }
    }

    /// Whether a server with paid subscriptions is yours to run, which keeps
    /// two-factor on.
    fn runs_subscriptions(&self) -> bool {
        self.store.guilds.iter().any(|(id, g)| g.guild.has_feature("ROLE_SUBSCRIPTIONS_AVAILABLE_FOR_PURCHASE") && self.store.has_perm(*id, discord::model::permissions::ADMINISTRATOR))
    }

    /// The header's "Account / Multi-Factor Authentication".
    pub(super) fn mfa_breadcrumb(&mut self, ui: &mut Ui, t: &Theme, at: egui::Pos2) {
        let account = tr("Account");
        let size = ui.fonts(|f| f.layout_no_wrap(account.to_string(), FontId::proportional(16.0), t.interactive_normal).size());
        let back = Rect::from_min_size(pos2(at.x, at.y - 10.0), size);
        let resp = ui.interact(back, Id::new("mfa-breadcrumb"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let color = if resp.hovered() { t.interactive_hover } else { t.interactive_normal };
        ui.painter().text(back.left_center(), egui::Align2::LEFT_CENTER, account, FontId::proportional(16.0), color);
        let slash = ui.painter().text(pos2(back.right() + 8.0, at.y), egui::Align2::LEFT_CENTER, "/", FontId::proportional(16.0), color);
        ui.painter().text(pos2(slash.right() + 8.0, at.y), egui::Align2::LEFT_CENTER, tr("Multi-Factor Authentication"), crate::style::medium(16.0), t.text_normal);
        if resp.clicked() {
            set_page(ui.ctx(), false);
        }
    }

    pub(super) fn mfa_page(&mut self, ui: &mut Ui, t: &Theme) {
        self.api_get_once("us:me", "/users/@me");
        self.api_get_once(KEYS, KEYS_PATH);
        let me = self.own_account();
        if self.security.window.is_none() {
            error_line(ui, t, &self.security.error);
        }
        self.security_keys(ui, t, &me);
        divider(ui, t);
        self.authenticator(ui, t, &me);
        if has_totp(&me) {
            divider(ui, t);
            self.sms(ui, t, &me);
        }
        if me["mfa_enabled"].as_bool() == Some(true) {
            divider(ui, t);
            self.backup_codes(ui, t);
        }
    }

    fn security_keys(&mut self, ui: &mut Ui, t: &Theme, me: &Value) {
        heading(ui, t, "Security Keys", "Use your fingerprint, face, screenlock, or security key when logging in.");
        match self.api_results.get(KEYS) {
            None => {
                ui.add(egui::Spinner::new().size(20.0));
            }
            Some(Err(e)) => {
                let e = Some(e.clone());
                error_line(ui, t, &e);
                if Button::secondary("Try again").show(ui, t).clicked() {
                    self.api(KEYS, Method::GET, KEYS_PATH, None);
                }
            }
            Some(Ok(list)) => {
                let mut open = None;
                for k in list.as_array().into_iter().flatten() {
                    let (Some(id), name) = (k["id"].as_str(), k["name"].as_str().unwrap_or_default()) else { continue };
                    Frame::none().fill(crate::style::overlay(0.04)).rounding(8.0).inner_margin(Margin::symmetric(14.0, 10.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(name).size(16.0).color(t.header_primary));
                                if let Some(at) = super::moderation::unix_of(&k["last_used"]) {
                                    let when = crate::dates::cached(at, crate::dates::Shown::Format(crate::dates::Format::Date));
                                    ui.label(RichText::new(trf("Last used {lastUsed}", &[("lastUsed", &when)])).size(14.0).color(t.text_muted));
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if Button::new(ButtonKind::CriticalSecondary, "Delete").show(ui, t).clicked() {
                                    open = Some(Window::RemoveKey { id: id.into(), name: name.into() });
                                }
                                if Button::secondary("Edit").show(ui, t).clicked() {
                                    open = Some(Window::RenameKey { id: id.into(), was: name.into(), name: String::new() });
                                }
                            });
                        });
                    });
                    ui.add_space(6.0);
                }
                if open.is_some() {
                    (self.security.window, self.security.error) = (open, None);
                }
            }
        }
        if me["verified"].as_bool() != Some(false) && button_row(ui, t, "Add Security Key", "Adding one needs a browser: RustCord can't talk to the key itself.", "Open on discord.com", ButtonKind::Secondary) {
            self.open_discord(ui, "add a security key");
        }
    }

    fn authenticator(&mut self, ui: &mut Ui, t: &Theme, me: &Value) {
        heading(ui, t, "Authenticator App", "Use an app to generate a one-time code when logging in. This adds an extra layer of security to your Discord account, making sure that only you have the ability to log in.");
        if me["verified"].as_bool() == Some(false) {
            note(ui, t, "You must verify your account before you can enable two-factor authentication.");
        } else if has_totp(me) {
            let blocked = if flags(me) & STAFF != 0 {
                Some("This cannot be disabled for staff.")
            } else if self.runs_subscriptions() {
                Some("You cannot disable this as you are an admin of a server with published subscription tiers.")
            } else {
                None
            };
            let busy = self.api_busy(TOTP_OFF);
            let mut remove = false;
            ui.add_enabled_ui(blocked.is_none() && !busy, |ui| remove = button_row(ui, t, "Enabled", blocked.unwrap_or(""), "Remove", ButtonKind::CriticalSecondary));
            if remove {
                (self.security.window, self.security.error) = (Some(Window::RemoveTotp), None);
            }
        } else if Button::primary("Enable Authenticator App").show(ui, t).clicked() {
            let secret = secret_text(rand::random());
            let qr = crate::qr::encode(otpauth(me["email"].as_str().unwrap_or_default(), &secret).as_bytes());
            (self.security.window, self.security.error) = (Some(Window::Enable { secret, code: String::new(), qr }), None);
        }
    }

    fn sms(&mut self, ui: &mut Ui, t: &Theme, me: &Value) {
        heading(ui, t, "SMS Authentication", sms_blocked(me).unwrap_or(""));
        let phone = me["phone"].as_str().unwrap_or_default();
        if flags(me) & MFA_SMS != 0 {
            let shown = match self.security.reveal_phone {
                true => trf("Phone number: {phone}", &[("phone", &phone)]),
                false => {
                    let last: String = phone.chars().skip(phone.chars().count().saturating_sub(4)).collect();
                    trf("Phone number ending in ****{phone}", &[("phone", &last)])
                }
            };
            if !phone.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(shown).size(14.0).color(t.text_muted));
                    let toggle = if self.security.reveal_phone { "Hide" } else { "Reveal" };
                    if super::button::text_button(ui, toggle, 14.0, t.text_link).clicked() {
                        self.security.reveal_phone = !self.security.reveal_phone;
                    }
                });
            }
            if button_row(ui, t, "Enabled", "", "Remove", ButtonKind::CriticalSecondary) {
                (self.security.window, self.security.error) = (Some(Window::RemoveSms { password: String::new() }), None);
            }
        } else {
            let ready = sms_blocked(me).is_none() && !self.api_busy(SMS_ON);
            if Button::primary("Enable SMS Authentication").enabled(ready).show(ui, t).clicked() {
                match phone.is_empty() {
                    // Discord asks for a number first, then turns SMS on.
                    true => self.add_phone_then_sms(),
                    false => self.enable_sms(),
                }
            }
        }
    }

    pub(super) fn enable_sms(&mut self) {
        self.security_send(SMS_ON, Method::POST, "/users/@me/mfa/sms/enable", None);
    }

    fn backup_codes(&mut self, ui: &mut Ui, t: &Theme) {
        let shown = !self.security.codes.is_empty();
        heading(ui, t, "Backup Codes", match shown {
            true => "These codes will allow you to enter your account if you lose your authenticator app. Protect them like you would protect your password. Do not share them with anyone, and keep them somewhere safe. Each code can only be used once. Any previously generated backup codes will no longer work.",
            false => "These codes will allow you to enter your account if you lose your authenticator app. Protect them like you would protect your password. Do not share them with anyone, and keep them somewhere safe.",
        });
        if !shown {
            if Button::secondary("Show Backup Codes").show(ui, t).clicked() {
                (self.security.window, self.security.error) = (Some(Window::CodesPassword { password: String::new() }), None);
            }
            return;
        }
        let mut copied = None;
        egui::Grid::new("backup_codes").num_columns(2).spacing(vec2(48.0, 8.0)).show(ui, |ui| {
            for (i, (code, used)) in self.security.codes.iter().enumerate() {
                let label = RichText::new(dashed(code)).font(FontId::monospace(16.0)).color(if *used { t.text_muted } else { t.text_normal });
                let label = if *used { label.strikethrough() } else { label };
                if ui.add(Label::new(label).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    copied = Some(dashed(code));
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
        if let Some(code) = copied {
            ui.ctx().copy_text(code);
            self.toast(tr("Copied to clipboard."), false);
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if Button::secondary("Download Backup Codes").show(ui, t).clicked() {
                if let Err(e) = save_codes(&codes_file(&self.security.codes, None)) {
                    self.security.error = Some(e);
                }
            }
            if Button::secondary("Generate New Backup Codes").loading(self.api_busy(CODES)).show(ui, t).clicked() {
                if self.security.key.is_empty() {
                    (self.security.window, self.security.error) = (Some(Window::CodesPassword { password: String::new() }), None);
                } else {
                    let body = json!({ "key": self.security.key, "nonce": self.security.regenerate_nonce, "regenerate": true });
                    self.security_send(CODES, Method::POST, "/users/@me/mfa/codes-verification", Some(body));
                }
            }
        });
    }

    /// This page's window, if one is up.
    pub(crate) fn security_ui(&mut self, ctx: &egui::Context) {
        let Some(mut window) = self.security.window.take() else { return };
        let t = self.theme.clone();
        let error = self.security.error.clone();
        let me = self.own_account();
        let pending = &self.api_pending;
        let busy = |tag: &str| pending.contains(tag);
        let mut send: Option<(String, Method, String, Option<Value>)> = None;
        let mut next: Option<Option<Window>> = None;
        let challenge = |password: &str| Some((CHALLENGE.to_string(), Method::POST, "/auth/verify/view-backup-codes-challenge".to_string(), Some(json!({ "password": password }))));
        let close = match &mut window {
            Window::Enable { secret, code, qr } => dialog_over(ctx, &t, "sec-enable", tr("Enable Authenticator App"), Some(tr("Make your account safer in 3 easy steps:")), 520.0, |ui| {
                let step = |ui: &mut Ui, title: &str, desc: &str| {
                    ui.label(RichText::new(tr(title)).font(crate::style::medium(14.0)).color(t.header_primary));
                    ui.add(Label::new(RichText::new(tr(desc)).size(14.0).color(t.text_normal)).wrap());
                    ui.add_space(8.0);
                };
                step(ui, "Download an authenticator app", "Download and install Authy or Google Authenticator for your phone or tablet.");
                step(ui, "Scan the QR code", "Open the authentication app and scan the image to the left using your phone's camera.");
                ui.horizontal(|ui| {
                    if let Some(qr) = qr {
                        paint_qr(ui, qr, 160.0);
                        ui.add_space(16.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(tr("2FA Key (Manual entry)")).font(crate::style::medium(14.0)).color(t.header_primary));
                        ui.add(Label::new(RichText::new(secret.as_str()).font(FontId::monospace(14.0)).color(t.text_normal)).wrap().selectable(true));
                    });
                });
                ui.add_space(12.0);
                step(ui, "Log in with your code", "Enter the 6-digit verification code generated.");
                let enter = field(ui, &t, "sec-totp-code", "Enter Discord Auth Code", code, false);
                digits(code, 6);
                error_line(ui, &t, &error);
                let typed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
                let ready = !typed.is_empty() && !busy(TOTP_ON);
                ui.add_space(16.0);
                if Button::primary("Activate").width(ui.available_width()).enabled(ready).loading(busy(TOTP_ON)).show(ui, &t).clicked() || (enter && ready) {
                    send = Some((TOTP_ON.into(), Method::POST, "/users/@me/mfa/totp/enable".into(), Some(json!({ "code": typed, "secret": secret_key(secret) }))));
                }
            }),
            Window::Activated => dialog_over(ctx, &t, "sec-done", tr("2FA is activated! 🎉"), Some(tr("Here is something you should do!")), 440.0, |ui| {
                ui.label(RichText::new(tr("Download Backup Codes")).font(crate::style::medium(16.0)).color(t.header_primary));
                ui.add_space(4.0);
                text(ui, &t, tr("Without your backup codes, you are at risk of losing your account permanently if you lose access to your authenticator! Save these somewhere safe on and off your device to reduce the risk of losing your account!"));
                error_line(ui, &t, &error);
                ui.add_space(12.0);
                if Button::primary("Download Backup Codes").show(ui, &t).clicked() {
                    let email = me["email"].as_str().unwrap_or_default().to_string();
                    let heading = trf("These are your Discord backup codes for account {email}.  Keep them safe!", &[("email", &email)]);
                    match save_codes(&codes_file(&self.security.codes, Some(heading))) {
                        Ok(saved) => self.security.saved |= saved,
                        Err(e) => self.security.error = Some(e),
                    }
                }
            }),
            Window::SkipBackup => dialog_over(ctx, &t, "sec-skip", tr("Continue without Backup"), None, 440.0, |ui| {
                text(ui, &t, tr("Are you sure you don't want to enable SMS authentication or download your backup codes? Without them, you are at risk of losing your account permanently if you lose access to your authenticator app!"));
                match answer_row(ui, &t, ButtonKind::Primary, "I'm sure", true, false) {
                    Some(true) => next = Some(None),
                    Some(false) => next = Some(Some(Window::Activated)),
                    None => {}
                }
            }),
            Window::RemoveTotp => dialog_over(ctx, &t, "sec-remove-totp", tr("Remove Authenticator App"), None, 440.0, |ui| {
                // The longer warning when this is the only factor left.
                let has_keys = matches!(self.api_results.get(KEYS), Some(Ok(Value::Array(k))) if !k.is_empty());
                text(ui, &t, tr(match has_keys {
                    true => "Are you sure you want to remove your Authenticator App?",
                    false => "Heads up, removing your Authenticator App means your account will no longer require Multi-Factor Authentication to sign in. If you have not reached out to Discord support for help with removing your Authenticator App and someone reached out to you instead, back out and report them. Discord support will never contact you first in a direct message.",
                }));
                match answer_row(ui, &t, ButtonKind::Critical, "Remove", true, false) {
                    Some(true) => {
                        send = Some((TOTP_OFF.into(), Method::POST, "/users/@me/mfa/totp/disable".into(), None));
                        next = Some(None);
                    }
                    Some(false) => next = Some(None),
                    None => {}
                }
            }),
            Window::RemoveSms { password } => dialog_over(ctx, &t, "sec-remove-sms", tr("Remove SMS Authentication"), None, 440.0, |ui| {
                text(ui, &t, tr("This removes the ability to log in with an authentication code through SMS. Are you sure you want to remove this?"));
                ui.add_space(16.0);
                let enter = field(ui, &t, "sec-sms-password", "Password", password, true);
                error_line(ui, &t, &error);
                let ready = !password.is_empty();
                match answer_row(ui, &t, ButtonKind::Primary, "Confirm", ready, busy(SMS_OFF)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(SMS_OFF) => {
                        send = Some((SMS_OFF.into(), Method::POST, "/users/@me/mfa/sms/disable".into(), Some(json!({ "password": password }))));
                    }
                    _ => {}
                }
            }),
            Window::CodesPassword { password } => dialog_over(ctx, &t, "sec-codes-password", tr("Enter Your Password"), None, 440.0, |ui| {
                let enter = field(ui, &t, "sec-codes-pw", "Password", password, true);
                error_line(ui, &t, &error);
                let ready = !password.is_empty();
                match answer_row(ui, &t, ButtonKind::Primary, "Next", ready, busy(CHALLENGE)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(CHALLENGE) => send = challenge(password),
                    _ => {}
                }
            }),
            Window::CodesKey { password, key, resent } => dialog_over(ctx, &t, "sec-codes-key", tr("Enter Verification Key"), None, 440.0, |ui| {
                text(ui, &t, tr("As an added security measure, please enter the key we just sent to your email address. You should see it in a minute or two."));
                if *resent {
                    ui.add_space(8.0);
                    ui.label(RichText::new(tr("Verification email resent, please check your email.")).size(14.0).color(t.text_muted));
                }
                ui.add_space(16.0);
                let enter = field(ui, &t, "sec-codes-key-box", "Verification key", key, false);
                key.retain(|c| c.is_ascii_alphanumeric());
                key.truncate(8);
                error_line(ui, &t, &error);
                ui.add_space(8.0);
                if super::button::text_button(ui, "Don't see an email? Resend it.", 14.0, t.text_link).clicked() && !busy(CHALLENGE) {
                    send = challenge(password);
                }
                let ready = !key.trim().is_empty();
                match answer_row(ui, &t, ButtonKind::Primary, "Submit", ready, busy(CODES)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(CODES) => {
                        let body = json!({ "key": key.trim(), "nonce": self.security.view_nonce, "regenerate": false });
                        send = Some((CODES.into(), Method::POST, "/users/@me/mfa/codes-verification".into(), Some(body)));
                    }
                    _ => {}
                }
            }),
            Window::RenameKey { id, was, name } => dialog_over(ctx, &t, "sec-rename", tr("Rename your security key"), None, 440.0, |ui| {
                ui.label(RichText::new(was.as_str()).size(14.0).color(t.text_muted));
                ui.add_space(8.0);
                let enter = field(ui, &t, "sec-key-name", "New Key Name", name, false);
                if name.chars().count() > 32 {
                    *name = name.chars().take(32).collect();
                }
                error_line(ui, &t, &error);
                let ready = !name.is_empty();
                match answer_row(ui, &t, ButtonKind::Primary, "Done", ready, busy(KEY)) {
                    Some(false) => next = Some(None),
                    pressed if (pressed == Some(true) || enter) && ready && !busy(KEY) => {
                        send = Some((KEY.into(), Method::PATCH, format!("{KEYS_PATH}/{id}"), Some(json!({ "name": name }))));
                    }
                    _ => {}
                }
            }),
            Window::RemoveKey { id, name } => {
                let only = matches!(self.api_results.get(KEYS), Some(Ok(Value::Array(k))) if k.len() == 1) && !has_totp(&me);
                let tag = format!("sec:key-del:{id}");
                dialog_over(ctx, &t, "sec-remove-key", tr(if only { "This is your last Passkey" } else { "Delete" }), None, 440.0, |ui| {
                    text(ui, &t, match only {
                        true => tr("Heads up, removing your Passkey means your account will no longer require Multi-Factor Authentication to sign in. If you have not reached out to Discord support for help with removing your Passkey and someone reached out to you instead, back out and report them. Discord support will never contact you first in a direct message."),
                        false => name,
                    });
                    error_line(ui, &t, &error);
                    match answer_row(ui, &t, ButtonKind::Critical, "Delete", true, busy(&tag)) {
                        Some(false) => next = Some(None),
                        Some(true) => send = Some((tag.clone(), Method::DELETE, format!("{KEYS_PATH}/{id}"), None)),
                        None => {}
                    }
                })
            }
        };
        if close {
            // Leaving "2FA is activated" without the codes asks first.
            next = Some(matches!(window, Window::Activated if !self.security.saved).then_some(Window::SkipBackup));
        }
        if next.is_some() {
            self.security.error = None;
        }
        self.security.window = match next {
            Some(next) => next,
            None => Some(window),
        };
        if let Some((tag, method, path, body)) = send {
            self.security_send(&tag, method, &path, body);
        }
    }
}

/// What the demo answers to this page's requests (the key shown by mail: any).
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    let codes = || json!({ "backup_codes": (0..10).map(|i| json!({ "code": format!("abcd{i}f{}", 900 + i * 7), "consumed": i == 2 })).collect::<Vec<_>>() });
    Some(match (method.as_str(), path) {
        ("GET", "/users/@me") => json!({ "id": "1", "username": "you", "email": "you@example.com", "verified": true, "phone": "+15555550123", "mfa_enabled": false, "authenticator_types": [], "flags": 0 }),
        ("GET", KEYS_PATH) => json!([{ "id": "1", "name": "Blue key", "last_used": "2026-12-01T10:00:00Z" }]),
        ("PATCH", p) if p.starts_with(KEYS_PATH) => json!({ "id": "1", "name": "Renamed key", "last_used": null }),
        ("DELETE", p) if p.starts_with(KEYS_PATH) => Value::Null,
        ("POST", "/users/@me/mfa/totp/enable" | "/users/@me/mfa/codes-verification") => codes(),
        ("POST", "/auth/verify/view-backup-codes-challenge") => json!({ "nonce": "view", "regenerate_nonce": "new" }),
        ("POST", p) if p.starts_with("/users/@me/mfa/") => json!({}),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cutting the text by bytes crashed on anything but plain letters.
    #[test]
    fn a_pasted_code_keeps_its_digits_only() {
        for (pasted, kept) in [("123 456", "123456"), ("12345é7", "123457"), ("١٢٣٤٥٦", ""), ("1234567", "123456")] {
            let mut code = pasted.to_string();
            digits(&mut code, 6);
            assert_eq!(code, kept, "{pasted}");
        }
    }

    #[test]
    fn the_secret_is_shown_in_fours_and_sent_as_one() {
        let shown = secret_text(*b"12345678901234567890");
        assert_eq!(shown, "gezd gnbv gy3t qojq gezd gnbv gy3t qojq");
        assert_eq!(secret_key(&shown), "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(otpauth("a b@x.y", "ab cd"), "otpauth://totp/Discord:a%20b@x.y?secret=ABCD&issuer=Discord");
    }

    #[test]
    fn factors_follow_what_was_turned_on_and_off() {
        let mut me = json!({ "mfa_enabled": false });
        assert!(!has_totp(&me));
        set_factor(&mut me, TOTP, true);
        assert!(has_totp(&me) && me["mfa_enabled"] == true);
        // A security key keeps two-factor on without the app.
        set_factor(&mut me, WEBAUTHN, true);
        set_factor(&mut me, TOTP, false);
        assert!(!has_totp(&me) && me["mfa_enabled"] == true);
        set_factor(&mut me, WEBAUTHN, false);
        assert_eq!(me["mfa_enabled"], false);
        // No list from Discord: only the switch to go by.
        assert!(has_totp(&json!({ "mfa_enabled": true })));
    }

    #[test]
    fn sms_is_refused_to_those_discord_refuses_it_to() {
        assert_eq!(sms_blocked(&json!({ "email": "a@b.c", "flags": 0 })), None);
        assert!(sms_blocked(&json!({ "email": "a@b.c", "flags": 1 })).unwrap().starts_with("Staff"));
        assert!(sms_blocked(&json!({ "email": "a@b.c", "flags": 2 })).unwrap().starts_with("Partnered"));
        assert!(sms_blocked(&json!({ "email": null })).unwrap().starts_with("You must add an email"));
    }

    #[test]
    fn backup_codes_are_sorted_dashed_and_marked_used() {
        let codes = codes_from(&json!({ "backup_codes": [{ "code": "zzzz1111", "consumed": false }, { "code": "aaaa2222", "consumed": true }] }));
        assert_eq!(codes_file(&codes, None), "* aaaa-2222 (used)\r\n* zzzz-1111");
        assert_eq!(codes_file(&codes[1..], Some("H".into())), "H\r\n\r\n* zzzz-1111");
        assert_eq!(dashed("ab"), "ab");
    }
}
