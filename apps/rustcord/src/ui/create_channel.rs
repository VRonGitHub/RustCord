//! Discord's Create Channel / Create Category dialog, with the "Add members or
//! roles" step a private one (and a stage) goes through.

use super::button::Button;
use super::server::dim;
use crate::app::RustCord;
use crate::backend::Command;
use crate::i18n::{tr, trf};
use crate::style::{bold, bold_font, icon, icon_font, overlay, Theme, POPOUT_SHADOW};
use discord::model::{channel_kind, permissions, Channel, Id};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Frame, Key, Margin, Order, Rect, RichText, Sense, Stroke, Ui};
use serde_json::{json, Value};

const WIDTH: f32 = 412.0;
/// What a stage moderator is allowed on the channel.
const STAGE_MODERATOR: u64 = permissions::MANAGE_CHANNELS | permissions::MUTE_MEMBERS | permissions::MOVE_MEMBERS;
/// Members listed in the second step, at most.
const SHOWN_MEMBERS: usize = 50;

/// The second step: who gets into the new channel.
#[derive(Clone, Default)]
struct Step {
    guild: Id,
    /// (role or member, 0 role / 1 member)
    picked: Vec<(Id, u8)>,
    query: String,
}

fn step_id() -> egui::Id {
    egui::Id::new("create_channel_members")
}

/// The kinds offered, in Discord's order, with its name and description.
fn channel_types(has_feature: impl Fn(&str) -> bool, can_manage_roles_and_channels: bool) -> Vec<(u8, &'static str, &'static str)> {
    let mut list = vec![
        (channel_kind::GUILD_TEXT, "Text", "Send messages, images, GIFs, emoji, opinions, and puns"),
        (channel_kind::GUILD_VOICE, "Voice", "Hang out together with voice, video, and screen share"),
        (channel_kind::GUILD_FORUM, "Forum", "Create a space for organized discussions"),
    ];
    let monetised = has_feature("CREATOR_MONETIZABLE") || has_feature("CREATOR_MONETIZABLE_PROVISIONAL");
    if monetised && has_feature("COMMUNITY") || has_feature("INTERNAL_EMPLOYEE_ONLY") {
        list.push((channel_kind::GUILD_MEDIA, "Media", "Share videos, photos, and files with your members."));
    }
    if has_feature("NEWS") {
        list.push((channel_kind::GUILD_ANNOUNCEMENT, "Announcement", "Important updates for people in and out of the server"));
    }
    if has_feature("COMMUNITY") && can_manage_roles_and_channels {
        list.push((channel_kind::GUILD_STAGE_VOICE, "Stage", "Host events, panels, and Q&As for an audience"));
    }
    list
}

/// Text, announcement, forum and media names are lowercase-with-dashes.
fn slugged(kind: u8) -> bool {
    matches!(kind, channel_kind::GUILD_TEXT | channel_kind::GUILD_ANNOUNCEMENT) || channel_kind::is_forum(kind)
}

/// What a private channel of this kind takes from @everyone and gives to those let in.
fn access_bits(kind: u8) -> u64 {
    match kind {
        channel_kind::GUILD_VOICE | channel_kind::GUILD_CATEGORY => permissions::VIEW_CHANNEL | permissions::CONNECT,
        _ => permissions::VIEW_CHANNEL,
    }
}

/// Why this person can't make a private channel of this kind, if they can't.
fn private_refusal(kind: u8, view: bool, connect: bool) -> Option<&'static str> {
    match kind {
        channel_kind::GUILD_TEXT | channel_kind::GUILD_ANNOUNCEMENT if !view => Some("View Channels permission required to create this private channel."),
        channel_kind::GUILD_VOICE if !(view && connect) => Some("View Channels and Connect permissions required to create this private channel."),
        channel_kind::GUILD_CATEGORY if !(view && connect) => Some("View Channels and Connect permissions required to create this private category."),
        _ => None,
    }
}

fn overwrite(id: Id, kind: u8, allow: u64, deny: u64) -> Value {
    json!({ "id": id.to_string(), "type": kind, "allow": allow.to_string(), "deny": deny.to_string() })
}

struct NewChannel<'a> {
    guild: Id,
    kind: u8,
    name: &'a str,
    parent: Option<Id>,
    private: bool,
    picked: &'a [(Id, u8)],
    /// Duplicate Channel: the original.
    source: Option<&'a Channel>,
    /// You, when nothing else would let you into your private channel.
    add_me: Option<Id>,
}

/// The `POST /guilds/{id}/channels` body, as the web client builds it.
fn create_body(c: &NewChannel) -> Value {
    let mut body = json!({ "type": c.kind, "name": c.name.trim() });
    let overwrites: Vec<Value> = if let Some(source) = c.source {
        if let Some(b) = source.bitrate.filter(|b| *b != 64_000) {
            body["bitrate"] = json!(b);
        }
        if source.user_limit > 0 {
            body["user_limit"] = json!(source.user_limit);
        }
        source.permission_overwrites.iter().map(|o| serde_json::to_value(o).unwrap_or_default()).collect()
    } else if c.kind == channel_kind::GUILD_ANNOUNCEMENT {
        vec![overwrite(c.guild, 0, 0, permissions::SEND_MESSAGES)]
    } else if c.kind == channel_kind::GUILD_STAGE_VOICE {
        c.picked.iter().map(|(id, k)| overwrite(*id, *k, STAGE_MODERATOR, 0)).collect()
    } else if c.private {
        let bits = access_bits(c.kind);
        let mut list = vec![overwrite(c.guild, 0, 0, bits)];
        list.extend(c.picked.iter().map(|(id, k)| overwrite(*id, *k, bits, 0)));
        list.extend(c.add_me.map(|me| overwrite(me, 1, bits, 0)));
        list
    } else {
        Vec::new()
    };
    body["permission_overwrites"] = json!(overwrites);
    if let Some(p) = c.parent.filter(|_| c.kind != channel_kind::GUILD_CATEGORY) {
        body["parent_id"] = json!(p.to_string());
    }
    body
}

/// A row that can be ticked in the second step.
struct Candidate {
    id: Id,
    kind: u8,
    name: String,
    note: String,
    color: u32,
    avatar: Option<String>,
    /// Already has what ticking it would give.
    locked: bool,
}

/// What the dialog is making, as `ServerDialog::CreateChannel` holds it.
pub(super) struct Form<'a> {
    pub guild: Id,
    pub parent: Option<Id>,
    pub name: &'a mut String,
    pub kind: &'a mut u8,
    pub private: &'a mut bool,
    pub category: bool,
    pub clone: Option<Id>,
}

impl Form<'_> {
    fn shown_kind(&self) -> u8 {
        if self.category { channel_kind::GUILD_CATEGORY } else { *self.kind }
    }
}

impl RustCord {
    /// One frame of the dialog. Returns true once it is done with.
    pub(super) fn create_channel_frame(&mut self, ctx: &egui::Context, t: &Theme, mut form: Form) -> bool {
        let guild = form.guild;
        // (A dialog just opened has no name yet: an earlier one's step is stale.)
        let step = ctx.data(|d| d.get_temp::<Step>(step_id())).filter(|s| s.guild == guild && !form.name.is_empty());
        let source = form.clone.and_then(|c| self.store.channels.get(&c)).cloned();
        let perms = self.store.guild_perms(guild);
        let admin = self.store.has_perm(guild, permissions::ADMINISTRATOR);
        let can = |p: u64| admin || perms & p != 0;
        let refusal = (*form.private && source.is_none()).then(|| private_refusal(form.shown_kind(), can(permissions::VIEW_CHANNEL), can(permissions::CONNECT))).flatten();
        let needs_members = source.is_none() && (*form.private || form.shown_kind() == channel_kind::GUILD_STAGE_VOICE);

        let (close, create) = match step {
            None => self.create_channel_first(ctx, t, &mut form, source.as_ref(), needs_members, refusal),
            Some(step) => self.create_channel_members(ctx, t, &form, step),
        };
        if create {
            let picked = ctx.data(|d| d.get_temp::<Step>(step_id())).map(|s| s.picked).unwrap_or_default();
            let gs = self.store.guilds.get(&guild);
            let mine = self.store.me_id().and_then(|me| self.store.members.get(&(guild, me)));
            let has_role = picked.iter().any(|(id, k)| *k == 0 && mine.is_some_and(|m| m.roles.contains(id)));
            let add_me = self.store.me_id().filter(|me| !admin && !has_role && gs.is_none_or(|g| g.guild.owner_id != Some(*me)));
            let body = create_body(&NewChannel { guild, kind: form.shown_kind(), name: form.name, parent: form.parent, private: *form.private, picked: &picked, source: source.as_ref(), add_me });
            self.backend.send(Command::CreateChannel { guild, body });
        }
        let done = close || create;
        if done {
            ctx.data_mut(|d| d.remove::<Step>(step_id()));
        }
        done
    }

    /// Type, name and the private switch. Returns (close, create).
    fn create_channel_first(&mut self, ctx: &egui::Context, t: &Theme, form: &mut Form, source: Option<&Channel>, needs_members: bool, refusal: Option<&'static str>) -> (bool, bool) {
        let (guild, category) = (form.guild, form.category);
        let both = self.store.has_perm(guild, permissions::MANAGE_ROLES) && self.store.has_perm(guild, permissions::MANAGE_CHANNELS);
        let types = self.store.guilds.get(&guild).map(|g| channel_types(|f| g.guild.has_feature(f), both)).unwrap_or_default();
        let parent_name = form.parent.and_then(|p| self.store.channels.get(&p)).and_then(|c| c.name.clone());
        let duplicate = source.map(crate::store::Store::channel_label);
        // An announcement channel's warning needs the server's profile.
        let announcing = !category && *form.kind == channel_kind::GUILD_ANNOUNCEMENT && duplicate.is_none();
        let profile_hidden = announcing && {
            let tag = format!("guild_profile:{guild}");
            self.api_get_once(&tag, format!("/guilds/{guild}/profile"));
            matches!(self.api_result(&tag), Some(Ok(v)) if !matches!(v["visibility"].as_u64(), Some(1 | 3)))
        };
        // (The emoji picker over it takes the clicks and the cursor, and the
        // click that closed the picker isn't the dialog's.)
        let picking = self.emoji_picker.as_ref().is_some_and(|p| matches!(p.target, crate::features::PickerTarget::NewChannelName))
            || ctx.data(|d| d.get_temp::<u64>(super::popups::dismissed_id())) == Some(ctx.cumulative_pass_nr());
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut go = false;
        let mut emoji_at = None;
        dim(ctx, 170);
        // Clicking off closes it only while no name is typed.
        let unnamed = form.name.is_empty();
        let Form { kind, name, private, .. } = form;
        let area = card(ctx, t, |ui| {
            let title = if category {
                tr("Create Category")
            } else if duplicate.is_some() {
                tr("Duplicate Channel")
            } else {
                tr("Create Channel")
            };
            let sub = parent_name.filter(|_| !category).map(|p| trf("in {p}", &[("p", &p)]));
            close |= heading(ui, t, &title, sub.as_deref());

            // (A duplicate keeps the original's type.)
            if !category && duplicate.is_none() {
                ui.label(RichText::new(tr("Channel Type")).font(bold_font(16.0)).color(t.header_primary));
                ui.add_space(8.0);
                // Six of them have to fit a small window.
                let tall = if types.len() > 4 { 46.0 } else { 58.0 };
                for &(k, title, desc) in &types {
                    let (row, resp) = ui.allocate_exact_size(vec2(WIDTH, tall), Sense::click());
                    let sel = **kind == k;
                    let c = pos2(row.left() + 10.0, row.top() + 13.0);
                    ui.painter().circle_stroke(c, 9.0, Stroke::new(2.0_f32, if sel { t.accent } else { t.interactive_normal }));
                    if sel {
                        ui.painter().circle_filled(c, 9.0, t.accent);
                        ui.painter().circle_filled(c, 3.5, Color32::WHITE);
                    }
                    let ix = row.left() + 42.0;
                    let fg = if resp.hovered() || sel { t.header_primary } else { t.text_normal };
                    paint_kind(ui, Rect::from_center_size(pos2(ix, c.y), vec2(18.0, 18.0)), k, **private, fg);
                    ui.painter().text(pos2(ix + 14.0, c.y), Align2::LEFT_CENTER, tr(title), bold_font(16.0), fg);
                    ui.painter().text(pos2(row.left() + 32.0, c.y + 20.0), Align2::LEFT_CENTER, tr(desc), FontId::proportional(13.0), t.text_muted);
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        **kind = k;
                        if slugged(k) {
                            **name = name.to_lowercase().replace(' ', "-");
                        }
                        // Neither has a private switch.
                        if matches!(k, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_STAGE_VOICE) {
                            **private = false;
                        }
                    }
                }
                ui.add_space(10.0);
            }

            ui.label(RichText::new(if category { tr("Category Name") } else { tr("Channel Name") }).font(bold_font(16.0)).color(t.header_primary));
            ui.add_space(10.0);
            let id = super::new_channel_name_id();
            let focused = ui.memory(|m| m.has_focus(id));
            Frame::none()
                .fill(Color32::from_black_alpha(46))
                .stroke(Stroke::new(if focused { 2.0_f32 } else { 1.0_f32 }, if focused { t.accent } else { overlay(0.2) }))
                .rounding(8.0)
                .inner_margin(Margin { left: 12.0, right: 12.0, top: 9.0, bottom: 9.0 })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if !category {
                            let (g, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
                            paint_kind(ui, Rect::from_center_size(g.center(), vec2(16.0, 16.0)), **kind, **private, t.text_muted);
                            ui.add_space(6.0);
                        }
                        // (Emoji in it show as pictures; Discord's button for
                        // them is at the end.)
                        let hint = match **kind {
                            _ if category => tr("New Category"),
                            channel_kind::GUILD_FORUM => tr("forum-discussion"),
                            _ => tr("new-channel"),
                        };
                        let w = ui.available_width() - 28.0;
                        let r = super::emoji_text_edit(ui, name, false, FontId::proportional(16.0), t.text_normal, |edit| edit.id(id).frame(false).desired_width(w).char_limit(100).hint_text(hint)).response;
                        if !focused && name.is_empty() && !picking {
                            r.request_focus();
                        }
                        let emoji = super::emoji_button(ui, t, id.with("emoji"), 24.0);
                        if emoji.clicked() && !picking {
                            emoji_at = Some(emoji.rect.right_top() + vec2(20.0, -200.0));
                        }
                        // As you type, like Discord.
                        if r.changed() && !category && slugged(**kind) {
                            **name = name.to_lowercase().replace(' ', "-");
                        }
                        go |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    });
                });
            ui.add_space(20.0);

            if announcing {
                note(ui, t, &tr("Users can Follow this channel in their own servers. Posts you \"Publish\" from this channel will appear in those servers."));
                if profile_hidden {
                    ui.add_space(8.0);
                    note(ui, t, &tr("By creating an announcement channel, your server profile will be visible to others outside your server members. You can control Profile privacy in Server Settings > Profile."));
                }
                ui.add_space(20.0);
            }
            if let Some(original) = &duplicate {
                // Discord's note instead of the private switch.
                let prefix = if slugged(**kind) { "#" } else { "" };
                note(ui, t, &trf("A new channel will be created with the same permissions, user limit and bitrate as {channel}.", &[("channel", &format!("{prefix}{original}"))]));
                ui.add_space(24.0);
            } else if category || !matches!(**kind, channel_kind::GUILD_ANNOUNCEMENT | channel_kind::GUILD_STAGE_VOICE) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::LOCK).font(icon_font(14.0)).color(t.header_primary));
                    ui.add_space(4.0);
                    ui.label(RichText::new(if category { tr("Private Category") } else { tr("Private Channel") }).font(bold_font(15.0)).color(t.header_primary));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        super::toggle_switch(ui, private, t);
                    });
                });
                ui.add_space(6.0);
                let desc = if category {
                    "By making a category private, only select members and roles will be able to view this category. Linked channels in this category will automatically match to this setting."
                } else {
                    "Only selected members and roles will be able to view this channel."
                };
                note(ui, t, &tr(desc));
                ui.add_space(24.0);
            }
            if let Some(why) = refusal {
                ui.add(egui::Label::new(RichText::new(tr(why)).size(13.0).color(t.danger)).wrap());
                ui.add_space(12.0);
            }

            // Cancel / Next or Create.
            let ready = !name.trim().is_empty() && refusal.is_none();
            go &= ready;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = (WIDTH - 8.0) / 2.0;
                close |= Button::secondary("Cancel").width(w).show(ui, t).clicked();
                let label = match () {
                    _ if needs_members => "Next",
                    _ if category => "Create Category",
                    _ => "Create Channel",
                };
                go |= Button::primary(label).width(w).enabled(ready).show(ui, t).clicked();
            });
        });
        if let Some(at) = emoji_at {
            self.open_emoji_picker(crate::features::PickerTarget::NewChannelName, at);
        }
        if picking {
            ctx.set_sublayer(area.layer_id, egui::LayerId::new(Order::Tooltip, egui::Id::new("emoji_picker")));
        }
        close |= unnamed && !picking && super::pressed_outside(ctx, area.rect);
        if go && needs_members {
            ctx.data_mut(|d| d.insert_temp(step_id(), Step { guild, ..Default::default() }));
            ctx.request_repaint();
            return (close, false);
        }
        (close, go)
    }

    /// The roles and members that can be let into the new channel.
    fn create_channel_candidates(&mut self, guild: Id, stage: bool, query: &str) -> (Vec<Candidate>, Vec<Candidate>) {
        // "@name" looks for members only.
        let members_only = query.starts_with('@');
        let q = query.trim_start_matches('@').trim().to_lowercase();
        self.member_search.borrow_mut().want(guild, &q, 20, std::time::Instant::now());
        let Some(gs) = self.store.guilds.get(&guild) else { return Default::default() };
        let bits = |p: &str| p.parse::<u64>().unwrap_or(0);
        let mut roles: Vec<&discord::model::Role> = gs
            .guild
            .roles
            .iter()
            .filter(|r| r.id != guild && !members_only && bits(&r.permissions) & permissions::ADMINISTRATOR == 0 && r.name.to_lowercase().contains(&q))
            .collect();
        roles.sort_by_key(|r| (std::cmp::Reverse(r.position), r.id));
        let roles = roles
            .into_iter()
            .map(|r| Candidate {
                id: r.id,
                kind: 0,
                name: r.name.clone(),
                note: String::new(),
                color: r.color,
                avatar: None,
                locked: stage && bits(&r.permissions) & STAGE_MODERATOR == STAGE_MODERATOR,
            })
            .collect();
        let (me, owner) = (self.store.me_id(), gs.guild.owner_id);
        let mut found: Vec<(String, Id)> = self
            .store
            .members
            .iter()
            .filter(|((g, u), _)| *g == guild && Some(*u) != me && Some(*u) != owner)
            .filter_map(|((_, u), m)| {
                let user = self.store.users.get(u)?;
                let shown = m.nick.clone().unwrap_or_else(|| user.display_name().to_string());
                (shown.to_lowercase().contains(&q) || user.username.to_lowercase().contains(&q)).then_some((shown, *u))
            })
            .collect();
        found.sort_by_cached_key(|(shown, id)| (shown.to_lowercase(), *id));
        found.truncate(SHOWN_MEMBERS);
        let members = found
            .into_iter()
            .filter_map(|(name, id)| {
                let user = self.store.users.get(&id)?;
                let avatar = self.avatar_in(Some(guild), user, 48, false);
                Some(Candidate { id, kind: 1, name, note: user.username.clone(), color: 0, avatar: Some(avatar), locked: false })
            })
            .collect();
        (roles, members)
    }

    /// "Add members or roles". Returns (close, create).
    fn create_channel_members(&mut self, ctx: &egui::Context, t: &Theme, form: &Form, mut step: Step) -> (bool, bool) {
        let kind = form.shown_kind();
        let stage = kind == channel_kind::GUILD_STAGE_VOICE;
        let (roles, members) = self.create_channel_candidates(form.guild, stage, &step.query);
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut back = false;
        let mut create = false;
        dim(ctx, 170);
        card(ctx, t, |ui| {
            let title = if stage { tr("Add Stage moderators") } else { tr("Add members or roles") };
            close |= heading(ui, t, &title, None);
            ui.horizontal(|ui| {
                let (g, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_kind(ui, g, kind, *form.private, t.text_muted);
                ui.add_space(6.0);
                ui.label(RichText::new(form.name.as_str()).size(14.0).color(t.text_muted));
            });
            ui.add_space(12.0);
            if stage {
                note(ui, t, &tr("Stage moderators are Speakers who can add and remove other Speakers. They can also start the Stage event. Stage moderators don't have to be mods of the server."));
                ui.add_space(12.0);
            }
            Frame::none().fill(Color32::from_black_alpha(46)).stroke(Stroke::new(1.0_f32, overlay(0.2))).rounding(8.0).inner_margin(Margin::symmetric(12.0, 9.0)).show(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut step.query).frame(false).desired_width(f32::INFINITY).hint_text(tr("e.g. Moderators, @wumpus"))).request_focus();
            });
            ui.add_space(8.0);
            ui.label(RichText::new(tr("Add individual members by starting with @, or type a role name")).size(12.0).color(t.text_muted));
            ui.add_space(8.0);
            crate::ui::scroll::vertical().max_height(260.0).show(ui, |ui| {
                ui.set_min_height(260.0);
                for (heading, list) in [("Roles", &roles), ("Members", &members)] {
                    if list.is_empty() {
                        continue;
                    }
                    ui.label(bold(tr(heading)).size(12.0).color(t.text_muted));
                    ui.add_space(4.0);
                    for c in list {
                        candidate_row(ui, t, c, &mut step.picked);
                    }
                    ui.add_space(8.0);
                }
            });
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let w = (WIDTH - 8.0) / 2.0;
                back = Button::secondary("Back").width(w).show(ui, t).clicked();
                let label = match () {
                    _ if step.picked.is_empty() => "Skip",
                    _ if kind == channel_kind::GUILD_CATEGORY => "Create Category",
                    _ => "Create Channel",
                };
                create = Button::primary(label).width(w).show(ui, t).clicked();
            });
        });
        if back {
            ctx.data_mut(|d| d.remove::<Step>(step_id()));
            ctx.request_repaint();
        } else {
            ctx.data_mut(|d| d.insert_temp(step_id(), step));
        }
        (close, create)
    }
}

/// The dialog's card, centred over the dimmed app.
fn card(ctx: &egui::Context, t: &Theme, body: impl FnOnce(&mut Ui)) -> egui::Response {
    egui::Area::new(egui::Id::new("create_channel_dialog"))
        .order(Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            Frame::none()
                .fill(t.bg_secondary)
                .rounding(12.0)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .shadow(POPOUT_SHADOW)
                .inner_margin(Margin::same(24.0))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    body(ui);
                });
        })
        .response
}

/// Title, the line under it and the close cross. Returns whether it was closed.
fn heading(ui: &mut Ui, t: &Theme, title: &str, sub: Option<&str>) -> bool {
    let top = ui.cursor().min;
    ui.label(RichText::new(title).font(bold_font(20.0)).color(t.header_primary));
    if let Some(sub) = sub {
        ui.add_space(6.0);
        ui.label(RichText::new(sub).size(14.0).color(t.text_muted));
    }
    let x = Rect::from_center_size(pos2(top.x + WIDTH - 10.0, top.y + 12.0), vec2(24.0, 24.0));
    let xr = ui.interact(x, egui::Id::new("create_channel_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(15.0), if xr.hovered() { t.header_primary } else { t.interactive_normal });
    ui.add_space(16.0);
    xr.clicked()
}

fn note(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(13.0).color(t.text_muted)).wrap());
}

fn paint_kind(ui: &Ui, rect: Rect, kind: u8, private: bool, color: Color32) {
    if kind == channel_kind::GUILD_TEXT && !private {
        super::paint_hashtag(ui.painter(), rect, color);
    } else {
        let glyph = super::channel_icon(kind);
        super::paint_icon(ui.painter(), rect, if private { super::locked_icon(glyph) } else { glyph }, color);
    }
}

fn candidate_row(ui: &mut Ui, t: &Theme, c: &Candidate, picked: &mut Vec<(Id, u8)>) {
    let sense = if c.locked { Sense::hover() } else { Sense::click() };
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), sense);
    let on = c.locked || picked.contains(&(c.id, c.kind));
    if resp.hovered() && !c.locked {
        ui.painter().rect_filled(row, 4.0, overlay(0.06));
    }
    let tick = Rect::from_center_size(row.left_center() + vec2(14.0, 0.0), vec2(20.0, 20.0));
    if on {
        ui.painter().rect_filled(tick, 4.0, if c.locked { t.interactive_muted } else { t.accent });
        ui.painter().text(tick.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(13.0), Color32::WHITE);
    } else {
        ui.painter().rect_stroke(tick, 4.0, Stroke::new(1.5_f32, t.interactive_normal));
    }
    let color = if c.color == 0 { t.header_primary } else { super::rgb(c.color) };
    let at = row.left_center() + vec2(46.0, 0.0);
    if let Some(url) = &c.avatar {
        egui::Image::new(url.as_str()).rounding(12.0).paint_at(ui, Rect::from_center_size(at, vec2(24.0, 24.0)));
    } else {
        ui.painter().circle_filled(at, 6.0, if c.color == 0 { t.interactive_normal } else { color });
    }
    let p = ui.painter_at(row);
    let name = p.layout_no_wrap(c.name.clone(), FontId::proportional(14.0), color);
    let end = at.x + 20.0 + name.size().x;
    p.galley(pos2(at.x + 20.0, row.center().y - name.size().y / 2.0), name, color);
    p.text(pos2(end + 6.0, row.center().y), Align2::LEFT_CENTER, &c.note, FontId::proportional(12.5), t.text_muted);
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && !c.locked {
        match picked.iter().position(|p| *p == (c.id, c.kind)) {
            Some(i) => {
                picked.remove(i);
            }
            None => picked.push((c.id, c.kind)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(features: &[&str], both: bool) -> Vec<u8> {
        channel_types(|f| features.contains(&f), both).iter().map(|t| t.0).collect()
    }

    #[test]
    fn types_follow_the_server() {
        assert_eq!(kinds(&[], true), [0, 2, 15]);
        assert_eq!(kinds(&["COMMUNITY", "NEWS"], true), [0, 2, 15, 5, 13]);
        assert_eq!(kinds(&["COMMUNITY", "NEWS"], false), [0, 2, 15, 5]);
        assert_eq!(kinds(&["COMMUNITY", "CREATOR_MONETIZABLE"], false), [0, 2, 15, 16]);
    }

    fn new_channel<'a>(kind: u8, private: bool, picked: &'a [(Id, u8)], add_me: Option<Id>) -> NewChannel<'a> {
        NewChannel { guild: Id(1), kind, name: " lounge ", parent: Some(Id(2)), private, picked, source: None, add_me }
    }

    #[test]
    fn a_private_voice_channel_hides_and_lets_in() {
        let body = create_body(&new_channel(2, true, &[(Id(5), 0)], Some(Id(9))));
        let bits = (permissions::VIEW_CHANNEL | permissions::CONNECT).to_string();
        assert_eq!(body["name"], "lounge");
        assert_eq!(body["parent_id"], "2");
        assert_eq!(
            body["permission_overwrites"],
            json!([
                { "id": "1", "type": 0, "allow": "0", "deny": bits },
                { "id": "5", "type": 0, "allow": bits, "deny": "0" },
                { "id": "9", "type": 1, "allow": bits, "deny": "0" },
            ])
        );
    }

    #[test]
    fn announcements_are_read_only_and_stages_get_moderators() {
        let body = create_body(&new_channel(5, false, &[], None));
        assert_eq!(body["permission_overwrites"], json!([{ "id": "1", "type": 0, "allow": "0", "deny": "2048" }]));
        let body = create_body(&new_channel(13, false, &[(Id(7), 1)], None));
        assert_eq!(body["permission_overwrites"], json!([{ "id": "7", "type": 1, "allow": STAGE_MODERATOR.to_string(), "deny": "0" }]));
        let body = create_body(&new_channel(4, false, &[], None));
        assert!(body.get("parent_id").is_none());
        assert_eq!(body["permission_overwrites"], json!([]));
    }

    #[test]
    fn private_needs_what_it_hides() {
        assert!(private_refusal(0, false, true).is_some());
        assert!(private_refusal(2, true, false).is_some());
        assert!(private_refusal(15, false, false).is_none());
        assert!(private_refusal(4, true, true).is_none());
    }
}
