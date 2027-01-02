//! Settings → System → Backup: saving RustCord's settings to a file and
//! putting them back (see `crate::backup` for what goes into one).

use super::button::Button;
use super::guild_menu;
use super::settings::{button_row, ButtonKind};
use crate::app::RustCord;
use crate::backup;
use crate::i18n::{tr, trf};
use crate::style::Theme;
use eframe::egui::{Label, RichText, Ui};

impl RustCord {
    pub(super) fn backup_ui(&mut self, ui: &mut Ui, t: &Theme) {
        let desc = "Save RustCord's settings to a file: how it looks and behaves, keybinds, plugins, themes, and your own pictures, sounds and words. Your logins, API keys and logged messages aren't in it.";
        if button_row(ui, t, "Back Up Settings", desc, "Save File…", ButtonKind::Secondary) {
            self.save_backup();
        }
        let desc = "Replace RustCord's settings with the ones in such a file. RustCord restarts, and you stay logged in.";
        if button_row(ui, t, "Restore Settings", desc, "Choose File…", ButtonKind::Secondary) {
            if let Some(path) = crate::file_dialog::pick(crate::file_dialog::new().set_title(tr("Restore Settings")).add_filter("JSON", &["json"])) {
                match backup::read(&path) {
                    Ok(backup) => {
                        let turned_on = self.turned_on_by(&backup);
                        self.restoring = Some((backup, turned_on));
                    }
                    Err(e) => self.toast(e, true),
                }
            }
        }
        let Some((backup, turned_on)) = &self.restoring else { return };
        let (mut restore, mut cancel) = (false, false);
        let about = trf("This backup was made with RustCord {version}. Your settings are replaced and RustCord restarts.", &[("version", &backup.version)]);
        cancel |= guild_menu::dialog(ui.ctx(), t, "Restore these settings?", Some(&about), 400.0, |ui| {
            for text in turned_on {
                ui.add(Label::new(RichText::new(text).size(14.0).color(t.header_secondary)).wrap());
                ui.add_space(12.0);
            }
            guild_menu::footer(ui, |ui| {
                restore = Button::primary("Restore").show(ui, t).clicked();
                cancel |= guild_menu::secondary(ui, t, "Cancel").clicked();
            });
        });
        if restore {
            let (backup, _) = self.restoring.take().unwrap_or_default();
            match self.config_dir.as_deref().map(|dir| backup::leave(dir, &backup)) {
                Some(Ok(())) => self.restart(ui.ctx()),
                Some(Err(e)) => self.toast(trf("Couldn't restore the settings: {error}", &[("error", &e)]), true),
                None => {}
            }
        } else if cancel {
            self.restoring = None;
        }
    }

    /// What a backup turns on that isn't on here and then acts by itself, a
    /// sentence each: the file may be somebody else's.
    fn turned_on_by(&self, backup: &backup::Backup) -> Vec<String> {
        let (mut plugins, mut sites) = backup.turns_on();
        plugins.retain(|id| self.rencord.entries().iter().any(|e| e.meta.id == id && !e.on()));
        sites.retain(|site| !self.prefs.trusted_domains.contains(site));
        let list = |names: &[String]| {
            const MOST: usize = 20;
            let mut shown = names.iter().take(MOST).map(|name| name.chars().take(60).collect::<String>()).collect::<Vec<_>>().join(", ");
            if names.len() > MOST {
                shown = format!("{shown} {}", trf("+ {n} more", &[("n", &(names.len() - MOST))]));
            }
            shown
        };
        [("It turns on these plugins: {names}", plugins), ("Links to these sites then open without asking: {names}", sites)]
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(text, names)| trf(text, &[("names", &list(&names))]))
            .collect()
    }

    fn save_backup(&mut self) {
        self.save_prefs();
        self.rencord.save();
        let Some(bytes) = self.config_dir.as_deref().and_then(backup::make) else { return };
        let name = format!("RustCord settings {}.json", chrono::Local::now().format("%Y-%m-%d"));
        let Some(path) = crate::file_dialog::new().set_title(tr("Back Up Settings")).add_filter("JSON", &["json"]).set_file_name(name).save_file() else { return };
        match std::fs::write(&path, bytes) {
            Ok(()) => self.toast_success(tr("Settings saved to the file.")),
            Err(e) => self.toast(trf("Couldn't save the file: {error}", &[("error", &e)]), true),
        }
    }
}
