//! A server's Welcome Screen: the window Discord opens once you've joined
//! through an invite, with the channels its moderators point newcomers to.

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::invites::Welcome;
use crate::style::{bold, bold_font, medium};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, FontId, RichText, Sense};

impl RustCord {
    /// You joined `guild`: its Welcome Screen waits for the server to be open.
    pub(super) fn welcome_after_joining(&mut self, guild: Id, welcome: Option<Welcome>) {
        self.invites.welcome = welcome.map(|w| (guild, w));
    }

    /// After its rules and questions, as on web, whose windows come one by one.
    pub(crate) fn welcome_window_ui(&mut self, ctx: &egui::Context) {
        let Some((g, w)) = self.invites.welcome.clone() else { return };
        if self.current_guild != Some(g) || !self.member_of(g) || self.gate.form_open() || self.onboarding_due(g) {
            return;
        }
        let Some(guild) = self.store.guilds.get(&g).map(|s| s.guild.clone()) else { return };
        let t = self.theme.clone();
        // (A channel you can't see isn't shown.)
        let rows: Vec<_> = w.channels.iter().filter_map(|c| Some((c, self.store.channels.get(&c.channel).filter(|ch| self.store.can_view(ch))?.name.clone().unwrap_or_default()))).collect();
        let (mut go, mut done) = (None, false);
        let closed = super::guild_menu::dialog_over(ctx, &t, "welcome_screen", "Explore the Server", None, 440.0, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(12.0);
                let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
                super::paint_avatar(ui, r, guild.icon_url(128), &guild.name);
                ui.add_space(8.0);
                ui.add(egui::Label::new(RichText::new(trf("Welcome to {guildName}", &[("guildName", &guild.name)])).font(bold_font(24.0)).color(t.header_primary)).wrap());
                if let Some(about) = &w.description {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(about).size(14.0).color(t.text_normal)).wrap());
                }
            });
            ui.add_space(16.0);
            ui.label(bold(tr("Top things to do here")).size(12.0).color(t.header_secondary));
            ui.add_space(8.0);
            for (c, name) in &rows {
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                super::a11y(&resp, egui::WidgetType::Button, format!("{}, {name}", c.description));
                ui.painter().rect_filled(r, 8.0, if resp.hovered() || resp.has_focus() { t.bg_hover } else { t.bg_secondary });
                let face = egui::Rect::from_center_size(pos2(r.left() + 28.0, r.center().y), vec2(24.0, 24.0));
                match super::emoji_image(c.emoji, c.emoji_name.as_deref(), false) {
                    Some(url) => egui::Image::new(url).paint_at(ui, face),
                    None => drop(ui.painter().text(face.center(), Align2::CENTER_CENTER, "#", medium(20.0), t.text_muted)),
                }
                let (x, wide) = (r.left() + 56.0, r.width() - 72.0);
                let what = super::media_viewer::elided(ui, &c.description, FontId::proportional(16.0), t.header_primary, wide);
                ui.painter().galley(pos2(x, r.top() + 9.0), what, t.header_primary);
                let place = super::media_viewer::elided(ui, &format!("#{name}"), FontId::proportional(12.0), t.text_muted, wide);
                ui.painter().galley(pos2(x, r.top() + 32.0), place, t.text_muted);
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    go = Some(c.channel);
                }
                ui.add_space(8.0);
            }
            ui.add_space(8.0);
            done = super::button::Button::secondary("I'll just look around for now").width(ui.available_width()).show(ui, &t).clicked();
        });
        if closed || done || go.is_some() {
            self.invites.welcome = None;
        }
        if let Some(channel) = go {
            self.select_channel(Some(channel));
        }
    }
}
