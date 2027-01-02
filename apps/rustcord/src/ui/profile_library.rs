//! Settings → Profiles' library: ready-made profile themes, bios to fill in,
//! and the profiles you saved to come back to.
//!
//! All of it only fills in the draft (see [`super::profile_editor`]); Save
//! sends it as if you had typed it. A saved profile is a file in `profiles`
//! in the config folder, its pictures beside it, and stays on this computer.
//!
//! Themes are Nitro's. Without it, Rencord's FakeProfileThemes hides the two
//! colours in the bio, in the form Vencord's plugin of that name reads.

use super::button::{icon_button, Button, Size};
use super::crop::Upload;
use super::profile_editor::{colour_picker, number, Cosmetic, BIO_LIMIT, BRAND};
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, overlay, rgb, Theme, GRADIENT_PRESETS};
use base64::Engine;
use discord::model::{DisplayNameStyle, Id, Message, UserProfile};
use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, FontId, Frame, Key, Margin, Rect, RichText, Sense, Stroke, TextEdit, Ui, Vec2, WidgetType};
use rencord::plugins::fake_profile_themes as hidden;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};

/// A profile theme: the card's top and bottom (Discord's "primary" and
/// "accent"), 0xRRGGBB.
pub(super) type Colours = [u32; 2];

/// The library's own themes.
const THEMES: [(&str, [Colours; 12]); 6] = [
    ("Warm", [
        [0xff5f6d, 0xffc371], [0xf12711, 0xf5af19], [0xeb3349, 0xf45c43], [0xff9966, 0xff5e62], [0xe65c00, 0xf9d423], [0xd38312, 0xa83279],
        [0xff416c, 0xff4b2b], [0xffb75e, 0xed8f03], [0xc31432, 0x240b36], [0x93291e, 0xed213a], [0x870000, 0x190a05], [0xb24592, 0xf15f79],
    ]),
    ("Cool", [
        [0x2193b0, 0x6dd5ed], [0x00c6ff, 0x0072ff], [0x1cb5e0, 0x000851], [0x4776e6, 0x8e54e9], [0x36d1dc, 0x5b86e5], [0x005c97, 0x363795],
        [0x43cea2, 0x185a9d], [0x5433ff, 0x20bdff], [0x1a2980, 0x26d0ce], [0x2b5876, 0x4e4376], [0x0f2027, 0x2c5364], [0x83a4d4, 0xb6fbff],
    ]),
    ("Nature", [
        [0x11998e, 0x38ef7d], [0x134e5e, 0x71b280], [0x56ab2f, 0xa8e063], [0x5a3f37, 0x2c7744], [0x3e5151, 0xdecba4], [0x02aab0, 0x00cdac],
        [0x348f50, 0x56b4d3], [0x1d976c, 0x93f9b9], [0x603813, 0xb29f94], [0x2f4f2f, 0x0b1f14], [0xc9b458, 0x4b6e3a], [0x99b898, 0x2a363b],
    ]),
    ("Pastel", [
        [0xfbc2eb, 0xa6c1ee], [0xffecd2, 0xfcb69f], [0xa1c4fd, 0xc2e9fb], [0xe0c3fc, 0x8ec5fc], [0xfad0c4, 0xffd1ff], [0xd4fc79, 0x96e6a1],
        [0xfdcbf1, 0xe6dee9], [0xfff1eb, 0xace0f9], [0xc1dfc4, 0xdeecdd], [0x84fab0, 0x8fd3f4], [0xf6d365, 0xfda085], [0xcfd9df, 0xe2ebf0],
    ]),
    ("Vivid", [
        [0xfc466b, 0x3f5efb], [0xb721ff, 0x21d4fd], [0xff0099, 0x493240], [0xfa709a, 0xfee140], [0x8e2de2, 0x4a00e0], [0xf953c6, 0xb91d73],
        [0x00f260, 0x0575e6], [0xe100ff, 0x7f00ff], [0xff00cc, 0x333399], [0x12c2e9, 0xf64f59], [0x22c1c3, 0xfdbb2d], [0x39ff14, 0x0b3d0b],
    ]),
    ("Dark", [
        [0x232526, 0x414345], [0x0f0c29, 0x302b63], [0x434343, 0x000000], [0x141e30, 0x243b55], [0x16222a, 0x3a6073], [0x1f1c2c, 0x928dab],
        [0x6f0000, 0x200122], [0x0b486b, 0x0b0b0b], [0x2c003e, 0x0a0908], [0x3a1c71, 0x0b0614], [0x5865f2, 0x1b1b1f], [0x1e130c, 0x9a8478],
    ]),
];

/// The bios, by what they are for. `{github}` and the like become the name
/// of the account you connected to Discord.
const BIOS: [(&str, &[&str]); 9] = [
    ("Developer", &[
        "💻 Developer\n🛠️ Building: …\n⚡ Rust · Python · TypeScript\n🔗 github.com/{github}",
        "Turning coffee into code ☕\nWorking on: …\nAsk me about: …",
        "> It works on my machine.\n🖥️ …\n📫 DMs are open for project questions",
    ]),
    ("Artist", &[
        "🎨 I draw …\n✏️ Commissions: open\n🖼️ Portfolio: …\n🚫 Please don't repost my art",
        "✨ Artist & designer\n📋 Queue: 0/5\n💌 DM me for prices",
    ]),
    ("Music", &[
        "🎧 Always listening to something\n🎹 I make …\n💿 Latest release: …",
        "🎤 Singer · 🎸 Guitar\n🎶 Favorites: …",
    ]),
    ("Streams & Videos", &[
        "🔴 twitch.tv/{twitch}\n🗓️ Mon · Wed · Fri\n🎮 Now playing: …\n💼 Business: …",
        "🎬 Videos about …\n▶️ YouTube: {youtube}\n📅 A new one every week",
    ]),
    ("Gaming", &[
        "🎮 Main: …\n🏆 Rank: …\n🕹️ Also playing: …\n➕ Steam: {steam}",
        "Just here for the games 🎮\nLooking for teammates in …",
    ]),
    ("Photos & Writing", &[
        "📷 Photographer\n📍 …\n🌅 Mostly landscapes and streets",
        "📖 Writing …\n🖋️ Words today: …\n🍵 Powered by tea",
    ]),
    ("Student", &[
        "🎓 Studying …\n📚 Exams until …, so I answer slowly\n🌱 Learning: …",
    ]),
    ("Communities", &[
        "👑 Owner of …\n🤝 Partnerships: DM me\n📜 Please read the rules before you ask",
        "🛡️ Moderator of …\n🎫 Need help? Open a ticket instead of a DM",
    ]),
    ("Simple", &[
        "📍 …  ·  🎂 …  ·  🗣️ …",
        "**Now:** …\n**Next:** …\n**Someday:** …",
        "❤️ …\n💔 …\n💬 Ask me anything",
        "🌙 Night owl\n☕ Coffee first\n🐈 Cat person",
    ]),
];

/// How a theme gets onto your profile.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeBy {
    /// Discord takes it (Nitro).
    Nitro,
    /// Hidden in the bio (FakeProfileThemes).
    Bio,
    /// Not at all: the themes are there to look at.
    Nobody,
}

/// The two pictures of a profile, in the order everything here has them.
const PICTURES: [&str; 2] = ["avatar", "banner"];

/// A profile saved to come back to.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    name: String,
    /// A server's profile: what it doesn't have is as on the main one.
    server: bool,
    display_name: String,
    pronouns: String,
    bio: String,
    theme: Option<Colours>,
    style: Option<DisplayNameStyle>,
    /// The avatar and the banner.
    pictures: [Option<SavedPicture>; 2],
    decoration: Option<Cosmetic>,
    effect: Option<Cosmetic>,
    nameplate: Option<Cosmetic>,
    tag: Option<Id>,
}

/// A saved profile's picture, in a file of its own.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct SavedPicture {
    /// The file's ending.
    kind: String,
    /// What Discord calls it, once it was on a profile: one that's still
    /// there isn't uploaded again.
    hash: String,
}

/// A picture on its way into a saved profile.
#[derive(Clone)]
enum Part {
    Nothing,
    Asked { url: String, hash: String },
    Here { bytes: Arc<[u8]>, hash: String },
}

struct Saving {
    saved: Saved,
    parts: [Part; 2],
}

/// What the library's popups keep while Settings is open.
#[derive(Default)]
pub(super) struct Library {
    /// The theme under the pointer: the card shows it until the pointer goes.
    pub(super) tried: Option<Colours>,
    /// The two colours as they're typed, and the one whose picker is open.
    typed: [String; 2],
    picking: Option<usize>,
    /// The bio before a template took its place.
    bio_before: Option<String>,
    /// The saved profiles (each with its file's name), read when they're
    /// first shown.
    saved: Option<Vec<(String, Saved)>>,
    /// The name this profile is about to be saved under.
    name: String,
    saving: Option<Saving>,
    writing: Option<mpsc::Receiver<Result<(String, Saved), String>>>,
    /// The one whose bin was clicked.
    deleting: Option<String>,
    /// The one the draft was filled in from.
    used: Option<String>,
}

impl Library {
    /// The popup went away.
    pub(super) fn popup_closed(&mut self) {
        (self.tried, self.picking, self.bio_before, self.deleting) = (None, None, None, None);
        self.name.clear();
    }

    pub(crate) fn waits_for(&self, url: &str) -> bool {
        self.saving.as_ref().is_some_and(|s| s.parts.iter().any(|p| matches!(p, Part::Asked { url: asked, .. } if asked == url)))
    }

    fn busy(&self) -> bool {
        self.saving.is_some() || self.writing.is_some()
    }
}

/// The colour a hex number stands for, with or without its "#".
fn hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

/// Two colours that go together: a hue and, mostly, one near it, the second
/// a good deal darker or lighter.
fn shuffled() -> Colours {
    let random = rand::random::<f32>;
    let hue = random() * 360.0;
    let turn = if random() < 0.2 { 180.0 } else { 20.0 + random() * 60.0 };
    let (saturation, light) = (0.45 + random() * 0.45, 0.3 + random() * 0.35);
    let other = if light > 0.47 { light - 0.2 } else { light + 0.2 };
    [number(crate::style::hsl(hue, saturation, light)), number(crate::style::hsl((hue + turn) % 360.0, saturation, other))]
}

/// Themes made of a profile's pictures: each one's two colours, and one
/// into the other.
fn from_pictures(avatar: Option<[u32; 2]>, banner: Option<[u32; 2]>) -> Vec<Colours> {
    let darker = |c: u32| number(rgb(c).lerp_to_gamma(egui::Color32::BLACK, 0.6));
    let mut out: Vec<Colours> = Vec::new();
    for pair in [avatar, avatar.map(|a| [a[0], darker(a[0])]), banner, banner.map(|b| [b[0], darker(b[0])]), avatar.zip(banner).map(|(a, b)| [b[0], a[0]])].into_iter().flatten() {
        if !out.contains(&pair) {
            out.push(pair);
        }
    }
    out
}

/// A bio template with the names of the accounts you connected.
fn filled(text: &str, profile: Option<&UserProfile>) -> String {
    let account = |kind: &str| profile.and_then(|p| p.connected_accounts.iter().find(|a| a.kind == kind)).map_or("…", |a| a.name.as_str());
    trf(text, &[("github", &account("github")), ("twitch", &account("twitch")), ("youtube", &account("youtube")), ("steam", &account("steam"))])
}

fn title(ui: &mut Ui, t: &Theme, text: &str) {
    ui.label(RichText::new(tr(text)).font(medium(12.0)).color(t.header_secondary));
    ui.add_space(4.0);
}

fn note(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(t.text_muted)).wrap());
}

/// What the pointer does to the themes: the one it's on, the one it clicked.
#[derive(Default)]
struct Pointed {
    on: Option<Colours>,
    clicked: Option<Colours>,
}

/// A group of themes, six in a row.
fn themes(ui: &mut Ui, t: &Theme, heading: &str, list: impl Iterator<Item = (Colours, Option<&'static str>)>, worn: Option<Colours>, pointed: &mut Pointed) {
    title(ui, t, heading);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for (colours, name) in list {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::click());
            let numbers = format!("#{:06X}, #{:06X}", colours[0], colours[1]);
            let tip = name.map_or_else(|| numbers.clone(), |name| format!("{}\n{numbers}", tr(name)));
            super::a11y(&resp, WidgetType::Button, name.map_or(numbers.as_str(), tr));
            if ui.is_rect_visible(r) {
                super::call::gradient_rrect(ui.painter(), r, 8.0, rgb(colours[0]), rgb(colours[1]));
                let (inset, line) = if worn == Some(colours) { (1.0, Stroke::new(2.0_f32, t.header_primary)) } else { (0.5, Stroke::new(1.0_f32, overlay(if resp.hovered() { 0.5 } else { 0.12 }))) };
                ui.painter().rect_stroke(r.shrink(inset), 8.0 - inset, line);
            }
            if resp.hovered() {
                pointed.on = Some(colours);
            }
            if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                pointed.clicked = Some(colours);
            }
        }
    });
    ui.add_space(12.0);
}

/// One of the two colours: a swatch that opens its picker, and its number,
/// which can be typed. True when the colour changed.
fn colour_box(ui: &mut Ui, t: &Theme, name: &str, value: &mut u32, typed: &mut String, open: &mut bool) -> bool {
    let id = egui::Id::new(("profile_colour", name));
    let mut changed = false;
    Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, if *open { t.accent } else { t.border_subtle })).inner_margin(Margin::same(6.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (r, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
        super::a11y(&resp, WidgetType::Button, tr(name));
        ui.painter().rect(r.shrink(0.5), 5.0, rgb(*value), Stroke::new(1.0_f32, overlay(0.2)));
        if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr(name)).clicked() {
            *open = !*open;
        }
        if !ui.memory(|m| m.has_focus(id)) {
            *typed = format!("#{:06X}", *value);
        }
        if ui.add(TextEdit::singleline(typed).id(id).frame(false).desired_width(58.0).char_limit(7).font(FontId::proportional(14.0)).text_color(t.text_normal)).changed() {
            if let Some(colour) = hex(typed) {
                *value = colour;
                changed = true;
            }
        }
    });
    changed
}

/// Where saved profiles are kept.
fn folder() -> Option<PathBuf> {
    Some(crate::paths::config_dir()?.join("profiles"))
}

/// The kinds of pictures kept, as their files end.
const KINDS: [&str; 4] = ["png", "jpg", "gif", "webp"];

fn picture_path(folder: &Path, id: &str, which: usize, kind: &str) -> Option<PathBuf> {
    KINDS.contains(&kind).then(|| folder.join(format!("{id}-{}.{kind}", PICTURES[which])))
}

fn small_path(folder: &Path, id: &str) -> PathBuf {
    folder.join(format!("{id}-small.png"))
}

/// The small avatar's name in egui's image cache.
fn small_uri(id: &str) -> String {
    format!("bytes://profile-saved/{id}")
}

fn read_all(folder: &Path) -> Vec<(String, Saved)> {
    let mut out: Vec<(String, Saved)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|file| {
            let path = file.path();
            let id = path.file_stem()?.to_str()?.to_string();
            let ours = path.extension()? == "json" && id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit());
            let saved = serde_json::from_slice::<Saved>(&std::fs::read(&path).ok().filter(|_| ours)?).ok()?;
            Some((id, saved))
        })
        .collect();
    out.sort_by_cached_key(|(_, s)| s.name.to_lowercase());
    out
}

fn description(folder: &Path, id: &str, saved: &Saved) -> std::io::Result<(PathBuf, Arc<[u8]>)> {
    Ok((folder.join(format!("{id}.json")), serde_json::to_vec_pretty(saved)?.into()))
}

/// Writes files in place of older ones, which stay until all of the new ones
/// are on the disk.
fn write_files(files: &[(PathBuf, Arc<[u8]>)]) -> std::io::Result<()> {
    let part = |path: &Path| path.with_extension("part");
    for (path, bytes) in files {
        if let Err(e) = std::fs::write(part(path), bytes) {
            files.iter().for_each(|(path, _)| drop(std::fs::remove_file(part(path))));
            return Err(e);
        }
    }
    files.iter().try_for_each(|(path, _)| std::fs::rename(part(path), path))
}

/// Writes a profile and its pictures, in place of an older one of that id
/// (which stays if that can't be done).
fn write(folder: &Path, id: &str, mut saved: Saved, parts: [Part; 2]) -> Result<Saved, String> {
    let mut files = Vec::new();
    for (which, part) in parts.into_iter().enumerate() {
        let Part::Here { bytes, hash } = part else { continue };
        let kind = match image::guess_format(&bytes) {
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::Jpeg) => "jpg",
            Ok(image::ImageFormat::Gif) => "gif",
            Ok(image::ImageFormat::WebP) => "webp",
            _ => return Err(tr("That file isn't a picture.").to_string()),
        };
        if which == 0 {
            let mut small = std::io::Cursor::new(Vec::new());
            let drawn = crate::net_images::decode_upright(&bytes).ok().and_then(|picture| picture.thumbnail(96, 96).write_to(&mut small, image::ImageFormat::Png).ok());
            files.extend(drawn.map(|()| (small_path(folder, id), small.into_inner().into())));
        }
        files.push((picture_path(folder, id, which, kind).ok_or("picture")?, bytes));
        saved.pictures[which] = Some(SavedPicture { kind: kind.into(), hash });
    }
    let written = std::fs::create_dir_all(folder).and_then(|()| {
        files.push(description(folder, id, &saved)?);
        write_files(&files)
    });
    written.map_err(|e| e.to_string())?;
    // (What the older one had besides.)
    names(folder, id).filter(|path| files.iter().all(|(new, _)| new != path)).for_each(|path| drop(std::fs::remove_file(path)));
    Ok(saved)
}

/// Notes Discord's names for the pictures of a saved profile among those just
/// `sent` to it. Whether one of them is new.
fn name_pictures(folder: &Path, id: &str, saved: &mut Saved, sent: &Value, answer: &Value) -> bool {
    let mut new = false;
    for (which, name) in PICTURES.iter().enumerate() {
        let (Some(p), Some(uri), Some(hash)) = (&mut saved.pictures[which], sent[name].as_str(), answer[name].as_str()) else { continue };
        if p.hash == hash {
            continue;
        }
        // (Another picture may have been chosen since the profile was used.)
        let its = picture_path(folder, id, which, &p.kind).and_then(|path| std::fs::read(path).ok());
        if its.is_some_and(|its| bytes_of(uri).is_some_and(|sent| *sent == *its)) {
            p.hash = hash.to_string();
            new = true;
        }
    }
    new
}

/// The files a saved profile can have.
fn names<'a>(folder: &'a Path, id: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    let pictures = (0..PICTURES.len()).flat_map(move |which| KINDS.iter().filter_map(move |kind| picture_path(folder, id, which, kind)));
    [folder.join(format!("{id}.json")), small_path(folder, id)].into_iter().chain(pictures)
}

/// Deletes a saved profile's files.
fn forget(folder: &Path, id: &str) {
    names(folder, id).for_each(|path| drop(std::fs::remove_file(path)));
}

/// The bytes in a `data:` URI.
fn bytes_of(data_uri: &str) -> Option<Arc<[u8]>> {
    let (_, data) = data_uri.split_once(";base64,")?;
    Some(base64::engine::general_purpose::STANDARD.decode(data).ok()?.into())
}

impl RustCord {
    /// How a theme chosen now would get onto the profile being edited.
    pub(super) fn theme_by(&self) -> ThemeBy {
        if self.full_nitro() {
            ThemeBy::Nitro
        } else if self.profile_editor.guild.is_none() && self.rencord.enabled(hidden::ID).is_some() {
            ThemeBy::Bio
        } else {
            ThemeBy::Nobody
        }
    }

    /// The colours hidden in the saved bio of the profile being edited.
    pub(super) fn hidden_in_bio(&self) -> Option<Colours> {
        let Some(Ok(p)) = self.profile_editor.key.and_then(|key| self.profiles.get(&key)) else { return None };
        let meta = if self.profile_editor.guild.is_some() { p.guild_member_profile.as_ref() } else { p.user_profile.as_ref() };
        hidden::find(meta?.bio.as_deref()?)
    }

    /// How long the bio can be: colours hidden in it count, too.
    pub(crate) fn bio_limit(&self) -> usize {
        let taken = match self.theme_by() {
            ThemeBy::Bio => self.profile_editor.draft.theme,
            _ => self.hidden_in_bio(),
        };
        BIO_LIMIT - taken.map_or(0, |_| hidden::HIDDEN)
    }

    /// FakeProfileThemes: a profile wears the colours hidden in its bio.
    pub(crate) fn wear_hidden_theme(&self, p: &mut UserProfile) {
        let Some(plugin) = self.rencord.enabled(hidden::ID) else { return };
        let nitro_first = plugin.settings.bool(hidden::NITRO_FIRST);
        for meta in [p.user_profile.as_mut(), p.guild_member_profile.as_mut()].into_iter().flatten() {
            if nitro_first && meta.theme_colors.is_some() {
                continue;
            }
            if let Some(colours) = meta.bio.as_deref().and_then(hidden::find) {
                meta.theme_colors = Some(colours.to_vec());
            }
        }
    }

    /// FakeProfileThemes was switched or set differently: the profiles it's
    /// about are asked for again.
    pub(super) fn hidden_themes_changed(&mut self) {
        let has = |p: &UserProfile| [&p.user_profile, &p.guild_member_profile].into_iter().flatten().any(|m| m.bio.as_deref().is_some_and(|b| hidden::find(b).is_some()));
        let gone: Vec<_> = self.profiles.iter().filter(|(_, r)| r.as_ref().is_ok_and(has)).map(|(key, _)| *key).collect();
        for key in gone {
            self.profiles.remove(&key);
            self.profile_asked.remove(&key);
        }
    }

    /// The Theme tile's popup: themes to pick from (pointed at, the card
    /// shows them), then your own two colours.
    pub(super) fn theme_menu(&mut self, ui: &mut Ui, t: &Theme) {
        let by = self.theme_by();
        let server = self.profile_editor.guild.is_some();
        let pictures = self.picture_themes(ui.ctx());
        // (Starting from the colours the card shows, your main ones on a server.)
        let shown = self.profile_editor.worn_theme();
        let worn = self.profile_editor.draft.theme;
        let mut pointed = Pointed::default();
        super::scroll::in_margin(ui, 8.0, super::scroll::vertical().id_salt("profile_themes").max_height(282.0), |ui| {
            if !pictures.is_empty() {
                themes(ui, t, "From Your Pictures", pictures.iter().map(|c| (*c, None)), worn, &mut pointed);
            }
            let discords = GRADIENT_PRESETS.iter().filter_map(|p| Some(([number(rgb(p.stops.first()?.0)), number(rgb(p.stops.last()?.0))], Some(p.name))));
            themes(ui, t, "From Discord's Themes", discords, worn, &mut pointed);
            for (heading, list) in &THEMES {
                themes(ui, t, heading, list.iter().map(|c| (*c, None)), worn, &mut pointed);
            }
        });

        ui.add_space(8.0);
        title(ui, t, "Your Own Colors");
        let library = &mut self.profile_editor.library;
        // (The one pointed at is on the card: these are its colours then.)
        let tried = library.tried.filter(|_| ui.memory(|m| m.focused().is_none()));
        let mut own = tried.or(worn).or(shown).unwrap_or([BRAND, BRAND]);
        let mut changed = false;
        // (The buttons go under the colours in languages with longer words for them.)
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(8.0);
            for (i, name) in ["Primary", "Accent"].into_iter().enumerate() {
                let mut open = library.picking == Some(i);
                changed |= colour_box(ui, t, name, &mut own[i], &mut library.typed[i], &mut open);
                if open {
                    library.picking = Some(i);
                } else if library.picking == Some(i) {
                    library.picking = None;
                }
            }
            if icon_button(ui, t, icon::ARROWS_UP_DOWN, Size::Sm, "Swap Colors").on_hover_text(tr("Swap Colors")).clicked() {
                own.swap(0, 1);
                changed = true;
            }
            if Button::secondary("Shuffle").size(Size::Sm).show(ui, t).clicked() {
                own = shuffled();
                changed = true;
            }
        });
        if let Some(i) = library.picking {
            ui.add_space(8.0);
            changed |= colour_picker(ui, t, ["Primary", "Accent"][i], &mut own[i]);
        }
        // Discord offers going back to the main profile's theme on a server
        // only; colours hidden in a bio can go as well.
        if (server || by == ThemeBy::Bio) && worn.is_some() {
            ui.add_space(8.0);
            if Button::secondary("Reset Theme").size(Size::Sm).show(ui, t).clicked() {
                self.profile_editor.draft.theme = None;
            }
        }
        let mut turn_on = false;
        match by {
            ThemeBy::Nitro => {}
            ThemeBy::Bio => {
                ui.add_space(8.0);
                note(ui, t, tr("The colors hide in your bio: people with the FakeProfileThemes plugin, in RustCord or Vencord, see them."));
            }
            ThemeBy::Nobody => {
                ui.add_space(8.0);
                note(ui, t, tr("Profile themes need Nitro. Without it, the FakeProfileThemes plugin can hide the colors in your bio, where people with that plugin, in RustCord or Vencord, see them."));
                ui.add_space(8.0);
                turn_on = Button::secondary("Turn On FakeProfileThemes").size(Size::Sm).show(ui, t).clicked();
            }
        }

        if self.profile_editor.library.tried != pointed.on {
            self.profile_editor.library.tried = pointed.on;
            ui.ctx().request_repaint();
        }
        if let Some(colours) = pointed.clicked.or(changed.then_some(own)) {
            if by == ThemeBy::Nobody {
                self.toast(tr("You need Nitro to change this."), true);
            } else {
                self.profile_editor.draft.theme = Some(colours);
            }
        }
        if turn_on {
            if let Some(i) = self.rencord.entries().iter().position(|e| e.meta.id == hidden::ID) {
                self.switch_plugin(i, true);
            }
        }
    }

    /// The themes your avatar and your banner make, as the card has them.
    fn picture_themes(&self, ctx: &egui::Context) -> Vec<Colours> {
        // (A small, still version is enough to take the colours from.)
        let small = |uri: &str, size: u32| match uri.split_once('?').and_then(|(path, _)| path.rsplit_once('.')) {
            Some((path, _)) if uri.starts_with("https://") && !uri.contains("/embed/") => format!("{path}.webp?size={size}"),
            _ => uri.to_string(),
        };
        let pair = |uri: String| {
            if uri.starts_with("https://") {
                crate::palette::ask(ctx, &uri)?;
            }
            crate::palette::get_pair(&uri).map(|p| p.map(|[r, g, b]| u32::from_be_bytes([0, r, g, b])))
        };
        let (avatar, banner) = self.profile_editor.shown_pictures();
        from_pictures(avatar.and_then(|uri| pair(small(&uri, 128))), banner.and_then(|uri| pair(small(&uri, crate::palette::BANNER_SIZE))))
    }

    /// The bio's "Templates": a click puts one in the box.
    pub(super) fn bio_menu(&mut self, ui: &mut Ui, t: &Theme) {
        let profile = self.profile_editor.key.and_then(|key| self.profiles.get(&key)).and_then(|r| r.as_ref().ok());
        let mut picked = None;
        let mut undo = false;
        if let Some(before) = self.profile_editor.library.bio_before.as_ref().filter(|b| **b != self.profile_editor.draft.bio) {
            undo = Button::secondary(if before.trim().is_empty() { "Clear" } else { "Put My Old Bio Back" }).size(Size::Sm).width(ui.available_width()).show(ui, t).clicked();
            ui.add_space(12.0);
        }
        let plain = Message::default();
        super::scroll::in_margin(ui, 8.0, super::scroll::vertical().id_salt("bio_templates").max_height(430.0), |ui| {
            for (heading, list) in BIOS {
                title(ui, t, heading);
                for text in list {
                    let text = filled(text, profile);
                    let id = ui.make_persistent_id(("bio_template", &text));
                    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered());
                    let card = Frame::none().fill(overlay(if hovered { 0.14 } else { 0.06 })).rounding(8.0).inner_margin(Margin::symmetric(10.0, 8.0)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.render_bio(t, ui, &plain, &text, &mut Vec::new());
                    });
                    let resp = ui.interact(card.response.rect, id, Sense::click());
                    super::a11y(&resp, WidgetType::Button, &text);
                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        picked = Some(text);
                    }
                    ui.add_space(6.0);
                }
                ui.add_space(6.0);
            }
        });
        let limit = self.bio_limit();
        let e = &mut self.profile_editor;
        if undo {
            e.draft.bio = e.library.bio_before.take().unwrap_or_default();
        }
        if let Some(text) = picked {
            let before = std::mem::replace(&mut e.draft.bio, text.chars().take(limit).collect());
            e.library.bio_before.get_or_insert(before);
        }
    }

    /// "Saved Profiles": this one can be kept under a name, and a click on
    /// one fills in the draft. Returns true once one is clicked. `opened`:
    /// the popup has just come up.
    pub(super) fn saved_menu(&mut self, ui: &mut Ui, t: &Theme, opened: bool) -> bool {
        let Some(folder) = folder() else { return true };
        let library = &mut self.profile_editor.library;
        if library.saved.is_none() {
            let list = read_all(&folder);
            for (id, _) in &list {
                if let Ok(bytes) = std::fs::read(small_path(&folder, id)) {
                    ui.ctx().include_bytes(small_uri(id), bytes);
                }
            }
            library.saved = Some(list);
        }
        title(ui, t, "Save This Profile");
        let busy = library.busy();
        let id = egui::Id::new("saved_profile_name");
        let mut save = false;
        let taken = |library: &Library| library.saved.iter().flatten().find(|(_, s)| s.name.to_lowercase() == library.name.trim().to_lowercase()).map(|(id, _)| id.clone());
        let replaces = taken(library).is_some();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let button = Button::primary(if replaces { "Replace" } else { "Save" }).size(Size::Sm).enabled(!library.name.trim().is_empty()).loading(busy);
            let room = ui.available_width() - button.measure(ui) - 8.0;
            let typed = Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::symmetric(8.0, 6.0)).show(ui, |ui| {
                ui.add(TextEdit::singleline(&mut library.name).id(id).frame(false).desired_width(room - 16.0).char_limit(40).hint_text(RichText::new(tr("Name")).color(t.text_muted)).font(FontId::proportional(14.0)).text_color(t.text_normal))
            });
            save = button.show(ui, t).clicked() || (typed.inner.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)));
            if opened {
                typed.inner.request_focus();
            }
        });
        ui.add_space(6.0);
        note(ui, t, tr("Everything the card shows, pictures included. It's kept on this computer only."));

        let mut used = None;
        let mut delete = None;
        let list = library.saved.as_deref().unwrap_or_default();
        if !list.is_empty() {
            ui.add_space(12.0);
            title(ui, t, "Saved Profiles");
            let deleting = &mut library.deleting;
            let room = (list.len() as f32 * 60.0 - 4.0).clamp(0.0, 300.0);
            super::scroll::in_margin(ui, 8.0, super::scroll::vertical().id_salt("saved_profiles").max_height(room), |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (id, saved) in list {
                    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
                    if deleting.as_ref() == Some(id) {
                        ui.painter().rect_filled(row, 8.0, overlay(0.06));
                        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(row.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
                        inside.spacing_mut().item_spacing.x = 8.0;
                        if Button::critical("Delete").size(Size::Sm).show(&mut inside, t).clicked() {
                            delete = Some(id.clone());
                        }
                        if Button::secondary("Cancel").size(Size::Sm).show(&mut inside, t).clicked() {
                            *deleting = None;
                        }
                        let room = inside.available_rect_before_wrap();
                        super::settings::text_line(&inside, room.left(), room.center().y, &saved.name, medium(14.0), t.header_primary, room.width());
                        continue;
                    }
                    super::a11y(&resp, WidgetType::Button, &saved.name);
                    let bin = Rect::from_center_size(pos2(row.right() - 20.0, row.center().y), Vec2::splat(28.0));
                    let bin_resp = ui.interact(bin, resp.id.with("bin"), Sense::click());
                    let hovered = resp.hovered() || bin_resp.hovered();
                    ui.painter().rect_filled(row, 8.0, overlay(if hovered { 0.14 } else { 0.06 }));
                    let face = Rect::from_min_size(row.min + vec2(4.0, 4.0), Vec2::splat(48.0));
                    match saved.theme {
                        Some([a, b]) => super::call::gradient_rrect(ui.painter(), face, 6.0, rgb(a), rgb(b)),
                        None => {
                            ui.painter().rect_filled(face, 6.0, overlay(0.1));
                        }
                    }
                    let picture = saved.pictures[0].as_ref().map(|_| small_uri(id));
                    super::paint_avatar(ui, face.shrink(7.0), picture, if saved.display_name.is_empty() { &saved.name } else { &saved.display_name });
                    let (left, room) = (face.right() + 12.0, row.right() - 40.0 - face.right() - 12.0);
                    let under = if saved.display_name.is_empty() { saved.bio.lines().next().unwrap_or_default() } else { &saved.display_name };
                    let middle = row.center().y;
                    super::settings::text_line(ui, left, if under.is_empty() { middle } else { middle - 9.0 }, &saved.name, medium(14.0), t.header_primary, room);
                    super::settings::text_line(ui, left, middle + 9.0, under, FontId::proportional(12.0), t.text_muted, room);
                    if hovered {
                        super::a11y(&bin_resp, WidgetType::Button, tr("Delete"));
                        ui.painter().text(bin.center(), Align2::CENTER_CENTER, icon::DELETE, icon_font(16.0), if bin_resp.hovered() { t.danger } else { t.interactive_normal });
                    }
                    if bin_resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr("Delete")).clicked() {
                        *deleting = Some(id.clone());
                    } else if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        used = Some(id.clone());
                    }
                }
            });
        }

        if let Some(id) = delete {
            forget(&folder, &id);
            ui.ctx().forget_image(&small_uri(&id));
            library.deleting = None;
            library.saved.iter_mut().for_each(|list| list.retain(|(other, _)| *other != id));
        }
        if save && !busy && !library.name.trim().is_empty() {
            self.save_this_profile();
        }
        match used {
            Some(id) => {
                self.use_saved(&folder, &id);
                true
            }
            None => false,
        }
    }

    /// The name Discord has for the avatar (0) or banner (1) the profile
    /// being edited has now.
    fn picture_now(&self, which: usize) -> Option<String> {
        let (me, guild) = self.profile_editor.key?;
        let p = self.profiles.get(&(me, guild))?.as_ref().ok()?;
        match (which, guild) {
            (0, None) => self.store.me.as_ref()?.avatar.clone(),
            (0, Some(_)) => p.guild_member.as_ref()?.avatar.clone(),
            (_, None) => p.user_profile.as_ref().and_then(|m| m.banner.clone()).or_else(|| p.user.banner.clone()),
            (_, Some(_)) => p.guild_member_profile.as_ref()?.banner.clone(),
        }
    }

    /// Keeps the profile as the card shows it under the name typed, once its
    /// pictures are here.
    fn save_this_profile(&mut self) {
        let Some((me, guild)) = self.profile_editor.key else { return };
        let whose = guild.map_or_else(String::new, |g| format!("guilds/{g}/users/"));
        let parts = [0, 1].map(|which| match self.profile_editor.draft.picture(which) {
            Some(Some(new)) => bytes_of(new).map_or(Part::Nothing, |bytes| Part::Here { bytes, hash: String::new() }),
            Some(None) => Part::Nothing,
            None => self.picture_now(which).map_or(Part::Nothing, |hash| {
                let kind = if hash.starts_with("a_") { "gif" } else { "png" };
                let (at, size) = if which == 0 { ("avatars", 1024) } else { ("banners", 2048) };
                // (A server's picture: guilds/<id>/users/<you>/avatars/<name>.)
                let path = if guild.is_some() { format!("{whose}{me}/{at}/{hash}") } else { format!("{at}/{me}/{hash}") };
                Part::Asked { url: format!("https://cdn.discordapp.com/{path}.{kind}?size={size}"), hash }
            }),
        });
        let saved = self.profile_editor.draft.to_saved(self.profile_editor.library.name.trim(), guild.is_some());
        for part in &parts {
            if let Part::Asked { url, .. } = part {
                self.backend.send(crate::backend::Command::FetchBytes(url.clone()));
            }
        }
        self.profile_editor.library.saving = Some(Saving { saved, parts });
        self.write_saved_profile();
    }

    /// A picture of the profile being saved has arrived (or hasn't).
    pub(crate) fn saved_picture_arrived(&mut self, url: &str, result: Result<Arc<[u8]>, String>) {
        let library = &mut self.profile_editor.library;
        match result {
            Ok(bytes) => {
                for part in library.saving.iter_mut().flat_map(|s| &mut s.parts) {
                    if let Part::Asked { url: asked, hash } = part {
                        if asked == url {
                            *part = Part::Here { bytes: bytes.clone(), hash: std::mem::take(hash) };
                        }
                    }
                }
                self.write_saved_profile();
            }
            Err(e) => {
                library.saving = None;
                self.toast(trf("Couldn't save this profile: {e}", &[("e", &e)]), true);
            }
        }
    }

    /// With everything at hand, the files are written (on a thread of their
    /// own: an animated banner is megabytes, its small picture work).
    fn write_saved_profile(&mut self) {
        let library = &mut self.profile_editor.library;
        if library.saving.as_ref().is_none_or(|s| s.parts.iter().any(|p| matches!(p, Part::Asked { .. }))) {
            return;
        }
        let (Some(Saving { saved, parts }), Some(folder)) = (library.saving.take(), folder()) else { return };
        let same = library.saved.iter().flatten().find(|(_, s)| s.name.to_lowercase() == saved.name.to_lowercase()).map(|(id, _)| id.clone());
        let id = same.unwrap_or_else(|| format!("{:08x}", rand::random::<u32>()));
        let (tell, told) = mpsc::channel();
        let ctx = self.ctx.clone();
        library.writing = Some(told);
        let _ = std::thread::Builder::new().name("rustcord-profile".into()).spawn(move || {
            let _ = tell.send(write(&folder, &id, saved, parts).map(|saved| (id, saved)));
            ctx.request_repaint();
        });
    }

    /// Once a frame while the page is open: a profile that has been written
    /// joins the list.
    pub(super) fn library_tick(&mut self) {
        let Some(told) = &self.profile_editor.library.writing else { return };
        let result = match told.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(String::from("thread")),
        };
        let library = &mut self.profile_editor.library;
        library.writing = None;
        match result {
            Ok((id, saved)) => {
                library.name.clear();
                let list = library.saved.get_or_insert_with(Vec::new);
                list.retain(|(other, _)| *other != id);
                list.push((id.clone(), saved));
                list.sort_by_cached_key(|(_, s)| s.name.to_lowercase());
                self.ctx.forget_image(&small_uri(&id));
                if let Some(bytes) = folder().and_then(|f| std::fs::read(small_path(&f, &id)).ok()) {
                    self.ctx.include_bytes(small_uri(&id), bytes);
                }
            }
            Err(e) => self.toast(trf("Couldn't save this profile: {e}", &[("e", &e)]), true),
        }
    }

    /// Fills in the draft from a saved profile, as far as this account (and
    /// a server) can have it.
    fn use_saved(&mut self, folder: &Path, id: &str) {
        let Some(saved) = self.profile_editor.library.saved.iter().flatten().find(|(other, _)| other == id).map(|(_, s)| s.clone()) else { return };
        let guild = self.profile_editor.guild;
        let (nitro, by) = (self.full_nitro(), self.theme_by());
        // (What can't be had isn't missed where the profile has it already.)
        let (style_now, theme_now) = (self.profile_editor.draft.style.clone(), self.profile_editor.draft.theme);
        let mut left_out = false;
        for (which, picture) in saved.pictures.iter().enumerate() {
            let now = self.picture_now(which);
            let change = match picture {
                // A server's profile without one shows the main one.
                None if saved.server && guild.is_none() => None,
                None => now.is_some().then_some(None),
                Some(p) if now.as_ref() == Some(&p.hash) => None,
                // (Banners and moving avatars are Nitro's.)
                Some(p) if !nitro && (which == 1 || p.kind == "gif") => {
                    left_out = true;
                    continue;
                }
                Some(p) => {
                    let Some(upload) = picture_path(folder, id, which, &p.kind).and_then(|path| Upload::new(std::fs::read(path).ok()?.into())) else { continue };
                    Some(Some(self.draft_picture(upload)))
                }
            };
            self.profile_editor.draft.set_picture(which, change);
        }
        let limit = BIO_LIMIT - if by == ThemeBy::Bio && saved.theme.is_some() { hidden::HIDDEN } else { 0 };
        left_out |= (saved.theme.is_some() && saved.theme != theme_now && by == ThemeBy::Nobody) || (saved.style.is_some() && saved.style != style_now && !nitro);
        let can_name = guild.is_none_or(|g| self.store.guild_perms(g) & discord::model::permissions::CHANGE_NICKNAME != 0);
        self.profile_editor.draft.fill_in(saved_into_draft(&saved, guild, nitro, by, can_name, limit));
        self.profile_editor.library.used = Some(id.to_string());
        self.forget_unused_pictures();
        if left_out {
            self.toast(tr("What needs Nitro was left out."), false);
        }
    }

    /// Discord's names for the pictures a save has just uploaded: the saved
    /// profile they came from remembers them, so that coming back to it
    /// doesn't upload them again.
    pub(super) fn saved_pictures_named(&mut self, sent: &Value, answer: &Value) {
        let library = &mut self.profile_editor.library;
        let (Some(id), Some(folder)) = (library.used.clone(), folder()) else { return };
        let Some((_, saved)) = library.saved.iter_mut().flatten().find(|(other, _)| *other == id) else { return };
        if name_pictures(&folder, &id, saved, sent, answer) {
            if let Err(e) = description(&folder, &id, saved).and_then(|file| write_files(&[file])) {
                log::warn!("profiles: {e}");
            }
        }
    }
}

/// What a saved profile puts in the draft (`None`: leave that as it is).
pub(super) struct FillIn {
    pub(super) name: Option<String>,
    pub(super) pronouns: Option<String>,
    pub(super) bio: Option<String>,
    pub(super) theme: Option<Option<Colours>>,
    pub(super) style: Option<Option<DisplayNameStyle>>,
    pub(super) decoration: Option<Option<Cosmetic>>,
    pub(super) effect: Option<Option<Cosmetic>>,
    pub(super) nameplate: Option<Option<Cosmetic>>,
    pub(super) tag: Option<Option<Id>>,
}

fn saved_into_draft(saved: &Saved, guild: Option<Id>, nitro: bool, by: ThemeBy, can_name: bool, limit: usize) -> FillIn {
    // What a server's profile doesn't have is as on the main one: that says
    // nothing about how the main one should look.
    let own = |empty: bool| !(empty && saved.server && guild.is_none());
    FillIn {
        name: (can_name && own(saved.display_name.is_empty())).then(|| saved.display_name.clone()),
        pronouns: own(saved.pronouns.is_empty()).then(|| saved.pronouns.clone()),
        // (A server's own bio is Nitro's.)
        bio: ((guild.is_none() || nitro) && own(saved.bio.is_empty())).then(|| saved.bio.chars().take(limit).collect()),
        theme: (by != ThemeBy::Nobody && own(saved.theme.is_none())).then_some(saved.theme),
        style: (nitro && own(saved.style.is_none())).then(|| saved.style.clone()),
        decoration: own(saved.decoration.is_none()).then(|| saved.decoration.clone()),
        effect: own(saved.effect.is_none()).then(|| saved.effect.clone()),
        nameplate: (guild.is_none() && !saved.server).then(|| saved.nameplate.clone()),
        tag: (!saved.server).then_some(saved.tag),
    }
}

impl super::profile_editor::Draft {
    fn to_saved(&self, name: &str, server: bool) -> Saved {
        Saved {
            name: name.to_string(),
            server,
            display_name: self.name.trim().to_string(),
            pronouns: self.pronouns.clone(),
            bio: self.bio.trim().to_string(),
            theme: self.theme,
            style: self.style.clone(),
            pictures: [None, None],
            decoration: self.decoration.clone(),
            effect: self.effect.clone(),
            nameplate: self.nameplate.clone(),
            tag: self.tag,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A folder of its own for one test, gone at its end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("rustcord-profiles-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn png() -> Arc<[u8]> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(200, 200).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out.into()
    }

    #[test]
    fn a_profile_comes_back_from_its_files() {
        let folder = Folder::new("back");
        let saved = Saved { name: "Work".into(), bio: "hi".into(), theme: Some([1, 2]), ..Default::default() };
        let written = write(&folder.0, "0123abcd", saved, [Part::Here { bytes: png(), hash: "a1".into() }, Part::Nothing]).unwrap();
        assert_eq!(written.pictures[0].as_ref().map(|p| (p.kind.as_str(), p.hash.as_str())), Some(("png", "a1")));
        let list = read_all(&folder.0);
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].0.as_str(), list[0].1.name.as_str(), list[0].1.theme), ("0123abcd", "Work", Some([1, 2])));
        // The list's picture is a small one.
        let small = image::open(small_path(&folder.0, "0123abcd")).unwrap();
        assert!(small.width() <= 96);
        forget(&folder.0, "0123abcd");
        assert!(read_all(&folder.0).is_empty() && std::fs::read_dir(&folder.0).unwrap().next().is_none());
    }

    #[test]
    fn only_its_own_files_are_read() {
        let folder = Folder::new("own");
        std::fs::create_dir_all(&folder.0).unwrap();
        for name in ["note.json", "0123abcd.txt", "..json"] {
            std::fs::write(folder.0.join(name), r#"{"name":"x"}"#).unwrap();
        }
        std::fs::write(folder.0.join("0123abce.json"), "broken").unwrap();
        assert!(read_all(&folder.0).is_empty());
        assert!(picture_path(&folder.0, "0123abcd", 0, "/../x").is_none());
    }

    #[test]
    fn something_else_than_a_picture_isnt_kept() {
        let folder = Folder::new("else");
        let part = Part::Here { bytes: Arc::from(&b"<html>"[..]), hash: String::new() };
        assert!(write(&folder.0, "0123abcd", Saved::default(), [part.clone(), Part::Nothing]).is_err());
        assert!(read_all(&folder.0).is_empty());
        // The one it was to replace stays as it was, with its picture.
        let saved = Saved { name: "Work".into(), ..Default::default() };
        write(&folder.0, "0123abcd", saved, [Part::Here { bytes: png(), hash: "a1".into() }, Part::Nothing]).unwrap();
        assert!(write(&folder.0, "0123abcd", Saved::default(), [part, Part::Nothing]).is_err());
        assert_eq!(read_all(&folder.0)[0].1.name, "Work");
        assert_eq!(std::fs::read(picture_path(&folder.0, "0123abcd", 0, "png").unwrap()).unwrap(), *png());
        // One without pictures takes those away, and leaves nothing half done.
        write(&folder.0, "0123abcd", Saved { name: "Play".into(), ..Default::default() }, [Part::Nothing, Part::Nothing]).unwrap();
        assert_eq!(read_all(&folder.0)[0].1.name, "Play");
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
    }

    #[test]
    fn a_picture_gets_discords_name_only_if_it_is_the_one_that_was_sent() {
        let folder = Folder::new("names");
        let parts = [Part::Here { bytes: png(), hash: "mine".into() }, Part::Nothing];
        let mut saved = write(&folder.0, "0123abcd", Saved::default(), parts).unwrap();
        let uri = |bytes: &[u8]| json!({ "avatar": format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)) });
        let answer = json!({ "avatar": "a1b2", "banner": null });
        // Another one was picked after the profile was used.
        assert!(!name_pictures(&folder.0, "0123abcd", &mut saved, &uri(b"another"), &answer));
        assert_eq!(saved.pictures[0].as_ref().unwrap().hash, "mine");
        assert!(name_pictures(&folder.0, "0123abcd", &mut saved, &uri(&png()), &answer));
        assert_eq!(saved.pictures[0].as_ref().unwrap().hash, "a1b2");
        // Known already, or nothing sent.
        assert!(!name_pictures(&folder.0, "0123abcd", &mut saved, &uri(&png()), &answer));
        assert!(!name_pictures(&folder.0, "0123abcd", &mut saved, &json!({ "bio": "x" }), &answer));
    }

    #[test]
    fn a_servers_profile_leaves_the_main_one_what_it_doesnt_have() {
        let server = Saved { server: true, bio: "here".into(), tag: Some(Id(1)), ..Default::default() };
        let main = saved_into_draft(&server, None, true, ThemeBy::Nitro, true, BIO_LIMIT);
        assert!(main.name.is_none() && main.theme.is_none() && main.style.is_none() && main.decoration.is_none() && main.nameplate.is_none() && main.tag.is_none());
        assert_eq!((main.bio.as_deref(), main.pronouns), (Some("here"), None));
        let quiet = saved_into_draft(&Saved { bio: String::new(), ..server.clone() }, None, true, ThemeBy::Nitro, true, BIO_LIMIT);
        assert!(quiet.bio.is_none());
        // On a server, it takes its own away.
        let there = saved_into_draft(&server, Some(Id(2)), true, ThemeBy::Nitro, true, BIO_LIMIT);
        assert_eq!((there.name.as_deref(), there.theme), (Some(""), Some(None)));
    }

    #[test]
    fn without_nitro_only_what_is_free_is_filled_in() {
        let saved = Saved { bio: "x".repeat(190), theme: Some([1, 2]), style: Some(DisplayNameStyle::default()), ..Default::default() };
        let free = saved_into_draft(&saved, None, false, ThemeBy::Nobody, true, BIO_LIMIT);
        assert!(free.theme.is_none() && free.style.is_none());
        // (With the plugin, the theme goes into the bio, which gets shorter.)
        let plugin = saved_into_draft(&saved, None, false, ThemeBy::Bio, true, BIO_LIMIT - hidden::HIDDEN);
        assert_eq!((plugin.theme, plugin.bio.map(|b| b.len())), (Some(Some([1, 2])), Some(172)));
    }

    #[test]
    fn templates_leave_room_for_longer_languages() {
        for (heading, list) in BIOS {
            for text in list {
                assert!(text.chars().count() <= 150, "{heading}: {text}");
            }
        }
    }

    #[test]
    fn a_template_names_the_account_you_connected() {
        let mut p = UserProfile::default();
        assert_eq!(filled("github.com/{github}", Some(&p)), "github.com/…");
        p.connected_accounts.push(discord::model::ConnectedAccount { kind: "github".into(), name: "ferris".into(), ..Default::default() });
        assert_eq!(filled("github.com/{github}", Some(&p)), "github.com/ferris");
    }

    #[test]
    fn themes_from_pictures_come_once() {
        assert!(from_pictures(None, None).is_empty());
        let both = from_pictures(Some([0xff0000, 0x00ff00]), Some([0xff0000, 0x00ff00]));
        assert_eq!(both[0], [0xff0000, 0x00ff00]);
        assert_eq!(both.len(), both.iter().collect::<std::collections::HashSet<_>>().len());
    }

    #[test]
    fn colours_can_be_typed() {
        assert_eq!(hex("#5865F2"), Some(BRAND));
        assert_eq!(hex("5865f2 "), Some(BRAND));
        assert_eq!(hex("#58"), None);
        assert_eq!(hex("#58é5F"), None);
    }

    #[test]
    fn a_shuffled_theme_has_two_colours() {
        for _ in 0..200 {
            let [a, b] = shuffled();
            assert!(a != b && a <= 0xffffff && b <= 0xffffff);
        }
    }
}
