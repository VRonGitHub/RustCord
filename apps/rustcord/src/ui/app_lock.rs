//! App Lock's screen, and when it comes up (see `crate::app_lock`).

use super::button::{Button, Look};
use crate::app::{RustCord, Screen};
use crate::app_lock;
use crate::i18n::tr;
use crate::style::bold_font;
use eframe::egui::{self, Event, Key, RichText, TextEdit};

impl RustCord {
    /// The lock screen stands in for the app. (Never for the login page:
    /// there is nothing of yours behind it.)
    pub(crate) fn app_locked(&self) -> bool {
        self.app_lock.locked() && self.screen == Screen::Main
    }

    /// Once per frame, before anything is drawn or acted on.
    pub(crate) fn app_lock_tick(&mut self, ctx: &egui::Context) {
        if !self.prefs.app_lock_enabled || self.demo {
            if self.app_lock.locked() {
                self.app_lock.unlock();
            }
            self.app_lock.touch();
            return;
        }
        if !self.app_lock.checked {
            self.app_lock.checked = true;
            // Removed from the keyring by hand (a forgotten password): off.
            // A keyring that can't be read leaves RustCord locked.
            if app_lock::has_password() == Ok(false) {
                self.prefs.app_lock_enabled = false;
                self.save_prefs();
                self.app_lock.unlock();
                return;
            }
        }
        if !self.app_lock.locked() {
            // (Looked at before this frame's input counts: the key pressed on
            // coming back doesn't put the lock off.)
            if self.screen == Screen::Main && self.app_lock.idle_for(self.prefs.app_lock_idle_minutes) {
                self.app_lock.lock();
            } else if ctx.input(|i| {
                i.events.iter().any(|e| matches!(e, Event::Key { .. } | Event::Text(_) | Event::Paste(_) | Event::PointerMoved(_) | Event::PointerButton { .. } | Event::MouseWheel { .. } | Event::Touch { .. }))
            }) {
                self.app_lock.touch();
            }
        }
        if self.app_locked() {
            self.app_lock_seal(ctx);
        }
    }

    /// Put away whatever would still show or play your things.
    fn app_lock_seal(&mut self, ctx: &egui::Context) {
        if !self.app_lock.sealed {
            self.app_lock.sealed = true;
            crate::tray::clear_notifications();
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        // Players and the captcha are web pages drawn over the window.
        self.embed_view = None;
        self.video_player = None;
        // (Dropped, not hidden: it is opened again after unlocking.)
        if let Some(captcha) = self.captcha.as_mut() {
            captcha.view = None;
        }
        self.close_call_popout();
        self.tts_queue.clear();
    }

    pub(crate) fn app_lock_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let wait = self.app_lock.wait();
        if wait.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        let mut submit = false;
        egui::CentralPanel::default().frame(egui::Frame::none().fill(t.bg_tertiary)).show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() / 2.0 - 140.0).max(16.0));
                ui.label(RichText::new(tr("RustCord is locked")).font(bold_font(24.0)).color(t.header_primary));
                ui.add_space(8.0);
                ui.label(RichText::new(tr("Enter your App Lock password.")).color(t.text_muted));
                ui.add_space(16.0);
                let field = ui.add_enabled(wait.is_none(), TextEdit::singleline(&mut self.app_lock.entry).password(true).hint_text(tr("Password")).desired_width(280.0));
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if wait.is_none() && !entered {
                    field.request_focus();
                }
                ui.add_space(12.0);
                let pressed = Button::new(Look::Primary, "Unlock").show(ui, &t).clicked();
                submit = wait.is_none() && (entered || pressed);
                ui.add_space(12.0);
                if let Some(seconds) = wait {
                    ui.label(RichText::new(format!("Too many tries. Wait {seconds} s.")).color(t.danger));
                } else if let Some(error) = &self.app_lock.error {
                    ui.label(RichText::new(error).color(t.danger));
                }
                ui.add_space(24.0);
                ui.label(RichText::new(tr("Forgot it? Delete RustCord's \"app-lock-password\" entry from your system's keyring, then restart RustCord.")).size(12.0).color(t.text_muted));
            });
        });
        if submit && !self.app_lock.entry.is_empty() {
            match app_lock::verify_password(&self.app_lock.entry) {
                Ok(true) => {
                    self.app_lock.unlock();
                    ctx.request_repaint();
                }
                Ok(false) => self.app_lock.wrong_password(),
                Err(e) => self.app_lock.error = Some(format!("Couldn't read the keyring: {e}")),
            }
        }
    }
}
