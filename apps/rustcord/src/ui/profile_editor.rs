//! User Settings → Profiles, laid out like Discord's: "Main Profile" or a
//! server's profile at the top left, the tiles that change how it looks under
//! it, and the profile card on the right, edited where it's drawn.
//!
//! Endpoints and fields (docs.discord.food, read 2026-12-07): your own
//! picture, name and cosmetics go to `PATCH /users/@me`, the rest of your
//! profile to `PATCH /users/@me/profile`; a server's go to
//! `/guilds/{id}/members/@me` and `/guilds/{id}/profile/@me`. Only what
//! changed is sent.

use crate::app::{CaptchaPrompt, RustCord};
use crate::captcha_view::Challenge;
use crate::backend::Command;
use crate::style::{icon, icon_font, overlay, Theme};
use discord::model::{AvatarDecoration, Collectibles, DisplayNameStyle, Id, Nameplate, ProfileEffectRef, ProfileMeta, User, UserProfile};
use eframe::egui::{self, color_picker, pos2, vec2, Align2, Color32, FontId, Frame, Key, Margin, Order, Rect, RichText, ScrollArea, Sense, Stroke, Ui};
use serde_json::{json, Map, Value};

/// A change to something that can also be taken away: `None` leaves it as it
/// is, `Some(None)` removes it.
type Change<T> = Option<Option<T>>;

/// A picture chosen from a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    /// The `data:` URI Discord is sent.
    data: String,
    /// Where the preview loads it from.
    preview: String,
    animated: bool,
}

/// A collectible you own: an avatar decoration, profile effect or nameplate.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cosmetic {
    sku: Id,
    /// What a profile effect is saved by (the others use `sku`).
    id: Id,
    name: String,
    asset: String,
    palette: Option<String>,
    thumbnail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// The display name, or on a server the nickname.
    pub name: String,
    pub pronouns: String,
    pub bio: String,
    theme: Option<[u32; 2]>,
    style: Option<DisplayNameStyle>,
    avatar: Change<Picture>,
    banner: Change<Picture>,
    decoration: Change<Cosmetic>,
    effect: Change<Cosmetic>,
    nameplate: Change<Cosmetic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tile {
    Nameplate,
    Avatar,
    Decoration,
    NameStyle,
    Theme,
    Banner,
    Effect,
}

/// The page's state, kept until it's saved or reset.
#[derive(Default)]
pub struct ProfileEditor {
    /// The server whose profile is being edited (`None`: Main Profile).
    pub guild: Option<Id>,
    /// Whose draft this is: (you, server), once its profile has arrived.
    key: Option<(Id, Option<Id>)>,
    pub draft: Draft,
    original: Draft,
    /// The open tile's popup: which, where, and the frame it opened.
    picker: Option<(Tile, egui::Pos2, u64)>,
    /// Requests of the last save still unanswered, and whether one failed.
    saving: Vec<&'static str>,
    /// What that Save sent, to send again after a captcha, and which have been.
    requests: Vec<(&'static str, String, Value)>,
    solved: Vec<&'static str>,
    failed: bool,
}

impl ProfileEditor {
    pub fn popup_open(&self) -> bool {
        self.picker.is_some()
    }

    pub fn close_popup(&mut self) {
        self.picker = None;
    }
}

/// The text box the bio is typed in.
pub fn bio_id() -> egui::Id {
    egui::Id::new("profile_editor_bio")
}

pub const BIO_LIMIT: usize = 190;

/// The requests that save what differs between `was` and `now`:
/// (tag, path, body).
fn save_requests(guild: Option<Id>, was: &Draft, now: &Draft) -> Vec<(&'static str, String, Value)> {
    let (mut user, mut profile) = (Map::new(), Map::new());
    let text = |s: &str| Value::from(s.trim());
    if now.name != was.name {
        let name = now.name.trim();
        user.insert(if guild.is_some() { "nick" } else { "global_name" }.into(), json!((!name.is_empty()).then_some(name)));
    }
    if now.pronouns != was.pronouns {
        profile.insert("pronouns".into(), text(&now.pronouns));
    }
    if now.bio != was.bio {
        profile.insert("bio".into(), text(&now.bio));
    }
    if now.theme != was.theme {
        profile.insert("theme_colors".into(), json!(now.theme));
    }
    if now.style != was.style {
        let s = now.style.as_ref();
        user.insert("display_name_font_id".into(), json!(s.map(|s| s.font_id)));
        user.insert("display_name_effect_id".into(), json!(s.map(|s| s.effect_id)));
        user.insert("display_name_colors".into(), json!(s.map(|s| &s.colors)));
    }
    if let Some(p) = &now.avatar {
        user.insert("avatar".into(), json!(p.as_ref().map(|p| &p.data)));
    }
    if let Some(p) = &now.banner {
        profile.insert("banner".into(), json!(p.as_ref().map(|p| &p.data)));
    }
    if let Some(c) = &now.decoration {
        user.insert("avatar_decoration_sku_id".into(), json!(c.as_ref().map(|c| c.sku.to_string())));
    }
    if let Some(c) = &now.effect {
        profile.insert("profile_effect_id".into(), json!(c.as_ref().map(|c| c.id.to_string())));
    }
    // (A server's nameplate is saved another way, which isn't offered here.)
    if let (None, Some(c)) = (guild, &now.nameplate) {
        user.insert("nameplate_sku_id".into(), json!(c.as_ref().map(|c| c.sku.to_string())));
    }
    let (user_path, profile_path) = match guild {
        Some(g) => (format!("/guilds/{g}/members/@me"), format!("/guilds/{g}/profile/@me")),
        None => ("/users/@me".to_string(), "/users/@me/profile".to_string()),
    };
    [("pe:user", user_path, user), ("pe:profile", profile_path, profile)]
        .into_iter()
        .filter(|(_, _, body)| !body.is_empty())
        .map(|(tag, path, body)| (tag, path, Value::Object(body)))
        .collect()
}

/// The captcha to show for a refused save, if Discord asked for one and it
/// hasn't been solved for this request already.
fn captcha_for(error: &str, solved: bool) -> Option<Challenge> {
    Challenge::from_error(error).filter(|_| !solved)
}

/// The collectibles in `GET /users/@me/collectibles-purchases` that haven't
/// run out: (item type, item). Bundles and colour variants count as the
/// things in them.
fn owned(purchases: &Value, now: chrono::DateTime<chrono::Utc>) -> Vec<(u64, Cosmetic)> {
    fn add(product: &Value, out: &mut Vec<(u64, Cosmetic)>) {
        for variant in product["variants"].as_array().into_iter().flatten() {
            add(variant, out);
        }
        for item in product["items"].as_array().into_iter().flatten() {
            let (Some(kind), Some(sku)) = (item["type"].as_u64(), Id::from_value(&item["sku_id"])) else { continue };
            if out.iter().any(|(_, c)| c.sku == sku) {
                continue;
            }
            let string = |key: &str| item[key].as_str().map(str::to_string);
            let cosmetic = Cosmetic {
                sku,
                id: Id::from_value(&item["id"]).unwrap_or(sku),
                name: product["name"].as_str().unwrap_or_default().to_string(),
                asset: string("asset").unwrap_or_default(),
                palette: string("palette"),
                thumbnail: string("thumbnailPreviewSrc"),
            };
            out.push((kind, cosmetic));
        }
    }
    let mut out = Vec::new();
    for product in purchases.as_array().into_iter().flatten() {
        let ran_out = product["expires_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).is_some_and(|at| at < now);
        if !ran_out {
            add(product, &mut out);
        }
    }
    out
}

/// What your profile (or your profile in `guild`) says now.
fn current(me: &User, nick: Option<String>, profile: &UserProfile, guild: Option<Id>) -> Draft {
    let meta: Option<&ProfileMeta> = if guild.is_some() { profile.guild_member_profile.as_ref() } else { profile.user_profile.as_ref() };
    let style = match guild {
        Some(_) => profile.guild_member.as_ref().and_then(|m| m.display_name_styles.clone()),
        None => me.display_name_styles.clone().or_else(|| profile.user.display_name_styles.clone()),
    };
    Draft {
        name: match guild {
            Some(_) => nick.unwrap_or_default(),
            None => me.global_name.clone().unwrap_or_default(),
        },
        pronouns: meta.and_then(|m| m.pronouns.clone()).unwrap_or_default(),
        bio: meta.and_then(|m| m.bio.clone()).unwrap_or_default(),
        theme: meta.and_then(|m| m.theme_colors.as_deref()).and_then(|c| Some([*c.first()?, *c.get(1)?])),
        style,
        ..Default::default()
    }
}

fn extension(hash: &str) -> &'static str {
    if hash.starts_with("a_") {
        "gif"
    } else {
        "png"
    }
}

/// The profile as it will look once `d` is saved, with its banner and avatar.
fn preview(me: &User, profile: &UserProfile, guild: Option<Id>, d: &Draft) -> (UserProfile, Option<String>, String) {
    let mut p = profile.clone();
    let member = p.guild_member.clone().unwrap_or_default();
    let mut user = if p.user.username.is_empty() { me.clone() } else { p.user.clone() };
    user.primary_guild = me.primary_guild.clone();
    user.clan = me.clan.clone();
    user.collectibles = me.collectibles.clone();
    user.avatar_decoration_data = me.avatar_decoration_data.clone();
    if guild.is_some() && member.avatar_decoration_data.is_some() {
        user.avatar_decoration_data = member.avatar_decoration_data.clone();
    }
    if let Some(c) = &d.decoration {
        user.avatar_decoration_data = c.as_ref().map(|c| AvatarDecoration { asset: c.asset.clone(), sku_id: Some(c.sku) });
    }
    if let Some(c) = &d.nameplate {
        user.collectibles = Some(Collectibles { nameplate: c.as_ref().map(|c| Nameplate { asset: c.asset.clone(), palette: c.palette.clone(), label: None }) });
    }
    let name = (!d.name.trim().is_empty()).then(|| d.name.trim().to_string());
    match guild {
        Some(_) => {
            let m = p.guild_member.get_or_insert_with(Default::default);
            m.nick = name;
            m.display_name_styles = d.style.clone();
            user.display_name_styles = d.style.clone().or_else(|| me.display_name_styles.clone());
        }
        None => {
            user.global_name = name;
            user.display_name_styles = d.style.clone();
            // (The card falls back to the account's own bio: a cleared one
            // stays cleared.)
            user.bio = None;
        }
    }

    let banner = match &d.banner {
        Some(Some(picture)) => Some(picture.preview.clone()),
        Some(None) if guild.is_some() => profile.banner_url(),
        Some(None) => None,
        None => match (guild, profile.guild_member_profile.as_ref().and_then(|m| m.banner.as_deref())) {
            (Some(g), Some(hash)) => Some(format!("https://cdn.discordapp.com/guilds/{g}/users/{}/banners/{hash}.{}?size=600", me.id, extension(hash))),
            _ => profile.banner_url(),
        },
    };
    let avatar = match &d.avatar {
        Some(Some(picture)) => picture.preview.clone(),
        Some(None) if guild.is_none() => User { avatar: None, ..me.clone() }.avatar_or_default(160),
        Some(None) => me.avatar_animated(160),
        None => match (guild, member.avatar.as_deref()) {
            (Some(g), Some(hash)) => format!("https://cdn.discordapp.com/guilds/{g}/users/{}/avatars/{hash}.{}?size=160", me.id, extension(hash)),
            _ => me.avatar_animated(160),
        },
    };

    let meta = if guild.is_some() { &mut p.guild_member_profile } else { &mut p.user_profile }.get_or_insert_with(Default::default);
    meta.pronouns = Some(d.pronouns.clone());
    meta.bio = Some(d.bio.clone());
    meta.theme_colors = d.theme.map(|c| c.to_vec());
    if let Some(c) = &d.effect {
        meta.profile_effect = c.as_ref().map(|c| ProfileEffectRef { id: c.id, sku_id: Some(c.sku) });
    }
    p.user = user;
    (p, banner, avatar)
}

/// Ask for an image file and keep it for the preview and the save.
fn pick_picture(ctx: &egui::Context) -> Option<Picture> {
    let path = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "gif", "webp"]).pick_file()?;
    let bytes = std::fs::read(&path).ok()?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "image/png",
    };
    use base64::Engine;
    let data = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&bytes));
    // (A name of its own each time: the image cache goes by name.)
    let preview = format!("bytes://profile-draft/{}.{ext}", ctx.cumulative_pass_nr());
    ctx.include_bytes(preview.clone(), bytes);
    Some(Picture { data, preview, animated: ext == "gif" })
}

/// A tile's heading, with Discord's Nitro mark on the ones that need it.
fn tile_title(ui: &mut Ui, t: &Theme, title: &str, nitro: bool) {
    ui.add_space(16.0);
    let g = ui.painter().layout_no_wrap(crate::i18n::tr(title).to_string(), crate::style::medium(14.0), t.header_primary);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    let w = g.size().x;
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.header_primary);
    if nitro {
        super::settings::nav_icon(ui, "nitro", pos2(r.left() + w + 14.0, r.center().y), t.header_primary);
    }
    ui.add_space(8.0);
}

fn tile(ui: &mut Ui, size: egui::Vec2, tip: &str) -> (Rect, egui::Response) {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr(tip));
    ui.painter().rect_filled(r, 8.0, overlay(if resp.hovered() { 0.16 } else { 0.08 }));
    (r, resp)
}

/// The "+" an empty tile shows.
fn plus(ui: &Ui, t: &Theme, at: egui::Pos2) {
    ui.painter().circle_filled(at, 11.0, t.header_primary);
    ui.painter().text(at, Align2::CENTER_CENTER, icon::ADD, icon_font(12.0), t.bg_primary);
}

fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn number(c: Color32) -> u32 {
    (c.r() as u32) << 16 | (c.g() as u32) << 8 | c.b() as u32
}

fn colour_picker(ui: &mut Ui, t: &Theme, label: &str, value: &mut u32) -> bool {
    ui.label(RichText::new(crate::i18n::tr(label)).size(12.0).color(t.header_secondary));
    let mut colour = rgb(*value);
    let changed = color_picker::color_picker_color32(ui, &mut colour, color_picker::Alpha::Opaque);
    if changed {
        *value = number(colour);
    }
    ui.add_space(8.0);
    changed
}

/// Discord's display-name fonts that are still offered (11 is gg sans).
const FONTS: &[(u32, &str)] = &[(11, "gg sans"), (3, "Sakura"), (4, "Jellybean"), (6, "Modern"), (7, "Medieval"), (8, "8Bit"), (10, "Vampyre"), (12, "Tempo"), (13, "Monkey Bars"), (14, "Mainframe"), (15, "Headbang"), (16, "Journal")];
const EFFECTS: &[(u32, &str)] = &[(1, "Solid"), (2, "Gradient"), (3, "Neon"), (4, "Toon"), (5, "Pop")];

impl RustCord {
    /// Open User Settings → Profiles on a server's profile.
    pub(super) fn open_profile_editor(&mut self, guild: Option<Id>) {
        self.settings_open = true;
        self.settings_tab = crate::app::SettingsTab::Profiles;
        self.choose_profile(guild);
    }

    /// Switch which profile is edited, unless this one has unsaved changes.
    fn choose_profile(&mut self, guild: Option<Id>) {
        if self.profile_editor.guild == guild {
            return;
        }
        if self.profile_editor.key.is_some() && self.profile_editor.draft != self.profile_editor.original {
            self.toast(crate::i18n::tr("Careful — you have unsaved changes!"), true);
            return;
        }
        self.profile_editor = ProfileEditor { guild, ..Default::default() };
    }

    /// Nitro itself, which banners, themes, name styles and server profiles
    /// need (not Nitro Basic).
    pub(super) fn full_nitro(&self) -> bool {
        self.store.me.as_ref().and_then(|u| u.premium_type) == Some(2)
    }

    pub(super) fn profiles_tab(&mut self, ui: &mut Ui, t: &Theme) {
        super::settings::heading(ui, t, "Profiles");
        let Some(me) = self.store.me.clone() else {
            ui.spinner();
            return;
        };
        self.profile_save_answers();
        // A server you've since left.
        if self.profile_editor.guild.is_some_and(|g| !self.store.guilds.contains_key(&g)) {
            self.profile_editor = Default::default();
        }
        let guild = self.profile_editor.guild;
        // The boxes start from your profile, so wait for it: boxes filled
        // before it arrived stayed empty, and saving them erased your
        // pronouns and bio.
        let profile = match self.profiles.get(&(me.id, guild)) {
            Some(Ok(p)) => p.clone(),
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load the full profile: {error}", &[("error", &e)])).size(14.0).color(t.text_muted));
                return;
            }
            None => {
                self.want_profile(me.id, guild);
                ui.spinner();
                return;
            }
        };
        let nick = guild.and_then(|g| self.store.members.get(&(g, me.id))).and_then(|m| m.nick.clone()).or_else(|| profile.guild_member.as_ref().and_then(|m| m.nick.clone()));
        let now = current(&me, nick, &profile, guild);
        let e = &mut self.profile_editor;
        // Until something is changed here, follow changes made elsewhere.
        if e.key != Some((me.id, guild)) || e.draft == e.original {
            e.key = Some((me.id, guild));
            e.draft = now.clone();
            e.original = now;
        }
        let (shown, banner, avatar) = preview(&me, &profile, guild, &e.draft);

        const SIDE: f32 = 232.0;
        const GAP: f32 = 24.0;
        let card_w = (ui.available_width() - SIDE - GAP).clamp(300.0, 400.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.vertical(|ui| {
                ui.set_width(SIDE);
                self.profile_tiles(ui, t, &shown, &avatar, banner.as_deref());
            });
            ui.add_space(GAP);
            ui.vertical(|ui| {
                ui.set_width(card_w);
                // (Not once the dropdown has moved on to another profile.)
                if self.profile_editor.guild == guild {
                    self.profile_editor_card(ui, card_w, shown, banner, avatar);
                }
            });
        });

        if self.profile_editor.draft != self.profile_editor.original {
            ui.add_space(80.0);
            let (save, reset) = super::server_settings::page_save_bar(ui, t, !self.profile_editor.saving.is_empty());
            if reset {
                self.profile_editor.draft = self.profile_editor.original.clone();
            } else if save {
                let e = &mut self.profile_editor;
                let requests = save_requests(guild, &e.original, &e.draft);
                e.failed = false;
                e.requests = requests.clone();
                e.solved.clear();
                e.saving = requests.iter().map(|(tag, _, _)| *tag).collect();
                for (tag, path, body) in requests {
                    self.api(tag, reqwest::Method::PATCH, path, Some(body));
                }
            }
        }
        self.profile_picker_ui(ui.ctx(), t);
    }

    /// Send a challenged save again with the captcha you solved for it.
    pub(crate) fn profile_save_solved(&mut self, (tag, path, body): (&'static str, String, Value), captcha: discord::model::CaptchaAnswer) {
        self.profile_editor.solved.push(tag);
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::ApiSolved { tag: tag.to_string(), method: reqwest::Method::PATCH, path, body, captcha });
    }

    /// You closed the captcha: that save is off.
    pub(crate) fn profile_save_cancelled(&mut self, tag: &str) {
        self.profile_editor.saving.retain(|t| *t != tag);
        self.profile_editor.failed = true;
    }

    /// Answers to "Save Changes". Once all are in, the profile is read again.
    fn profile_save_answers(&mut self) {
        for tag in self.profile_editor.saving.clone() {
            // A captcha at a time: the next challenged request waits its turn.
            let challenged = matches!(self.api_result(tag), Some(Err(e)) if captcha_for(e, self.profile_editor.solved.contains(&tag)).is_some());
            if challenged && self.captcha.is_some() {
                continue;
            }
            let Some(result) = self.api_take(tag) else { continue };
            if let Err(e) = &result {
                if let Some(challenge) = captcha_for(e, self.profile_editor.solved.contains(&tag)) {
                    if let Some((_, path, body)) = self.profile_editor.requests.iter().find(|(t, _, _)| *t == tag) {
                        let request = Some((tag, path.clone(), body.clone()));
                        self.captcha = Some(CaptchaPrompt { msg: Default::default(), friend: None, friend_stranger: false, friend_name: None, server: None, request, challenge, view: None, rect: None, error: None });
                        continue;
                    }
                }
            }
            self.profile_editor.saving.retain(|t| *t != tag);
            match result {
                Ok(v) => {
                    if let Ok(u) = serde_json::from_value::<User>(v) {
                        if !u.username.is_empty() && self.store.me_id() == Some(u.id) {
                            self.store.me = Some(u);
                        }
                    }
                }
                Err(e) => {
                    self.profile_editor.failed = true;
                    self.toast(crate::i18n::trf("Couldn't save your profile: {e}", &[("e", &e)]), true);
                }
            }
            if self.profile_editor.saving.is_empty() && !self.profile_editor.failed {
                self.toast(crate::i18n::tr("Profile saved."), false);
                // Fetched again once Discord has it, not when Save is pressed
                // (an earlier answer would hold the old pronouns and bio).
                if let Some(key) = self.profile_editor.key.take() {
                    self.profiles.remove(&key);
                    self.profile_requested.remove(&key);
                }
                self.profile_editor.original = self.profile_editor.draft.clone();
            }
        }
    }

    /// The left column: which profile, then a tile for each thing about its looks.
    fn profile_tiles(&mut self, ui: &mut Ui, t: &Theme, shown: &UserProfile, avatar: &str, banner: Option<&str>) {
        let guild = self.profile_editor.guild;
        let mut choice = guild;
        let main = crate::i18n::tr("Main Profile");
        let name_of = |g: Id| self.store.guilds.get(&g).map(|g| g.guild.name.clone()).unwrap_or_default();
        super::select::Select::from_id_salt("profile_editor_which").width(ui.available_width()).height(320.0).selected_text(guild.map_or_else(|| main.to_string(), name_of)).show_ui(ui, |ui| {
            super::select::option_value(ui, &mut choice, None, main);
            for g in &self.store.guild_order {
                super::select::option_value(ui, &mut choice, Some(*g), name_of(*g));
            }
        });
        if choice != guild {
            self.choose_profile(choice);
            return;
        }

        let mut open: Option<(Tile, egui::Pos2)> = None;
        let half = vec2((ui.available_width() - 8.0) / 2.0, 100.0);
        let user = &shown.user;
        let server = guild.is_some();
        if !server {
            tile_title(ui, t, "Nameplate", false);
            let (r, resp) = tile(ui, vec2(ui.available_width(), 40.0), "Change Nameplate");
            super::paint_nameplate(ui, r, 8.0, user, super::Plate::MemberList, resp.hovered(), false, None);
            ui.painter().circle_filled(pos2(r.left() + 22.0, r.center().y), 12.0, overlay(0.2));
            ui.painter().rect_filled(Rect::from_min_size(pos2(r.left() + 42.0, r.center().y - 6.0), vec2(r.width() * 0.5, 12.0)), 6.0, overlay(0.2));
            if resp.clicked() {
                open = Some((Tile::Nameplate, r.left_bottom()));
            }
        }

        tile_title(ui, t, "Avatar & Decoration", server);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, resp) = tile(ui, half, "Change Avatar");
            super::paint_avatar(ui, Rect::from_center_size(r.center(), vec2(72.0, 72.0)), Some(avatar.to_string()), user.display_name());
            if resp.clicked() {
                open = Some((Tile::Avatar, r.left_bottom()));
            }
            let (r, resp) = tile(ui, half, "Change Decoration");
            match super::decoration_uri(user, false) {
                Some(uri) => egui::Image::new(uri).paint_at(ui, Rect::from_center_size(r.center(), vec2(80.0, 80.0))),
                None => plus(ui, t, r.center()),
            }
            if resp.clicked() {
                open = Some((Tile::Decoration, r.left_bottom()));
            }
        });

        tile_title(ui, t, "Display Name Style", true);
        let (r, resp) = tile(ui, vec2(ui.available_width(), 42.0), "Change Display Name Style");
        let name = shown.guild_member.as_ref().filter(|_| server).and_then(|m| m.nick.as_deref()).unwrap_or_else(|| user.display_name());
        super::paint_styled_name(&ui.painter_at(r.shrink(4.0)), r.center(), Align2::CENTER_CENTER, name, crate::style::medium(20.0), user, t.header_primary);
        if resp.clicked() {
            open = Some((Tile::NameStyle, r.left_bottom()));
        }

        tile_title(ui, t, "Theme & Banner", true);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, resp) = tile(ui, half, "Profile Theme");
            if let Some([a, b]) = self.profile_editor.draft.theme {
                ui.painter().rect_filled(Rect::from_min_max(r.min, pos2(r.right(), r.center().y)), egui::Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 }, rgb(a));
                ui.painter().rect_filled(Rect::from_min_max(pos2(r.left(), r.center().y), r.max), egui::Rounding { nw: 0.0, ne: 0.0, sw: 8.0, se: 8.0 }, rgb(b));
            }
            for y in [r.top() + 18.0, r.bottom() - 18.0] {
                ui.painter().rect_stroke(Rect::from_center_size(pos2(r.center().x, y), vec2(22.0, 22.0)), 6.0, Stroke::new(2.0_f32, Color32::WHITE));
            }
            if resp.clicked() {
                open = Some((Tile::Theme, r.left_bottom()));
            }
            let (r, resp) = tile(ui, half, "Change Banner");
            match banner {
                Some(uri) => super::paint_cover(ui, r, &super::anim(uri), egui::Rounding::same(8.0)),
                None => plus(ui, t, r.center()),
            }
            if resp.clicked() {
                open = Some((Tile::Banner, r.left_bottom()));
            }
        });

        tile_title(ui, t, "Profile Effect & Frame", server);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, resp) = tile(ui, half, "Change Effect");
            let thumbnail = shown.profile_effect().and_then(|sku| {
                let product = self.api_results.get(&format!("effect:{sku}"))?.as_ref().ok()?;
                product["items"].as_array()?.iter().find_map(|i| i["thumbnailPreviewSrc"].as_str()).map(str::to_string)
            });
            match thumbnail {
                Some(uri) => egui::Image::new(uri).paint_at(ui, Rect::from_center_size(r.center(), vec2(56.0, 88.0))),
                None => plus(ui, t, r.center()),
            }
            if resp.clicked() {
                open = Some((Tile::Effect, r.left_bottom()));
            }
            // Frames are chosen on discord.com.
            let (r, resp) = tile(ui, half, "Change Frame");
            plus(ui, t, r.center());
            if resp.clicked() {
                self.open_discord(ui, "your profile frame is changed");
            }
        });

        if let Some((which, at)) = open {
            // A decoration, effect or nameplate you own works on your main
            // profile without Nitro.
            let needs_nitro = match which {
                Tile::NameStyle | Tile::Theme | Tile::Banner => true,
                Tile::Avatar | Tile::Decoration | Tile::Effect => server,
                Tile::Nameplate => false,
            };
            if needs_nitro && !self.full_nitro() {
                self.toast(crate::i18n::tr("You need Nitro to change this."), true);
            } else {
                self.profile_editor.picker = Some((which, at + vec2(0.0, 4.0), ui.ctx().cumulative_pass_nr()));
            }
        }
    }

    /// The popup of the tile that was clicked.
    fn profile_picker_ui(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some((which, at, opened)) = self.profile_editor.picker else { return };
        let collectible = matches!(which, Tile::Decoration | Tile::Effect | Tile::Nameplate);
        if collectible {
            self.api_get_once("pe:owned", "/users/@me/collectibles-purchases?variants_return_style=2");
        }
        let mut done = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape));
        let area = egui::Area::new(egui::Id::new("profile_editor_picker")).order(Order::Tooltip).fixed_pos(at).constrain(true).show(ctx, |ui| {
            Frame::none().fill(t.bg_floating).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::same(8.0)).show(ui, |ui| {
                ui.set_width(if collectible { 328.0 } else { 232.0 });
                match which {
                    Tile::Avatar | Tile::Banner => done |= self.picture_menu(ui, t, which),
                    Tile::Theme => self.theme_menu(ui, t),
                    Tile::NameStyle => self.name_style_menu(ui, t),
                    Tile::Decoration | Tile::Effect | Tile::Nameplate => done |= self.cosmetic_menu(ui, t, which),
                }
            });
        });
        let outside = ctx.cumulative_pass_nr() > opened + 1 && super::pressed_outside(ctx, area.response.rect);
        if done || outside {
            self.profile_editor.picker = None;
        }
    }

    /// "Change Avatar" / "Remove Avatar" (and the banner's). Returns true once picked.
    fn picture_menu(&mut self, ui: &mut Ui, t: &Theme, which: Tile) -> bool {
        let (change, remove) = if which == Tile::Avatar { ("Change Avatar", "Remove Avatar") } else { ("Change Banner", "Remove Banner") };
        let change = super::ctx_row(ui, t, None, crate::i18n::tr(change), None, false, false).clicked();
        let remove = super::ctx_row(ui, t, None, crate::i18n::tr(remove), None, false, true).clicked();
        let picked = if change { pick_picture(ui.ctx()).map(Some) } else { remove.then_some(None) };
        if let Some(picked) = picked {
            // Moving pictures are a Nitro perk, Basic included.
            if picked.as_ref().is_some_and(|p| p.animated) && !self.has_nitro() {
                self.toast(crate::i18n::tr("You need Nitro to change this."), true);
            } else if which == Tile::Avatar {
                self.profile_editor.draft.avatar = Some(picked);
            } else {
                self.profile_editor.draft.banner = Some(picked);
            }
        }
        change || remove
    }

    fn theme_menu(&mut self, ui: &mut Ui, t: &Theme) {
        let d = &mut self.profile_editor.draft;
        let mut colours = d.theme.unwrap_or([0x5865F2, 0x5865F2]);
        let primary = colour_picker(ui, t, "Primary", &mut colours[0]);
        let accent = colour_picker(ui, t, "Accent", &mut colours[1]);
        if primary || accent {
            d.theme = Some(colours);
        }
        if super::settings::secondary_button(ui, t, "Reset Theme").clicked() {
            d.theme = None;
        }
    }

    fn name_style_menu(&mut self, ui: &mut Ui, t: &Theme) {
        let d = &mut self.profile_editor.draft;
        let mut style = d.style.clone().unwrap_or(DisplayNameStyle { font_id: 11, effect_id: 1, colors: vec![0x5865F2] });
        let before = style.clone();
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            ui.label(RichText::new(crate::i18n::tr("Font")).size(12.0).color(t.header_secondary));
            ui.horizontal_wrapped(|ui| {
                for (id, name) in FONTS {
                    let family = crate::style::dns_family(*id);
                    if *id != 11 && family.is_none() {
                        continue;
                    }
                    let font = family.map_or_else(|| FontId::proportional(14.0), |f| FontId::new(14.0, f));
                    ui.selectable_value(&mut style.font_id, *id, RichText::new(*name).font(font));
                }
            });
            ui.add_space(8.0);
            ui.label(RichText::new(crate::i18n::tr("Effect")).size(12.0).color(t.header_secondary));
            ui.horizontal_wrapped(|ui| {
                for (id, name) in EFFECTS {
                    ui.selectable_value(&mut style.effect_id, *id, crate::i18n::tr(name));
                }
            });
            ui.add_space(8.0);
            // A gradient takes two colours, the others one.
            let first = style.colors.first().copied().unwrap_or(0x5865F2);
            style.colors.resize(if style.effect_id == 2 { 2 } else { 1 }, first);
            for colour in &mut style.colors {
                colour_picker(ui, t, "Colour", colour);
            }
        });
        if style != before {
            d.style = Some(style);
        }
        if super::settings::secondary_button(ui, t, "Remove Style").clicked() {
            d.style = None;
        }
    }

    /// The decorations, effects or nameplates you own. Returns true once picked.
    fn cosmetic_menu(&mut self, ui: &mut Ui, t: &Theme, which: Tile) -> bool {
        let (kind, size) = match which {
            Tile::Nameplate => (2, vec2(ui.available_width(), 40.0)),
            Tile::Effect => (1, vec2(76.0, 118.0)),
            _ => (0, vec2(76.0, 76.0)),
        };
        let list: Vec<Cosmetic> = match self.api_results.get("pe:owned") {
            Some(Ok(v)) => owned(v, chrono::Utc::now()).into_iter().filter(|(k, _)| *k == kind).map(|(_, c)| c).collect(),
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(13.0).color(t.text_muted));
                return false;
            }
            None => {
                ui.spinner();
                return false;
            }
        };
        let mut pick: Option<Option<Cosmetic>> = None;
        ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let (r, resp) = tile(ui, size, "None");
                ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::i18n::tr("None"), FontId::proportional(14.0), t.header_primary);
                if resp.clicked() {
                    pick = Some(None);
                }
                for c in &list {
                    let (r, resp) = tile(ui, size, &c.name);
                    match which {
                        Tile::Nameplate => {
                            let user = User { collectibles: Some(Collectibles { nameplate: Some(Nameplate { asset: c.asset.clone(), palette: c.palette.clone(), label: None }) }), ..Default::default() };
                            super::paint_nameplate(ui, r, 8.0, &user, super::Plate::MemberList, resp.hovered(), false, None);
                            ui.painter().text(pos2(r.left() + 10.0, r.center().y), Align2::LEFT_CENTER, &c.name, FontId::proportional(14.0), t.header_primary);
                        }
                        Tile::Effect => {
                            if let Some(uri) = &c.thumbnail {
                                egui::Image::new(uri.as_str()).paint_at(ui, r.shrink(4.0));
                            }
                        }
                        _ => egui::Image::new(format!("https://cdn.discordapp.com/avatar-decoration-presets/{}.png?size=96&passthrough=false", c.asset)).paint_at(ui, r.shrink(4.0)),
                    }
                    if resp.clicked() {
                        pick = Some(Some(c.clone()));
                    }
                }
            });
            if list.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new(crate::i18n::tr("You don't own any of these yet.")).size(13.0).color(t.text_muted));
            }
        });
        let Some(pick) = pick else { return false };
        // The preview needs the effect's layers.
        if let (Tile::Effect, Some(c)) = (which, &pick) {
            let locale = discord::http::account_locale().unwrap_or_else(|| "en-US".into());
            self.api_get_once(&format!("effect:{}", c.sku), format!("/collectibles-products/{}?locale={locale}", c.sku));
        }
        let d = &mut self.profile_editor.draft;
        match which {
            Tile::Nameplate => d.nameplate = Some(pick),
            Tile::Effect => d.effect = Some(pick),
            _ => d.decoration = Some(pick),
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cosmetic(sku: u64, id: u64) -> Cosmetic {
        Cosmetic { sku: Id(sku), id: Id(id), ..Default::default() }
    }

    #[test]
    fn nothing_changed_sends_nothing() {
        let was = Draft { name: "Crab".into(), bio: "hi".into(), ..Default::default() };
        assert!(save_requests(None, &was, &was.clone()).is_empty());
    }

    #[test]
    fn main_profile_splits_between_account_and_profile() {
        let was = Draft { name: "Crab".into(), ..Default::default() };
        let now = Draft {
            name: "  ".into(),
            bio: "hello ".into(),
            theme: Some([1, 2]),
            avatar: Some(Some(Picture { data: "data:image/png;base64,AA==".into(), ..Default::default() })),
            banner: Some(None),
            decoration: Some(Some(cosmetic(10, 10))),
            nameplate: Some(None),
            effect: Some(Some(cosmetic(20, 21))),
            ..was.clone()
        };
        let sent = save_requests(None, &was, &now);
        assert_eq!(sent[0], ("pe:user", "/users/@me".to_string(), json!({ "global_name": null, "avatar": "data:image/png;base64,AA==", "avatar_decoration_sku_id": "10", "nameplate_sku_id": null })));
        assert_eq!(sent[1], ("pe:profile", "/users/@me/profile".to_string(), json!({ "bio": "hello", "theme_colors": [1, 2], "banner": null, "profile_effect_id": "21" })));
    }

    #[test]
    fn server_profile_uses_the_servers_endpoints_and_has_no_nameplate() {
        let now = Draft { name: "Nick".into(), pronouns: "they/them".into(), nameplate: Some(None), ..Default::default() };
        let sent = save_requests(Some(Id(5)), &Draft::default(), &now);
        assert_eq!(sent[0], ("pe:user", "/guilds/5/members/@me".to_string(), json!({ "nick": "Nick" })));
        assert_eq!(sent[1], ("pe:profile", "/guilds/5/profile/@me".to_string(), json!({ "pronouns": "they/them" })));
    }

    #[test]
    fn a_name_style_is_sent_whole_and_cleared_whole() {
        let styled = Draft { style: Some(DisplayNameStyle { font_id: 3, effect_id: 2, colors: vec![1, 2] }), ..Default::default() };
        let sent = save_requests(None, &Draft::default(), &styled);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].2, json!({ "display_name_font_id": 3, "display_name_effect_id": 2, "display_name_colors": [1, 2] }));
        let cleared = save_requests(None, &styled, &Draft::default());
        assert_eq!(cleared[0].2, json!({ "display_name_font_id": null, "display_name_effect_id": null, "display_name_colors": null }));
    }

    #[test]
    fn owned_collectibles_include_bundles_and_variants_but_not_expired_ones() {
        let purchases = json!([
            { "name": "Bundle", "items": [{ "type": 0, "sku_id": "1", "asset": "a_one" }, { "type": 1, "sku_id": "2", "id": "3" }] },
            { "name": "Plates", "items": [], "variants": [{ "name": "Red", "items": [{ "type": 2, "sku_id": "4", "palette": "crimson" }] }] },
            { "name": "Again", "items": [{ "type": 0, "sku_id": "1" }] },
            { "name": "Old", "expires_at": "2020-01-01T00:00:00+00:00", "items": [{ "type": 0, "sku_id": "9" }] }
        ]);
        let got = owned(&purchases, chrono::Utc::now());
        let ids: Vec<_> = got.iter().map(|(k, c)| (*k, c.sku.0, c.id.0)).collect();
        assert_eq!(ids, [(0, 1, 1), (1, 2, 3), (2, 4, 4)]);
        assert_eq!(got[2].1.name, "Red");
    }
    #[test]
    fn a_challenged_save_asks_for_the_captcha_once() {
        let error = r#"Discord returned 400: {"captcha_key":["x"],"captcha_sitekey":"k","captcha_service":"hcaptcha"}"#;
        assert!(captcha_for(error, false).is_some());
        // Refused again after you solved it: an error, not another round.
        assert!(captcha_for(error, true).is_none());
        assert!(captcha_for("Discord returned 400: {}", false).is_none());
    }

}
