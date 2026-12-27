//! The update that is ready or out (see `crate::updater`): Discord's green
//! download button in the title bar ("Update Ready!") restarts into it, after
//! Discord's "Briefly leave voice?" when you're in a call. A bar across the
//! top, in the style of Discord's notices, announces it once per version and
//! does the same; closing it leaves the green button.

use crate::app::{RustCord, Screen};
use crate::i18n::{tr, trf};
use crate::updater::Status;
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
    /// The title bar's button and the bar's: restart into the version that is
    /// ready; fetch one that is out first, or open its page if this copy
    /// can't install it.
    pub fn update_now(&mut self, ctx: &egui::Context) {
        let Some(updater) = &self.updater else { return };
        match updater.status() {
            Status::Ready(_) => self.install_update(ctx),
            Status::Found { version, .. } => self.updating = updater.install_found().then_some(version),
            Status::Available(version) => ctx.open_url(egui::OpenUrl::new_tab(crate::updater::release_page(&version))),
            _ => {}
        }
    }

    /// Once the version "Update Now" fetched is installed, restart into it.
    fn update_follow(&mut self, ctx: &egui::Context) {
        if self.updating.is_none() {
            return;
        }
        match self.updater.as_ref().map_or(Status::Idle, |u| u.status()) {
            Status::Found { .. } => {}
            status if status.busy() => {}
            Status::Ready(_) => {
                self.updating = None;
                self.install_update(ctx);
            }
            Status::Failed(e) => {
                self.updating = None;
                self.toast(format!("{}: {e}", tr("Couldn't update")), true);
            }
            _ => self.updating = None,
        }
    }

    /// The bar that announces a new version, unless another notice is up or
    /// you closed it for this version. Whether it showed.
    pub fn update_notice_ui(&mut self, ctx: &egui::Context) -> bool {
        if !self.prefs.announce_updates || self.screen != Screen::Main {
            return false;
        }
        let Some(status) = self.updater.as_ref().map(|u| u.status()) else { return false };
        // (Closed for a version: for older ones, too.)
        let closed = |version: &str| !self.prefs.update_dismissed.is_empty() && !crate::updater::newer(version, &self.prefs.update_dismissed);
        let of = |text: &str, version: &str| trf(text, &[("version", &version)]);
        let (version, message, button) = if let (Some(version), false) = (self.updating.clone(), matches!(status, Status::Ready(_))) {
            let message = match status {
                Status::Installing(_) => of("Installing RustCord {version}\u{2026}", &version),
                Status::Downloading { done, total, .. } if total > 0 => format!("{} {}%", of("Downloading RustCord {version}\u{2026}", &version), done * 100 / total),
                _ => of("Downloading RustCord {version}\u{2026}", &version),
            };
            (version, message, None)
        } else {
            let (text, button) = match status {
                Status::Ready(_) => ("RustCord {version} is ready", "Update Now"),
                Status::Available(_) => ("RustCord {version} is out", "Download"),
                _ => ("RustCord {version} is out", "Update Now"),
            };
            match status.waiting() {
                Some(version) => (version.to_string(), of(text, version), Some(tr(button))),
                None => return false,
            }
        };
        if closed(&version) {
            return false;
        }
        let t = self.theme.clone();
        let answer = super::voice_notice::nagbar(ctx, &t, "update_notice", (t.accent, Color32::WHITE), crate::style::rgba(255, 255, 255, 40), &message, button);
        if answer.action {
            self.update_now(ctx);
        }
        // (The release page has opened: the bar is done. Closed while it
        // downloads, the update waits for the green button or the next start.)
        if answer.dismiss || (answer.action && matches!(status, Status::Available(_))) {
            self.updating = None;
            self.prefs.update_dismissed = version;
            self.save_prefs();
        }
        true
    }

    /// Settings' "Restart", among others: restart into the update, asking
    /// first during a call.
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
        self.update_follow(ctx);
        self.update_found_ui(ctx);
        self.update_back_ui(ctx);
        if !self.update_confirm {
            return;
        }
        let t = self.theme.clone();
        let answer = Alert::new("update_confirm", crate::i18n::tr(LEAVE_TITLE), Button::critical(LEAVE_CONFIRM)).order(egui::Order::Tooltip).subtitle(crate::i18n::tr(LEAVE_BODY)).enter_confirms().show(ctx, &t, |_| {});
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

    /// Settings → About → "Go Back…": what going back a version does, before
    /// it is done.
    fn update_back_ui(&mut self, ctx: &egui::Context) {
        if !self.update_back {
            return;
        }
        let t = self.theme.clone();
        let version = env!("CARGO_PKG_VERSION");
        let title = crate::i18n::tr("Go back to the version before this one?");
        let body = crate::i18n::trf(
            "RustCord downloads the release before {version}, checks it like an update and installs it for the next start. You stay signed in and your settings are kept. Automatic updates are switched off, so that it stays.",
            &[("version", &version)],
        );
        let answer = Alert::new("update_back", title, Button::primary("Go Back")).order(egui::Order::Tooltip).subtitle(&body).enter_confirms().show(ctx, &t, |_| {});
        if answer.confirm || answer.cancel {
            self.update_back = false;
        }
        if answer.confirm && self.updater.as_ref().is_some_and(|u| u.go_back()) {
            // The older version doesn't offer the one you left with its bar.
            self.prefs.update_dismissed = version.into();
            self.save_prefs();
        }
    }

    /// "Check for Updates" found a new version: whether to download it, asked
    /// once (after a "Cancel", the button in Settings still installs it).
    fn update_found_ui(&mut self, ctx: &egui::Context) {
        let Some(version) = self.updater.as_ref().and_then(|u| u.found()).filter(|v| self.update_declined.as_ref() != Some(v)) else { return };
        let t = self.theme.clone();
        let title = crate::i18n::trf(FOUND_TITLE, &[("version", &version)]);
        let answer = Alert::new("update_found", &title, Button::primary("Update")).order(egui::Order::Tooltip).subtitle(crate::i18n::tr(FOUND_BODY)).enter_confirms().show(ctx, &t, |_| {});
        if answer.confirm {
            if let Some(u) = &self.updater {
                u.install_found();
            }
        } else if answer.cancel {
            self.update_declined = Some(version);
        }
    }
}
