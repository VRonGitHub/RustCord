// SPDX-License-Identifier: MIT
//! Rencord's ChatExporter: native RustCord modal ("Export Chat" / "Export Forum"),
//! parallel history engine from `chat_export` (`ParallelFetcher` + shared `Pacer`),
//! Forum ZIP export (`zip`), and RustCord-native rendering (`render`).
//! Pages come from [`discord::http::Http::export_page`] and [`discord::http::Http::forum_threads_page`].

mod render;
mod zip;

use super::button::{Button, Size};
use super::select::{self, Select};
use crate::app::RustCord;
use crate::style::{bold_font, icon, icon_font, POPOUT_SHADOW, Theme};
use chat_export::engine::{Direction, EngineOptions, Pacer, ParallelFetcher};
use chat_export::{snowflake_from_unix_ms, Cursor, ExportError, FetchError, Page, PageSource, HYPER, PACED};
use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use discord::model::{channel_kind, permissions, Channel, Id};
use eframe::egui::{self, vec2, Align2, FontId, Frame, Margin, Order, Rect, RichText, Stroke, TextEdit};
use rencord::plugins::chat_exporter as plugin;
use render::ExportNames;
use serde_json::Value;
use std::collections::HashSet;
use std::future::Future;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;

// Newest-first exports buffer every selected message before reversing them.
const MAX_NEWEST: u64 = 10_000;
const READ_MESSAGE_HISTORY: u64 = 1 << 16;
const CONNECT: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    HtmlZip,
    HtmlDark,
    HtmlLight,
    Json,
    Csv,
    PlainText,
}

impl ExportFormat {
    const CHANNEL_ALL: [ExportFormat; 5] = [
        ExportFormat::HtmlDark,
        ExportFormat::HtmlLight,
        ExportFormat::Json,
        ExportFormat::Csv,
        ExportFormat::PlainText,
    ];
    const FORUM_ALL: [ExportFormat; 6] = [
        ExportFormat::HtmlZip,
        ExportFormat::HtmlDark,
        ExportFormat::HtmlLight,
        ExportFormat::Json,
        ExportFormat::Csv,
        ExportFormat::PlainText,
    ];

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::HtmlZip => "zip",
            ExportFormat::HtmlDark | ExportFormat::HtmlLight => "html",
            ExportFormat::Json => "json",
            ExportFormat::Csv => "csv",
            ExportFormat::PlainText => "txt",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::HtmlZip => "HTML Archive (.zip, one page per post)",
            ExportFormat::HtmlDark => "HTML (Dark Theme)",
            ExportFormat::HtmlLight => "HTML (Light Theme)",
            ExportFormat::Json => "JSON (Full metadata)",
            ExportFormat::Csv => "CSV (Spreadsheet)",
            ExportFormat::PlainText => "Plain Text (.txt)",
        }
    }

    fn is_dark(self) -> bool {
        self != ExportFormat::HtmlLight
    }
}

pub(super) fn can_export(store: &crate::store::Store, c: &Channel) -> bool {
    if c.guild_id.is_none() {
        return matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM);
    }
    if (!channel_kind::is_text(c.kind) && !channel_kind::is_voice(c.kind)) || store.is_hidden(c) {
        return false;
    }
    if channel_kind::is_thread(c.kind) {
        let Some(parent) = c.parent_id.and_then(|id| store.channels.get(&id)) else { return false };
        if parent.guild_id != c.guild_id || store.is_hidden(parent) {
            return false;
        }
    }
    let Some(perms) = store.channel_perms(c) else { return false };
    perms & READ_MESSAGE_HISTORY != 0
        && (!channel_kind::is_voice(c.kind) || perms & CONNECT != 0)
        && (c.kind != channel_kind::PRIVATE_THREAD || store.joined_threads.contains(&c.id) || perms & permissions::MANAGE_THREADS != 0)
}

pub(super) fn can_export_forum(store: &crate::store::Store, c: &Channel) -> bool {
    if c.guild_id.is_none() || !channel_kind::is_forum(c.kind) || store.is_hidden(c) {
        return false;
    }
    store.channel_perms(c).is_some_and(|perms| perms & READ_MESSAGE_HISTORY != 0)
}

#[derive(Clone, Debug)]
struct WhenBound {
    date: NaiveDate,
    minute: u16, // 0..1440 in 15-min steps
}

impl WhenBound {
    fn new(default_end: bool) -> Self {
        let today = Local::now().date_naive();
        Self { date: today, minute: if default_end { 23 * 60 + 45 } else { 0 } }
    }

    fn time_label(&self) -> String {
        format!("{:02}:{:02}", self.minute / 60, self.minute % 60)
    }

    fn to_snowflake(&self) -> Result<u64, String> {
        let time = NaiveTime::from_hms_opt(u32::from(self.minute / 60), u32::from(self.minute % 60), 0)
            .ok_or_else(|| "Invalid time.".to_owned())?;
        let naive = NaiveDateTime::new(self.date, time);
        let local = Local
            .from_local_datetime(&naive)
            .earliest()
            .ok_or_else(|| format!("{} doesn't exist in your time zone.", naive.format("%Y-%m-%d %H:%M")))?;
        let ms = local.timestamp_millis();
        let id = snowflake_from_unix_ms(ms);
        if Id(id).timestamp_ms() as i64 != ms {
            return Err(format!("{} is outside Discord's date range.", self.date));
        }
        Ok(id)
    }
}

/// The dialog's fields.
pub struct ExportDialog {
    channel: Id,
    name: String,
    is_dm: bool,
    is_forum: bool,
    format: ExportFormat,
    after: Option<WhenBound>,
    before: Option<WhenBound>,
    limit: String,
    newest_first: bool,
    include_bots: bool,
    include_archived: bool,
    hyper: bool,
    error: Option<String>,
}

/// Progress snapshot shared between the export worker and UI card.
#[derive(Clone, Debug, Default)]
pub struct ExportProgress {
    pub messages: u64,
    pub fraction: f64,
    pub msg_per_sec: f64,
    pub post_done: usize,
    pub post_total: usize,
    pub elapsed_secs: f64,
}

#[derive(Debug, Default)]
pub struct JobState {
    pub progress: ExportProgress,
    /// Set when the job ends: message count, `Ok(None)` if canceled, or error message.
    pub done: Option<Result<Option<u64>, String>>,
    /// Forum posts that couldn't be read, left out of the file.
    pub skipped: usize,
}

pub struct ExportJob {
    id: u64,
    name: String,
    is_dm: bool,
    is_forum: bool,
    path: PathBuf,
    state: Arc<Mutex<JobState>>,
    cancel: CancellationToken,
}

impl Drop for ExportJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[derive(Clone, Debug)]
pub struct CachedPost {
    pub id: u64,
    pub title: String,
    pub archived: bool,
}

#[derive(Clone, Debug)]
pub struct ExportOpts {
    pub format: ExportFormat,
    pub after: Option<u64>,
    pub before: Option<u64>,
    pub max_messages: Option<u64>,
    pub include_bots: bool,
    pub newest_first: bool,
    pub include_archived: bool,
    pub hyper: bool,
}

/// What the backend needs to run an export (`Command::ExportChat`).
pub struct ExportRequest {
    pub channel: Id,
    pub name: String,
    pub is_forum: bool,
    pub cached_posts: Vec<CachedPost>,
    pub names: ExportNames,
    pub opts: ExportOpts,
    pub path: PathBuf,
    pub state: Arc<Mutex<JobState>>,
    pub cancel: CancellationToken,
}

fn channel_label(name: &str, is_dm: bool, is_forum: bool) -> String {
    if is_dm {
        name.to_owned()
    } else if is_forum {
        format!("{name} (forum)")
    } else {
        format!("#{name}")
    }
}

fn format_of(value: &str) -> ExportFormat {
    match value {
        "HtmlLight" => ExportFormat::HtmlLight,
        "Json" => ExportFormat::Json,
        "Csv" => ExportFormat::Csv,
        "PlainText" => ExportFormat::PlainText,
        _ => ExportFormat::HtmlDark,
    }
}

/// Format an ETA string once enough progress has elapsed to estimate meaningfully.
fn format_eta(fraction: f64, elapsed_secs: f64) -> Option<String> {
    if !fraction.is_finite() || !elapsed_secs.is_finite() || fraction <= 0.01 || fraction >= 0.999 || elapsed_secs < 1.0 {
        return None;
    }
    let remaining = (elapsed_secs * (1.0 - fraction) / fraction).round().max(1.0) as u64;
    if remaining >= 3600 {
        Some(format!("~{}h {}m", remaining / 3600, (remaining % 3600) / 60))
    } else if remaining >= 60 {
        Some(format!("~{}m {}s", remaining / 60, remaining % 60))
    } else {
        Some(format!("~{remaining}s"))
    }
}

/// A file name from the channel's name: letters, digits, `-` and `_` only.
fn file_stem(name: &str) -> String {
    let stem: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let stem = stem.trim_matches('_');
    if stem.is_empty() { "chat".into() } else { stem.chars().take(80).collect() }
}

impl ExportDialog {
    fn options(&self) -> Result<ExportOpts, String> {
        let after = self.after.as_ref().map(WhenBound::to_snowflake).transpose()?;
        let before = self.before.as_ref().map(WhenBound::to_snowflake).transpose()?;
        if let (Some(a), Some(b)) = (after, before) {
            if a >= b {
                return Err("\"From\" has to be before \"Until\".".into());
            }
        }
        let limit = self.limit.trim();
        let max_messages = if limit.is_empty() {
            None
        } else {
            match limit.replace([',', ' ', '_'], "").parse::<u64>() {
                Ok(0) | Err(_) => return Err(format!("\"{limit}\" isn't a number of messages.")),
                Ok(n) if self.newest_first && !self.is_forum && n > MAX_NEWEST => {
                    return Err(format!("Choose at most {MAX_NEWEST} newest messages or turn off newest first."))
                }
                Ok(n) => Some(n),
            }
        };
        Ok(ExportOpts {
            format: self.format,
            after,
            before,
            max_messages,
            include_bots: self.include_bots,
            newest_first: self.newest_first && !self.is_forum && max_messages.is_some(),
            include_archived: self.include_archived,
            hyper: self.hyper,
        })
    }
}

fn date_row(
    ui: &mut egui::Ui,
    t: &Theme,
    salt: &str,
    label: &str,
    bound: &mut Option<WhenBound>,
    default_end: bool,
) -> bool {
    let mut edited = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(crate::i18n::tr(label)).font(bold_font(13.0)).color(t.header_secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            match bound {
                None => {
                    if Button::secondary("Any time").size(Size::Sm).show(ui, t).clicked() {
                        *bound = Some(WhenBound::new(default_end));
                        edited = true;
                    }
                }
                Some(w) => {
                    let (xr, xresp) = ui.allocate_exact_size(vec2(24.0, 24.0), egui::Sense::click());
                    let xresp = xresp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().text(xr.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(12.0), if xresp.hovered() { t.header_primary } else { t.interactive_normal });
                    if xresp.on_hover_text(crate::i18n::tr("Clear date")).clicked() {
                        *bound = None;
                        edited = true;
                        return;
                    }
                    let mut time_label = w.time_label();
                    let cur_min = w.minute;
                    Select::from_id_salt((salt, "time"))
                        .width(82.0)
                        .field_height(30.0)
                        .selected_text(&time_label)
                        .show_ui(ui, |ui| {
                            for m in (0..1440u16).step_by(15) {
                                let lbl = format!("{:02}:{:02}", m / 60, m % 60);
                                let r = select::option(ui, cur_min == m, &lbl);
                                if r.clicked() && cur_min != m {
                                    w.minute = m;
                                    time_label = lbl;
                                    edited = true;
                                }
                            }
                        });
                    let date_salt = format!("{salt}_date");
                    if ui.add(egui_extras::DatePickerButton::new(&mut w.date).id_salt(&date_salt).calendar_week(false).show_icon(false).format("%-d %b %Y")).changed() {
                        edited = true;
                    }
                }
            }
        });
    });
    edited
}

impl RustCord {
    /// "Export Chat" / "Export Forum" in a channel's, forum's or DM's menu.
    pub fn open_export_dialog(&mut self, channel: Id) {
        let Some(entry) = self.rencord.enabled(plugin::ID) else { return };
        let Some(c) = self.store.channels.get(&channel) else { return };
        let is_dm = c.guild_id.is_none();
        let is_forum = channel_kind::is_forum(c.kind);
        let s = &entry.settings;
        let format = if is_forum { ExportFormat::HtmlZip } else { format_of(&s.text(plugin::FORMAT)) };
        self.export_dialog = Some(ExportDialog {
            channel,
            name: self.store.channel_name(channel),
            is_dm,
            is_forum,
            format,
            after: None,
            before: None,
            limit: String::new(),
            newest_first: true,
            include_bots: s.bool(plugin::INCLUDE_BOTS),
            include_archived: true,
            hyper: s.bool(plugin::HYPER_SPEED),
            error: None,
        });
    }

    /// The dialog and stacked progress cards (called every frame).
    pub fn chat_export_ui(&mut self, ctx: &egui::Context) {
        self.export_dialog_ui(ctx);
        self.export_jobs_ui(ctx);
    }

    fn export_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.export_dialog.as_mut() else { return };
        let t = self.theme.clone();
        let title = format!("Export {}", channel_label(&dialog.name, dialog.is_dm, dialog.is_forum));
        let mut cancel_clicked = false;
        let mut export_clicked = false;
        let mut edited = false;

        let open = super::compose_tools::modal(ctx, &t, "chat_export_modal", &title, 460.0, true, true, |ui| {
            let max_h = (ctx.screen_rect().height() - 180.0).clamp(180.0, 520.0);
            crate::ui::scroll::vertical()
                .id_salt("chat_export_scroll")
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(RichText::new(crate::i18n::tr("Format")).font(bold_font(13.0)).color(t.header_secondary));
                    ui.add_space(6.0);
                    let formats: &[ExportFormat] = if dialog.is_forum { &ExportFormat::FORUM_ALL } else { &ExportFormat::CHANNEL_ALL };
                    Select::from_id_salt("chat_export_format")
                        .width(ui.available_width())
                        .selected_text(dialog.format.label())
                        .show_ui(ui, |ui| {
                            for &f in formats {
                                if select::option_value(ui, &mut dialog.format, f, f.label()).changed() {
                                    edited = true;
                                }
                            }
                        });
                    ui.add_space(14.0);

                    edited |= date_row(ui, &t, "chat_export_after", "From", &mut dialog.after, false);
                    ui.add_space(8.0);
                    edited |= date_row(ui, &t, "chat_export_before", "Until", &mut dialog.before, true);
                    ui.add_space(14.0);

                    ui.label(RichText::new(crate::i18n::tr(if dialog.is_forum { "Limit per post" } else { "Message limit" })).font(bold_font(13.0)).color(t.header_secondary));
                    ui.add_space(6.0);
                    Frame::none()
                        .fill(t.input_bg)
                        .stroke(Stroke::new(1.0_f32, t.border_subtle))
                        .rounding(8.0)
                        .inner_margin(Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            let r = ui.add(
                                TextEdit::singleline(&mut dialog.limit)
                                    .frame(false)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(RichText::new(crate::i18n::tr("All messages")).color(t.text_muted))
                                    .font(FontId::proportional(14.0))
                                    .text_color(t.text_normal),
                            );
                            if r.changed() {
                                dialog.limit.retain(|c| c.is_ascii_digit() || c == ',' || c == '_' || c == ' ');
                                edited = true;
                            }
                        });
                    ui.add_space(14.0);

                    if !dialog.is_forum && !dialog.limit.trim().is_empty() {
                        if super::guild_menu::switch(ui, &t, "Take newest messages", Some("Buffer up to 10,000 newest messages, written oldest first."), dialog.newest_first) {
                            dialog.newest_first = !dialog.newest_first;
                            edited = true;
                        }
                        ui.add_space(10.0);
                    }
                    if dialog.is_forum {
                        if super::guild_menu::switch(ui, &t, "Include archived posts", Some("Fetch closed/archived forum posts too."), dialog.include_archived) {
                            dialog.include_archived = !dialog.include_archived;
                            edited = true;
                        }
                        ui.add_space(10.0);
                    }
                    if super::guild_menu::switch(ui, &t, "Include bot messages", Some("Keep messages sent by bots and webhooks."), dialog.include_bots) {
                        dialog.include_bots = !dialog.include_bots;
                        edited = true;
                    }
                    ui.add_space(10.0);
                    if super::guild_menu::switch(
                        ui,
                        &t,
                        "Hyper-Speed",
                        Some("Up to 12 requests at once. Paging history this fast is what Discord's anti-spam looks for, so it can flag the account."),
                        dialog.hyper,
                    ) {
                        dialog.hyper = !dialog.hyper;
                        edited = true;
                    }
                    if edited {
                        dialog.error = None;
                    }
                    if let Some(e) = &dialog.error {
                        ui.add_space(10.0);
                        ui.label(RichText::new(e).color(t.danger));
                    }
                });
            ui.add_space(14.0);
            super::guild_menu::footer(ui, |ui| {
                if Button::primary(crate::i18n::tr("Export")).show(ui, &t).clicked() {
                    export_clicked = true;
                }
                ui.add_space(8.0);
                if Button::secondary(crate::i18n::tr("Cancel")).show(ui, &t).clicked() {
                    cancel_clicked = true;
                }
            });
        });

        if !open || cancel_clicked {
            self.export_dialog = None;
            return;
        }
        if !export_clicked {
            return;
        }
        let opts = match dialog.options() {
            Ok(o) => {
                dialog.error = None;
                o
            }
            Err(e) => {
                dialog.error = Some(e);
                return;
            }
        };
        let (channel, name, is_dm, is_forum) = (dialog.channel, dialog.name.clone(), dialog.is_dm, dialog.is_forum);
        let allowed = self.store.channels.get(&channel).is_some_and(|c| {
            if is_forum { can_export_forum(&self.store, c) } else { can_export(&self.store, c) }
        });
        if !allowed {
            self.export_dialog = None;
            self.toast_failure("This channel's history isn't available.");
            return;
        }
        let title = if is_forum { "Export Forum" } else { "Export Chat" };
        let suggested = format!("{}.{}", file_stem(&name), opts.format.extension());
        let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::tr(title)).set_file_name(suggested).save_file() else { return };
        if self.exports.iter().any(|j| j.path == path) {
            dialog.error = Some("An export to that file is already running.".into());
            return;
        }
        self.export_dialog = None;
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let names = ExportNames::from_store(&self.store, guild);
        let cached_posts = if is_forum {
            self.store
                .channels
                .values()
                .filter(|c| c.parent_id == Some(channel) && channel_kind::is_thread(c.kind) && !self.store.is_hidden(c))
                .map(|c| CachedPost { id: c.id.0, title: c.name.clone().unwrap_or_else(|| format!("post-{}", c.id.0)), archived: false })
                .collect()
        } else {
            Vec::new()
        };
        let state = Arc::new(Mutex::new(JobState::default()));
        let cancel = CancellationToken::new();
        let command = crate::backend::Command::ExportChat(Box::new(ExportRequest {
            channel,
            name: name.clone(),
            is_forum,
            cached_posts,
            names,
            opts,
            path: path.clone(),
            state: state.clone(),
            cancel: cancel.clone(),
        }));
        if self.backend.commands().send(command).is_err() {
            self.toast_failure("Couldn't start the export: the network thread has stopped.");
            return;
        }
        let id = self.exports.iter().map(|j| j.id).max().unwrap_or(0) + 1;
        self.exports.push(ExportJob { id, name, is_dm, is_forum, path, state, cancel });
    }

    /// Stacked styled progress cards at the bottom right; toasts when each finishes.
    fn export_jobs_ui(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.exports.retain(|job| {
            let (done, skipped) = {
                let mut state = job.state.lock().unwrap_or_else(|e| e.into_inner());
                (state.done.take(), state.skipped)
            };
            if let Some(result) = done {
                finished.push((job.name.clone(), job.is_dm, job.is_forum, job.path.clone(), result, skipped));
                false
            } else {
                true
            }
        });
        for (name, is_dm, is_forum, path, result, skipped) in finished {
            let label = channel_label(&name, is_dm, is_forum);
            match result {
                Ok(Some(n)) if skipped > 0 => self.toast_failure(format!("Exported {n} messages from {label} to {}, but {skipped} of its posts couldn't be read", path.display())),
                Ok(Some(n)) => self.toast_success(format!("Exported {n} messages from {label} to {}", path.display())),
                Ok(None) => self.toast_message(format!("Export of {label} canceled")),
                Err(e) => self.toast_failure(format!("Export of {label} failed: {e}")),
            }
        }
        if self.exports.is_empty() {
            return;
        }
        let t = self.theme.clone();
        egui::Area::new(egui::Id::new("chat_export_jobs"))
            .anchor(Align2::RIGHT_BOTTOM, [-16.0, -16.0])
            .order(Order::Foreground)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    for job in &self.exports {
                        let p = job.state.lock().unwrap_or_else(|e| e.into_inner()).progress.clone();
                        let label = channel_label(&job.name, job.is_dm, job.is_forum);
                        let frac = if p.fraction.is_finite() { p.fraction.clamp(0.0, 1.0) as f32 } else { 0.0 };
                        let eta = format_eta(p.fraction, p.elapsed_secs);
                        Frame::none()
                            .fill(t.surface_high)
                            .rounding(10.0)
                            .stroke(Stroke::new(1.0_f32, super::modal_border(&t)))
                            .shadow(POPOUT_SHADOW)
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(290.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("Exporting {label}")).font(bold_font(14.0)).color(t.header_primary));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let pct = format!("{:.0}%", frac * 100.0);
                                        ui.label(RichText::new(pct).size(12.0).color(t.text_muted));
                                    });
                                });
                                ui.add_space(4.0);
                                let mut meta = format!("{} msgs · {:.0}/s", p.messages, p.msg_per_sec);
                                if p.post_total > 0 {
                                    meta.push_str(&format!(" · Post {}/{}", p.post_done.min(p.post_total), p.post_total));
                                }
                                if let Some(e) = eta {
                                    meta.push_str(" · ");
                                    meta.push_str(&e);
                                }
                                ui.label(RichText::new(meta).size(12.0).color(t.header_secondary));
                                ui.add_space(6.0);
                                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), egui::Sense::hover());
                                ui.painter().rect_filled(bar, 3.0, t.bg_tertiary);
                                if frac > 0.0 {
                                    let fill = Rect::from_min_size(bar.min, vec2(bar.width() * frac, bar.height()));
                                    ui.painter().rect_filled(fill, 3.0, t.accent);
                                }
                                ui.add_space(8.0);
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let canceling = job.cancel.is_cancelled();
                                    if Button::secondary(if canceling { "Canceling…" } else { "Cancel" })
                                        .size(Size::Sm)
                                        .enabled(!canceling)
                                        .show(ui, &t)
                                        .clicked()
                                    {
                                        job.cancel.cancel();
                                    }
                                });
                            });
                    }
                });
            });
        ctx.request_repaint_after(Duration::from_millis(250));
    }
}

/// Pages from Discord through RustCord's own HTTP client.
struct HttpSource {
    http: discord::http::Http,
    channel: Id,
}

impl PageSource for HttpSource {
    fn fetch(&self, cursor: Cursor) -> Pin<Box<dyn Future<Output = Result<Page, FetchError>> + Send + '_>> {
        Box::pin(async move {
            let (after, before) = match cursor {
                Cursor::After(a) => (Some(Id(a)), None),
                Cursor::Before(b) => (None, Some(Id(b))),
            };
            match self.http.export_page(self.channel, after, before).await {
                Ok((Value::Array(messages), was_rate_limited)) => Ok(Page { messages, was_rate_limited }),
                Ok((other, _)) => Err(FetchError::Fatal(format!("Discord answered {} instead of a page of messages", other.to_string().chars().take(200).collect::<String>()))),
                Err(e) => Err(match e.downcast_ref::<discord::http::ApiError>() {
                    Some(api) if api.status < 500 => FetchError::Fatal(format!("{e:#}")),
                    _ => FetchError::Transient(format!("{e:#}")),
                }),
            }
        })
    }
}

/// Only publish a flushed, synced export. A valid empty export may create a new file.
fn commit(out: BufWriter<NamedTempFile>, path: &Path, n: u64, cancel: &CancellationToken) -> Result<u64, ExportError> {
    let file = out.into_inner().map_err(|e| e.into_error())?;
    if file.as_file().metadata()?.len() == 0 {
        return Err(std::io::Error::other("The exporter wrote no data.").into());
    }
    file.as_file().sync_all()?;
    if cancel.is_cancelled() {
        return Err(ExportError::Canceled);
    }
    if n == 0 {
        file.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                std::io::Error::other("No messages matched. The existing file was kept.")
            } else {
                e.error
            }
        })?;
    } else {
        file.persist(path).map_err(|e| e.error)?;
    }
    Ok(n)
}

fn make_engine_opts(channel_id: u64, opts: &ExportOpts, pacer: Arc<Pacer>, newest_first: bool) -> EngineOptions {
    let speed = if opts.hyper { &HYPER } else { &PACED };
    let mut eo = EngineOptions::new(
        opts.after.unwrap_or(0),
        opts.before.unwrap_or_else(|| snowflake_from_unix_ms(chrono::Utc::now().timestamp_millis() + 1000)),
        speed.concurrency,
    );
    eo.partition_from = Some(channel_id);
    eo.direction = if newest_first { Direction::Desc } else { Direction::Asc };
    eo.start_rate = Some(speed.start_rate);
    eo.max_rate = Some(speed.max_rate);
    eo.min_rate = Some(speed.min_rate);
    eo.pacer = Some(pacer);
    eo.max_messages = opts.max_messages;
    if !opts.include_bots {
        eo.filter = Some(Box::new(|m: &Value| !m.get("author").and_then(|a| a.get("bot")).and_then(Value::as_bool).unwrap_or(false)));
    }
    eo
}

fn make_pacer(hyper: bool) -> Arc<Pacer> {
    let speed = if hyper { &HYPER } else { &PACED };
    Arc::new(Pacer::new(Some(speed.max_rate), Some(speed.start_rate), Some(speed.min_rate)))
}

fn write_channel_stream<W: Write + Send>(
    http: discord::http::Http,
    channel: Id,
    title: &str,
    opts: &ExportOpts,
    names: &ExportNames,
    pacer: Arc<Pacer>,
    out: &mut W,
    cancel: &CancellationToken,
    report: impl Fn(u64, f64) + Send + Sync,
) -> Result<u64, ExportError> {
    let newest_first = opts.newest_first && opts.max_messages.is_some();
    let header = match opts.format {
        ExportFormat::HtmlDark | ExportFormat::HtmlLight | ExportFormat::HtmlZip => render::html_header(title, &format!("Channel ID {}", channel.0), opts.format.is_dark()),
        ExportFormat::Json => render::json_channel_header(title, channel.0),
        ExportFormat::Csv => render::CSV_HEADER.to_owned(),
        ExportFormat::PlainText => render::plain_text_header(title, channel.0),
    };
    out.write_all(header.as_bytes())?;

    let fetcher = ParallelFetcher::new(make_engine_opts(channel.0, opts, pacer, newest_first), cancel.clone());
    let source = Arc::new(HttpSource { http, channel });
    let mut newest_batches: Vec<Vec<Value>> = Vec::new();
    let mut first_json = true;
    let mut emitted = 0u64;

    let write_batch = |batch: &[Value], out: &mut W, first_json: &mut bool| -> Result<(), ExportError> {
        for m in batch {
            match opts.format {
                ExportFormat::HtmlDark | ExportFormat::HtmlLight | ExportFormat::HtmlZip => {
                    out.write_all(render::render_message_html(m, names).as_bytes())?;
                }
                ExportFormat::Json => {
                    if !*first_json {
                        out.write_all(b",")?;
                    }
                    *first_json = false;
                    let s = serde_json::to_string(m).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                    out.write_all(s.as_bytes())?;
                }
                ExportFormat::Csv => {
                    out.write_all(render::render_message_csv(m, None).as_bytes())?;
                }
                ExportFormat::PlainText => {
                    out.write_all(render::render_message_txt(m, names).as_bytes())?;
                }
            }
        }
        Ok(())
    };

    let fetch = fetcher.run(source, |batch, stats| {
        emitted += batch.len() as u64;
        report(emitted, stats.fraction);
        if newest_first {
            newest_batches.push(batch);
            Ok(())
        } else {
            write_batch(&batch, out, &mut first_json)
        }
    });
    let total = tokio::runtime::Handle::current().block_on(fetch)?;

    if newest_first {
        for mut batch in newest_batches.into_iter().rev() {
            batch.reverse();
            write_batch(&batch, out, &mut first_json)?;
        }
    }
    let footer = match opts.format {
        ExportFormat::HtmlDark | ExportFormat::HtmlLight | ExportFormat::HtmlZip => render::html_footer(),
        ExportFormat::Json => "]}\n",
        ExportFormat::Csv | ExportFormat::PlainText => "",
    };
    out.write_all(footer.as_bytes())?;
    Ok(total)
}

fn discover_forum_posts(
    http: &discord::http::Http,
    forum: Id,
    include_archived: bool,
    cached: Vec<CachedPost>,
    cancel: &CancellationToken,
) -> Result<Vec<CachedPost>, ExportError> {
    let rt = tokio::runtime::Handle::current();
    let mut seen = HashSet::new();
    let mut posts = Vec::new();
    let modes: &[bool] = if include_archived { &[false, true] } else { &[false] };
    for &archived in modes {
        let mut offset = 0usize;
        loop {
            if cancel.is_cancelled() {
                return Err(ExportError::Canceled);
            }
            let val = match rt.block_on(http.forum_threads_page(forum, archived, offset)) {
                Ok(v) => v,
                // (Half a list would make an export that looks whole.)
                Err(e) => return Err(ExportError::Fetch(format!("couldn't list the posts ({e:#})"))),
            };
            let Some(arr) = val.get("threads").and_then(Value::as_array) else {
                return Err(ExportError::Fetch("Discord is still getting the list of posts ready. Try again in a moment.".into()));
            };
            if arr.is_empty() {
                break;
            }
            for t in arr {
                let Some(id) = t.get("id").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()) else { continue };
                if seen.insert(id) {
                    let title = t.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or("Untitled").to_owned();
                    posts.push(CachedPost { id, title, archived });
                }
            }
            if !val.get("has_more").and_then(Value::as_bool).unwrap_or(false) {
                break;
            }
            offset += arr.len();
        }
    }
    for c in cached {
        if seen.insert(c.id) {
            posts.push(c);
        }
    }
    Ok(posts)
}

fn run_forum(
    http: discord::http::Http,
    forum: Id,
    forum_name: &str,
    cached_posts: Vec<CachedPost>,
    opts: &ExportOpts,
    names: &ExportNames,
    out: &mut BufWriter<NamedTempFile>,
    cancel: &CancellationToken,
    state: &Arc<Mutex<JobState>>,
    repaint: Option<&egui::Context>,
    started: Instant,
) -> Result<u64, ExportError> {
    let posts = discover_forum_posts(&http, forum, opts.include_archived, cached_posts, cancel)?;
    let total_posts = posts.len();
    let pacer = make_pacer(opts.hyper);
    let mut total_msgs = 0u64;
    let mut post_metas = Vec::with_capacity(total_posts);
    enum ForumOut<'a, W: Write> {
        Zip(zip::ZipWriter<&'a mut W>),
        Plain(&'a mut W),
    }

    let mut sink = if opts.format == ExportFormat::HtmlZip {
        ForumOut::Zip(zip::ZipWriter::new(&mut *out))
    } else {
        let header = match opts.format {
            ExportFormat::HtmlDark | ExportFormat::HtmlLight => render::html_header(forum_name, &format!("Forum ID {} · {total_posts} posts", forum.0), opts.format.is_dark()),
            ExportFormat::Json => render::json_forum_header(forum_name, forum.0),
            ExportFormat::Csv => render::FORUM_CSV_HEADER.to_owned(),
            ExportFormat::PlainText => render::plain_text_header(forum_name, forum.0),
            ExportFormat::HtmlZip => unreachable!(),
        };
        out.write_all(header.as_bytes())?;
        ForumOut::Plain(&mut *out)
    };

    let mut first_json_post = true;
    for (idx, post) in posts.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(ExportError::Canceled);
        }
        let fetcher = ParallelFetcher::new(make_engine_opts(post.id, opts, pacer.clone(), false), cancel.clone());
        let source = Arc::new(HttpSource { http: http.clone(), channel: Id(post.id) });
        let mut post_buf: Vec<Value> = Vec::new();
        let base_msgs = total_msgs;

        let res = tokio::runtime::Handle::current().block_on(fetcher.run(source, |batch, stats| {
            let cur_msgs = base_msgs + post_buf.len() as u64 + batch.len() as u64;
            let elapsed = started.elapsed().as_secs_f64().max(0.1);
            let frac = if total_posts > 0 { (idx as f64 + stats.fraction.clamp(0.0, 1.0)) / total_posts as f64 } else { 1.0 };
            state.lock().unwrap_or_else(|e| e.into_inner()).progress = ExportProgress {
                messages: cur_msgs,
                fraction: frac,
                msg_per_sec: cur_msgs as f64 / elapsed,
                post_done: idx,
                post_total: total_posts,
                elapsed_secs: elapsed,
            };
            if let Some(c) = repaint {
                c.request_repaint();
            }
            post_buf.extend(batch);
            Ok(())
        }));
        let count = match res {
            Ok(n) => n,
            Err(ExportError::Canceled) => return Err(ExportError::Canceled),
            Err(e) => {
                log::warn!("chat export: skipping forum post {}: {e}", post.id);
                state.lock().unwrap_or_else(|e| e.into_inner()).skipped += 1;
                continue;
            }
        };
        total_msgs += count;

        match &mut sink {
            ForumOut::Zip(zw) => {
                let file = format!("posts/{}_{}.html", post.id, file_stem(&post.title));
                let mut html = render::html_header(&post.title, &format!("{forum_name} · Post ID {}", post.id), opts.format.is_dark());
                for m in &post_buf {
                    html.push_str(&render::render_message_html(m, names));
                }
                html.push_str(render::html_footer());
                zw.add_file(&file, html.as_bytes())?;
                post_metas.push(render::ForumPostMeta { title: post.title.clone(), file, messages: count, archived: post.archived });
            }
            ForumOut::Plain(w) => match opts.format {
                ExportFormat::HtmlDark | ExportFormat::HtmlLight => {
                    w.write_all(format!("<h2>{}</h2>\n", render::esc_html(&post.title)).as_bytes())?;
                    for m in &post_buf {
                        w.write_all(render::render_message_html(m, names).as_bytes())?;
                    }
                }
                ExportFormat::Json => {
                    if !first_json_post {
                        w.write_all(b",")?;
                    }
                    first_json_post = false;
                    let entry = serde_json::json!({ "id": post.id.to_string(), "title": post.title, "archived": post.archived, "messages": post_buf });
                    let s = serde_json::to_string(&entry).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
                    w.write_all(s.as_bytes())?;
                }
                ExportFormat::Csv => {
                    for m in &post_buf {
                        w.write_all(render::render_message_csv(m, Some((forum.0, forum_name, post.id, &post.title))).as_bytes())?;
                    }
                }
                ExportFormat::PlainText => {
                    w.write_all(format!("\n--- {} ({}) ---\n", post.title, post.id).as_bytes())?;
                    for m in &post_buf {
                        w.write_all(render::render_message_txt(m, names).as_bytes())?;
                    }
                }
                ExportFormat::HtmlZip => unreachable!(),
            },
        }
    }

    match sink {
        ForumOut::Zip(mut zw) => {
            let index = render::render_forum_index_html(forum_name, forum.0, &post_metas, opts.format.is_dark());
            zw.add_file("index.html", index.as_bytes())?;
            zw.finish()?;
        }
        ForumOut::Plain(w) => {
            let footer = match opts.format {
                ExportFormat::HtmlDark | ExportFormat::HtmlLight => render::html_footer(),
                ExportFormat::Json => "]}\n",
                ExportFormat::Csv | ExportFormat::PlainText => "",
                ExportFormat::HtmlZip => unreachable!(),
            };
            w.write_all(footer.as_bytes())?;
        }
    }
    let _ = post_metas;
    Ok(total_msgs)
}

/// Poll the exporter on a blocking thread: rendering and file writes are synchronous.
pub async fn run(http: discord::http::Http, req: ExportRequest, ctx: Option<egui::Context>) {
    let ExportRequest { channel, name, is_forum, cached_posts, names, opts, path, state, cancel } = req;
    let shared = state.clone();
    let repaint = ctx.clone();
    let worker = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(ExportError::Canceled);
        }
        let dir = path.parent().ok_or_else(|| std::io::Error::other("Missing destination directory"))?;
        let mut out = BufWriter::new(NamedTempFile::new_in(dir)?);
        let started = Instant::now();
        let n = if is_forum {
            run_forum(http, channel, &name, cached_posts, &opts, &names, &mut out, &cancel, &shared, repaint.as_ref(), started)?
        } else {
            let pacer = make_pacer(opts.hyper);
            write_channel_stream(http, channel, &name, &opts, &names, pacer, &mut out, &cancel, |msgs, frac| {
                let elapsed = started.elapsed().as_secs_f64().max(0.1);
                shared.lock().unwrap_or_else(|e| e.into_inner()).progress = ExportProgress {
                    messages: msgs,
                    fraction: frac,
                    msg_per_sec: msgs as f64 / elapsed,
                    post_done: 0,
                    post_total: 0,
                    elapsed_secs: elapsed,
                };
                if let Some(c) = &repaint {
                    c.request_repaint();
                }
            })?
        };
        commit(out, &path, n, &cancel)
    });
    let result = match worker.await {
        Ok(Ok(n)) => Ok(Some(n)),
        Ok(Err(ExportError::Canceled)) => Ok(None),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(format!("Export worker stopped: {e}")),
    };
    finish(&state, result, ctx.as_ref());
}

/// End an export: its result shows as a toast on the next UI pass.
pub fn finish(state: &Mutex<JobState>, result: Result<Option<u64>, String>, ctx: Option<&egui::Context>) {
    match &result {
        Ok(Some(n)) => log::info!("chat export: {n} messages written"),
        Ok(None) => log::info!("chat export canceled"),
        Err(e) => log::warn!("chat export failed: {e}"),
    }
    state.lock().unwrap_or_else(|e| e.into_inner()).done = Some(result);
    if let Some(c) = ctx {
        c.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_limits_and_eta() {
        let mut d = ExportDialog {
            channel: Id(1),
            name: "x".into(),
            is_dm: false,
            is_forum: false,
            format: ExportFormat::Json,
            after: Some(WhenBound { date: NaiveDate::from_ymd_opt(2026, 12, 2).unwrap(), minute: 0 }),
            before: Some(WhenBound { date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), minute: 0 }),
            limit: String::new(),
            newest_first: true,
            include_bots: true,
            include_archived: true,
            hyper: false,
            error: None,
        };
        assert!(d.options().is_err());
        d.before = Some(WhenBound { date: NaiveDate::from_ymd_opt(2026, 12, 3).unwrap(), minute: 0 });
        d.limit = "1,000".into();
        let o = d.options().unwrap();
        assert_eq!(o.max_messages, Some(1000));
        assert!(o.newest_first);
        d.limit = "0".into();
        assert!(d.options().is_err());
        d.limit = "10,000".into();
        assert_eq!(d.options().unwrap().max_messages, Some(10_000));
        d.limit = "10,001".into();
        assert!(d.options().is_err());
        d.newest_first = false;
        assert_eq!(d.options().unwrap().max_messages, Some(10_001));
        d.newest_first = true;
        d.limit.clear();
        assert!(!d.options().unwrap().newest_first);

        assert_eq!(format_eta(0.0, 5.0), None);
        assert_eq!(format_eta(0.5, 0.5), None);
        assert_eq!(format_eta(0.5, 10.0).as_deref(), Some("~10s"));
        assert_eq!(format_eta(0.25, 30.0).as_deref(), Some("~1m 30s"));
        assert_eq!(format_eta(0.5, 3660.0).as_deref(), Some("~1h 1m"));
    }

    #[test]
    fn only_completed_exports_replace_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        std::fs::write(&path, b"previous").unwrap();
        let staged = |bytes: &[u8]| {
            let mut out = BufWriter::new(NamedTempFile::new_in(dir.path()).unwrap());
            out.write_all(bytes).unwrap();
            out
        };
        let cancel = CancellationToken::new();
        assert!(commit(staged(b"[]"), &path, 0, &cancel).is_err());
        assert!(commit(staged(b""), &path, 1, &cancel).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");

        let job = ExportJob { id: 1, name: "chat".into(), is_dm: false, is_forum: false, path: path.clone(), state: Default::default(), cancel: cancel.clone() };
        let out = staged(b"partial");
        drop(job);
        assert!(matches!(commit(out, &path, 1, &cancel), Err(ExportError::Canceled)));
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let cancel = CancellationToken::new();
        commit(staged(b"[1]"), &path, 1, &cancel).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"[1]");
        let empty = dir.path().join("empty.json");
        commit(staged(b"[]"), &empty, 0, &cancel).unwrap();
        assert_eq!(std::fs::read(empty).unwrap(), b"[]");
    }

    #[test]
    fn threads_and_forums_require_readable_history() {
        use discord::model::User;
        let mut store = crate::store::Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let guild = store.upsert_guild(&serde_json::json!({
            "id": "500", "name": "Server",
            "roles": [{ "id": "500", "name": "@everyone", "permissions": "66560", "position": 0 }],
            "channels": [
                {"id": "10", "type": 15},
                {"id": "11", "type": 0, "permission_overwrites": [{"id": "500", "type": 0, "deny": "65536", "allow": "0"}]},
                {"id": "12", "type": 0, "flags": 131072},
                {"id": "13", "type": 0, "permission_overwrites": [{"id": "500", "type": 0, "deny": "1024", "allow": "0"}]}
            ]
        })).unwrap();
        store.my_roles.insert(guild, vec![]);
        let mut post = Channel { kind: channel_kind::PUBLIC_THREAD, guild_id: Some(guild), parent_id: Some(Id(10)), ..Default::default() };
        assert!(can_export(&store, &post));
        assert!(can_export_forum(&store, &store.channels[&Id(10)]));
        for id in 10..=13 {
            assert!(!can_export(&store, &store.channels[&Id(id)]));
        }
        assert!(!can_export_forum(&store, &store.channels[&Id(11)]));
        for id in 11..=14 {
            post.parent_id = Some(Id(id));
            assert!(!can_export(&store, &post));
        }
    }

    #[test]
    fn file_names() {
        assert_eq!(file_stem("general"), "general");
        assert_eq!(file_stem("💬・chat / memes"), "chat___memes");
        assert_eq!(file_stem("///"), "chat");
    }
}
