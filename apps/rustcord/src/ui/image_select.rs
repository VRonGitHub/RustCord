//! Discord's "Select an Image" window (profile avatar and banner): upload a
//! file, choose a GIF or take a recent avatar, then crop it (`image_crop`).

use super::button::{Alert, Button};
pub use super::image_crop::Shape;
use super::image_crop::{self, Frame};
use crate::app::RustCord;
use crate::backend::Command;
use crate::style::{icon, icon_font, Theme};
use discord::model::{Gif, Id};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Key, Rect, RichText, Sense, Stroke, TextureHandle, Ui};
use serde_json::Value;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The largest picture Discord takes.
const MAX_BYTES: u64 = 10 * 1024 * 1024;
/// How long the recent avatars are kept before asking again, as on web.
const RECENT_KEPT: Duration = Duration::from_secs(300);
const RECENT_SLOTS: usize = 6;
const RECENT_TAG: &str = "imgsel:recent";
const DELETE_TAG: &str = "imgsel:delete";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Recent {
    id: Id,
    hash: String,
    description: String,
}

impl Recent {
    fn url(&self, me: Id, size: u32) -> String {
        let ext = if self.hash.starts_with("a_") { "gif" } else { "png" };
        format!("https://cdn.discordapp.com/avatars/{me}/archived/{}/{}.{ext}?size={size}", self.id, self.hash)
    }
}

/// `GET /users/@me/avatars`.
fn recents(v: &Value) -> Vec<Recent> {
    v["avatars"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| Some(Recent { id: Id::from_value(&a["id"])?, hash: a["storage_hash"].as_str()?.to_string(), description: a["description"].as_str().unwrap_or_default().to_string() }))
        .take(RECENT_SLOTS)
        .collect()
}

struct Crop {
    /// The file as it came.
    bytes: Arc<[u8]>,
    /// The recent avatar it is.
    recent: Option<Id>,
    frame: Frame,
    texture: TextureHandle,
    /// The picture being made, once Apply is pressed.
    working: Option<mpsc::Receiver<Result<(Vec<u8>, &'static str), String>>>,
}

/// A picture's own size, and a copy small enough to show.
type Opened = Result<((u32, u32), egui::ColorImage), String>;

fn shown(bytes: &[u8]) -> Opened {
    let picture = image_crop::still(bytes)?;
    let small = picture.thumbnail(1024, 1024).to_rgba8();
    let size = [small.width() as usize, small.height() as usize];
    Ok(((picture.width(), picture.height()), egui::ColorImage::from_rgba_unmultiplied(size, &small)))
}

enum Stage {
    /// The file is here and being read.
    Opening { bytes: Arc<[u8]>, recent: Option<Id>, rx: mpsc::Receiver<Opened> },
    Choose,
    Gifs {
        search: String,
        edited: Option<Instant>,
        asked: Option<String>,
    },
    /// Waiting for a GIF's or recent avatar's file.
    Fetching {
        url: String,
        recent: Option<Id>,
    },
    Crop(Box<Crop>),
}

pub struct ImageSelect {
    shape: Shape,
    /// The profile it was opened for.
    guild: Option<Id>,
    stage: Stage,
    /// The picked file's name, for the picture's description.
    name: Option<String>,
    error: Option<String>,
    /// The recent avatar waiting for "Are you sure".
    removing: Option<Id>,
}

/// What a press asks the window to do, once it's drawn.
enum Act {
    Upload,
    Gifs,
    Back,
    Pick(String, Option<Id>),
    Remove(Id),
    Apply,
}

fn gif_tag(query: &str) -> String {
    format!("imgsel:gifs:{query}")
}

/// The GIF file itself (a picker's `src` may be a video clip).
fn gif_file(g: &Gif) -> Option<String> {
    g.gif_src.clone().filter(|s| !s.is_empty()).or_else(|| Some(g.src.clone()).filter(|s| s.split('?').next().is_some_and(|p| p.ends_with(".gif"))))
}

/// The file a picture was made from.
struct Origin {
    name: Option<String>,
    /// It was a recent avatar.
    edited: bool,
    /// Its MD5.
    sum: String,
}

impl ImageSelect {
    pub fn new(shape: Shape, guild: Option<Id>) -> Self {
        Self { shape, guild, stage: Stage::Choose, name: None, error: None, removing: None }
    }

    /// Whether it's waiting for the file at `url`.
    pub fn waiting(&self, url: &str) -> bool {
        matches!(&self.stage, Stage::Fetching { url: u, .. } if u == url)
    }

    /// Start cropping `bytes`; animated WebP can't be cropped here and is
    /// handed back to be used as it is.
    fn open(&mut self, ctx: &egui::Context, bytes: Arc<[u8]>, recent: Option<Id>) -> Option<Arc<[u8]>> {
        if image_webp_moves(&bytes) {
            if bytes.len() as u64 <= MAX_BYTES {
                return Some(bytes);
            }
            self.stage = Stage::Choose;
            self.error = Some(too_big(bytes.len()));
            return None;
        }
        // (A camera's photo takes long enough to read to hold up a frame.)
        let (tx, rx) = mpsc::channel();
        let (file, waker) = (bytes.clone(), ctx.clone());
        std::thread::spawn(move || {
            if tx.send(shown(&file)).is_ok() {
                waker.request_repaint();
            }
        });
        self.stage = Stage::Opening { bytes, recent, rx };
        self.error = None;
        None
    }

    /// Once the picture is read, it can be cropped.
    fn opened(&mut self, ctx: &egui::Context) {
        let Stage::Opening { bytes, recent, rx } = &self.stage else { return };
        let result = match rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return ctx.request_repaint_after(Duration::from_millis(50)),
            Err(mpsc::TryRecvError::Disconnected) => Err(crate::i18n::tr("RustCord couldn't read it").to_string()),
            Ok(r) => r,
        };
        match result {
            Ok(((width, height), small)) => {
                let frame = Frame::new(self.shape, width, height);
                let texture = ctx.load_texture("image_select", small, egui::TextureOptions::LINEAR);
                self.stage = Stage::Crop(Box::new(Crop { bytes: bytes.clone(), recent: *recent, frame, texture, working: None }));
            }
            Err(e) => {
                self.stage = Stage::Choose;
                self.error = Some(crate::i18n::trf("Failed to load the image. Please try again. ({error})", &[("error", &e)]));
            }
        }
    }

    /// The fetched file has arrived.
    pub fn fetched(&mut self, ctx: &egui::Context, result: Result<Arc<[u8]>, String>) -> Option<Arc<[u8]>> {
        let Stage::Fetching { recent, .. } = self.stage else {
            return None;
        };
        match result {
            Ok(bytes) => self.open(ctx, bytes, recent),
            Err(e) => {
                log::warn!("image select: couldn't get the file: {e}");
                self.stage = Stage::Choose;
                self.error = Some(crate::i18n::tr("Something went wrong getting your file. Please try again.").into());
                None
            }
        }
    }
}

fn too_big_file() -> String {
    let text = crate::i18n::trf("The max file size is {maxSize}.", &[("maxSize", &super::human_size(MAX_BYTES))]);
    format!("{} {text}", crate::i18n::tr("Your files are too powerful"))
}

/// What a new or edited avatar is called under Recent Avatars.
fn description(name: Option<&str>, edited: bool, at: &str) -> String {
    let name = name.unwrap_or(crate::i18n::tr("Avatar"));
    crate::i18n::trf(if edited { "{name}, edited {dateTime}" } else { "{name}, added {dateTime}" }, &[("name", &name), ("dateTime", &at)])
}

fn too_big(size: usize) -> String {
    let text = crate::i18n::trf("After cropping, this image is {fileSize}. The max file size is {maxSize}.", &[("fileSize", &super::human_size(size as u64)), ("maxSize", &super::human_size(MAX_BYTES))]);
    format!("{} {text}", crate::i18n::tr("Your files are too powerful"))
}

fn image_webp_moves(bytes: &[u8]) -> bool {
    bytes.get(..4) == Some(b"RIFF") && bytes.get(8..16) == Some(b"WEBPVP8X") && bytes.get(20).is_some_and(|flags| flags & 0x02 != 0)
}

impl RustCord {
    pub(super) fn image_select_ui(&mut self, ctx: &egui::Context, t: &Theme) {
        let Some(mut w) = self.profile_editor.window.take() else {
            return;
        };
        let Some(me) = self.store.me_id() else { return };
        if let Some(result) = self.api_take(DELETE_TAG) {
            match result {
                Ok(_) => {}
                Err(e) => {
                    log::warn!("image select: couldn't remove a recent avatar: {e}");
                    w.error = Some(crate::i18n::trf("Removing the avatar failed. Please try again later. ({error})", &[("error", &e)]));
                }
            }
            self.api_results.remove(RECENT_TAG);
        }
        w.opened(ctx);
        // The picture Apply asked for.
        if let Stage::Crop(c) = &mut w.stage {
            if let Some(rx) = &c.working {
                match rx.try_recv() {
                    Ok(Ok((bytes, mime))) => {
                        if bytes.len() as u64 > MAX_BYTES {
                            w.error = Some(too_big(bytes.len()));
                            c.working = None;
                        } else {
                            // (An untouched recent avatar is worn by its id.)
                            let recent = c.recent.filter(|_| !c.frame.edited());
                            let shown = if recent.is_some() { c.bytes.to_vec() } else { bytes.clone() };
                            self.take_picture(w.shape, w.guild, shown, &bytes, mime, recent, Origin { name: w.name.take(), edited: c.recent.is_some(), sum: discord::http::md5_sum(&c.bytes) });
                            return;
                        }
                    }
                    Ok(Err(e)) => {
                        w.error = Some(crate::i18n::trf("Something went wrong getting your file. Please try again. ({error})", &[("error", &e)]));
                        c.working = None;
                    }
                    Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        w.error = Some(crate::i18n::tr("Something went wrong getting your file. Please try again.").into());
                        c.working = None;
                    }
                }
            }
        }

        let mut act = None;
        let title = if matches!(w.stage, Stage::Crop(_)) { "Edit Image" } else { "Select an Image" };
        let banner = w.shape == Shape::Banner;
        let close = super::guild_menu::dialog_over(ctx, t, "image_select", title, None, 480.0, |ui| {
            if let Some(e) = &w.error {
                ui.add(egui::Label::new(RichText::new(e).size(12.0).color(t.controls.critical_text)).wrap());
                ui.add_space(8.0);
            }
            match &mut w.stage {
                Stage::Choose => {
                    let half = vec2((ui.available_width() - 8.0) / 2.0, 120.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if choose_tile(ui, t, half, icon::ADD, "Upload Image") {
                            act = Some(Act::Upload);
                        }
                        if choose_tile(ui, t, half, "GIF", "Choose GIF") {
                            act = Some(Act::Gifs);
                        }
                    });
                    if banner {
                        ui.add_space(8.0);
                        ui.label(RichText::new(crate::i18n::tr("Upload a PNG, JPG, or GIF under 10MB. Images should be at least 680x240.")).size(14.0).color(t.text_muted));
                    } else {
                        self.recent_avatars(ui, t, me, &mut w.removing, &mut act);
                    }
                }
                Stage::Gifs { search, edited, asked } => self.gif_choice(ui, t, search, edited, asked, &mut act),
                Stage::Fetching { .. } | Stage::Opening { .. } => {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.spinner();
                        ui.add_space(40.0);
                    });
                }
                Stage::Crop(c) => crop_ui(ui, t, c, &mut act),
            }
        });

        // "Are you sure" sits over the window.
        if let Some(id) = w.removing {
            let answer = Alert::new("image_select_remove", crate::i18n::tr("Remove Avatar"), Button::critical("Remove")).order(egui::Order::Tooltip).show(ctx, t, |ui| {
                ui.label(RichText::new(crate::i18n::tr("Are you sure you want to remove this avatar?")).size(16.0).color(t.text_normal));
            });
            if answer.confirm {
                act = Some(Act::Remove(id));
            }
            if answer.confirm || answer.cancel {
                w.removing = None;
            }
        } else if close {
            return;
        }

        match act {
            None => {}
            Some(Act::Upload) => {
                if let Some(path) = rfd::FileDialog::new().add_filter("Image", &["png", "jpg", "jpeg", "gif", "webp"]).pick_file() {
                    w.name = path.file_stem().map(|n| n.to_string_lossy().into_owned());
                    // (Discord takes no more than this into its editor either.)
                    match std::fs::metadata(&path).and_then(|m| if m.len() > MAX_BYTES { Ok(None) } else { std::fs::read(&path).map(Some) }) {
                        Ok(None) => w.error = Some(too_big_file()),
                        Ok(Some(bytes)) => {
                            if let Some(as_is) = w.open(ctx, bytes.into(), None) {
                                self.take_picture(w.shape, w.guild, as_is.to_vec(), &as_is, "image/webp", None, Origin { name: w.name.take(), edited: false, sum: discord::http::md5_sum(&as_is) });
                                return;
                            }
                        }
                        Err(e) => w.error = Some(crate::i18n::trf("Something went wrong getting your file. Please try again. ({error})", &[("error", &e.to_string())])),
                    }
                }
            }
            Some(Act::Gifs) => w.stage = Stage::Gifs { search: String::new(), edited: None, asked: None },
            Some(Act::Back) => {
                w.stage = Stage::Choose;
                w.error = None;
            }
            Some(Act::Pick(url, recent)) => {
                // (A recent one is named as it was, up to its date.)
                let list = recent.and_then(|_| self.api_result(RECENT_TAG)).and_then(|r| r.as_ref().ok()).map(recents).unwrap_or_default();
                w.name = list.iter().find(|r| Some(r.id) == recent).and_then(|r| r.description.split(',').next()).filter(|n| !n.is_empty()).map(String::from);
                self.backend.send(Command::FetchBytes(url.clone()));
                w.stage = Stage::Fetching { url, recent };
                w.error = None;
            }
            Some(Act::Remove(id)) => self.api(DELETE_TAG, reqwest::Method::DELETE, format!("/users/@me/avatars/{id}"), None),
            Some(Act::Apply) => {
                if let Stage::Crop(c) = &mut w.stage {
                    if image_crop::is_moving_gif(&c.bytes) && !self.full_nitro() {
                        self.toast(crate::i18n::tr("You need Nitro to change this."), true);
                    } else {
                        let (tx, rx) = mpsc::channel();
                        let (bytes, frame, ctx) = (c.bytes.clone(), c.frame, ctx.clone());
                        std::thread::spawn(move || {
                            // (The window may have been closed by now.)
                            if tx.send(image_crop::render(&bytes, frame, MAX_BYTES as usize)).is_ok() {
                                ctx.request_repaint();
                            }
                        });
                        c.working = Some(rx);
                        w.error = None;
                    }
                }
            }
        }
        self.profile_editor.window = Some(w);
    }

    fn recent_avatars(&mut self, ui: &mut Ui, t: &Theme, me: Id, removing: &mut Option<Id>, act: &mut Option<Act>) {
        ui.add_space(16.0);
        ui.label(RichText::new(crate::i18n::tr("Recent Avatars")).font(crate::style::medium(16.0)).color(t.header_primary));
        ui.label(RichText::new(crate::i18n::tr("Access your 6 most recent avatar uploads.")).size(14.0).color(t.text_muted));
        ui.add_space(8.0);
        if self.profile_editor.recent_at.is_none_or(|at| at.elapsed() > RECENT_KEPT) {
            self.profile_editor.recent_at = Some(Instant::now());
            self.api_results.remove(RECENT_TAG);
        }
        self.api_get_once(RECENT_TAG, "/users/@me/avatars");
        let list = match self.api_result(RECENT_TAG) {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load your recent avatars: {error}", &[("error", e)])).size(12.0).color(t.controls.critical_text));
                return;
            }
            Some(Ok(v)) => recents(v),
        };
        let shift = ui.input(|i| i.modifiers.shift);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for (n, a) in list.iter().enumerate() {
                let (r, resp) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::click());
                let name = if a.description.is_empty() { crate::i18n::tr("Avatar").to_string() } else { a.description.clone() };
                super::a11y(&resp, egui::WidgetType::Button, crate::i18n::trf("Select avatar {orderNumber}: {description}", &[("orderNumber", &(n + 1)), ("description", &name)]));
                super::paint_avatar(ui, r, Some(a.url(me, 128)), &name);
                let bin = Rect::from_center_size(r.right_top() + vec2(-6.0, 6.0), vec2(20.0, 20.0));
                let trash = ui.interact(bin, egui::Id::new(("image_select_bin", a.id)), Sense::click()).on_hover_text(crate::i18n::tr("Remove")).on_hover_cursor(egui::CursorIcon::PointingHand);
                super::a11y(&trash, egui::WidgetType::Button, crate::i18n::trf("Remove avatar {orderNumber}: {description}", &[("orderNumber", &(n + 1)), ("description", &name)]));
                if resp.hovered() || trash.hovered() {
                    ui.painter().circle_filled(bin.center(), 10.0, t.surface_high);
                    ui.painter().text(bin.center(), Align2::CENTER_CENTER, icon::DELETE, icon_font(12.0), t.controls.critical_text);
                }
                if trash.clicked() {
                    // (Shift removes at once, as on Discord.)
                    if shift {
                        *act = Some(Act::Remove(a.id));
                    } else {
                        *removing = Some(a.id);
                    }
                } else if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    *act = Some(Act::Pick(a.url(me, 1024), Some(a.id)));
                }
            }
            for _ in list.len()..RECENT_SLOTS {
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 28.0, crate::style::overlay(0.08));
            }
        });
    }

    fn gif_choice(&mut self, ui: &mut Ui, t: &Theme, search: &mut String, edited: &mut Option<Instant>, asked: &mut Option<String>, act: &mut Option<Act>) {
        ui.horizontal(|ui| {
            if Button::secondary("Back").size(super::button::Size::Sm).show(ui, t).clicked() {
                *act = Some(Act::Back);
            }
            if ui.add(egui::TextEdit::singleline(search).hint_text(crate::i18n::tr("Search GIFs")).desired_width(f32::INFINITY)).changed() {
                *edited = Some(Instant::now());
            }
        });
        ui.add_space(8.0);
        // (Once typing pauses, as the message box's picker waits.)
        match edited {
            Some(at) if at.elapsed() < Duration::from_millis(250) => ui.ctx().request_repaint_after(Duration::from_millis(80)),
            _ => {
                *edited = None;
                let query = search.trim();
                if asked.as_deref() != Some(query) {
                    self.api_results.remove(&gif_tag(query));
                    *asked = Some(query.to_string());
                }
            }
        }
        let Some(query) = asked.clone() else { return };
        let tag = gif_tag(&query);
        self.api_get_once(&tag, discord::http::gif_list_path(Some(query.as_str()).filter(|q| !q.is_empty())));
        let found: Vec<Gif> = match self.api_result(&tag) {
            None => {
                ui.spinner();
                return;
            }
            Some(Err(e)) => {
                ui.label(RichText::new(crate::i18n::trf("Couldn't load GIFs: {error}", &[("error", e)])).size(12.0).color(t.controls.critical_text));
                return;
            }
            Some(Ok(v)) => v.as_array().into_iter().flatten().filter_map(|g| serde::Deserialize::deserialize(g).ok()).filter(|g| gif_file(g).is_some()).collect(),
        };
        if found.is_empty() {
            ui.label(RichText::new(crate::i18n::tr("No GIFs found")).color(t.text_muted));
        }
        // (The card sizes itself to its contents: give the list its height.)
        ui.set_min_height(400.0);
        super::scroll::vertical().max_height(360.0).show(ui, |ui| {
            let side = ((ui.available_width() - 16.0) / 3.0).floor();
            for row in found.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    for g in row {
                        let (r, resp) = ui.allocate_exact_size(vec2(side, side * 0.75), Sense::click());
                        super::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr("Choose GIF"));
                        if ui.is_rect_visible(r) {
                            ui.painter().rect_filled(r, 4.0, crate::style::overlay(0.08));
                            if let Some(still) = &g.preview {
                                super::paint_cover(ui, r, still, egui::Rounding::same(4.0));
                            }
                        }
                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            *act = gif_file(g).map(|url| Act::Pick(url, None));
                        }
                    }
                });
            }
        });
    }

    /// A GIF's or recent avatar's file has arrived.
    pub(crate) fn image_fetched(&mut self, result: Result<Arc<[u8]>, String>) {
        let ctx = self.ctx.clone();
        let Some(w) = self.profile_editor.window.as_mut() else {
            return;
        };
        let (shape, guild, name) = (w.shape, w.guild, w.name.clone());
        if let Some(as_is) = w.fetched(&ctx, result) {
            self.profile_editor.window = None;
            self.take_picture(shape, guild, as_is.to_vec(), &as_is, "image/webp", None, Origin { name, edited: false, sum: discord::http::md5_sum(&as_is) });
        }
    }

    /// Put the made picture in the profile draft it was chosen for.
    fn take_picture(&mut self, shape: Shape, guild: Option<Id>, shown: Vec<u8>, data: &[u8], mime: &str, recent: Option<Id>, from: Origin) {
        use base64::Engine;
        let data = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(data));
        let animated = mime != "image/png";
        if mime == "image/webp" {
            self.toast(crate::i18n::tr("RustCord can't crop an animated WebP, so it's used as it is."), false);
        }
        let at = crate::dates::local(crate::app::now_ms() as i64 / 1000).map(|d| crate::dates::format(&d, crate::dates::Format::LongDateTime)).unwrap_or_default();
        let description = (shape == Shape::Avatar && recent.is_none()).then(|| description(from.name.as_deref(), from.edited, &at));
        self.set_profile_picture(shape == Shape::Avatar, guild, shown, data, animated, recent, from.sum, description);
    }
}

fn choose_tile(ui: &mut Ui, t: &Theme, size: egui::Vec2, glyph: &str, label: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    super::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr(label));
    ui.painter().rect_filled(r, 8.0, crate::style::overlay(if resp.hovered() { 0.16 } else { 0.08 }));
    let at = pos2(r.center().x, r.center().y - 14.0);
    let font = if glyph == "GIF" { crate::style::medium(24.0) } else { icon_font(24.0) };
    ui.painter().text(at, Align2::CENTER_CENTER, glyph, font, t.header_primary);
    ui.painter().text(pos2(r.center().x, r.center().y + 24.0), Align2::CENTER_CENTER, crate::i18n::tr(label), crate::style::medium(14.0), t.header_primary);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The picture under the crop, its slider and buttons.
fn crop_ui(ui: &mut Ui, t: &Theme, c: &mut Crop, act: &mut Option<Act>) {
    let busy = c.working.is_some();
    let (area, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 320.0), Sense::click_and_drag());
    super::a11y(&resp, egui::WidgetType::Other, crate::i18n::tr("Image editor"));
    let resp = resp.on_hover_cursor(egui::CursorIcon::Grab);
    if resp.clicked() || resp.drag_started() {
        resp.request_focus();
    }
    if !busy {
        let mut by = resp.drag_delta();
        if resp.has_focus() {
            // (Else egui takes an arrow key to go to another widget.)
            let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
            ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, arrows));
            ui.input_mut(|i| {
                let step = if i.modifiers.shift { 40.0 } else { 4.0 };
                for (key, to) in [(Key::ArrowLeft, vec2(-1.0, 0.0)), (Key::ArrowRight, vec2(1.0, 0.0)), (Key::ArrowUp, vec2(0.0, -1.0)), (Key::ArrowDown, vec2(0.0, 1.0))] {
                    if i.key_pressed(key) {
                        by += to * step;
                    }
                }
            });
        }
        if by != egui::Vec2::ZERO {
            c.frame.move_to(c.frame.offset.0 + by.x, c.frame.offset.1 + by.y);
        }
    }
    let p = ui.painter_at(area);
    p.rect_filled(area, 8.0, Color32::BLACK);
    let (shown, crop) = (c.frame.shown(), c.frame.crop());
    let picture = Rect::from_center_size(area.center() + vec2(c.frame.offset.0, c.frame.offset.1), vec2(shown.0, shown.1));
    // The texture's corners, turned with the picture.
    let uv = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
    let mut mesh = egui::Mesh::with_texture(c.texture.id());
    for (n, at) in [picture.left_top(), picture.right_top(), picture.right_bottom(), picture.left_bottom()].into_iter().enumerate() {
        mesh.vertices.push(egui::epaint::Vertex { pos: at, uv: uv[(n + 4 - usize::from(c.frame.turns % 4)) % 4], color: Color32::WHITE, shape: Default::default() });
    }
    mesh.indices.extend([0, 1, 2, 0, 2, 3]);
    p.add(mesh);
    let hole = Rect::from_center_size(area.center(), vec2(crop.0, crop.1));
    let dim = Color32::from_black_alpha(160);
    let edge = Stroke::new(2.0_f32, Color32::WHITE);
    match c.frame.shape {
        Shape::Avatar => {
            // A ring from the circle out past the corners.
            let mut ring = egui::Mesh::default();
            const STEPS: u32 = 64;
            for n in 0..=STEPS {
                let way = egui::Vec2::angled(n as f32 / STEPS as f32 * std::f32::consts::TAU);
                ring.colored_vertex(hole.center() + way * (hole.width() / 2.0), dim);
                ring.colored_vertex(hole.center() + way * area.width(), dim);
            }
            for n in 0..STEPS {
                let a = n * 2;
                ring.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
            }
            p.add(ring);
            p.circle_stroke(hole.center(), hole.width() / 2.0, edge);
        }
        Shape::Banner => {
            for part in [
                Rect::from_min_max(area.min, pos2(area.right(), hole.top())),
                Rect::from_min_max(pos2(area.left(), hole.bottom()), area.max),
                Rect::from_min_max(pos2(area.left(), hole.top()), hole.left_bottom()),
                Rect::from_min_max(hole.right_top(), pos2(area.right(), hole.bottom())),
            ] {
                p.rect_filled(part, 0.0, dim);
            }
            p.rect_stroke(hole, 4.0, edge);
        }
    }
    let reach = c.frame.reach();
    if reach == (0.0, 0.0) {
        ui.label(RichText::new(crate::i18n::tr("Zoom in to enable repositioning")).size(12.0).color(t.text_muted));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let mut zoom = c.frame.zoom;
        ui.spacing_mut().slider_width = ui.available_width() - 90.0;
        // (The theme's rail is as dark as the card.)
        ui.visuals_mut().widgets.inactive.bg_fill = crate::style::overlay(0.24);
        let slider = ui.add_enabled(!busy, egui::Slider::new(&mut zoom, 1.0..=2.0).step_by(0.025).show_value(false));
        super::a11y(&slider, egui::WidgetType::Slider, crate::i18n::tr("Image scale"));
        if slider.changed() {
            c.frame.set_zoom(zoom);
        }
        let turn = Button::secondary("Rotate").size(super::button::Size::Sm).enabled(!busy).show(ui, t);
        if turn.on_hover_text(crate::i18n::tr("Rotate clockwise")).clicked() && !busy {
            c.frame.rotate();
        }
    });
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        if Button::secondary("Reset").enabled(c.frame.edited() && !busy).show(ui, t).clicked() {
            c.frame.reset();
        }
        super::guild_menu::footer(ui, |ui| {
            if Button::primary("Apply").loading(busy).show(ui, t).clicked() && !busy {
                *act = Some(Act::Apply);
            }
            if Button::secondary("Cancel").show(ui, t).clicked() {
                *act = Some(Act::Back);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recent_avatars_are_read_and_addressed_as_discords() {
        let list = recents(&json!({ "avatars": [{ "id": "7", "storage_hash": "a_beef", "description": "cat" }, { "id": "8" }] }));
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].url(Id(1), 1024), "https://cdn.discordapp.com/avatars/1/archived/7/a_beef.gif?size=1024");
    }

    #[test]
    fn only_animated_webp_skips_the_crop() {
        let mut webp = *b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0";
        assert!(image_webp_moves(&webp));
        webp[20] = 0x10;
        assert!(!image_webp_moves(&webp));
    }

    #[test]
    fn an_avatar_is_described_as_discords() {
        let at = "December 5, 2026 at 5:51 PM";
        assert_eq!(description(Some("cat"), false, at), "cat, added December 5, 2026 at 5:51 PM");
        assert_eq!(description(Some("cat"), true, at), "cat, edited December 5, 2026 at 5:51 PM");
        assert_eq!(description(None, false, at), "Avatar, added December 5, 2026 at 5:51 PM");
    }

    #[test]
    fn a_picture_is_read_aside_and_then_cropped() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgb8(3000, 1500).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let ((w, h), small) = shown(&png).unwrap();
        assert_eq!(((w, h), small.size), ((3000, 1500), [1024, 512]));
        assert!(shown(b"not a picture").is_err());

        let ctx = egui::Context::default();
        let read = |bytes: &[u8]| {
            let mut w = ImageSelect::new(Shape::Avatar, None);
            assert!(w.open(&ctx, bytes.into(), Some(Id(5))).is_none());
            assert!(matches!(w.stage, Stage::Opening { .. }));
            for _ in 0..500 {
                w.opened(&ctx);
                if !matches!(w.stage, Stage::Opening { .. }) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            w
        };
        assert!(matches!(read(&png).stage, Stage::Crop(c) if c.recent == Some(Id(5))));
        let broken = read(b"not a picture");
        assert!(matches!(broken.stage, Stage::Choose) && broken.error.is_some());
    }

    #[test]
    fn an_animated_webp_over_the_limit_is_refused() {
        let ctx = egui::Context::default();
        let mut w = ImageSelect::new(Shape::Avatar, None);
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x02\0\0\0".to_vec();
        assert!(w.open(&ctx, webp.clone().into(), None).is_some());
        webp.resize(MAX_BYTES as usize + 1, 0);
        assert!(w.open(&ctx, webp.into(), None).is_none());
        assert!(w.error.is_some());
    }
}
