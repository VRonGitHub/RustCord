//! The update that is ready (see `crate::updater`): Discord's green download
//! button in the title bar ("Update Ready!") restarts into it, after Discord's
//! "Briefly leave voice?" when you're in a call.

use crate::app::RustCord;
use super::button::{Alert, Button};
use eframe::egui::{self, Color32};

/// Discord's `GREEN_360`, the button's colour (Discord web, 2026-12-03).
pub const GREEN: Color32 = Color32::from_rgb(0x3d, 0x9e, 0x60);

/// Discord's strings (its desktop app's, in its web client), with RustCord
/// for Discord.
pub const READY: &str = "Update Ready!";
pub const DOWNLOADING: &str = "Downloading Update";
const FOUND_TITLE: &str = "Update to RustCord {version}?";
pub const FOUND_BODY: &str = "It\u{2019}s downloaded in the background and starts the next time RustCord does.";
const LEAVE_TITLE: &str = "Briefly leave voice?";
const LEAVE_BODY: &str = "Updating RustCord while in a voice channel will cause you to leave briefly. You\u{2019}re probably going to update anyway but, you know, just warning you.";
const LEAVE_CONFIRM: &str = "Update anyway!";

impl RustCord {
    /// The title bar button or Settings' "Restart": restart into the update,
    /// asking first during a call.
    pub fn install_update(&mut self, ctx: &egui::Context) {
        if self.voice.is_some() || self.go_live.is_some() || !self.watching.is_empty() {
            self.update_confirm = true;
        } else {
            log::info!("updater: restarting into the new version");
            self.restart(ctx);
        }
    }

    /// "Briefly leave voice?", laid out as Discord's other confirmations
    /// (see `stranger_confirm_ui`), with its red confirm button. Enter
    /// updates; Esc, ✕ or a click on the dimmed window cancels.
    pub fn update_confirm_ui(&mut self, ctx: &egui::Context) {
        self.update_found_ui(ctx);
        if !self.update_confirm {
            return;
        }
        let t = self.theme.clone();
        let answer = Alert::new("update_confirm", crate::i18n::tr(LEAVE_TITLE), Button::critical(LEAVE_CONFIRM)).subtitle(crate::i18n::tr(LEAVE_BODY)).enter_confirms().show(ctx, &t, |_| {});
        let confirm = answer.confirm;
        if confirm || answer.cancel {
            self.update_confirm = false;
        }
        if confirm && crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").as_deref() == Ok("update-confirm") {
            self.toast(crate::i18n::tr("Update anyway (test): nothing restarted."), false);
        } else if confirm {
            log::info!("updater: leaving the call to restart into the new version");
            self.leave_voice();
            self.restart(ctx);
        }
    }

    /// "Check for Updates" found a new version: whether to download it, asked
    /// once (after a "Cancel", the button in Settings still installs it).
    fn update_found_ui(&mut self, ctx: &egui::Context) {
        let Some(version) = self.updater.as_ref().and_then(|u| u.found()).filter(|v| self.update_declined.as_ref() != Some(v)) else { return };
        let t = self.theme.clone();
        let title = crate::i18n::trf(FOUND_TITLE, &[("version", &version)]);
        let answer = Alert::new("update_found", &title, Button::primary("Update")).subtitle(crate::i18n::tr(FOUND_BODY)).enter_confirms().show(ctx, &t, |_| {});
        if answer.confirm {
            if let Some(u) = &self.updater {
                u.install_found();
            }
        } else if answer.cancel {
            self.update_declined = Some(version);
        }
    }
}
