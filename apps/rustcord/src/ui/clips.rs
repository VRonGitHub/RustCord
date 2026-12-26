//! Clips: the last moments of your own stream saved as a file (`voice::clips` keeps and
//! writes them), and Settings → Clips with the clips you have: watch, name, cut, share, delete.
//! Off until you turn it on. The list of them is `clips.json` beside the preferences; the files
//! are where you chose and go nowhere until you share one.

use super::button::{icon_button, Alert, Button, Look, Size};
use super::settings;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, overlay, Theme};
use crate::video_player::{fmt_time, VideoPlayer};
use discord::model::{ClipDetails, Id, Upload, UploadData};
use eframe::egui::{self, pos2, vec2, Align2, Color32, ColorImage, CursorIcon, FontId, Rect, RichText, Rounding, Sense, TextEdit, Ui};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// The lengths Discord offers, in seconds.
const LENGTHS: [(u32, &str); 3] = [(30, "30 seconds"), (60, "1 minute"), (120, "2 minutes")];
/// The shortest a cut may be, in seconds.
const LEAST: f32 = 1.0;
const TITLE: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipPrefs {
    pub on: bool,
    pub seconds: u32,
    /// Where the files go; none: Videos/RustCord/Clips.
    pub folder: Option<PathBuf>,
    /// Say so when a clip was saved.
    pub remind: bool,
    /// Say so when others in the call use Clips.
    pub tell: bool,
}

impl Default for ClipPrefs {
    fn default() -> Self {
        Self { on: false, seconds: 30, folder: None, remind: true, tell: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    /// When it was made (Unix ms); no two have the same.
    pub id: u64,
    pub file: PathBuf,
    pub title: String,
    pub seconds: f64,
    /// The other people heard in it.
    pub people: Vec<Id>,
}

type Picture = Result<(usize, usize, Vec<u8>), String>;

/// A clip being watched and cut.
struct Open {
    id: u64,
    title: String,
    start: f32,
    end: f32,
    player: VideoPlayer,
}

#[derive(Default)]
pub(crate) struct ClipsUi {
    /// Read when first wanted. An unreadable list is never written over.
    library: Option<Result<Vec<Clip>, String>>,
    /// A clip being saved or cut.
    work: Option<Receiver<Result<Clip, String>>>,
    stills: HashMap<u64, Option<egui::TextureHandle>>,
    still: Option<(u64, Receiver<Picture>)>,
    search: String,
    oldest_first: bool,
    open: Option<Open>,
    pub(super) deleting: Option<u64>,
    /// People in the call whose app has Clips on, and whether you were told.
    others: HashSet<u64>,
    told: bool,
}

fn read_list(path: &Path) -> Result<Vec<Clip>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.to_string()),
    }
}

fn write_list(path: &Path, clips: &[Clip]) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(clips).map_err(|e| e.to_string())?;
    let new = path.with_extension("json.new");
    std::fs::write(&new, bytes).and_then(|()| std::fs::rename(&new, path)).map_err(|e| e.to_string())
}

/// A name for the clip made at `at`: the moment, in local time.
fn file_name(at: chrono::DateTime<chrono::Local>) -> String {
    format!("Clip {}.mp4", at.format("%Y-%m-%d %H-%M-%S%.3f"))
}

/// The clips to show: those whose title has the words, newest first or oldest first.
fn shown<'a>(clips: &'a [Clip], words: &str, oldest_first: bool) -> Vec<&'a Clip> {
    let words = words.trim().to_lowercase();
    let mut out: Vec<&Clip> = clips.iter().filter(|c| c.title.to_lowercase().contains(&words)).collect();
    out.sort_by_key(|c| c.id);
    if !oldest_first {
        out.reverse();
    }
    out
}

/// Where a cut may start and end once one of the two was moved.
fn bounds(start: f32, end: f32, length: f32, moved_start: bool) -> (f32, f32) {
    let least = LEAST.min(length);
    if moved_start {
        let start = start.clamp(0.0, length - least);
        (start, end.clamp(start + least, length))
    } else {
        let end = end.clamp(least, length);
        (start.clamp(0.0, end - least), end)
    }
}

impl RustCord {
    fn clip_list(&self) -> Option<PathBuf> {
        self.config_dir.as_ref().map(|d| d.join("clips.json"))
    }

    fn clip_folder(&self) -> Option<PathBuf> {
        self.prefs.clips.folder.clone().or_else(|| {
            let user = directories::UserDirs::new()?;
            Some(user.video_dir().unwrap_or(user.home_dir()).join("RustCord").join("Clips"))
        })
    }

    fn clips_loaded(&mut self) -> &mut Result<Vec<Clip>, String> {
        let path = self.clip_list();
        self.clips.library.get_or_insert_with(|| path.map_or_else(|| Ok(Vec::new()), |p| read_list(&p)))
    }

    /// Change the list, and keep it.
    fn change_clips(&mut self, change: impl FnOnce(&mut Vec<Clip>)) {
        let result = match self.clips_loaded() {
            Ok(clips) => {
                change(clips);
                let clips = clips.clone();
                self.clip_list().map_or(Ok(()), |p| write_list(&p, &clips))
            }
            Err(e) => Err(e.clone()),
        };
        if let Err(e) = result {
            self.toast(trf("Couldn't save your list of clips: {e}", &[("e", &e)]), true);
        }
    }

    /// What the voice crate keeps and Discord hears about Clips, as the settings are now.
    pub(crate) fn apply_clip_prefs(&mut self) {
        voice::clips::keep(if self.prefs.clips.on { self.prefs.clips.seconds } else { 0 });
        // (Until the account's settings are here, nobody hears that your voice may be recorded.)
        let voice = self.proto_ready() && self.account_proto.bool(&[19, 1]).unwrap_or(true);
        let mut flags = 0;
        if self.prefs.clips.on {
            flags |= voice::clips::CLIPS_ENABLED;
        }
        if voice {
            flags |= voice::clips::ALLOW_VOICE_RECORDING;
        }
        if self.voice_flags != flags {
            self.voice_flags = flags;
            self.backend.send(crate::backend::Command::VoiceFlags(flags));
        }
    }

    /// Save the last moments of your stream.
    pub(crate) fn save_clip(&mut self) {
        if !self.prefs.clips.on {
            return self.toast(tr("Clipping is disabled."), true);
        }
        if self.clips.work.is_some() {
            return self.toast(tr("This clip is already being prepared. Please wait a moment."), true);
        }
        let Some(folder) = self.clip_folder() else { return self.toast(tr("Choose where to store your clips."), true) };
        let now = chrono::Local::now();
        let title = now.format("%x %X").to_string();
        let file = folder.join(file_name(now));
        self.clip_work(move || {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let saved = voice::clips::save(&file)?;
            Ok(Clip { id: now.timestamp_millis() as u64, file, title, seconds: saved.seconds, people: saved.people.into_iter().map(Id).collect() })
        });
    }

    /// Writing a clip takes a moment: not on the thread that draws.
    fn clip_work(&mut self, work: impl FnOnce() -> Result<Clip, String> + Send + 'static) {
        let (send, receive) = channel();
        let ctx = self.ctx.clone();
        let started = std::thread::Builder::new().name("clip".into()).spawn(move || {
            // (Nobody waits for it once RustCord closes.)
            let _ = send.send(work());
            ctx.request_repaint();
        });
        match started {
            Ok(_) => self.clips.work = Some(receive),
            Err(e) => self.toast(trf("Unable to save clip: {e}", &[("e", &e)]), true),
        }
    }

    pub(crate) fn clips_tick(&mut self) {
        // (Its sound would go on behind a page you left.)
        if self.clips.open.is_some() && !(self.settings_open && self.settings_tab == crate::app::SettingsTab::Clips) {
            self.clips.open = None;
        }
        let done = match self.clips.work.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => return,
            Some(Ok(done)) => done,
            Some(Err(TryRecvError::Disconnected)) => Err("stopped".to_string()),
        };
        self.clips.work = None;
        match done {
            Ok(clip) => {
                self.change_clips(|clips| clips.push(clip));
                if self.prefs.clips.remind {
                    self.toast_success(tr("You recently captured a clip!"));
                }
            }
            Err(e) => self.toast(trf("Unable to save clip: {e}", &[("e", &tr_owned(&e))]), true),
        }
    }

    /// Someone's app said whether it has Clips on (`voice::VoiceEvent::Flags`).
    pub(crate) fn clip_flags(&mut self, user: u64, flags: u64) {
        if flags & voice::clips::CLIPS_ENABLED == 0 {
            self.clips.others.remove(&user);
            return;
        }
        self.clips.others.insert(user);
        if self.prefs.clips.tell && !self.clips.told {
            self.clips.told = true;
            let included = self.voice_flags & voice::clips::ALLOW_VOICE_RECORDING != 0;
            self.toast_message(tr(if included { "Someone has Clips turned on. Your voice may be recorded." } else { "People in this call are using Clips. Your voice is not included in their Clips." }));
        }
    }

    pub(crate) fn clips_new_call(&mut self) {
        self.clips.others.clear();
        self.clips.told = false;
    }

    /// Settings → Clips.
    pub(super) fn clips_tab(&mut self, ui: &mut Ui, t: &Theme) {
        settings::heading(ui, t, "Clips");
        let before = self.prefs.clips.clone();
        settings::note(ui, t, "Capture your top gaming moments. All clips are saved on your PC and only shared when you choose.");
        if let Some(on) = settings::toggle_row(ui, t, "Enable Clipping", "Enables you to capture clips while you're streaming by using the clipping keybind.", self.prefs.clips.on) {
            self.prefs.clips.on = on;
        }
        let names: Vec<&str> = LENGTHS.iter().map(|(_, name)| *name).collect();
        let now = LENGTHS.iter().position(|(s, _)| *s == self.prefs.clips.seconds).unwrap_or(0);
        if let Some(i) = settings::choice_row(ui, t, "clip_length", "Clip length", "While you stream, this much of it is kept in memory.", &names, now) {
            self.prefs.clips.seconds = LENGTHS[i].0;
        }
        if settings::button_row(ui, t, "Clipping keybind", "The key that saves a clip, in any app.", "Edit Keybind", Look::Secondary) {
            settings::jump_to_keybinds(ui.ctx());
            self.settings_tab = crate::app::SettingsTab::System;
        }
        let folder = self.clip_folder().map(|f| f.display().to_string()).unwrap_or_default();
        if settings::button_row(ui, t, "Choose where your Clips are stored locally.", &folder, "Change", Look::Secondary) {
            if let Some(dir) = rfd::FileDialog::new().set_title(tr("Choose where to store your clips.")).pick_folder() {
                self.prefs.clips.folder = Some(dir);
            }
        }
        if let Some(on) = settings::toggle_row(ui, t, "After a clip is captured, show a reminder for new clips.", "", self.prefs.clips.remind) {
            self.prefs.clips.remind = on;
        }
        if let Some(on) = settings::toggle_row(ui, t, "Notify me when others in my voice channel use Clips", "", self.prefs.clips.tell) {
            self.prefs.clips.tell = on;
        }
        self.proto_toggle(ui, t, &[19, 1], "Use my voice in others’ Clips", "Other peoples’ clips can include your voice.", false, true, true);
        if self.prefs.clips != before {
            self.save_prefs();
            self.apply_clip_prefs();
        }
        ui.add_space(24.0);
        settings::subheading(ui, t, "Clips Library");
        self.clip_library(ui, t);
    }

    fn clip_library(&mut self, ui: &mut Ui, t: &Theme) {
        let clips = match self.clips_loaded() {
            Ok(clips) => clips.clone(),
            Err(e) => {
                let text = trf("Couldn't read your list of clips: {e}", &[("e", e)]);
                ui.label(RichText::new(text).size(14.0).color(t.danger));
                return;
            }
        };
        if self.clips.open.is_some() {
            self.clip_editor(ui, t, &clips);
            return;
        }
        if clips.is_empty() {
            ui.label(RichText::new(tr("Your clips will show up here")).size(14.0).color(t.text_muted));
            return;
        }
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut self.clips.search).id(egui::Id::new("clip_search")).hint_text(tr("Search clips")).desired_width(240.0).margin(vec2(10.0, 7.0)).font(FontId::proportional(14.0)));
            let order = if self.clips.oldest_first { "Oldest" } else { "Newest" };
            if Button::secondary(tr(order)).size(Size::Sm).show(ui, t).on_hover_text(tr("Sort Clips")).clicked() {
                self.clips.oldest_first ^= true;
            }
        });
        ui.add_space(12.0);
        let list: Vec<Clip> = shown(&clips, &self.clips.search, self.clips.oldest_first).into_iter().cloned().collect();
        if list.is_empty() {
            ui.label(RichText::new(tr("We can't find any clips matching your query.")).size(14.0).color(t.text_muted));
            return;
        }
        let cols = ((ui.available_width() + 16.0) / 236.0).floor().max(1.0);
        let w = (ui.available_width() + 16.0) / cols - 16.0;
        let mut act = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(15.9, 16.0);
            for clip in &list {
                let (card, resp) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0 + 52.0), Sense::click());
                super::a11y(&resp, egui::WidgetType::Button, &clip.title);
                if !ui.is_rect_visible(card) {
                    continue;
                }
                let picture = Rect::from_min_size(card.min, vec2(w, w * 9.0 / 16.0));
                self.clip_still(ui, t, clip, picture);
                if resp.hovered() || resp.has_focus() {
                    ui.painter().rect_filled(picture, 8.0, Color32::from_black_alpha(90));
                    ui.painter().text(picture.center(), Align2::CENTER_CENTER, icon::PLAY, icon_font(28.0), Color32::WHITE);
                }
                let long = ui.painter().layout_no_wrap(fmt_time(clip.seconds), medium(12.0), Color32::WHITE);
                let tag = Rect::from_min_size(picture.right_bottom() - long.size() - vec2(14.0, 10.0), long.size() + vec2(8.0, 4.0));
                ui.painter().rect_filled(tag, 4.0, Color32::from_black_alpha(190));
                ui.painter().galley(tag.min + vec2(4.0, 2.0), long, Color32::WHITE);
                let p = ui.painter_at(card.with_max_x(card.right() - 62.0));
                p.text(pos2(card.left(), picture.bottom() + 14.0), Align2::LEFT_CENTER, &clip.title, medium(14.0), t.text_normal);
                let when = chrono::DateTime::from_timestamp_millis(clip.id as i64).map(|d| d.with_timezone(&chrono::Local).format("%x").to_string()).unwrap_or_default();
                p.text(pos2(card.left(), picture.bottom() + 34.0), Align2::LEFT_CENTER, when, FontId::proportional(12.0), t.text_muted);
                let mut tools = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(card.right() - 60.0, picture.bottom() + 8.0), card.max)).layout(egui::Layout::left_to_right(egui::Align::Min)));
                tools.spacing_mut().item_spacing.x = 2.0;
                if icon_button(&mut tools, t, icon::FORWARD, Size::Xs, "Share Clip").on_hover_text(tr("Share Clip")).clicked() {
                    act = Some((clip.clone(), 's'));
                }
                if icon_button(&mut tools, t, icon::DELETE, Size::Xs, "Delete Clip").on_hover_text(tr("Delete Clip")).clicked() {
                    act = Some((clip.clone(), 'd'));
                }
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    act = Some((clip.clone(), 'o'));
                }
            }
        });
        match act {
            Some((clip, 's')) => self.share_clip(&clip),
            Some((clip, 'd')) => self.clips.deleting = Some(clip.id),
            Some((clip, _)) => self.open_clip(ui.ctx(), &clip),
            None => {}
        }
        self.clip_delete_ui(ui.ctx(), t, &clips);
    }

    /// The clip's first picture, read from its file once.
    fn clip_still(&mut self, ui: &Ui, t: &Theme, clip: &Clip, area: Rect) {
        if let Some((id, got)) = &self.clips.still {
            match got.try_recv() {
                Err(TryRecvError::Empty) => {}
                done => {
                    let texture = match done {
                        Ok(Ok((w, h, rgba))) => Some(ui.ctx().load_texture(format!("clip {id}"), ColorImage::from_rgba_unmultiplied([w, h], &rgba), Default::default())),
                        Ok(Err(e)) => {
                            log::warn!("clips: no picture for a clip: {e}");
                            None
                        }
                        Err(_) => None,
                    };
                    self.clips.stills.insert(*id, texture);
                    self.clips.still = None;
                }
            }
        }
        match self.clips.stills.get(&clip.id) {
            Some(Some(texture)) => {
                let [w, h] = texture.size().map(|v| v as f32);
                // Covering the area, as every other thumbnail does.
                let scale = (area.width() / w).max(area.height() / h);
                let part = vec2(area.width() / (w * scale), area.height() / (h * scale));
                let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
                egui::Image::new((texture.id(), area.size())).uv(uv).rounding(Rounding::same(8.0)).paint_at(ui, area);
                return;
            }
            Some(None) => {
                ui.painter().rect_filled(area, 8.0, overlay(0.16));
                ui.painter().text(area.center(), Align2::CENTER_CENTER, tr("Unable to Open Clip"), FontId::proportional(13.0), t.text_muted);
                return;
            }
            None if self.clips.still.is_none() => {
                let (send, receive) = channel();
                let (file, ctx) = (clip.file.clone(), ui.ctx().clone());
                let started = std::thread::Builder::new().name("clip picture".into()).spawn(move || {
                    let _ = send.send(voice::clips::still(&file).map(|(_, w, h, rgba)| (w, h, rgba)));
                    ctx.request_repaint();
                });
                if let Err(e) = started {
                    log::warn!("clips: no thread for a picture: {e}");
                } else {
                    self.clips.still = Some((clip.id, receive));
                }
            }
            None => {}
        }
        ui.painter().rect_filled(area, 8.0, overlay(0.16));
    }

    fn open_clip(&mut self, ctx: &egui::Context, clip: &Clip) {
        if !clip.file.is_file() {
            return self.toast(tr("We couldn't open this clip. The file may have been moved or deleted."), true);
        }
        let player = VideoPlayer::start(ctx, clip.file.to_string_lossy().into_owned(), false, 1.0);
        self.clips.open = Some(Open { id: clip.id, title: clip.title.clone(), start: 0.0, end: clip.seconds as f32, player });
    }

    fn clip_editor(&mut self, ui: &mut Ui, t: &Theme, clips: &[Clip]) {
        let Some(mut open) = self.clips.open.take() else { return };
        let Some(clip) = clips.iter().find(|c| c.id == open.id).cloned() else { return };
        let (mut back, mut cut, mut share) = (false, false, false);
        open.player.pump(ui.ctx(), &mut self.audio);
        let state = open.player.state();
        ui.horizontal(|ui| {
            back = Button::secondary(tr("Back")).size(Size::Sm).arrow(true).show(ui, t).clicked();
            let edit = ui.add(TextEdit::singleline(&mut open.title).id(egui::Id::new("clip_title")).char_limit(TITLE).hint_text(tr("Clip Title")).desired_width(300.0).margin(vec2(10.0, 7.0)).font(FontId::proportional(14.0)));
            if edit.lost_focus() && open.title.trim() != clip.title && !open.title.trim().is_empty() {
                let (id, title) = (open.id, open.title.trim().to_string());
                self.change_clips(|clips| clips.iter_mut().filter(|c| c.id == id).for_each(|c| c.title.clone_from(&title)));
            }
        });
        ui.add_space(12.0);
        let w = ui.available_width().min(720.0);
        let (area, resp) = ui.allocate_exact_size(vec2(w, w * 9.0 / 16.0), Sense::click());
        super::a11y(&resp, egui::WidgetType::Button, tr(if state.playing { "Pause" } else { "Play" }));
        ui.painter().rect_filled(area, 8.0, Color32::BLACK);
        if let Some(texture) = &open.player.texture {
            super::paint_contained(ui, area, egui::Image::new((texture.id(), texture.size_vec2())));
        }
        if let Some(e) = &state.error {
            ui.painter().text(area.center(), Align2::CENTER_CENTER, e, FontId::proportional(14.0), Color32::WHITE);
        } else if !state.playing && !state.loading {
            ui.painter().circle_filled(area.center(), 28.0, Color32::from_black_alpha(170));
            ui.painter().text(area.center(), Align2::CENTER_CENTER, icon::PLAY, icon_font(24.0), Color32::WHITE);
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            open.player.toggle();
        }
        ui.add_space(8.0);
        let length = clip.seconds as f32;
        // Where it is, over the part that would be kept.
        let (bar, seek) = ui.allocate_exact_size(vec2(w, 14.0), Sense::click_and_drag());
        let line = Rect::from_center_size(bar.center(), vec2(bar.width(), 6.0));
        let x = |s: f32| line.left() + line.width() * (s / length.max(0.1)).clamp(0.0, 1.0);
        ui.painter().rect_filled(line, 3.0, overlay(0.24));
        ui.painter().rect_filled(Rect::from_x_y_ranges(x(open.start)..=x(open.end), line.y_range()), 3.0, t.accent);
        ui.painter().circle_filled(pos2(x(state.position as f32), line.center().y), 6.0, Color32::WHITE);
        if let Some(at) = seek.interact_pointer_pos().filter(|_| seek.clicked() || seek.drag_stopped()) {
            open.player.seek(((at.x - line.left()) / line.width()).clamp(0.0, 1.0));
        }
        ui.label(RichText::new(format!("{} / {}", fmt_time(state.position), fmt_time(clip.seconds))).size(12.0).color(t.text_muted));
        ui.add_space(8.0);
        let (mut start, mut end) = (open.start, open.end);
        let said = |v: f32| format!("{v:.1} s");
        if super::voice_menu::slider_row_fmt(ui, t, egui::Id::new("clip_start"), "Start", &mut start, length, said).0 {
            (open.start, open.end) = bounds(start, open.end, length, true);
        }
        if super::voice_menu::slider_row_fmt(ui, t, egui::Id::new("clip_end"), "End", &mut end, length, said).0 {
            (open.start, open.end) = bounds(open.start, end, length, false);
        }
        ui.add_space(12.0);
        let whole = open.start <= 0.05 && open.end >= length - 0.05;
        ui.horizontal(|ui| {
            cut = Button::primary(tr("Save as new Clip")).size(Size::Sm).enabled(!whole && self.clips.work.is_none()).show(ui, t).clicked();
            share = Button::secondary(tr("Share Clip")).size(Size::Sm).show(ui, t).clicked();
        });
        if cut {
            let (from, folder) = (clip.file.clone(), clip.file.parent().map(Path::to_path_buf).unwrap_or_default());
            let (start, end, now) = (f64::from(open.start), f64::from(open.end), chrono::Local::now());
            let (title, people) = (clip.title.clone(), clip.people.clone());
            self.clip_work(move || {
                let file = folder.join(file_name(now));
                let seconds = voice::clips::trim(&from, &file, start, end)?;
                Ok(Clip { id: now.timestamp_millis() as u64, file, title, seconds, people })
            });
        }
        if share {
            self.share_clip(&clip);
        }
        if !back && !cut {
            self.clips.open = Some(open);
        }
    }

    fn clip_delete_ui(&mut self, ctx: &egui::Context, t: &Theme, clips: &[Clip]) {
        let Some(clip) = self.clips.deleting.and_then(|id| clips.iter().find(|c| c.id == id)) else { return };
        let answer = Alert::new("clip_delete", tr("Delete this clip?"), Button::critical(tr("Delete Clip"))).order(egui::Order::Tooltip).show(ctx, t, |ui| {
            let text = tr("Deleting a clip cannot be undone. Would you like to delete this clip and remove the file from your computer?");
            ui.label(RichText::new(text).size(15.0).color(t.text_normal));
            ui.label(RichText::new(clip.file.display().to_string()).size(12.0).color(t.text_muted));
        });
        if answer.confirm || answer.cancel {
            self.clips.deleting = None;
        }
        if answer.confirm {
            match std::fs::remove_file(&clip.file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => self.toast(trf("Couldn't delete the clip: {e}", &[("e", &e)]), true),
                // (A file that is gone already only leaves the list.)
                _ => {
                    self.clips.stills.remove(&clip.id);
                    self.change_clips(|clips| clips.retain(|c| c.id != clip.id));
                }
            }
        }
    }

    fn share_clip(&mut self, clip: &Clip) {
        if !clip.file.is_file() {
            return self.toast(tr("We couldn't open this clip. The file may have been moved or deleted."), true);
        }
        self.start_clip_share(clip.clone());
    }
}

/// An error from the voice crate, said in the app's language when it's one of its own.
fn tr_owned(e: &str) -> String {
    match e {
        "Clips is off" => tr("Clipping is disabled.").to_string(),
        "Nothing to clip yet: clips are made while you're streaming" => tr("Nothing to clip yet: clips are made while you're streaming").to_string(),
        other => other.to_string(),
    }
}

impl Clip {
    /// The file and what's said about it, for a message.
    pub(crate) fn upload(&self) -> (Upload, ClipDetails) {
        let created_at = chrono::DateTime::from_timestamp_millis(self.id as i64).unwrap_or_default().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let filename = self.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Clip.mp4".into());
        let details = ClipDetails { title: self.title.clone(), application: None, created_at, people: self.people.clone() };
        (Upload { filename, description: None, data: UploadData::Disk(self.file.clone()), anonymise: Some(false) }, details)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: u64, title: &str) -> Clip {
        Clip { id, title: title.into(), file: format!("/tmp/{id}.mp4").into(), seconds: 30.0, people: vec![Id(7)] }
    }

    #[test]
    fn clips_are_off_until_turned_on() {
        let prefs: ClipPrefs = serde_json::from_str("{}").unwrap();
        assert!(!prefs.on && prefs.seconds == 30 && prefs.tell);
    }

    #[test]
    fn the_list_comes_back_and_a_broken_one_is_an_error() {
        let dir = std::env::temp_dir().join(format!("rustcord-clip-list-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clips.json");
        assert_eq!(read_list(&path), Ok(vec![]), "none yet");
        write_list(&path, &[clip(1, "a")]).unwrap();
        assert_eq!(read_list(&path), Ok(vec![clip(1, "a")]));
        for broken in ["", "[{", "{}"] {
            std::fs::write(&path, broken).unwrap();
            assert!(read_list(&path).is_err(), "{broken:?} is not an empty list");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn clips_are_found_by_title_and_sorted() {
        let all = [clip(1, "Shell yeah"), clip(3, "Rust"), clip(2, "shell shock")];
        let ids = |words, oldest| shown(&all, words, oldest).iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!((ids("", false), ids(" SHELL ", true), ids("x", true)), (vec![3, 2, 1], vec![1, 2], vec![]));
    }

    #[test]
    fn a_cut_keeps_at_least_a_second() {
        assert_eq!(bounds(29.8, 30.0, 30.0, true), (29.0, 30.0));
        assert_eq!(bounds(10.0, 4.0, 30.0, false), (3.0, 4.0));
        assert_eq!(bounds(5.0, 4.0, 30.0, true), (5.0, 6.0));
        assert_eq!(bounds(0.4, 0.5, 0.5, true), (0.0, 0.5), "a clip shorter than that stays whole");
    }

    #[test]
    fn a_shared_clip_names_its_moment_and_its_people() {
        let (upload, details) = clip(1_798_283_400_123, "Shell yeah").upload();
        assert_eq!(upload.filename, "1798283400123.mp4");
        assert_eq!((details.created_at.as_str(), &details.people[..]), ("2026-12-26T11:10:00.123Z", &[Id(7)][..]));
    }
}
