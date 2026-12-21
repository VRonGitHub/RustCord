//! Rencord's ChatExporter: the "Export Chat" dialog, and exports running in
//! the background with their progress in a card at the bottom right. The
//! fetching and writing are the `chat_export` crate's; the pages come from
//! [`discord::http::Http::export_page`], so they go out like every other
//! request (same headers, same route holds after a 429).

use super::button::{Alert, Button};
use crate::app::RustCord;
use chat_export::{ChannelInfo, Cursor, ExportError, ExportOptions, FetchError, Format, Page, PageSource, Progress};
use discord::model::{channel_kind, permissions, Channel, Id};
use eframe::egui::{self, Align2, RichText};
use rencord::plugins::chat_exporter as plugin;
use serde_json::Value;
use std::future::Future;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use tempfile::NamedTempFile;
use tokio_util::sync::CancellationToken;

// Newest-first exports buffer every selected message before reversing them.
const MAX_NEWEST: u64 = 10_000;

pub(super) fn can_export(store: &crate::store::Store, c: &Channel) -> bool {
    if c.guild_id.is_none() {
        return matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM);
    }
    if !channel_kind::is_text(c.kind) && !channel_kind::is_voice(c.kind) || store.is_hidden(c) {
        return false;
    }
    if channel_kind::is_thread(c.kind) {
        let Some(parent) = c.parent_id.and_then(|id| store.channels.get(&id)) else { return false };
        if parent.guild_id != c.guild_id || store.is_hidden(parent) {
            return false;
        }
    }
    const READ_MESSAGE_HISTORY: u64 = 1 << 16;
    const CONNECT: u64 = 1 << 20;
    let Some(perms) = store.channel_perms(c) else { return false };
    perms & READ_MESSAGE_HISTORY != 0
        && (!channel_kind::is_voice(c.kind) || perms & CONNECT != 0)
        && (c.kind != channel_kind::PRIVATE_THREAD || store.joined_threads.contains(&c.id) || perms & permissions::MANAGE_THREADS != 0)
}

/// The dialog's fields, as typed.
pub struct ExportDialog {
    channel: Id,
    name: String,
    is_dm: bool,
    format: Format,
    after: String,
    before: String,
    limit: String,
    newest_first: bool,
    include_bots: bool,
    hyper: bool,
    error: Option<String>,
}

/// An export's progress, shared with its task.
#[derive(Debug, Default)]
pub struct JobState {
    pub progress: Progress,
    /// Set when it ends: message count, Ok(None) for cancellation, or failure.
    pub done: Option<Result<Option<u64>, String>>,
}

pub struct ExportJob {
    name: String,
    is_dm: bool,
    path: PathBuf,
    state: Arc<Mutex<JobState>>,
    cancel: CancellationToken,
}

fn channel_label(name: &str, is_dm: bool) -> String {
    if is_dm { name.to_owned() } else { format!("#{name}") }
}

impl Drop for ExportJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// What the backend needs to run an export (`Command::ExportChat`).
pub struct ExportRequest {
    pub info: ChannelInfo,
    pub opts: ExportOptions,
    pub path: PathBuf,
    pub state: Arc<Mutex<JobState>>,
    pub cancel: CancellationToken,
}

fn format_of(value: &str) -> Format {
    match value {
        "HtmlLight" => Format::HtmlLight,
        "Json" => Format::Json,
        "Csv" => Format::Csv,
        "PlainText" => Format::PlainText,
        _ => Format::HtmlDark,
    }
}

/// "2026-12-01" or "2026-12-01 18:30", in local time, as a snowflake.
fn parse_when(text: &str) -> Result<Option<u64>, String> {
    use chrono::{Local, NaiveDate, NaiveDateTime, TimeZone};
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let naive = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDate::parse_from_str(text, "%Y-%m-%d").map(|d| d.and_hms_opt(0, 0, 0).expect("midnight exists")))
        .map_err(|_| format!("\"{text}\" isn't a date like 2026-12-01 or 2026-12-01 18:30"))?;
    let local = Local.from_local_datetime(&naive).earliest().ok_or_else(|| format!("{text} doesn't exist in your time zone"))?;
    let ms = local.timestamp_millis();
    let id = chat_export::snowflake_from_unix_ms(ms);
    if Id(id).timestamp_ms() as i64 != ms {
        return Err(format!("{text} is outside Discord's date range."));
    }
    Ok(Some(id))
}

/// A file name from the channel's name: letters, digits, `-` and `_` only.
fn file_stem(name: &str) -> String {
    let stem: String = name.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let stem = stem.trim_matches('_');
    if stem.is_empty() { "chat".into() } else { stem.chars().take(80).collect() }
}

impl ExportDialog {
    /// The options, or what's wrong with what was typed.
    fn options(&self) -> Result<ExportOptions, String> {
        let after = parse_when(&self.after)?;
        let before = parse_when(&self.before)?;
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
                Ok(n) if self.newest_first && n > MAX_NEWEST => return Err(format!("Choose at most {MAX_NEWEST} newest messages or uncheck newest first.")),
                Ok(n) => Some(n),
            }
        };
        Ok(ExportOptions {
            format: self.format,
            after,
            before,
            max_messages,
            include_bots: self.include_bots,
            newest_first: self.newest_first && max_messages.is_some(),
            hyper: self.hyper,
        })
    }
}

impl RustCord {
    /// "Export Chat" in a channel's or DM's menu: the dialog, with the plugin's defaults.
    pub fn open_export_dialog(&mut self, channel: Id) {
        if !self.exports.is_empty() {
            self.toast_message("An export is already running.");
            return;
        }
        let Some(entry) = self.rencord.enabled(plugin::ID) else { return };
        let s = &entry.settings;
        let is_dm = self.store.channels.get(&channel).is_some_and(|c| c.guild_id.is_none());
        self.export_dialog = Some(ExportDialog {
            channel,
            name: self.store.channel_name(channel),
            is_dm,
            format: format_of(&s.text(plugin::FORMAT)),
            after: String::new(),
            before: String::new(),
            limit: String::new(),
            newest_first: true,
            include_bots: s.bool(plugin::INCLUDE_BOTS),
            hyper: s.bool(plugin::HYPER_SPEED),
            error: None,
        });
    }

    /// The dialog and the exports' card (called every frame).
    pub fn chat_export_ui(&mut self, ctx: &egui::Context) {
        self.export_dialog_ui(ctx);
        self.export_jobs_ui(ctx);
    }

    fn export_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.export_dialog.as_mut() else { return };
        let t = self.theme.clone();
        let title = format!("Export {}", channel_label(&dialog.name, dialog.is_dm));
        let answer = Alert::new("chat_export", &title, Button::primary("Export")).show(ctx, &t, |ui| {
            let label = |text: &str| RichText::new(text).color(t.header_secondary);
            let mut edited = false;
            egui::Grid::new("chat_export_grid").num_columns(2).spacing([12.0, 10.0]).show(ui, |ui| {
                ui.label(label("Format"));
                egui::ComboBox::from_id_salt("chat_export_format").selected_text(dialog.format.label()).show_ui(ui, |ui| {
                    for f in Format::ALL {
                        edited |= ui.selectable_value(&mut dialog.format, f, f.label()).changed();
                    }
                });
                ui.end_row();
                ui.label(label("From"));
                edited |= ui.add(egui::TextEdit::singleline(&mut dialog.after).hint_text("2026-12-01 (optional)")).changed();
                ui.end_row();
                ui.label(label("Until"));
                edited |= ui.add(egui::TextEdit::singleline(&mut dialog.before).hint_text("2026-12-20 18:30 (optional)")).changed();
                ui.end_row();
                ui.label(label("Limit"));
                edited |= ui.add(egui::TextEdit::singleline(&mut dialog.limit).hint_text("All messages")).changed();
                ui.end_row();
            });
            ui.add_space(6.0);
            if !dialog.limit.trim().is_empty() {
                edited |= ui.checkbox(&mut dialog.newest_first, format!("Take the newest messages (up to {MAX_NEWEST})")).changed();
            }
            edited |= ui.checkbox(&mut dialog.include_bots, "Include bot messages").changed();
            edited |= ui.checkbox(&mut dialog.hyper, "Hyper-Speed").changed();
            if edited {
                dialog.error = None;
            }
            if dialog.hyper {
                ui.label(RichText::new("Up to 12 requests at once. Paging history this fast is what Discord's anti-spam looks for, so it can flag the account.").small().color(t.header_secondary));
            }
            if let Some(e) = &dialog.error {
                ui.add_space(4.0);
                ui.label(RichText::new(e).color(egui::Color32::from_rgb(0xf2, 0x3f, 0x43)));
            }
        });
        if answer.cancel {
            self.export_dialog = None;
            return;
        }
        if !answer.confirm {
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
        let (channel, name, is_dm) = (dialog.channel, dialog.name.clone(), dialog.is_dm);
        if !self.store.channels.get(&channel).is_some_and(|c| can_export(&self.store, c)) {
            self.export_dialog = None;
            self.toast_failure("This channel's history isn't available.");
            return;
        }
        let suggested = format!("{}.{}", file_stem(&name), opts.format.extension());
        let Some(path) = rfd::FileDialog::new().set_title(crate::i18n::tr("Export Chat")).set_file_name(suggested).save_file() else { return };
        self.export_dialog = None;
        let state = Arc::new(Mutex::new(JobState::default()));
        let cancel = CancellationToken::new();
        let command = crate::backend::Command::ExportChat(Box::new(ExportRequest {
            info: ChannelInfo { id: channel.0, name: name.clone() },
            opts,
            path: path.clone(),
            state: state.clone(),
            cancel: cancel.clone(),
        }));
        if self.backend.commands().send(command).is_err() {
            self.toast_failure("Couldn't start the export: the network thread has stopped.");
            return;
        }
        self.exports.push(ExportJob { name, is_dm, path, state, cancel });
    }

    /// One progress card at the bottom right; a toast when it ends.
    fn export_jobs_ui(&mut self, ctx: &egui::Context) {
        let mut finished = Vec::new();
        self.exports.retain(|job| {
            let done = job.state.lock().unwrap_or_else(|e| e.into_inner()).done.take();
            if let Some(result) = done {
                finished.push((job.name.clone(), job.is_dm, job.path.clone(), result));
                false
            } else {
                true
            }
        });
        for (name, is_dm, path, result) in finished {
            let label = channel_label(&name, is_dm);
            match result {
                Ok(Some(n)) => self.toast_success(format!("Exported {n} messages from {label} to {}", path.display())),
                Ok(None) => self.toast_message(format!("Export of {label} canceled")),
                Err(e) => self.toast_failure(format!("Export of {label} failed: {e}")),
            }
        }
        let Some(job) = self.exports.first() else { return };
        let p = job.state.lock().unwrap_or_else(|e| e.into_inner()).progress.clone();
        let t = self.theme.clone();
        let label = channel_label(&job.name, job.is_dm);
        let frac = if p.fraction.is_finite() { (p.fraction as f32).clamp(0.0, 1.0) } else { 0.0 };
        egui::Area::new(egui::Id::new("chat_export_jobs")).anchor(Align2::RIGHT_BOTTOM, [-16.0, -16.0]).order(egui::Order::Foreground).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).fill(t.bg_floating).show(ui, |ui| {
                ui.set_width(300.0);
                ui.label(RichText::new(format!("Exporting {label}")).strong().color(t.header_primary));
                ui.label(RichText::new(format!("{} messages · {:.0}/s · {} requests", p.messages, p.msg_per_sec, p.requests)).color(t.header_secondary));
                ui.add(egui::ProgressBar::new(frac).show_percentage());
                let canceling = job.cancel.is_cancelled();
                if Button::secondary(if canceling { "Canceling…" } else { "Cancel" }).size(super::button::Size::Sm).enabled(!canceling).show(ui, &t).clicked() {
                    job.cancel.cancel();
                }
            });
        });
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
}

/// Pages from Discord through RustCord's own client.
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
                    // Discord said no (no access, unknown channel): asking again won't help.
                    Some(api) if api.status < 500 => FetchError::Fatal(format!("{e:#}")),
                    // Its servers failing, the connection dropping, or 429s it kept sending.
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

/// Poll the exporter on a blocking thread: rendering and file writes are synchronous.
pub async fn run(http: discord::http::Http, req: ExportRequest, ctx: Option<egui::Context>) {
    let ExportRequest { info, opts, path, state, cancel } = req;
    let shared = state.clone();
    let repaint = ctx.clone();
    let worker = tokio::task::spawn_blocking(move || {
        if cancel.is_cancelled() {
            return Err(ExportError::Canceled);
        }
        let dir = path.parent().ok_or_else(|| std::io::Error::other("Missing destination directory"))?;
        let mut out = BufWriter::new(NamedTempFile::new_in(dir)?);
        let source = Arc::new(HttpSource { http, channel: Id(info.id) });
        let export = chat_export::export(&info, &opts, source, &mut out, cancel.clone(), |p| {
            shared.lock().unwrap_or_else(|e| e.into_inner()).progress = p;
            if let Some(c) = &repaint {
                c.request_repaint();
            }
        });
        let n = tokio::runtime::Handle::current().block_on(export)?;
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

/// End an export: its result shows in its progress box.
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
    use std::io::Write;

    #[test]
    fn dates_and_limits() {
        assert_eq!(parse_when("  "), Ok(None));
        assert!(parse_when("2026-12-01").unwrap().is_some());
        assert!(parse_when("2026-12-01 18:30").unwrap().is_some());
        assert!(parse_when("2026-12-01").unwrap() < parse_when("2026-12-01 00:01").unwrap());
        assert!(parse_when("yesterday").is_err());
        assert!(parse_when("2014-12-01").is_err());
        assert!(parse_when("2155-01-01").is_err());
        let mut d = ExportDialog { channel: Id(1), name: "x".into(), is_dm: false, format: Format::Json, after: "2026-12-02".into(), before: "2026-12-01".into(), limit: String::new(), newest_first: true, include_bots: true, hyper: false, error: None };
        assert!(d.options().is_err());
        d.before = "2026-12-03".into();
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
    }

    #[test]
    fn only_completed_exports_replace_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.json");
        std::fs::write(&path, b"previous").unwrap();
        let staged = |bytes: &[u8]| {
            let mut out = std::io::BufWriter::new(tempfile::NamedTempFile::new_in(dir.path()).unwrap());
            out.write_all(bytes).unwrap();
            out
        };
        let cancel = CancellationToken::new();
        assert!(commit(staged(b"[]"), &path, 0, &cancel).is_err());
        assert!(commit(staged(b""), &path, 1, &cancel).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");

        let job = ExportJob { name: "chat".into(), is_dm: false, path: path.clone(), state: Default::default(), cancel: cancel.clone() };
        let out = staged(b"partial");
        drop(job);
        assert!(matches!(commit(out, &path, 1, &cancel), Err(chat_export::ExportError::Canceled)));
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
    fn threads_require_readable_history_in_the_parent() {
        use discord::model::{Channel, User, channel_kind};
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
        for id in 10..=13 {
            assert!(!can_export(&store, &store.channels[&Id(id)]));
        }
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
