//! Translate's channel button. Remember the two channel choices in the
//! plugin's settings, separately for each signed-in account.

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::icon;
use discord::model::Id;
use eframe::egui::Ui;
use rencord::{plugins::translate as plugin, SettingValue};

impl RustCord {
    pub(super) fn translation_header(&mut self, ui: &mut Ui, ch: Id) {
        let Some((index, settings)) = self.translate_plugin() else { return };
        let Some(me) = self.store.me_id() else { return };
        let incoming = format!("always_{me}_{ch}");
        let outgoing = format!("outgoing_{me}_{ch}");
        let mut always = settings.bool(&incoming);
        let mut send = settings.bool(&outgoing);
        let online = plugin::online(settings);
        let c = &mut self.translator.conversation;
        if !c.watching(ch) {
            c.leave();
            c.channel = Some(ch);
            c.toggle(always);
            c.send = send;
        }
        let label = if c.active { tr("Show originals") } else { tr("Translate conversation") };
        let language = c.language.map(|tag| tr(crate::translate::name(tag))).unwrap_or_else(|| tr("Unknown"));
        let mut tip = trf("{action} · Main language: {language}\nRight-click for channel settings", &[("action", &label), ("language", &language)]);
        if online {
            tip.push('\n');
            tip.push_str(tr("Visible messages are sent to MyMemory or Google for translation."));
        }
        let button = super::chat::header_icon(ui, &self.theme, icon::LANGUAGE, c.active, &tip);
        if button.clicked() {
            c.toggle(!c.active);
        }
        let previous = c.send;
        button.context_menu(|ui| {
            if ui.checkbox(&mut always, tr("Always translate this channel")).changed() {
                self.rencord.set_setting(index, &incoming, SettingValue::Bool(always));
                c.toggle(always);
            }
            if ui.checkbox(&mut send, tr("Translate what I write into the channel's language")).changed() {
                self.rencord.set_setting(index, &outgoing, SettingValue::Bool(send));
                c.send = send;
                ui.close_menu();
            }
        });
        if previous != c.send {
            self.translator.forget_outgoing(ch);
        }
    }

    pub(super) fn translate_visible(&mut self, ch: Id, ids: Vec<Id>) {
        let Some(entry) = self.rencord.enabled(plugin::ID) else { return };
        let c = &mut self.translator.conversation;
        if !c.watching(ch) || !c.ready(&self.ctx, ids) { return; }
        c.detect(&self.store, ch);
        self.translator.next_visible(&self.ctx, &self.store, ch, &entry.settings);
    }
}
