//! Discord's two voice warnings: the red bar when your microphone delivers
//! nothing, and "New Audio Device Detected" when one is plugged in mid-call.

use crate::app::{RustCord, Screen, SettingsTab};
use crate::ui::button::{Alert, Button};
use eframe::egui;
use voice::{AudioDevice, AudioDevices};

/// Microphone frames (20 ms each) of pure silence before the warning shows: 5 s.
const SILENT_FRAMES: u32 = 250;

/// Whether this call's microphone has ever delivered anything.
#[derive(Default)]
struct InputWatch {
    gen: Option<u64>,
    /// (Frames with sound, silent frames) when this call's watch began.
    base: (u32, u32),
    /// Heard once, or the warning was dismissed: nothing more this call.
    done: bool,
}

impl InputWatch {
    /// `counts`: the engine's running (heard, silent) frame totals.
    fn warns(&mut self, gen: u64, counts: (u32, u32)) -> bool {
        if self.gen != Some(gen) {
            *self = Self { gen: Some(gen), base: counts, done: false };
        }
        self.done |= counts.0 != self.base.0;
        !self.done && counts.1.wrapping_sub(self.base.1) >= SILENT_FRAMES
    }
}

/// A device that just appeared, offered for switching to.
#[derive(Clone, Debug, PartialEq)]
struct NewDevice {
    name: String,
    input: Option<String>,
    output: Option<String>,
    /// "Switch both input and output" (0), input only (1) or output only (2).
    choice: u8,
}

/// The device names last seen in a call.
#[derive(Default)]
struct DeviceWatch {
    known: Option<(Vec<String>, Vec<String>)>,
}

impl DeviceWatch {
    /// The first device that wasn't there last time, unless it is already in
    /// use (`using`: microphone, speaker) or was asked not to be suggested.
    fn appeared(&mut self, list: &AudioDevices, using: (Option<&str>, Option<&str>), ignored: &[String]) -> Option<NewDevice> {
        let names = |l: &[AudioDevice]| l.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        let (inputs, outputs) = self.known.replace((names(&list.inputs), names(&list.outputs)))?;
        let fresh = |l: &[AudioDevice], old: &[String]| l.iter().filter(|d| !old.contains(&d.name)).map(|d| (d.name.clone(), d.id.clone())).collect::<Vec<_>>();
        let (new_in, new_out) = (fresh(&list.inputs, &inputs), fresh(&list.outputs, &outputs));
        let name = new_in
            .iter()
            .chain(&new_out)
            .map(|(name, _)| name)
            .find(|n| !ignored.contains(n) && using.0 != Some(n.as_str()) && using.1 != Some(n.as_str()))?
            .clone();
        let id = |l: &[(String, String)]| l.iter().find(|(n, _)| *n == name).map(|(_, id)| id.clone());
        Some(NewDevice { input: id(&new_in), output: id(&new_out), name, choice: 0 })
    }
}

#[derive(Default)]
pub struct InputNotice {
    watch: InputWatch,
    devices: DeviceWatch,
    offer: Option<NewDevice>,
    /// "We can't hear you!" after dismissing the bar: its "Don't show me the warning again".
    explain: Option<bool>,
}

impl RustCord {
    /// The bar and the dialogs. Call once a frame, among the other notices.
    pub fn input_notice_ui(&mut self, ctx: &egui::Context) {
        self.new_device_ui(ctx);
        self.cant_hear_ui(ctx);
        let Some((gen, connected)) = self.voice.as_ref().map(|v| (v.gen, v.connected)) else {
            self.input_notice.devices.known = None;
            return;
        };
        if !connected || self.screen != Screen::Main {
            return;
        }
        // (The counters and the device list move without input events.)
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
        self.voice_ui.want_devices(ctx);
        self.watch_new_devices();
        let no_devices = self.voice_ui.devices.as_ref().is_some_and(|d| d.inputs.is_empty());
        let prefs = &self.voice_ui.prefs;
        let push_to_talk = prefs.push_to_talk && prefs.hold_keys()[0].is_some();
        let silent = prefs.silence_warning && !push_to_talk && self.input_notice.watch.warns(gen, voice::call_input_frames());
        let message = if no_devices {
            "Well, it looks like RustCord is not detecting any input devices. Let's fix that!"
        } else if silent && !self.self_mute && !self.self_deaf {
            "Well, it looks like RustCord is not detecting any input from your mic. Let's fix that!"
        } else {
            return;
        };
        if self.input_notice.watch.done && self.input_notice.watch.gen == Some(gen) {
            return;
        }
        let t = self.theme.clone();
        let answer = super::voice_notice::nagbar(ctx, &t, "input_notice", (t.danger, egui::Color32::WHITE), egui::Color32::from_white_alpha(30), crate::i18n::tr(message), Some(crate::i18n::tr("Visit Settings")));
        if answer.action {
            self.settings_tab = SettingsTab::VoiceVideo;
            self.settings_open = true;
        } else if answer.dismiss {
            self.input_notice.watch = InputWatch { gen: Some(gen), base: voice::call_input_frames(), done: true };
            self.input_notice.explain = (!no_devices).then_some(false);
        }
    }

    fn watch_new_devices(&mut self) {
        let Some(list) = self.voice_ui.devices.as_ref() else { return };
        let prefs = &self.voice_ui.prefs;
        let using = |chosen: &Option<String>, devices: &[AudioDevice], default: &Option<String>| match chosen {
            Some(id) => devices.iter().find(|d| d.id == *id).map(|d| d.name.clone()),
            None => default.clone(),
        };
        let input = using(&prefs.input_device, &list.inputs, &list.default_input);
        let output = using(&prefs.output_device, &list.outputs, &list.default_output);
        let new = self.input_notice.devices.appeared(list, (input.as_deref(), output.as_deref()), &prefs.ignored_devices);
        if let Some(new) = new.filter(|_| prefs.device_suggestions) {
            self.input_notice.offer = Some(new);
        }
    }

    fn cant_hear_ui(&mut self, ctx: &egui::Context) {
        let Some(mut never) = self.input_notice.explain else { return };
        let t = self.theme.clone();
        let answer = Alert::new("cant_hear", crate::i18n::tr("We can't hear you!"), Button::primary("Okay"))
            .subtitle(crate::i18n::tr("Is your mic extra fancy and silencing itself? In that case you can turn off the red warning by clicking the\nteeny tiny small text below."))
            .alone()
            .enter_confirms()
            .show(ctx, &t, |ui| {
                if super::voice_menu::check_row(ui, &t, "Don't show me the warning again", never).clicked() {
                    never = !never;
                }
            });
        self.input_notice.explain = (!answer.confirm && !answer.cancel).then_some(never);
        if answer.confirm && never {
            self.voice_ui.prefs.silence_warning = false;
            self.voice_ui.changed();
        }
    }

    fn new_device_ui(&mut self, ctx: &egui::Context) {
        let Some(mut new) = self.input_notice.offer.clone() else { return };
        let t = self.theme.clone();
        let text = match (&new.input, &new.output) {
            (Some(_), Some(_)) => "RustCord has detected a new audio device named {name}! Do you want to switch to it?",
            (Some(_), None) => "RustCord has detected a new audio input device named {name}! Do you want to switch to it?",
            _ => "RustCord has detected a new audio output device named {name}! Do you want to switch to it?",
        };
        let subtitle = crate::i18n::trf(text, &[("name", &new.name)]);
        let mut never = false;
        let answer = Alert::new("new_audio_device", crate::i18n::tr("New Audio Device Detected"), Button::primary("Switch Device"))
            .subtitle(&subtitle)
            .cancel("Don't Switch")
            .show(ctx, &t, |ui| {
                if new.input.is_some() && new.output.is_some() {
                    for (choice, label) in [(0, "Switch both input and output"), (1, "Switch input only"), (2, "Switch output only")] {
                        if super::voice_menu::radio_row(ui, &t, label, new.choice == choice).clicked() {
                            new.choice = choice;
                        }
                    }
                    ui.add_space(8.0);
                }
                let label = crate::i18n::trf("Don't suggest {device} again", &[("device", &new.name)]);
                never = crate::ui::button::text_button(ui, &label, 14.0, t.text_link).clicked();
            });
        if answer.confirm {
            if let Some(id) = new.input.clone().filter(|_| new.choice != 2) {
                self.voice_ui.choose_device(true, Some(id), Some(new.name.clone()));
            }
            if let Some(id) = new.output.clone().filter(|_| new.choice != 1) {
                self.voice_ui.choose_device(false, Some(id), Some(new.name.clone()));
            }
        }
        if never {
            self.voice_ui.prefs.ignored_devices.push(new.name.clone());
            self.voice_ui.changed();
        }
        self.input_notice.offer = (!answer.confirm && !answer.cancel && !never).then_some(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_microphone_warns_until_it_is_heard_once() {
        let mut w = InputWatch::default();
        assert!(!w.warns(1, (10, 900)), "what an earlier call counted is not this call's");
        assert!(!w.warns(1, (10, 900 + SILENT_FRAMES - 1)));
        assert!(w.warns(1, (10, 900 + SILENT_FRAMES)));
        assert!(!w.warns(1, (11, 2000)), "sound clears it");
        assert!(!w.warns(1, (11, 9000)), "for the rest of the call");
        assert!(!w.warns(2, (11, 9000)), "a new call starts over");
        assert!(w.warns(2, (11, 9000 + SILENT_FRAMES)));
    }

    fn list(inputs: &[&str], outputs: &[&str]) -> AudioDevices {
        let devices = |names: &[&str]| names.iter().map(|n| AudioDevice { id: format!("id-{n}"), name: (*n).into() }).collect();
        AudioDevices { inputs: devices(inputs), outputs: devices(outputs), default_input: None, default_output: None }
    }

    #[test]
    fn only_a_device_that_appears_is_offered() {
        let mut w = DeviceWatch::default();
        assert_eq!(w.appeared(&list(&["Mic"], &["Speakers"]), (None, None), &[]), None, "the first list is what's there");
        let both = list(&["Mic", "Headset"], &["Speakers", "Headset"]);
        let new = w.appeared(&both, (Some("Mic"), Some("Speakers")), &[]).unwrap();
        assert_eq!((new.name.as_str(), new.input.as_deref(), new.output.as_deref()), ("Headset", Some("id-Headset"), Some("id-Headset")));
        assert_eq!(w.appeared(&both, (None, None), &[]), None, "offered once");
        w.appeared(&list(&["Mic"], &[]), (None, None), &[]);
        assert_eq!(w.appeared(&both, (None, None), &["Headset".into(), "Speakers".into()]), None, "not one you turned down for good");
        w.appeared(&list(&["Mic"], &[]), (None, None), &[]);
        assert_eq!(w.appeared(&list(&["Mic", "Webcam"], &[]), (Some("Webcam"), None), &[]), None, "nor the one already in use");
    }
}
