//! Settings → Account → Multi-Factor Authentication, as Discord's own page:
//! enable or disable the authenticator app, manage security keys, and view,
//! download or regenerate backup codes without opening a browser.

use super::button::{Button, Size};
use super::settings::{
    action_button, heading, mfa_answer, note, primary_button, radio_row, secondary_button,
    subheading, ButtonKind,
};
use crate::app::RustCord;
use crate::style::{medium, overlay, Theme};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Frame, Grid, Layout, Margin,
    Rect, RichText, Sense, Stroke, Ui,
};
use serde_json::{json, Value};

const KEYS_TAG: &str = "us:mfa:keys";
const ACTION_TAG: &str = "us:mfa:action";
const SETUP_TAG: &str = "us:mfa:enable";
const CHALLENGE_TAG: &str = "us:mfa:challenge";
const CODES_TAG: &str = "us:mfa:codes";

const KEYS_PATH: &str = "/users/@me/mfa/webauthn/credentials";
const CHALLENGE_PATH: &str = "/auth/verify/view-backup-codes-challenge";
const CODES_PATH: &str = "/users/@me/mfa/codes-verification";
const TOTP_ENABLE_PATH: &str = "/users/@me/mfa/totp/enable";
const TOTP_DISABLE_PATH: &str = "/users/@me/mfa/totp/disable";

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// One backup code Discord returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BackupCode {
    pub code: String,
    pub consumed: bool,
}

/// One security key on the account.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SecurityKey {
    id: String,
    name: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ActionKind {
    RenameKey,
    RemoveKey,
    DisableTotp,
}

struct Action {
    kind: ActionKind,
    id: String,
    name: String,
    draft: String,
    confirm: bool,
    error: Option<String>,
    mfa: Option<(String, Vec<String>)>,
    mfa_kind: String,
    mfa_data: String,
}

impl Action {
    /// The request this action sends, rebuilt after a verification ticket.
    fn request(&self) -> (reqwest::Method, String, Option<Value>) {
        match self.kind {
            ActionKind::RenameKey => (
                reqwest::Method::PATCH,
                format!("{KEYS_PATH}/{}", percent_encode(&self.id)),
                Some(json!({ "name": self.draft.trim() })),
            ),
            ActionKind::RemoveKey => (
                reqwest::Method::DELETE,
                format!("{KEYS_PATH}/{}", percent_encode(&self.id)),
                None,
            ),
            ActionKind::DisableTotp => (reqwest::Method::POST, TOTP_DISABLE_PATH.to_string(), None),
        }
    }
}

#[derive(Default)]
struct Setup {
    secret: String,
    code: String,
    password: String,
    error: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum BackupStage {
    #[default]
    Idle,
    Password,
    Email,
    Showing,
}

#[derive(Default)]
struct Backup {
    stage: BackupStage,
    password: String,
    code: String,
    nonce: String,
    regenerate: bool,
    codes: Vec<BackupCode>,
    error: Option<String>,
}

/// Settings → Account → Multi-Factor Authentication: the flows in progress.
#[derive(Default)]
pub struct MfaState {
    setup: Option<Setup>,
    action: Option<Action>,
    backup: Backup,
}

fn page_id() -> egui::Id {
    egui::Id::new("settings_mfa")
}

/// Is the MFA page open (instead of the Account page)?
pub(super) fn page_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(page_id())).unwrap_or(false)
}

/// Whether multi-factor authentication is on, from the freshly loaded user
/// when there is one, else from the last state the gateway gave.
pub(super) fn mfa_enabled(app: &RustCord) -> bool {
    app.api_results
        .get("us:me")
        .and_then(|r| r.as_ref().ok())
        .and_then(|v| v.get("mfa_enabled"))
        .and_then(Value::as_bool)
        .unwrap_or(app.store.account_mfa)
}

/// The backup codes in a Discord answer, whether it wrapped them in
/// `backup_codes` or was the array itself.
pub(crate) fn parse_backup_codes(v: &Value) -> Vec<BackupCode> {
    let list = v.get("backup_codes").unwrap_or(v);
    let Some(items) = list.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| match item {
            Value::String(s) => (!s.is_empty()).then(|| BackupCode {
                code: s.clone(),
                consumed: false,
            }),
            _ => {
                let code = item["code"].as_str()?.to_string();
                (!code.is_empty()).then_some(BackupCode {
                    code,
                    consumed: item["consumed"].as_bool().unwrap_or(false),
                })
            }
        })
        .collect()
}

/// The text file the Download button writes.
pub(crate) fn backup_codes_text(account: &str, codes: &[BackupCode]) -> String {
    let account = account.trim();
    let mut out = String::from("Discord backup codes");
    if !account.is_empty() {
        out.push_str(" for ");
        out.push_str(account);
    }
    out.push_str("\nKeep these codes somewhere safe. Each code can be used only once.\n\n");
    for c in codes {
        out.push_str(&c.code);
        if c.consumed {
            out.push_str(" (used)");
        }
        out.push('\n');
    }
    out
}

/// The codes to put on the clipboard: the ones still usable.
fn codes_plain(codes: &[BackupCode]) -> String {
    codes
        .iter()
        .filter(|c| !c.consumed)
        .map(|c| c.code.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_keys(v: &Value) -> Vec<SecurityKey> {
    let Some(items) = v.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let kind = item["type"]
                .as_u64()
                .or_else(|| item["type"].as_str().and_then(|s| s.parse().ok()));
            if kind.is_some_and(|k| k != 1) {
                return None;
            }
            let id = item["id"]
                .as_str()
                .map(String::from)
                .or_else(|| item["id"].as_u64().map(|n| n.to_string()))?;
            let name = item["name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or("Security Key")
                .to_string();
            Some(SecurityKey { id, name })
        })
        .collect()
}

/// RFC 4648 base32 without padding (a 20-byte secret is 32 characters,
/// the length Discord expects for an authenticator app).
fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &b in data {
        buffer = (buffer << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn generate_totp_secret() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 20];
    rand::thread_rng().fill_bytes(&mut bytes);
    base32_encode(&bytes)
}

fn format_secret(secret: &str) -> String {
    secret
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c))
        .collect::<Vec<_>>()
        .join(" ")
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The URI an authenticator app reads from a QR code (also shown as text,
/// since RustCord has no QR reader).
pub(crate) fn otpauth_uri(secret: &str, account: &str) -> String {
    let account = account.trim();
    let label = if account.is_empty() {
        "Discord".to_string()
    } else {
        format!("Discord:{account}")
    };
    format!(
        "otpauth://totp/{}?secret={}&issuer={}",
        percent_encode(&label),
        secret,
        percent_encode("Discord")
    )
}

fn field(ui: &mut Ui, t: &Theme, label: &str, text: &mut String, secret: bool) {
    ui.label(
        RichText::new(crate::i18n::tr(label))
            .size(12.0)
            .color(t.header_secondary),
    );
    ui.add_space(4.0);
    Frame::none()
        .fill(Color32::from_black_alpha(31))
        .stroke(Stroke::new(1.0_f32, overlay(0.2)))
        .rounding(8.0)
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(text)
                    .password(secret)
                    .frame(false)
                    .desired_width(ui.available_width()),
            );
        });
    ui.add_space(12.0);
}

fn card(ui: &mut Ui, t: &Theme, add: impl FnOnce(&mut Ui)) {
    Frame::none()
        .fill(overlay(0.04))
        .stroke(Stroke::new(1.0_f32, t.border_subtle))
        .rounding(8.0)
        .inner_margin(Margin::same(16.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
    ui.add_space(12.0);
}

fn show_error(ui: &mut Ui, t: &Theme, error: &Option<String>) {
    if let Some(err) = error {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(err).size(14.0).color(t.danger)).wrap());
    }
}

impl RustCord {
    /// Open the MFA page from the Account row, dropping whatever an earlier
    /// visit left behind.
    pub(super) fn mfa_open_page(&mut self, ctx: &egui::Context) {
        self.mfa = Default::default();
        for tag in [ACTION_TAG, SETUP_TAG, CHALLENGE_TAG, CODES_TAG] {
            self.api_results.remove(tag);
        }
        ctx.data_mut(|d| d.insert_temp(page_id(), true));
    }

    /// Leave the MFA page (breadcrumb, another Settings page, closing the
    /// window): forget passwords, secrets and codes shown there.
    pub(super) fn mfa_leave_page(&mut self, ctx: &egui::Context) {
        self.mfa = Default::default();
        for tag in [ACTION_TAG, SETUP_TAG, CHALLENGE_TAG, CODES_TAG] {
            self.api_results.remove(tag);
        }
        ctx.data_mut(|d| d.remove::<bool>(page_id()));
    }

    /// The header's breadcrumb on the page: "Account / Multi-Factor Authentication".
    pub(super) fn mfa_breadcrumb(&mut self, ui: &mut Ui, t: &Theme, at: egui::Pos2) {
        let account = crate::i18n::tr("Account");
        let back = ui.fonts(|f| {
            f.layout_no_wrap(
                account.to_string(),
                FontId::proportional(16.0),
                t.interactive_normal,
            )
        });
        let back_rect = Rect::from_min_size(pos2(at.x, at.y - 10.0), back.size());
        let resp = ui
            .interact(back_rect, egui::Id::new("mfa-breadcrumb"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let color = if resp.hovered() {
            t.interactive_hover
        } else {
            t.interactive_normal
        };
        ui.painter().galley(back_rect.min, back, color);
        let slash = ui.painter().text(
            pos2(back_rect.right() + 8.0, at.y),
            Align2::LEFT_CENTER,
            "/",
            FontId::proportional(16.0),
            color,
        );
        ui.painter().text(
            pos2(slash.right() + 8.0, at.y),
            Align2::LEFT_CENTER,
            crate::i18n::tr("Multi-Factor Authentication"),
            medium(16.0),
            t.text_normal,
        );
        if resp.clicked() {
            self.mfa_leave_page(ui.ctx());
        }
    }

    /// Drop the loaded answers and ask Discord for the user again, so the
    /// Account row's Enabled / Set up follows the change.
    fn mfa_refresh_me(&mut self) {
        if !self.demo {
            self.api_results.remove("us:me");
        }
    }

    fn mfa_refresh_keys(&mut self) {
        if self.demo {
            return;
        }
        self.api_results.remove(KEYS_TAG);
        self.api_get_once(KEYS_TAG, KEYS_PATH);
    }

    fn mfa_keys(&self) -> Vec<SecurityKey> {
        self.api_results
            .get(KEYS_TAG)
            .and_then(|r| r.as_ref().ok())
            .map(parse_keys)
            .unwrap_or_default()
    }

    /// Take the answers the MFA page asked for.
    fn mfa_answers(&mut self) {
        self.mfa_action_answer();
        self.mfa_setup_answer();
        self.mfa_backup_answers();
    }

    fn mfa_action_answer(&mut self) {
        let Some(result) = self.api_take(ACTION_TAG) else {
            return;
        };
        match result {
            Err(e) => {
                if let Some(action) = self.mfa.action.as_mut() {
                    action.error = Some(e);
                    action.mfa_data.clear();
                }
            }
            Ok(v) if v.get("__mfa").is_some() => {
                let Some(action) = self.mfa.action.as_mut() else {
                    return;
                };
                let methods: Vec<String> = v["__mfa"]["methods"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|m| m["type"].as_str())
                    .filter(|k| matches!(*k, "totp" | "password" | "backup"))
                    .map(String::from)
                    .collect();
                if methods.is_empty() {
                    action.error = Some(
                        crate::i18n::tr("Discord wants a security key or a texted code for this, which RustCord can't do: make this change on discord.com.")
                            .into(),
                    );
                    return;
                }
                action.mfa_kind = methods[0].clone();
                action.mfa_data.clear();
                action.error = None;
                action.mfa = Some((
                    v["__mfa"]["ticket"].as_str().unwrap_or("").to_string(),
                    methods,
                ));
            }
            Ok(v) => self.mfa_action_done(v),
        }
    }

    fn mfa_action_done(&mut self, v: Value) {
        let Some(action) = self.mfa.action.take() else {
            return;
        };
        match action.kind {
            ActionKind::RenameKey => {
                let name = v["name"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| action.draft.trim().to_string());
                if let Some(Ok(Value::Array(list))) = self.api_results.get_mut(KEYS_TAG) {
                    for item in list {
                        let id = item["id"]
                            .as_str()
                            .map(String::from)
                            .or_else(|| item["id"].as_u64().map(|n| n.to_string()));
                        if id.as_deref() == Some(action.id.as_str()) {
                            item["name"] = json!(name);
                        }
                    }
                }
                self.toast(crate::i18n::tr("Security key renamed"), false);
            }
            ActionKind::RemoveKey => {
                if let Some(Ok(Value::Array(list))) = self.api_results.get_mut(KEYS_TAG) {
                    list.retain(|item| {
                        let id = item["id"]
                            .as_str()
                            .map(String::from)
                            .or_else(|| item["id"].as_u64().map(|n| n.to_string()));
                        id.as_deref() != Some(action.id.as_str())
                    });
                }
                self.toast(crate::i18n::tr("Security key removed"), false);
                self.mfa_refresh_me();
            }
            ActionKind::DisableTotp => {
                if let Some(token) = v["token"].as_str().filter(|t| !t.is_empty()) {
                    self.login_with_token(token.to_string());
                }
                if self.mfa_keys().is_empty() {
                    self.store.account_mfa = false;
                }
                self.mfa.backup = Default::default();
                self.mfa.setup = None;
                self.mfa_refresh_me();
                self.toast(crate::i18n::tr("Authenticator app disabled"), false);
            }
        }
    }

    fn mfa_setup_answer(&mut self) {
        let Some(result) = self.api_take(SETUP_TAG) else {
            return;
        };
        if self.mfa.setup.is_none() {
            return;
        }
        match result {
            Err(e) => {
                if let Some(setup) = self.mfa.setup.as_mut() {
                    setup.error = Some(e);
                    setup.password.clear();
                    setup.code.clear();
                }
            }
            Ok(v) => {
                let token = v["token"]
                    .as_str()
                    .filter(|t| !t.is_empty())
                    .map(String::from);
                let codes = parse_backup_codes(&v);
                self.mfa.setup = None;
                self.store.account_mfa = true;
                if let Some(token) = token {
                    self.login_with_token(token);
                }
                self.mfa_refresh_me();
                self.mfa.backup = Backup {
                    stage: BackupStage::Showing,
                    codes,
                    ..Default::default()
                };
                self.toast(crate::i18n::tr("Authenticator app enabled"), false);
            }
        }
    }

    fn mfa_backup_answers(&mut self) {
        if let Some(result) = self.api_take(CHALLENGE_TAG) {
            match result {
                Err(e) => {
                    self.mfa.backup.error = Some(e);
                    self.mfa.backup.password.clear();
                }
                Ok(v) => {
                    let codes = parse_backup_codes(&v);
                    if v.get("backup_codes").is_some() && !codes.is_empty() {
                        self.mfa.backup.stage = BackupStage::Showing;
                        self.mfa.backup.codes = codes;
                        self.mfa.backup.error = None;
                        self.mfa.backup.password.clear();
                    } else {
                        let field = if self.mfa.backup.regenerate {
                            "regenerate_nonce"
                        } else {
                            "nonce"
                        };
                        match v[field].as_str() {
                            Some(nonce) => {
                                self.mfa.backup.nonce = nonce.to_string();
                                self.mfa.backup.stage = BackupStage::Email;
                                self.mfa.backup.code.clear();
                                self.mfa.backup.password.clear();
                                self.mfa.backup.error = None;
                            }
                            None => {
                                self.mfa.backup.error = Some(
                                    crate::i18n::tr("Discord didn't send a verification code.")
                                        .into(),
                                );
                                self.mfa.backup.password.clear();
                            }
                        }
                    }
                }
            }
        }
        if let Some(result) = self.api_take(CODES_TAG) {
            match result {
                Err(e) => {
                    self.mfa.backup.error = Some(e);
                    self.mfa.backup.code.clear();
                }
                Ok(v) => {
                    if v.get("backup_codes").and_then(Value::as_array).is_none() {
                        self.mfa.backup.error =
                            Some(crate::i18n::tr("Discord didn't return any backup codes.").into());
                        self.mfa.backup.code.clear();
                        return;
                    }
                    self.mfa.backup.codes = parse_backup_codes(&v);
                    self.mfa.backup.stage = BackupStage::Showing;
                    self.mfa.backup.error = None;
                    self.mfa.backup.code.clear();
                }
            }
        }
    }

    fn mfa_send_action(&mut self, mfa: Option<(String, String, String)>) {
        let request = {
            let Some(action) = self.mfa.action.as_mut() else {
                return;
            };
            action.error = None;
            action.request()
        };
        self.api_verified(ACTION_TAG, request.0, request.1, request.2, mfa);
    }

    /// The MFA page: status, authenticator app, security keys and backup codes.
    pub(super) fn mfa_page(&mut self, ui: &mut Ui, t: &Theme) {
        self.mfa_answers();
        if !self.demo {
            self.api_get_once(KEYS_TAG, KEYS_PATH);
        }
        let demo = self.demo;
        let enabled = mfa_enabled(self);
        heading(ui, t, "Multi-Factor Authentication");
        note(
            ui,
            t,
            "Multi-factor authentication adds a second step when you sign in or make sensitive changes to your account.",
        );
        if demo {
            note(ui, t, "You're in demo mode: nothing is sent to Discord.");
        }
        self.mfa_authenticator_section(ui, t, demo, enabled);
        self.mfa_keys_section(ui, t, demo);
        self.mfa_backup_section(ui, t, demo, enabled);
    }

    fn mfa_authenticator_section(&mut self, ui: &mut Ui, t: &Theme, demo: bool, enabled: bool) {
        subheading(ui, t, "Authenticator App");
        if !enabled {
            ui.add(
                egui::Label::new(
                    RichText::new(crate::i18n::tr(
                        "Protect your account with a 6-digit code from an authenticator app such as Google Authenticator or Authy.",
                    ))
                    .size(14.0)
                    .color(t.text_normal),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            let mut start = false;
            ui.add_enabled_ui(!demo && self.mfa.setup.is_none(), |ui| {
                start = primary_button(ui, t, "Enable Authenticator App").clicked();
            });
            ui.add_space(12.0);
            if start {
                self.mfa.setup = Some(Setup {
                    secret: generate_totp_secret(),
                    ..Default::default()
                });
            }
            if self.mfa.setup.is_some() {
                self.mfa_setup_card(ui, t, demo);
            }
        } else {
            ui.add(
                egui::Label::new(
                    RichText::new(crate::i18n::tr(
                        "Your account is protected with multi-factor authentication.",
                    ))
                    .size(14.0)
                    .color(t.text_normal),
                )
                .wrap(),
            );
            ui.add_space(10.0);
            let action_elsewhere = self.mfa.action.is_some();
            let mut start_disable = false;
            ui.add_enabled_ui(!demo && !action_elsewhere, |ui| {
                start_disable = action_button(
                    ui,
                    t,
                    "Disable Authenticator App",
                    ButtonKind::CriticalSecondary,
                )
                .clicked();
            });
            ui.add_space(12.0);
            if start_disable {
                self.mfa.action = Some(Action {
                    kind: ActionKind::DisableTotp,
                    id: String::new(),
                    name: String::new(),
                    draft: String::new(),
                    confirm: false,
                    error: None,
                    mfa: None,
                    mfa_kind: String::new(),
                    mfa_data: String::new(),
                });
            }
        }
        if self
            .mfa
            .action
            .as_ref()
            .is_some_and(|a| a.kind == ActionKind::DisableTotp)
        {
            self.mfa_action_card(ui, t, demo);
        }
    }

    fn mfa_setup_card(&mut self, ui: &mut Ui, t: &Theme, demo: bool) {
        let account = self
            .store
            .me
            .as_ref()
            .map(|u| u.username.clone())
            .unwrap_or_default();
        let busy = self.api_busy(SETUP_TAG);
        let mut submit = false;
        let mut cancel = false;
        let mut copy_secret = false;
        let mut copy_uri = false;
        if let Some(setup) = self.mfa.setup.as_mut() {
            let uri = otpauth_uri(&setup.secret, &account);
            let grouped = format_secret(&setup.secret);
            card(ui, t, |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::i18n::tr(
                            "Add this key to your authenticator app, then enter the 6-digit code it shows together with your password.",
                        ))
                        .size(14.0)
                        .color(t.text_normal),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(crate::i18n::tr("SETUP KEY"))
                        .size(12.0)
                        .color(t.header_secondary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&grouped)
                        .font(FontId::monospace(18.0))
                        .color(t.header_primary),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    copy_secret = secondary_button(ui, t, "Copy Key").clicked();
                    copy_uri = secondary_button(ui, t, "Copy Setup Link").clicked();
                });
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::i18n::trf("Setup link: {uri}", &[("uri", &uri)]))
                            .size(12.0)
                            .color(t.text_muted),
                    )
                    .wrap(),
                );
                ui.add_space(12.0);
                ui.add_enabled_ui(!busy, |ui| {
                    field(ui, t, "6-DIGIT CODE", &mut setup.code, false);
                    field(ui, t, "CURRENT PASSWORD", &mut setup.password, true);
                    let can_send =
                        !demo && !setup.code.trim().is_empty() && !setup.password.is_empty();
                    ui.add_enabled_ui(can_send, |ui| {
                        submit = primary_button(ui, t, "Done").clicked();
                    });
                    ui.add_space(8.0);
                    cancel = secondary_button(ui, t, "Cancel").clicked();
                });
                if busy {
                    ui.add_space(6.0);
                    ui.spinner();
                }
                show_error(ui, t, &setup.error);
            });
        }
        if copy_secret {
            if let Some(setup) = self.mfa.setup.as_ref() {
                ui.ctx()
                    .copy_text(format_secret(&setup.secret).replace(' ', ""));
                self.toast(crate::i18n::tr("Copied to clipboard."), false);
            }
        }
        if copy_uri {
            if let Some(setup) = self.mfa.setup.as_ref() {
                ui.ctx().copy_text(otpauth_uri(&setup.secret, &account));
                self.toast(crate::i18n::tr("Copied to clipboard."), false);
            }
        }
        if cancel {
            self.mfa.setup = None;
            return;
        }
        if submit {
            let body = self.mfa.setup.as_ref().map(|setup| {
                let code = mfa_answer("totp", &setup.code);
                json!({ "password": setup.password, "secret": setup.secret, "code": code })
            });
            if let Some(body) = body {
                self.api(
                    SETUP_TAG,
                    reqwest::Method::POST,
                    TOTP_ENABLE_PATH,
                    Some(body),
                );
            }
        }
    }

    fn mfa_keys_section(&mut self, ui: &mut Ui, t: &Theme, demo: bool) {
        subheading(ui, t, "Security Keys");
        let keys = self
            .api_results
            .get(KEYS_TAG)
            .cloned()
            .map(|r| r.map(|v| parse_keys(&v)));
        let action_active = self.mfa.action.is_some();
        let mut start_rename: Option<(String, String)> = None;
        let mut start_remove: Option<(String, String)> = None;
        let mut retry = false;
        let mut add_web = false;
        match keys {
            None if demo => {
                note(ui, t, "Security keys can't be loaded in demo mode.");
            }
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(
                        RichText::new(crate::i18n::tr("Loading your security keys..."))
                            .size(14.0)
                            .color(t.text_muted),
                    );
                });
                ui.add_space(12.0);
            }
            Some(Err(_)) => {
                egui::Frame::none()
                    .fill(t.danger.gamma_multiply(0.1))
                    .stroke(Stroke::new(1.0_f32, t.danger))
                    .rounding(8.0)
                    .inner_margin(Margin::symmetric(16.0, 10.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(crate::i18n::tr("Something went wrong..."))
                                    .size(14.0)
                                    .color(t.text_normal),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                retry = Button::critical("Retry").show(ui, t).clicked();
                            });
                        });
                    });
                ui.add_space(12.0);
            }
            Some(Ok(keys)) => {
                if keys.is_empty() {
                    note(ui, t, "No security keys are added to your account yet.");
                } else {
                    for key in keys {
                        Frame::none()
                            .fill(overlay(0.04))
                            .rounding(8.0)
                            .inner_margin(Margin::symmetric(12.0, 10.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&key.name)
                                            .font(medium(16.0))
                                            .color(t.header_primary),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.add_enabled_ui(!demo && !action_active, |ui| {
                                            if Button::secondary("Remove")
                                                .size(Size::Sm)
                                                .show(ui, t)
                                                .clicked()
                                            {
                                                start_remove =
                                                    Some((key.id.clone(), key.name.clone()));
                                            }
                                            if Button::secondary("Rename")
                                                .size(Size::Sm)
                                                .show(ui, t)
                                                .clicked()
                                            {
                                                start_rename =
                                                    Some((key.id.clone(), key.name.clone()));
                                            }
                                        });
                                    });
                                });
                            });
                        ui.add_space(8.0);
                    }
                }
            }
        }
        if self
            .mfa
            .action
            .as_ref()
            .is_some_and(|a| matches!(a.kind, ActionKind::RenameKey | ActionKind::RemoveKey))
        {
            self.mfa_action_card(ui, t, demo);
        }
        if super::settings::button_row(
            ui,
            t,
            "Add a Security Key",
            "Security keys and passkeys let you sign in with a key or your device. Adding one needs your browser's passkey prompt, so it's done on discord.com.",
            "Open on discord.com",
            ButtonKind::Secondary,
        ) {
            add_web = true;
        }
        if retry {
            self.mfa_refresh_keys();
        }
        if let Some((id, name)) = start_rename {
            self.mfa.action = Some(Action {
                kind: ActionKind::RenameKey,
                id,
                name,
                draft: String::new(),
                confirm: true,
                error: None,
                mfa: None,
                mfa_kind: String::new(),
                mfa_data: String::new(),
            });
            if let Some(action) = self.mfa.action.as_mut() {
                action.draft = action.name.clone();
            }
        }
        if let Some((id, name)) = start_remove {
            self.mfa.action = Some(Action {
                kind: ActionKind::RemoveKey,
                id,
                name,
                draft: String::new(),
                confirm: false,
                error: None,
                mfa: None,
                mfa_kind: String::new(),
                mfa_data: String::new(),
            });
        }
        if add_web {
            self.open_discord(ui, "add a security key");
        }
    }

    fn mfa_action_card(&mut self, ui: &mut Ui, t: &Theme, demo: bool) {
        let busy = self.api_busy(ACTION_TAG);
        let Some(action) = self.mfa.action.as_mut() else {
            return;
        };
        let kind = action.kind;
        let methods = action.mfa.as_ref().map(|(_, m)| m.clone());
        let mut cancel = false;
        let mut confirm = false;
        let mut save_rename = false;
        let mut verify = false;
        card(ui, t, |ui| {
            if let Some(methods) = methods.clone() {
                ui.label(
                    RichText::new(crate::i18n::tr("Verify it's you"))
                        .font(medium(16.0))
                        .color(t.header_primary),
                );
                ui.add_space(6.0);
                if methods.len() > 1 {
                    for m in &methods {
                        let title = match m.as_str() {
                            "totp" => "Authenticator app code",
                            "backup" => "Backup code",
                            _ => "Password",
                        };
                        if radio_row(ui, t, title, "", action.mfa_kind == *m)
                            && action.mfa_kind != *m
                        {
                            action.mfa_kind = m.clone();
                            action.mfa_data.clear();
                        }
                    }
                    ui.add_space(6.0);
                }
                let (label, secret) = match action.mfa_kind.as_str() {
                    "totp" => ("6-DIGIT CODE FROM YOUR AUTHENTICATOR APP", false),
                    "backup" => ("8-DIGIT BACKUP CODE", false),
                    _ => ("PASSWORD", true),
                };
                ui.add_enabled_ui(!busy, |ui| {
                    field(ui, t, label, &mut action.mfa_data, secret);
                    ui.add_enabled_ui(!demo && !action.mfa_data.trim().is_empty(), |ui| {
                        verify = primary_button(ui, t, "Confirm").clicked();
                    });
                    ui.add_space(8.0);
                    cancel = secondary_button(ui, t, "Cancel").clicked();
                });
            } else {
                match kind {
                    ActionKind::RenameKey => {
                        ui.label(
                            RichText::new(crate::i18n::trf(
                                "Rename security key {name}",
                                &[("name", &action.name)],
                            ))
                            .font(medium(16.0))
                            .color(t.header_primary),
                        );
                        ui.add_space(10.0);
                        ui.add_enabled_ui(!busy, |ui| {
                            field(ui, t, "KEY NAME", &mut action.draft, false);
                            let valid = !action.draft.trim().is_empty()
                                && action.draft.trim().chars().count() <= 32;
                            ui.add_enabled_ui(valid, |ui| {
                                save_rename = primary_button(ui, t, "Save").clicked();
                            });
                            ui.add_space(8.0);
                            cancel = secondary_button(ui, t, "Cancel").clicked();
                        });
                    }
                    ActionKind::RemoveKey => {
                        if !action.confirm {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(crate::i18n::trf(
                                        "Remove the security key {name}? Discord will ask you to verify it's you.",
                                        &[("name", &action.name)],
                                    ))
                                    .size(14.0)
                                    .color(t.text_normal),
                                )
                                .wrap(),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(!demo && !busy, |ui| {
                                    if action_button(
                                        ui,
                                        t,
                                        "Remove Security Key",
                                        ButtonKind::Critical,
                                    )
                                    .clicked()
                                    {
                                        action.confirm = true;
                                        confirm = true;
                                    }
                                });
                                cancel = secondary_button(ui, t, "Cancel").clicked();
                            });
                        } else if action.error.is_some() && !busy {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(!demo, |ui| {
                                    if primary_button(ui, t, "Try Again").clicked() {
                                        confirm = true;
                                    }
                                });
                                cancel = secondary_button(ui, t, "Cancel").clicked();
                            });
                        }
                    }
                    ActionKind::DisableTotp => {
                        if !action.confirm {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(crate::i18n::tr(
                                        "Disable the authenticator app? You'll stop using codes from it, and Discord will ask you to verify it's you.",
                                    ))
                                    .size(14.0)
                                    .color(t.text_normal),
                                )
                                .wrap(),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(!demo && !busy, |ui| {
                                    if action_button(
                                        ui,
                                        t,
                                        "Disable Authenticator App",
                                        ButtonKind::Critical,
                                    )
                                    .clicked()
                                    {
                                        action.confirm = true;
                                        confirm = true;
                                    }
                                });
                                cancel = secondary_button(ui, t, "Cancel").clicked();
                            });
                        } else if action.error.is_some() && !busy {
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                ui.add_enabled_ui(!demo, |ui| {
                                    if primary_button(ui, t, "Try Again").clicked() {
                                        confirm = true;
                                    }
                                });
                                cancel = secondary_button(ui, t, "Cancel").clicked();
                            });
                        }
                    }
                }
            }
            if busy {
                ui.add_space(6.0);
                ui.spinner();
            }
            show_error(ui, t, &action.error);
        });
        if cancel {
            self.mfa.action = None;
            return;
        }
        if save_rename {
            self.mfa_send_action(None);
            return;
        }
        if confirm {
            self.mfa_send_action(None);
            return;
        }
        if verify {
            let answer = self.mfa.action.as_ref().and_then(|action| {
                let (ticket, _) = action.mfa.as_ref()?;
                let kind = action.mfa_kind.clone();
                let data = mfa_answer(&kind, &action.mfa_data);
                Some((ticket.clone(), kind, data))
            });
            if let Some(answer) = answer {
                self.mfa_send_action(Some(answer));
            }
        }
    }

    fn mfa_backup_section(&mut self, ui: &mut Ui, t: &Theme, demo: bool, enabled: bool) {
        subheading(ui, t, "Backup Codes");
        if !enabled {
            note(
                ui,
                t,
                "Turn on multi-factor authentication to get backup codes.",
            );
            return;
        }
        let account = self
            .store
            .me
            .as_ref()
            .map(|u| u.username.clone())
            .unwrap_or_default();
        let busy_challenge = self.api_busy(CHALLENGE_TAG);
        let busy_codes = self.api_busy(CODES_TAG);
        let mut start_view = false;
        let mut start_regen = false;
        let mut submit_password: Option<String> = None;
        let mut submit_code: Option<Value> = None;
        let mut done = false;
        let mut cancel = false;
        let mut toast: Option<(String, bool)> = None;
        let backup = &mut self.mfa.backup;
        card(ui, t, |ui| match backup.stage {
            BackupStage::Idle => {
                ui.add(
                        egui::Label::new(
                            RichText::new(crate::i18n::tr(
                                "Use a backup code if you lose access to your authenticator app. Each code can be used only once.",
                            ))
                            .size(14.0)
                            .color(t.text_normal),
                        )
                        .wrap(),
                    );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(!demo && !busy_challenge && !busy_codes, |ui| {
                        if primary_button(ui, t, "View Backup Codes").clicked() {
                            start_view = true;
                        }
                        if secondary_button(ui, t, "Generate New Backup Codes").clicked() {
                            start_regen = true;
                        }
                    });
                });
            }
            BackupStage::Password => {
                let title = if backup.regenerate {
                    "Generate New Backup Codes"
                } else {
                    "View Backup Codes"
                };
                ui.label(
                    RichText::new(crate::i18n::tr(title))
                        .font(medium(16.0))
                        .color(t.header_primary),
                );
                ui.add_space(6.0);
                ui.add(
                        egui::Label::new(
                            RichText::new(crate::i18n::tr(
                                "Enter your password. Discord will email you a verification code before showing your backup codes.",
                            ))
                            .size(14.0)
                            .color(t.text_normal),
                        )
                        .wrap(),
                    );
                ui.add_space(10.0);
                ui.add_enabled_ui(!busy_challenge, |ui| {
                    field(ui, t, "CURRENT PASSWORD", &mut backup.password, true);
                });
                ui.add_enabled_ui(
                    !demo && !busy_challenge && !backup.password.is_empty(),
                    |ui| {
                        if primary_button(ui, t, "Continue").clicked() {
                            submit_password = Some(backup.password.clone());
                        }
                    },
                );
                ui.add_space(8.0);
                cancel = secondary_button(ui, t, "Cancel").clicked();
                if busy_challenge {
                    ui.add_space(6.0);
                    ui.spinner();
                }
                show_error(ui, t, &backup.error);
            }
            BackupStage::Email => {
                let title = if backup.regenerate {
                    "Generate New Backup Codes"
                } else {
                    "View Backup Codes"
                };
                ui.label(
                    RichText::new(crate::i18n::tr(title))
                        .font(medium(16.0))
                        .color(t.header_primary),
                );
                ui.add_space(6.0);
                ui.add(
                        egui::Label::new(
                            RichText::new(crate::i18n::tr(
                                "Enter the verification code Discord sent to your email to confirm it's you.",
                            ))
                            .size(14.0)
                            .color(t.text_normal),
                        )
                        .wrap(),
                    );
                ui.add_space(10.0);
                ui.add_enabled_ui(!busy_codes, |ui| {
                    field(ui, t, "EMAIL VERIFICATION CODE", &mut backup.code, false);
                });
                ui.add_enabled_ui(
                    !demo && !busy_codes && !backup.code.trim().is_empty(),
                    |ui| {
                        if primary_button(ui, t, "Continue").clicked() {
                            submit_code = Some(json!({
                                "key": backup.code.trim(),
                                "nonce": backup.nonce,
                                "regenerate": backup.regenerate,
                            }));
                        }
                    },
                );
                ui.add_space(8.0);
                cancel = secondary_button(ui, t, "Cancel").clicked();
                if busy_codes {
                    ui.add_space(6.0);
                    ui.spinner();
                }
                show_error(ui, t, &backup.error);
            }
            BackupStage::Showing => {
                ui.label(
                    RichText::new(crate::i18n::tr("Your Backup Codes"))
                        .font(medium(16.0))
                        .color(t.header_primary),
                );
                ui.add_space(6.0);
                ui.add(
                        egui::Label::new(
                            RichText::new(crate::i18n::tr(
                                "Keep these codes somewhere safe. Each code can be used only once, and anyone with a code can sign in to your account.",
                            ))
                            .size(14.0)
                            .color(t.text_normal),
                        )
                        .wrap(),
                    );
                ui.add_space(10.0);
                if backup.codes.is_empty() {
                    note(ui, t, "No backup codes were returned.");
                } else {
                    Grid::new("mfa-backup-codes")
                        .num_columns(2)
                        .spacing(vec2(16.0, 8.0))
                        .show(ui, |ui| {
                            for (i, c) in backup.codes.iter().enumerate() {
                                let color = if c.consumed {
                                    t.text_muted
                                } else {
                                    t.header_primary
                                };
                                let text = if c.consumed {
                                    format!("{} (used)", c.code)
                                } else {
                                    c.code.clone()
                                };
                                Frame::none()
                                    .fill(Color32::from_black_alpha(31))
                                    .rounding(6.0)
                                    .inner_margin(Margin::symmetric(10.0, 6.0))
                                    .show(ui, |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(text)
                                                    .font(FontId::monospace(16.0))
                                                    .color(color),
                                            )
                                            .selectable(true),
                                        );
                                    });
                                if i % 2 == 1 {
                                    ui.end_row();
                                }
                            }
                        });
                }
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    if secondary_button(ui, t, "Copy Codes").clicked() {
                        let text = codes_plain(&backup.codes);
                        if text.is_empty() {
                            toast = Some((
                                crate::i18n::tr("Every backup code has already been used.").into(),
                                true,
                            ));
                        } else {
                            ui.ctx().copy_text(text);
                            toast = Some((crate::i18n::tr("Copied to clipboard.").into(), false));
                        }
                    }
                    if secondary_button(ui, t, "Download").clicked() {
                        let text = backup_codes_text(&account, &backup.codes);
                        let saved = crate::file_dialog::new()
                            .set_title(crate::i18n::tr("Save Backup Codes"))
                            .add_filter("Text", &["txt"])
                            .set_file_name("rustcord-backup-codes.txt")
                            .save_file();
                        if let Some(path) = saved {
                            match std::fs::write(&path, text) {
                                Ok(()) => {
                                    toast = Some((
                                        crate::i18n::tr("Backup codes saved").to_string(),
                                        false,
                                    ))
                                }
                                Err(e) => {
                                    toast = Some((
                                        crate::i18n::trf(
                                            "Couldn't save the backup codes: {error}",
                                            &[("error", &e)],
                                        ),
                                        true,
                                    ))
                                }
                            }
                        }
                    }
                    if secondary_button(ui, t, "Generate New Backup Codes").clicked() {
                        start_regen = true;
                    }
                    if primary_button(ui, t, "Done").clicked() {
                        done = true;
                    }
                });
                show_error(ui, t, &backup.error);
            }
        });
        if let Some((text, error)) = toast {
            self.toast(text, error);
        }
        if done || cancel {
            self.mfa.backup = Default::default();
            return;
        }
        if start_view {
            self.mfa.backup = Backup {
                stage: BackupStage::Password,
                regenerate: false,
                ..Default::default()
            };
            return;
        }
        if start_regen {
            self.mfa.backup = Backup {
                stage: BackupStage::Password,
                regenerate: true,
                ..Default::default()
            };
            return;
        }
        if let Some(password) = submit_password {
            self.api(
                CHALLENGE_TAG,
                reqwest::Method::POST,
                CHALLENGE_PATH,
                Some(json!({ "password": password })),
            );
        }
        if let Some(body) = submit_code {
            self.api(CODES_TAG, reqwest::Method::POST, CODES_PATH, Some(body));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_matches_rfc_4648_without_padding() {
        assert_eq!(base32_encode(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32_encode(&[0u8; 20]).len(), 32);
    }

    #[test]
    fn totp_secrets_are_32_base32_characters() {
        let secret = generate_totp_secret();
        assert_eq!(secret.len(), 32);
        assert!(secret
            .chars()
            .all(|c| c.is_ascii_uppercase() || ('2'..='7').contains(&c)));
        assert_ne!(secret, generate_totp_secret());
    }

    #[test]
    fn secrets_are_shown_in_groups_of_four() {
        assert_eq!(format_secret("ABCDEFGH"), "ABCD EFGH");
        assert_eq!(format_secret("ABCD"), "ABCD");
    }

    #[test]
    fn otpauth_uri_encodes_the_account_and_issuer() {
        assert_eq!(
            otpauth_uri("ABCDEF", "alice"),
            "otpauth://totp/Discord%3Aalice?secret=ABCDEF&issuer=Discord"
        );
        assert_eq!(
            otpauth_uri("ABCDEF", ""),
            "otpauth://totp/Discord?secret=ABCDEF&issuer=Discord"
        );
    }

    #[test]
    fn backup_codes_parse_objects_and_strings() {
        let v = json!({
            "backup_codes": [
                { "code": "abcd1234", "consumed": false },
                { "code": "efgh5678", "consumed": true },
                "ijkl9012",
                { "code": "" },
                {}
            ]
        });
        assert_eq!(
            parse_backup_codes(&v),
            vec![
                BackupCode {
                    code: "abcd1234".into(),
                    consumed: false
                },
                BackupCode {
                    code: "efgh5678".into(),
                    consumed: true
                },
                BackupCode {
                    code: "ijkl9012".into(),
                    consumed: false
                },
            ]
        );
        assert_eq!(
            parse_backup_codes(&json!([{ "code": "onlyone", "consumed": false }])),
            vec![BackupCode {
                code: "onlyone".into(),
                consumed: false
            }]
        );
        assert!(parse_backup_codes(&json!({})).is_empty());
    }

    #[test]
    fn backup_codes_file_lists_codes_and_marks_used_ones() {
        let codes = vec![
            BackupCode {
                code: "abcd1234".into(),
                consumed: false,
            },
            BackupCode {
                code: "efgh5678".into(),
                consumed: true,
            },
        ];
        let text = backup_codes_text("alice", &codes);
        assert!(text.starts_with("Discord backup codes for alice\n"));
        assert!(text.contains("abcd1234\n"));
        assert!(text.contains("efgh5678 (used)\n"));
        assert_eq!(codes_plain(&codes), "abcd1234");
    }

    #[test]
    fn security_keys_parse_webauthn_authenticators() {
        let v = json!([
            { "id": "1219430671865610261", "type": 1, "name": "AlienKey", "last_used": null },
            { "id": "2", "type": 2, "name": "Authenticator" },
            { "id": "3", "name": "" },
            { "type": 1 }
        ]);
        assert_eq!(
            parse_keys(&v),
            vec![
                SecurityKey {
                    id: "1219430671865610261".into(),
                    name: "AlienKey".into()
                },
                SecurityKey {
                    id: "3".into(),
                    name: "Security Key".into()
                },
            ]
        );
        assert!(parse_keys(&json!({})).is_empty());
    }
}
