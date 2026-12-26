//! "Connect Your Device" (Discord's /activate page): the code a TV or console
//! shows, then the authorise window.

use crate::app::RustCord;
use crate::ui::button::Button;
use discord::model::Id;
use eframe::egui::{self, FontId, RichText};
use reqwest::Method;
use serde_json::{json, Value};

const TAG: &str = "device:verify";
const CODE_LENGTH: usize = 8;

#[derive(Clone, Default)]
struct Device {
    /// When the window was opened (ms): an earlier window's answer isn't its.
    opened: u64,
    code: String,
    /// The code last sent, so each is checked once.
    sent: String,
    error: Option<String>,
    focused: bool,
}

fn state_id() -> egui::Id {
    egui::Id::new("activate_device")
}

pub(super) fn forget(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Device>(state_id()));
}

/// What Discord's page says when a code isn't taken.
fn refused(status: u64) -> &'static str {
    match status {
        429 => "Slow down! You're submitting too fast.",
        400 | 404 => "Incorrect Code",
        _ => "Something went wrong, try again later.",
    }
}

/// The app and what it asks for, from Discord's answer about a code.
fn asked(body: &Value) -> Option<(Id, Vec<String>)> {
    let client = body["client_id"].as_str()?.parse().ok().map(Id)?;
    Some((client, body["scopes"].as_array()?.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()))
}

impl RustCord {
    /// `code`: the one a link to the page already carries.
    pub fn open_activate_device(&mut self, code: String) {
        self.ctx.data_mut(|d| d.insert_temp(state_id(), Device { opened: crate::app::now_ms(), code, ..Default::default() }));
    }

    pub fn activate_device_ui(&mut self, ctx: &egui::Context) {
        let Some(mut dev) = ctx.data(|d| d.get_temp::<Device>(state_id())) else { return };
        let mut done = false;
        let tag = format!("{TAG}:{}", dev.opened);
        if let Some(result) = self.api_take(&tag) {
            match result {
                Ok(v) if v["status"].as_u64().is_some_and(|s| s < 300) => {
                    let body = &v["body"];
                    if !body["two_way_link_code"].is_null() {
                        dev.error = Some(crate::i18n::tr("RustCord can't link this kind of console yet.").to_string());
                    } else if let Some((client, scopes)) = asked(body) {
                        self.open_authorize(super::authorize::Ask::device(client, scopes, dev.sent.clone()));
                        done = true;
                    } else {
                        dev.error = Some(crate::i18n::tr(refused(0)).to_string());
                    }
                }
                Ok(v) => dev.error = Some(crate::i18n::tr(refused(v["status"].as_u64().unwrap_or(0))).to_string()),
                Err(e) => dev.error = Some(e),
            }
        }
        let t = self.theme.clone();
        let busy = self.api_busy(&tag);
        let mut submit = false;
        let open = super::compose_tools::modal(ctx, &t, "activate_device_window", &crate::i18n::tr("Connect Your Device"), 440.0, true, true, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Enter the code displayed on your TV to link your device with your Discord account.")).size(16.0).color(t.text_normal));
            ui.add_space(16.0);
            let hint = crate::i18n::trf("{number} character code", &[("number", &CODE_LENGTH)]);
            let field = ui.add(egui::TextEdit::singleline(&mut dev.code).char_limit(CODE_LENGTH).hint_text(hint).desired_width(f32::INFINITY).margin(egui::vec2(10.0, 8.0)).font(FontId::proportional(18.0)));
            if !std::mem::replace(&mut dev.focused, true) {
                field.request_focus();
            }
            if field.changed() {
                dev.error = None;
            }
            if let Some(e) = &dev.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).size(14.0).color(t.danger));
            }
            ui.add_space(16.0);
            let full = dev.code.chars().count() == CODE_LENGTH;
            submit = Button::primary("Continue").enabled(full && !busy).show(ui, &t).clicked();
            // (A whole code is sent by itself, once, as Discord's page does.)
            submit |= full && !busy && dev.sent != dev.code;
        });
        if submit {
            dev.sent.clone_from(&dev.code);
            dev.error = None;
            self.api_raw(&tag, Method::POST, "/oauth2/device/verify".to_string(), Some(json!({ "user_code": dev.code })));
        }
        if !open || done {
            ctx.data_mut(|d| d.remove::<Device>(state_id()));
        } else {
            ctx.data_mut(|d| d.insert_temp(state_id(), dev));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_code_answer_is_read_and_refusals_are_worded_as_discord_does() {
        assert_eq!(asked(&json!({ "client_id": "7", "scopes": ["identify"] })), Some((Id(7), vec!["identify".to_string()])));
        assert_eq!(asked(&json!({ "scopes": [] })), None);
        assert_eq!(refused(404), "Incorrect Code");
        assert_eq!(refused(429), "Slow down! You're submitting too fast.");
    }
}
