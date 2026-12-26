//! The server-name dropdown (Discord's guild menu), channel editing and the
//! small dialogs they open.

use crate::app::RustCord;
use super::button::{Alert, Button, Size};
use super::guild_menu::GuildAct;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::features::ServerDialog;
use crate::style::{bold, icon, overlay, POPOUT_SHADOW};
use discord::model::{channel_kind, permissions, Id};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, Frame, Key, Margin, Order, Rect, RichText, Sense,
    Stroke, Ui,
};
use serde_json::json;

/// Slowmode choices, like Discord's slider stops.
const SLOWMODE: &[(u32, &str)] = &[
    (0, "Off"),
    (5, "5s"),
    (10, "10s"),
    (15, "15s"),
    (30, "30s"),
    (60, "1m"),
    (120, "2m"),
    (300, "5m"),
    (600, "10m"),
    (900, "15m"),
    (1800, "30m"),
    (3600, "1h"),
    (7200, "2h"),
    (21600, "6h"),
];

impl RustCord {
    /// Server header click: open / close the dropdown.
    pub fn toggle_server_menu(&mut self, guild: Id) {
        self.server_menu = match self.server_menu {
            Some((g, _)) if g == guild => None,
            _ => Some((guild, self.ctx.cumulative_pass_nr())),
        };
    }

    /// Discord's server dropdown, under the sidebar header. Items and their
    /// conditions follow Discord's GuildHeaderPopout (2026-11-23); what they do
    /// is shared with the server icon's right-click menu (`guild_menu.rs`).
    pub fn server_menu_ui(&mut self, ctx: &egui::Context, anchor: Rect) {
        let Some((guild, opened)) = self.server_menu else { return };
        let Some(gs) = self.store.guilds.get(&guild) else {
            self.server_menu = None;
            return;
        };
        let t = self.theme.clone();
        let perms = self.store.guild_perms(guild);
        let has = |p: u64| perms & p != 0;
        let feature = |f: &str| super::guild_pages::has_feature(&gs.guild, f);
        let community = feature("COMMUNITY");
        let owner = gs.guild.owner_id.is_some() && gs.guild.owner_id == self.store.me_id();
        let hide_muted = self.store.hide_muted.contains(&guild);
        let show_all = self.store.guild_notify.get(&guild).is_none_or(|n| n.flags & crate::store::GuildNotify::OPT_IN_CHANNELS_ON == 0);
        // Discord lists "Server Tag" whenever the server has one to adopt.
        let tag = gs.guild.tag().map(|(t, b)| (t.to_string(), b));
        let can_settings = self.server_settings_pages_any(guild);
        // Discord lists Active Threads only while the server has some.
        let threads = self.store.channels.values().any(|c| c.guild_id == Some(guild) && channel_kind::is_thread(c.kind) && !c.archived());
        // Security Actions / Report Raid: Community servers, moderators.
        let moderator = community && has(super::guild_menu::INCIDENT_PERMS);
        let linked_roles = self.has_linked_roles(guild);
        let lurking = self.store.lurking.contains(&guild);
        let dev = self.developer_mode();
        let mut picked: Option<GuildAct> = None;
        let mut tag_page = false;
        let medium14 = crate::style::medium(14.0);

        // Discord web's GuildHeaderPopout (measured 2026-12-14): a 220 px menu
        // centred under the header, 4 px below it, with the usual menu rows
        // (36 px, a 20 px icon 8 px in, the label in 14/18 medium) and a
        // lighter edge than the right-click menus (mod 12 %).
        const MENU_W: f32 = 220.0;
        let area = egui::Area::new(egui::Id::new("server_menu"))
            .order(Order::Foreground)
            .fixed_pos(pos2((anchor.center().x - MENU_W / 2.0).round(), anchor.bottom() + 4.0))
            .constrain(true)
            .show(ctx, |ui| {
                super::ctx_menu_frame(&t)
                    .stroke(Stroke::new(1.0_f32, overlay(0.12)))
                    .show(ui, |ui| {
                        ui.set_width(MENU_W - 2.0 - 16.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        // glyph, label, danger?, checkbox state; true when clicked
                        let row = |ui: &mut Ui, glyph: &'static str, label: &str, danger: bool, check: Option<bool>| -> bool {
                            let resp = super::ctx_row(ui, &t, Some(glyph), label, check.map(|_| super::CTX_CONTROL), danger, true);
                            if let Some(on) = check {
                                super::guild_menu::paint_check(ui, &t, Rect::from_center_size(pos2(resp.rect.right() - 18.0, resp.rect.center().y), vec2(20.0, 20.0)), on);
                            }
                            resp.clicked()
                        };
                        let sep = |ui: &mut Ui| super::ctx_separator(ui, &t);
                        let mut pick = |on: bool, act: GuildAct| {
                            if on {
                                picked = Some(act);
                            }
                        };
                        // A server you only preview: Discord's GuildHeaderPopout
                        // offers Leave Server alone there (and the ID).
                        if lurking {
                            pick(row(ui, icon::LEAVE, "Leave Server", true, None), GuildAct::Leave);
                            if dev {
                                sep(ui);
                                pick(row(ui, icon::ID, "Copy Server ID", false, None), GuildAct::CopyId);
                            }
                            return;
                        }

                        pick(row(ui, icon::BOOST, "Server Boost", false, None), GuildAct::Boost);
                        // The tag's chip in front of "Server Tag".
                        if let Some((tag, badge)) = &tag {
                            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), super::dense(36.0)), Sense::click());
                            let color = t.header_primary;
                            if resp.hovered() {
                                ui.painter().rect_filled(r, 4.0, t.bg_hover);
                            }
                            let p = ui.painter();
                            let chip_w = super::tag_adopt::tag_chip(ui, p, &t, pos2(r.left() + 8.0, r.center().y - 9.0), tag, badge.as_deref(), 16.0, 12.0);
                            p.text(pos2(r.left() + 8.0 + chip_w + 8.0, r.center().y), Align2::LEFT_CENTER, tr("Server Tag"), medium14.clone(), color);
                            tag_page |= resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                        }
                        sep(ui);
                        if has(permissions::CREATE_INSTANT_INVITE) {
                            pick(row(ui, icon::INVITE, "Invite to Server", false, None), GuildAct::Invite);
                        }
                        if can_settings {
                            pick(row(ui, icon::SETTINGS, "Server Settings", false, None), GuildAct::Settings(None));
                        }
                        // View Server Insights (1 << 19), Community servers only.
                        if has(1 << 19) && community {
                            pick(row(ui, icon::BADGE, "Server Insights", false, None), GuildAct::Insights);
                        }
                        if has(permissions::MANAGE_CHANNELS) {
                            pick(row(ui, icon::ADD, "Create Channel", false, None), GuildAct::CreateChannel);
                            pick(row(ui, icon::FOLDER, "Create Category", false, None), GuildAct::CreateCategory);
                        }
                        if has(super::guild_pages::MANAGE_EVENTS | super::guild_pages::CREATE_EVENTS) {
                            pick(row(ui, icon::CALENDAR, "Create Event", false, None), GuildAct::CreateEvent);
                        }
                        if threads {
                            pick(row(ui, icon::THREADS, "Active Threads", false, None), GuildAct::ActiveThreads);
                        }
                        if linked_roles {
                            pick(row(ui, icon::LINK, "Linked Roles", false, None), GuildAct::LinkedRoles);
                        }
                        pick(row(ui, icon::APPS, "App Directory", false, None), GuildAct::AppDirectory);
                        sep(ui);
                        if community {
                            pick(row(ui, icon::PEOPLE, "Show All Channels", false, Some(show_all)), GuildAct::ShowAllChannels);
                        }
                        pick(row(ui, icon::BELL, "Notification Settings", false, None), GuildAct::Notifications);
                        pick(row(ui, icon::SHIELD, "Privacy Settings", false, None), GuildAct::Privacy);
                        sep(ui);
                        pick(row(ui, icon::EDIT, "Edit Per-server Profile", false, None), GuildAct::PerServerProfile);
                        pick(row(ui, icon::EYE_SLASH, "Hide Muted Channels", false, Some(hide_muted)), GuildAct::HideMuted);
                        if moderator || !owner {
                            sep(ui);
                        }
                        if moderator {
                            pick(row(ui, icon::SHIELD, "Security Actions", true, None), GuildAct::SecurityActions);
                            pick(row(ui, icon::SHIELD, "Report Raid", true, None), GuildAct::ReportRaid);
                        }
                        if !owner {
                            pick(row(ui, icon::SHIELD, "Report Server", true, None), GuildAct::ReportServer);
                            pick(row(ui, icon::LEAVE, "Leave Server", true, None), GuildAct::Leave);
                        }
                        // (Copy Server ID only with Developer Mode, as on Discord.)
                        if dev {
                            sep(ui);
                            pick(row(ui, icon::ID, "Copy Server ID", false, None), GuildAct::CopyId);
                        }
                    });
            });

        let close_click = area.response.clicked_elsewhere() && ctx.cumulative_pass_nr() > opened + 1;
        if tag_page {
            self.server_menu = None;
            self.open_tag_adopt(guild);
            return;
        }
        match picked {
            None => {
                if close_click || ctx.input(|i| i.key_pressed(Key::Escape)) {
                    self.server_menu = None;
                }
            }
            Some(act) => {
                self.server_menu = None;
                self.guild_act(guild, act);
            }
        }
    }

    /// Whether any Server Settings page is open to you here.
    fn server_settings_pages_any(&self, guild: Id) -> bool {
        super::guild_menu::SETTINGS_PAGES.iter().any(|(k, _)| self.server_settings_has(guild, k))
    }

    /// Channel gear: edit the channel.
    pub fn open_channel_editor(&mut self, channel: Id) {
        let Some(c) = self.store.channels.get(&channel) else { return };
        self.server_dialog = Some(ServerDialog::EditChannel {
            channel,
            name: c.name.clone().unwrap_or_default(),
            topic: c.topic.clone().unwrap_or_default(),
            slowmode: c.rate_limit_per_user,
            nsfw: c.nsfw,
            confirm_delete: false,
        });
    }

    /// The dialog opened from the menu / gear, and the invite link box.
    pub fn server_dialog_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        if self.invite.is_some() {
            self.invite_modal_ui(ctx);
            return;
        }

        let Some(mut d) = self.server_dialog.take() else { return };
        let mut done = ctx.input(|i| i.key_pressed(Key::Escape));
        match &mut d {
            ServerDialog::EditChannel { channel, name, topic, slowmode, nsfw, confirm_delete } => {
                let channel = *channel;
                let is_text = self.store.channels.get(&channel).is_some_and(|c| channel_kind::is_text(c.kind));
                // Clicking off closes it only while nothing here is changed.
                let unchanged = !*confirm_delete
                    && self.store.channels.get(&channel).is_some_and(|c| {
                        c.name.as_deref().unwrap_or_default() == name.as_str()
                            && c.topic.as_deref().unwrap_or_default() == topic.as_str()
                            && c.rate_limit_per_user == *slowmode
                            && c.nsfw == *nsfw
                    });
                let off = modal(ctx, &t, "Channel Settings", |ui| {
                    field(ui, &t, "CHANNEL NAME");
                    super::emoji_field(ui, name, false, |e| e.desired_width(f32::INFINITY).margin(vec2(8.0, 6.0)));
                    if is_text {
                        ui.add_space(10.0);
                        field(ui, &t, "CHANNEL TOPIC");
                        super::emoji_field(ui, topic, true, |e| e.desired_width(f32::INFINITY).desired_rows(3).char_limit(1024).hint_text(tr("Let everyone know how to use this channel!")));
                        ui.add_space(10.0);
                        field(ui, &t, "SLOWMODE");
                        // (A value set elsewhere that isn't one of the stops shows as seconds.)
                        let now = SLOWMODE.iter().find(|(secs, _)| *secs == *slowmode).map_or_else(|| format!("{slowmode}s"), |(_, label)| tr(label).to_owned());
                        super::select::Select::from_id_salt("channel_slowmode").width(ui.available_width()).selected_text(now).show_ui(ui, |ui| {
                            for (secs, label) in SLOWMODE {
                                super::select::option_value(ui, slowmode, *secs, tr(label));
                            }
                        });
                        ui.add_space(10.0);
                        ui.checkbox(nsfw, tr("Age-Restricted Channel"));
                    }
                    ui.add_space(16.0);
                    if *confirm_delete {
                        // Its own row: the footer's buttons leave no room beside them.
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(tr("Delete this channel for good?")).color(t.danger));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if Button::secondary("Keep it").size(Size::Sm).show(ui, &t).clicked() {
                                    *confirm_delete = false;
                                }
                                if Button::critical("Delete").size(Size::Sm).show(ui, &t).clicked() {
                                    self.backend.send(Command::DeleteChannel(channel));
                                    done = true;
                                }
                            });
                        });
                        ui.add_space(12.0);
                    }
                    ui.horizontal(|ui| {
                        if !*confirm_delete && super::button::text_button(ui, "Delete Channel", 14.0, t.danger).clicked() {
                            *confirm_delete = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if Button::primary("Save Changes").show(ui, &t).clicked() {
                                let mut patch = json!({ "name": name.trim() });
                                if is_text {
                                    patch["topic"] = json!(topic.trim());
                                    patch["rate_limit_per_user"] = json!(slowmode);
                                    patch["nsfw"] = json!(nsfw);
                                }
                                self.backend.send(Command::EditChannel { channel, patch });
                                done = true;
                            }
                            if Button::secondary("Cancel").show(ui, &t).clicked() {
                                done = true;
                            }
                        });
                    });
                });
                done |= off && unchanged;
            }
            ServerDialog::CreateChannel { guild, parent, name, kind, private, category, clone } => {
                let form = super::create_channel::Form { guild: *guild, parent: *parent, name, kind, private, category: *category, clone: *clone };
                done |= self.create_channel_frame(ctx, &t, form);
            }
            ServerDialog::LeaveServer { guild } => {
                let guild = *guild;
                let name = self.store.guilds.get(&guild).map(|g| g.guild.name.clone()).unwrap_or_default();
                let title = trf("Leave '{name}'", &[("name", &name)]);
                let alert = Alert::new("server_dialog", &title, Button::critical("Leave Server")).subtitle(tr("You won't be able to rejoin this server unless you are re-invited.")).order(Order::Tooltip);
                let answer = alert.show(ctx, &t, |_| {});
                if answer.confirm {
                    self.social_own(guild);
                    // (A server you're previewing is left as Discord's client leaves it.)
                    if self.store.lurking.contains(&guild) {
                        self.stop_lurking(guild);
                    } else {
                        self.backend.send(Command::LeaveGuild(guild));
                    }
                }
                done |= answer.confirm || answer.cancel;
            }
            ServerDialog::DeleteChannel { channel, category } => {
                let (channel, category) = (*channel, *category);
                let Some(name) = self.store.channels.get(&channel).map(crate::store::Store::channel_label) else { return };
                let (title, what) = if category { ("Delete Category", name) } else { ("Delete Channel", format!("#{name}")) };
                let sure = trf("Are you sure you want to delete {what}? This cannot be undone.", &[("what", &what)]);
                let answer = Alert::new("server_dialog", tr(title), Button::critical(title)).subtitle(&sure).order(Order::Tooltip).show(ctx, &t, |_| {});
                if answer.confirm {
                    self.backend.send(Command::DeleteChannel(channel));
                }
                done |= answer.confirm || answer.cancel;
            }
        }
        if !done {
            self.server_dialog = Some(d);
        }
    }
}

/// The name field in Create Channel.
pub fn new_channel_name_id() -> egui::Id {
    egui::Id::new("create_channel_name")
}

/// Small section label above a field.
fn field(ui: &mut Ui, t: &crate::style::Theme, label: &str) {
    ui.label(bold(tr(label)).size(12.0).color(t.header_secondary));
    ui.add_space(4.0);
}

/// The dimmed app behind a dialog. It takes the pointer: a click off the
/// dialog stops here.
pub(super) fn dim(ctx: &egui::Context, alpha: u8) {
    let screen = ctx.screen_rect();
    egui::Area::new(egui::Id::new("server_dialog_dim")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
        ui.allocate_exact_size(screen.size(), Sense::click());
        ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(alpha));
    });
}

/// Centred dialog over a dimmed window. Returns whether the mouse was pressed
/// off it (on the dimmed app).
fn modal(ctx: &egui::Context, t: &crate::style::Theme, title: &str, body: impl FnOnce(&mut Ui)) -> bool {
    dim(ctx, 150);
    let area = egui::Area::new(egui::Id::new("server_dialog")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        // Discord's modal card: surface-high, 1 px border-normal, 12 px corners.
        Frame::none()
            .fill(t.surface_high)
            .rounding(12.0)
            .stroke(Stroke::new(1.0_f32, super::modal_border(t)))
            .shadow(POPOUT_SHADOW)
            .inner_margin(Margin::symmetric(20.0, 18.0))
            .show(ui, |ui| {
                ui.set_width(440.0);
                ui.label(bold(tr(title)).size(20.0).color(t.header_primary));
                ui.add_space(14.0);
                body(ui);
            });
    });
    super::pressed_outside(ctx, area.response.rect)
}
