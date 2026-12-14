//! Sandboxed QuickJS runtime for external JS/TS plugins.
//!
//! Format support, mirroring what Illegalcord (a Vencord/Equicord fork)
//! accepts, mapped onto Rencord's native hooks:
//!
//! | Illegalcord format | Here |
//! |---|---|
//! | Vencord/Equicord/Illegalcord `definePlugin({...})` (`.ts`/`.tsx`/`.js`, single file or folder `index.*`, incl. scoped `name.desktop.ts`) | Executed: `onBeforeMessageSend`/`onBeforeMessageEdit`, `flux` `MESSAGE_CREATE`/`MESSAGE_UPDATE`/`MESSAGE_DELETE`, `start`/`stop`, `definePluginSettings` settings, `dependencies`, `required`, `enabledByDefault`, `commands` (recorded) |
//! | BetterDiscord `.plugin.js` (`module.exports = class …`, `BdApi`) | Executed: `start`/`stop`, `BdApi.Data` (in-memory), other `BdApi` surfaces stubbed; `getName`/`getAuthor`/`getVersion`/`getDescription` metadata |
//! | Declarative JSON (`plugin.json` / `*.rencord.json`) | [`crate::external::DeclarativePlugin`] (fully native) |
//! | CSS themes (`.css`, BD `@meta`) | The Themes tab (local `.css` path), via [`crate::theme`] |
//! | Folder extras: `native.ts` (desktop IPC), `style.css` (`managedStyle`) | Detected and reported as unsupported notes |
//!
//! What cannot run, because RustCord is not Discord's web app: webpack
//! `patches`, React rendering, DOM access and Discord module lookups
//! (`@webpack/common`, stores). Those APIs are stubbed so a plugin loads and
//! its message/settings hooks still run, and the gaps are listed in the
//! plugin's `Partial` compatibility notes. A file that still does not parse
//! after the TS→JS transform (JSX, exotic types) falls back to a
//! non-runnable preview entry with the same metadata.
//!
//! The sandbox: QuickJS with a memory limit and a wall-clock interrupt
//! deadline per evaluation, no filesystem/network/timers (`setTimeout` and
//! `fetch` are no-ops), and hooks cross the boundary as JSON strings only.

use crate::external::{detect_script_source, extract_authors, jsdoc_tag};
use crate::{
    ActionOutcome, CommandOutcome, CompatStatus, Cx, DeleteAction, MessageAction, Plugin,
    PluginMeta, PluginSource, SettingDef, SettingValue,
};
use discord::model::{Id, Message, OutgoingMessage};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long one hook may run in JS before QuickJS interrupts it.
const HOOK_BUDGET: Duration = Duration::from_millis(100);
/// How long a plugin file may take to evaluate at load.
const LOAD_BUDGET: Duration = Duration::from_millis(500);
/// Biggest script accepted (a plugin is text hooks, not a bundle).
const MAX_SCRIPT_BYTES: usize = 2 * 1024 * 1024;
/// QuickJS heap per plugin.
const MEM_LIMIT: usize = 32 * 1024 * 1024;

#[allow(dead_code)] // runtime is kept alive for the context; never read directly
struct Inner {
    runtime: rquickjs::Runtime,
    context: rquickjs::Context,
}

pub struct ScriptPlugin {
    meta: PluginMeta,
    settings: Vec<SettingDef>,
    inner: Mutex<Inner>,
    deadline: Arc<Mutex<Instant>>,
    logs: Mutex<Vec<String>>,
}

// SAFETY: rquickjs `Context` is `!Send` (Rc-owned), so it cannot cross
// threads. `Inner` is only ever touched through the `Mutex` above, and all
// `Plugin` calls happen on the thread that owns `Rencord` (the app's UI
// thread, which holds every plugin for the process lifetime). The mutex
// serializes even `&self` hooks, so no concurrent or cross-thread use of
// the QuickJS context can occur.
unsafe impl Send for ScriptPlugin {}

impl ScriptPlugin {
    /// Load and evaluate one JS/TS/BetterDiscord plugin file. `Err` only when
    /// the file cannot run at all (parse failure, timeout, no plugin found);
    /// the caller falls back to a metadata preview entry for those.
    pub fn load(raw: &str, filename: &str, path: &Path) -> Result<Self, String> {
        if raw.len() > MAX_SCRIPT_BYTES {
            return Err("plugin file is over 2 MB".into());
        }
        let deadline = Arc::new(Mutex::new(Instant::now() + LOAD_BUDGET));
        let runtime = rquickjs::Runtime::new().map_err(|e| e.to_string())?;
        {
            let d = deadline.clone();
            runtime.set_interrupt_handler(Some(Box::new(move || {
                d.lock().map(|t| Instant::now() > *t).unwrap_or(false)
            })));
        }
        runtime.set_memory_limit(MEM_LIMIT);
        let context = rquickjs::Context::full(&runtime).map_err(|e| e.to_string())?;
        let plugin = Self {
            meta: PluginMeta {
                id: Cow::Borrowed(""),
                name: Cow::Borrowed(""),
                description: Cow::Borrowed(""),
                authors: Vec::new(),
                vencord_equivalent: None,
                default_enabled: false,
                source: PluginSource::User,
                version: None,
                tags: Vec::new(),
                compat: CompatStatus::Full,
                commands: Vec::new(),
                required: false,
                dependencies: Vec::new(),
            },
            settings: Vec::new(),
            inner: Mutex::new(Inner { runtime, context }),
            deadline,
            logs: Mutex::new(Vec::new()),
        };
        plugin.eval(&PRELUDE, LOAD_BUDGET)?;
        let js = transform_script(raw);
        plugin.eval(&js, LOAD_BUDGET)?;
        let info: Value = serde_json::from_str(&plugin.eval(EXTRACT_INFO, LOAD_BUDGET)?)
            .map_err(|e| format!("plugin metadata unreadable: {e}"))?;
        if info.get("found").and_then(Value::as_bool) != Some(true) {
            return Err("no definePlugin() or module.exports plugin found".into());
        }

        let source = detect_script_source(raw, filename);
        let fallback_name = fallback_name(filename, path);
        let name = info_str(&info, "name")
            .filter(|s| !s.is_empty())
            .or_else(|| jsdoc_tag(raw, "name"))
            .unwrap_or_else(|| fallback_name.clone());
        let description = info_str(&info, "description")
            .filter(|s| !s.is_empty())
            .or_else(|| jsdoc_tag(raw, "description"))
            .unwrap_or_else(|| format!("{} plugin.", source.label()));
        let version = info_str(&info, "version").or_else(|| jsdoc_tag(raw, "version"));
        let mut authors: Vec<Cow<'static, str>> = info
            .get("authors")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| Cow::Owned(s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        authors.retain(|a| !a.is_empty() && a != "[object Object]");
        if authors.is_empty() {
            authors = extract_authors(raw);
        }
        let tags: Vec<Cow<'static, str>> = info
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| Cow::Owned(s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let commands: Vec<Cow<'static, str>> = info
            .get("commands")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| Cow::Owned(s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let dependencies: Vec<Cow<'static, str>> = info
            .get("dependencies")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| Cow::Owned(s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let (settings, skipped_settings) = convert_settings(info.get("settingsDef"));
        let mut notes: Vec<String> = Vec::new();
        let patches = info.get("patches").and_then(Value::as_u64).unwrap_or(0);
        if patches > 0 {
            notes.push("webpack patches are ignored (RustCord has no Discord web bundle)".into());
        }
        for needle_note in unsupported_notes(raw) {
            notes.push(needle_note);
        }
        let flux_keys: Vec<String> = info
            .get("fluxKeys")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let unmapped_flux: Vec<&str> = flux_keys
            .iter()
            .map(String::as_str)
            .filter(|k| !matches!(*k, "MESSAGE_CREATE" | "MESSAGE_UPDATE" | "MESSAGE_DELETE"))
            .collect();
        if !unmapped_flux.is_empty() {
            notes.push(format!("flux events not mapped: {}", unmapped_flux.join(", ")));
        }
        let exec_commands: Vec<String> = info
            .get("executableCommands")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default();
        let unmapped_commands: Vec<&str> = commands
            .iter()
            .map(Cow::as_ref)
            .filter(|c| !exec_commands.iter().any(|ec| ec == *c))
            .collect();
        if !unmapped_commands.is_empty() {
            notes.push(format!(
                "commands are recorded, not dispatched: {}",
                unmapped_commands.join(", ")
            ));
        }
        if skipped_settings > 0 {
            notes.push(format!("{skipped_settings} custom/component setting(s) not shown"));
        }
        if let Some(dir) = path.parent() {
            if dir.join("style.css").is_file() {
                notes.push("style.css is not applied (no CSS engine)".into());
            }
            if dir.join("native.ts").is_file() || dir.join("native.js").is_file() {
                notes.push("native.ts desktop IPC is unsupported".into());
            }
        }

        let out = Self {
            meta: PluginMeta {
                id: Cow::Owned(name.clone()),
                name: Cow::Owned(name),
                description: Cow::Owned(description),
                authors,
                vencord_equivalent: None,
                default_enabled: info.get("enabledByDefault").and_then(Value::as_bool).unwrap_or(false),
                source,
                version: version.map(Cow::Owned),
                tags,
                compat: if notes.is_empty() {
                    CompatStatus::Full
                } else {
                    CompatStatus::Partial(notes)
                },
                commands,
                required: info.get("required").and_then(Value::as_bool).unwrap_or(false),
                dependencies,
            },
            settings,
            inner: plugin.inner,
            deadline: plugin.deadline,
            logs: plugin.logs,
        };
        out.drain_logs();
        Ok(out)
    }

    /// Evaluate statements; the result is `globalThis.__evalOut` when the
    /// code sets it (dispatch/extraction do), else an empty string.
    fn eval(&self, code: &str, budget: Duration) -> Result<String, String> {
        if let Ok(mut d) = self.deadline.lock() {
            *d = Instant::now() + budget;
        }
        let inner = self.inner.lock().map_err(|_| "plugin runtime poisoned".to_string())?;
        let out = inner.context.with(|ctx| {
            ctx.eval::<rquickjs::Value, _>("globalThis.__evalOut = null;")?;
            ctx.eval::<rquickjs::Value, _>(code)?;
            let v: rquickjs::Value = ctx.eval("globalThis.__evalOut")?;
            Ok::<String, rquickjs::Error>(
                v.as_string()
                    .and_then(|s| s.to_string().ok())
                    .unwrap_or_default(),
            )
        });
        match out {
            Ok(s) => Ok(s),
            Err(e) => Err(e.to_string()),
        }
    }

    fn push_log(&self, line: String) {
        if let Ok(mut logs) = self.logs.lock() {
            logs.push(line);
            if logs.len() > 50 {
                let drop_n = logs.len() - 50;
                logs.drain(0..drop_n);
            }
        }
    }

    /// Drain JS `console.*` / toast lines into `self.logs` (capped at 50).
    fn drain_logs(&self) {
        if let Ok(s) = self.eval("globalThis.__evalOut = JSON.stringify(globalThis.__logs.splice(0, 50));", HOOK_BUDGET) {
            if let Ok(Value::Array(lines)) = serde_json::from_str::<Value>(&s) {
                for line in lines.iter().filter_map(Value::as_str) {
                    log::debug!("plugin js: {line}");
                    self.push_log(line.to_string());
                }
            }
        }
    }

    fn settings_json(&self, cx: &Cx) -> Value {
        let mut obj = serde_json::Map::new();
        for def in &self.settings {
            let v = cx.settings.get(def.key.as_ref());
            obj.insert(
                def.key.to_string(),
                match v {
                    SettingValue::Bool(b) => json!(b),
                    SettingValue::Number(n) => json!(n),
                    SettingValue::Text(t) => json!(t),
                },
            );
        }
        json!(obj)
    }

    /// Run one dispatch through the JS wrapper; `{}` on any JS error (the
    /// hook then behaves as if the plugin had not spoken).
    fn dispatch(&self, cx: &Cx, hook: &str, payload: &Value) -> Value {
        let code = format!(
            "globalThis.__hostSettings = {};\nglobalThis.__hostPayload = {};\nglobalThis.__evalOut = globalThis.__rencordDispatch({});",
            json_string(&self.settings_json(cx).to_string()),
            json_string(&payload.to_string()),
            json_string(hook),
        );
        match self.eval(&code, HOOK_BUDGET) {
            Ok(s) => {
                self.drain_logs();
                serde_json::from_str(&s).unwrap_or_else(|_| json!({}))
            }
            Err(e) => {
                log::warn!("plugin {} hook {hook}: {e}", self.meta.name);
                self.push_log(format!("[error] {hook}: {e}"));
                json!({})
            }
        }
    }
}

impl Plugin for ScriptPlugin {
    fn meta(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn settings(&self) -> Vec<SettingDef> {
        self.settings.clone()
    }

    fn start(&mut self, cx: &Cx) {
        self.dispatch(cx, "start", &json!({}));
    }

    fn stop(&mut self, cx: &Cx) {
        self.dispatch(cx, "stop", &json!({}));
    }

    fn before_send(&mut self, cx: &Cx, msg: &mut OutgoingMessage) -> bool {
        let out = self.dispatch(
            cx,
            "before_send",
            &json!({ "content": msg.content, "channelId": msg.channel_id.0.to_string() }),
        );
        if out.get("cancel").and_then(Value::as_bool) == Some(true) {
            return false;
        }
        if let Some(content) = out.get("content").and_then(Value::as_str) {
            msg.content = content.to_string();
        }
        true
    }

    fn before_edit(&mut self, cx: &Cx, channel: Id, content: &mut String) -> bool {
        let out = self.dispatch(
            cx,
            "before_edit",
            &json!({ "content": *content, "channelId": channel.0.to_string(), "messageId": "" }),
        );
        if out.get("cancel").and_then(Value::as_bool) == Some(true) {
            return false;
        }
        if let Some(c) = out.get("content").and_then(Value::as_str) {
            *content = c.to_string();
        }
        true
    }

    fn message_create(&mut self, cx: &Cx, msg: &mut Message) {
        let out = self.dispatch(cx, "message_create", &json!({ "message": discord_message(msg) }));
        if let Some(content) = out.get("content").and_then(Value::as_str) {
            msg.content = content.to_string();
        }
    }

    fn message_update(&mut self, cx: &Cx, old: &Message, new: &mut Message) {
        let out = self.dispatch(
            cx,
            "message_update",
            &json!({ "oldMessage": discord_message(old), "newMessage": discord_message(new) }),
        );
        if let Some(content) = out.get("content").and_then(Value::as_str) {
            new.content = content.to_string();
        }
    }

    fn message_delete(&mut self, cx: &Cx, msg: &mut Message) -> DeleteAction {
        let out = self.dispatch(cx, "message_delete", &json!({ "message": discord_message(msg) }));
        if out.get("keep").and_then(Value::as_bool) == Some(true) {
            msg.meta.deleted = true;
            DeleteAction::Keep
        } else {
            DeleteAction::Remove
        }
    }

    fn typing(&mut self, cx: &Cx, channel: Id) -> bool {
        let out = self.dispatch(cx, "typing", &json!({ "channelId": channel.0.to_string() }));
        out.get("allow").and_then(Value::as_bool).unwrap_or(true)
    }

    fn reply_mention(&mut self, cx: &Cx, channel: Id, author: Id) -> bool {
        let out = self.dispatch(
            cx,
            "reply_mention",
            &json!({ "channelId": channel.0.to_string(), "authorId": author.0.to_string() }),
        );
        out.get("ping").and_then(Value::as_bool).unwrap_or(true)
    }

    fn message_actions(&self, cx: &Cx, msg: &Message) -> Vec<MessageAction> {
        let out = self.dispatch(cx, "message_actions", &json!({ "message": discord_message(msg) }));
        out.get("actions")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| {
                        Some(MessageAction::new(
                            v.get("id")?.as_str()?.to_string(),
                            v.get("label")?.as_str()?.to_string(),
                            v.get("danger").and_then(Value::as_bool).unwrap_or(false),
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn run_message_action(&mut self, cx: &Cx, action: &str, msg: &mut Message) -> ActionOutcome {
        let out = self.dispatch(
            cx,
            "run_message_action",
            &json!({ "action": action, "message": discord_message(msg) }),
        );
        match out.get("url").and_then(Value::as_str) {
            Some(url) if url.starts_with("https://") => ActionOutcome::OpenUrl(url.to_string()),
            _ => ActionOutcome::Nothing,
        }
    }

    fn run_command(&mut self, cx: &Cx, name: &str, args: &str, channel: Id) -> CommandOutcome {
        let out = self.dispatch(
            cx,
            "command",
            &json!({ "name": name, "args": args, "channelId": channel.0.to_string() }),
        );
        if let Some(text) = out.get("send").and_then(Value::as_str) {
            return CommandOutcome::Send(text.to_string());
        }
        if let Some(msg) = out.get("notice").and_then(Value::as_str) {
            return CommandOutcome::Notice(msg.to_string());
        }
        CommandOutcome::NotHandled
    }

    fn recent_logs(&self) -> Vec<String> {
        self.logs.lock().map(|l| l.clone()).unwrap_or_default()
    }

    fn clear_logs(&mut self) {
        if let Ok(mut logs) = self.logs.lock() {
            logs.clear();
        }
    }

    fn snapshot_data(&self) -> Option<BTreeMap<String, Value>> {
        let s = self
            .eval("globalThis.__evalOut = JSON.stringify(globalThis.__bdData || {});", HOOK_BUDGET)
            .ok()?;
        let map: BTreeMap<String, Value> = serde_json::from_str(&s).ok()?;
        (!map.is_empty()).then_some(map)
    }

    fn restore_data(&mut self, data: &BTreeMap<String, Value>) {
        if let Ok(json) = serde_json::to_string(data) {
            let code = format!(
                "try {{ globalThis.__bdData = JSON.parse({}); globalThis.__bdDirty = false; }} catch (e) {{}}",
                json_string(&json)
            );
            let _ = self.eval(&code, HOOK_BUDGET);
        }
    }

    fn take_data_dirty(&mut self) -> bool {
        self.eval(
            "globalThis.__evalOut = globalThis.__bdDirty ? '1' : ''; globalThis.__bdDirty = false;",
            HOOK_BUDGET,
        )
        .is_ok_and(|s| s == "1")
    }
}

fn info_str(info: &Value, key: &str) -> Option<String> {
    info.get(key).and_then(Value::as_str).map(str::to_string)
}

fn json_string(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

fn fallback_name(filename: &str, path: &Path) -> String {
    let stem = filename
        .strip_suffix(".plugin.js")
        .or_else(|| filename.strip_suffix(".tsx"))
        .or_else(|| filename.strip_suffix(".ts"))
        .or_else(|| filename.strip_suffix(".jsx"))
        .or_else(|| filename.strip_suffix(".mjs"))
        .or_else(|| filename.strip_suffix(".cjs"))
        .or_else(|| filename.strip_suffix(".js"))
        .unwrap_or(filename);
    // Scoped folder/file names (Illegalcord `name.desktop.ts`): the base name.
    let stem = stem.split('.').next().unwrap_or(stem);
    if stem.starts_with("index") {
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or(stem)
            .split('.')
            .next()
            .unwrap_or(stem)
            .to_string()
    } else {
        stem.to_string()
    }
}

/// A Discord-client-shaped message object (camelCase ids as strings), the
/// subset flux handlers and message hooks read.
fn discord_message(msg: &Message) -> Value {
    json!({
        "id": msg.id.0.to_string(),
        "channelId": msg.channel_id.0.to_string(),
        "guildId": msg.guild_id.map(|g| g.0.to_string()),
        "content": msg.content,
        "timestamp": msg.timestamp,
        "editedTimestamp": msg.edited_timestamp,
        "author": {
            "id": msg.author.id.0.to_string(),
            "username": msg.author.username,
            "bot": msg.author.bot,
        },
        "attachments": msg.attachments.iter().map(|a| json!({
            "id": a.id.0.to_string(),
            "filename": a.filename,
            "url": a.url,
            "size": a.size,
            "contentType": a.content_type,
            "width": a.width,
            "height": a.height,
        })).collect::<Vec<_>>(),
        "mentions": msg.mentions.iter().map(|u| json!({
            "id": u.id.0.to_string(),
            "username": u.username,
        })).collect::<Vec<_>>(),
        "pinned": msg.pinned,
        "type": msg.kind,
        "flags": msg.flags,
        "mentionEveryone": msg.mention_everyone,
    })
}

/// Vencord `definePluginSettings` definition → Rencord setting defs.
/// Returns (defs, skipped-count for COMPONENT/CUSTOM settings).
fn convert_settings(def: Option<&Value>) -> (Vec<SettingDef>, usize) {
    let Some(obj) = def.and_then(Value::as_object) else {
        return (Vec::new(), 0);
    };
    let mut out = Vec::new();
    let mut skipped = 0usize;
    for (key, v) in obj {
        let key = key.clone();
        let ty = v.get("type").and_then(Value::as_u64).unwrap_or(0);
        let description = v.get("description").and_then(Value::as_str).unwrap_or("").to_string();
        let label = v
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| key.clone());
        let def = match ty {
            3 => SettingDef::bool_dyn(key, label, description, v.get("default").and_then(Value::as_bool).unwrap_or(false)),
            1 | 5 => {
                let min = v.get("min").and_then(Value::as_f64).unwrap_or(0.0);
                let max = v.get("max").and_then(Value::as_f64).unwrap_or(100.0).max(min);
                let d = v.get("default").and_then(Value::as_f64).unwrap_or(min).clamp(min, max);
                SettingDef::number_dyn(key, label, description, d, min, max)
            }
            4 => {
                let options: Vec<(String, String)> = v
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|o| match o {
                                Value::Object(m) => {
                                    let val = m.get("value").and_then(Value::as_str)?.to_string();
                                    let lab = m.get("label").and_then(Value::as_str).unwrap_or(&val).to_string();
                                    Some((val, lab))
                                }
                                Value::String(s) => Some((s.clone(), s.clone())),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                SettingDef::select_dyn(key, label, description, v.get("default").and_then(Value::as_str).map(str::to_string).unwrap_or_default(), options)
            }
            6 | 7 => {
                skipped += 1;
                continue;
            }
            _ => SettingDef::text_dyn(
                key,
                label,
                description,
                v.get("default").and_then(Value::as_str).map(str::to_string).unwrap_or_default(),
                v.get("placeholder").and_then(Value::as_str).map(str::to_string).unwrap_or_default(),
                v.get("multiline").and_then(Value::as_bool).unwrap_or(false),
            ),
        };
        out.push(def);
    }
    (out, skipped)
}

/// APIs a plugin reaches for that the prelude only stubs (same list the
/// Phase-1 inspector reported), as `Partial` notes.
fn unsupported_notes(src: &str) -> Vec<String> {
    let mut notes = Vec::new();
    for (needle, label) in [
        ("@webpack/common", "Discord webpack modules"),
        ("BdApi.Patcher", "BetterDiscord Patcher"),
        ("document.", "DOM access"),
        ("window.", "window global"),
        ("React.createElement", "React UI"),
        ("FluxDispatcher.waitFor", "FluxDispatcher.waitFor"),
    ] {
        if src.contains(needle) {
            notes.push(format!("uses {label}: stubbed, may be a no-op"));
        }
    }
    notes
}

// ---- TS → JS transform -------------------------------------------------------
//
// Best-effort, for the shapes Illegalcord/Vencord/BetterDiscord plugins are
// written in. Anything it cannot handle stays in the source and fails the
// QuickJS parse, which the caller turns into a preview entry — never a
// silently half-transformed plugin.

pub fn transform_script(src: &str) -> String {
    let mut s = src.strip_prefix('\u{feff}').unwrap_or(src).to_string();
    // Decorator lines, `interface`/`type`/`enum` declarations.
    s = regex::Regex::new(r"(?m)^[ \t]*@[\w.]+(?:\([^)]*\))?[ \t]*\n").unwrap().replace_all(&s, "").into_owned();
    s = regex::Regex::new(r"(?s)(?:^|\n)[ \t]*(?:export[ \t]+)?interface[ \t]+[\w<> ,]+(?:extends[ \t]+[\w<> ,]+)?[ \t]*(?:\{[^{}]*\}|\{.*?\n\})").unwrap().replace_all(&s, "\n").into_owned();
    s = regex::Regex::new(r"(?s)(?:^|\n)[ \t]*(?:export[ \t]+)?(?:const[ \t]+)?enum[ \t]+\w+[ \t]*\{.*?\n\}").unwrap().replace_all(&s, "\n").into_owned();
    s = regex::Regex::new(r"(?s)(?:^|\n)[ \t]*(?:export[ \t]+)?type[ \t]+\w+(?:<[^>]*>)?[ \t]*=[^;]*;").unwrap().replace_all(&s, "\n").into_owned();
    // Imports (single- and multi-line, side-effect, default+named, and `import type`).
    s = regex::Regex::new(r#"(?s)(?:^|\n)[ \t]*import[ \t]+(?:type[ \t]+)?(?:[\w$]+[ \t]*,[ \t]*)?(?:\{.*?\}|[\w$*,\s]+?)[ \t]+from[ \t]+["'][^"']*["'];?"#).unwrap().replace_all(&s, "\n").into_owned();
    s = regex::Regex::new(r#"(?m)^[ \t]*import[ \t]+["'][^"']*["'];?[ \t]*$"#).unwrap().replace_all(&s, "").into_owned();
    // Exports.
    s = regex::Regex::new(r"(?m)^([ \t]*)export[ \t]+default[ \t]+").unwrap().replace_all(&s, "${1}globalThis.__def = ").into_owned();
    s = regex::Regex::new(r"(?s)(?:^|\n)[ \t]*export[ \t]+\{.*?\};?").unwrap().replace_all(&s, "\n").into_owned();
    s = regex::Regex::new(r"(?m)^([ \t]*)export[ \t]+").unwrap().replace_all(&s, "$1").into_owned();
    // Generics on the calls plugins make, `as` casts, `satisfies`, annotations.
    s = regex::Regex::new(r"\b(definePlugin|definePluginSettings)<[^<>]*>\s*\(").unwrap().replace_all(&s, "$1(").into_owned();
    for _ in 0..3 {
        let before = s.clone();
        s = regex::Regex::new(r"[ \t]+as[ \t]+(?:const\b|readonly\b|[A-Z][\w$]*(?:<[^<>]*>)?(?:\[\])?(?:[ \t]*\|[ \t]*[A-Za-z_$][\w$<>| ]*?)?)([\s,;\)\]\}])").unwrap().replace_all(&s, "$1").into_owned();
        s = regex::Regex::new(r"[ \t]+satisfies[ \t]+[A-Za-z_$][\w$<>| ]*?([\s,;\)\]\}])").unwrap().replace_all(&s, "$1").into_owned();
        if s == before {
            break;
        }
    }
    // Parameter annotations: `(x: T, y?: U)`, `(x: T) =>`, `(x: T = d)`.
    // (Looped: a match consumes its trailing comma, hiding the next param.)
    for _ in 0..4 {
        let before = s.clone();
        s = regex::Regex::new(r"([(,][ \t]*)([A-Za-z_$][\w$]*)\??[ \t]*:(?:[ \t]*\{[^{}]*\}|[ \t]*[A-Za-z_$][\w$]*(?:<[^<>]*>)?(?:\[\])?(?:[ \t]*\|[ \t]*[A-Za-z_$][\w$<>| ]*?)?)([ \t]*[,)=])").unwrap().replace_all(&s, "$1$2$3").into_owned();
        if s == before {
            break;
        }
    }
    // Return types: `) : T {` / `) : Promise<T> {`.
    s = regex::Regex::new(r"\)[ \t]*:[ \t]*[A-Za-z_$][\w$]*(?:<[^<>]*>)?(?:\[\])?([ \t]*\{)").unwrap().replace_all(&s, ")$1").into_owned();
    // Variable annotations: `const x: T =`, `let x: T;`.
    s = regex::Regex::new(r"\b(const|let|var)([ \t]+[A-Za-z_$][\w$]*)[ \t]*:(?:[ \t]*\{[^{}]*\}|[ \t]*[A-Za-z_$][\w$]*(?:<[^<>]*>)?(?:\[\])?(?:[ \t]*\|[ \t]*[A-Za-z_$][\w$<>| ]*?)?)([ \t]*[=;])").unwrap().replace_all(&s, "$1$2$3").into_owned();
    s
}

// ---- Prelude + dispatch (plain JS, ES2020 as QuickJS supports) ---------------

const PRELUDE: &str = r##"
globalThis.__def = null;
globalThis.__instance = null;
globalThis.__settingsDef = null;
globalThis.__settingsObj = null;
globalThis.__bdData = {};
globalThis.__bdDirty = false;
globalThis.__logs = [];
globalThis.__lastActions = {};
const __fluxSubs = {};
function __logWith(prefix, args) {
  try {
    const msg = Array.prototype.map.call(args, function(a) { return typeof a === "object" && a !== null ? JSON.stringify(a) : String(a); }).join(" ");
    globalThis.__logs.push(prefix ? (prefix + " " + msg) : msg);
    if (globalThis.__logs.length > 50) globalThis.__logs.splice(0, globalThis.__logs.length - 50);
  } catch (e) {}
}
function __log() { __logWith("[log]", arguments); }
function __warn() { __logWith("[warn]", arguments); }
function __err() { __logWith("[error]", arguments); }
globalThis.console = { log: __log, info: __log, warn: __warn, error: __err, debug: __log };
globalThis.setTimeout = function() { return 0; };
globalThis.setInterval = function() { return 0; };
globalThis.clearTimeout = function() {};
globalThis.clearInterval = function() {};
globalThis.fetch = function() { return Promise.resolve({ ok: false, status: 0, json: function() { return Promise.resolve({}); }, text: function() { return Promise.resolve(""); } }); };
globalThis.localStorage = { getItem: function() { return null; }, setItem: function() {}, removeItem: function() {} };
globalThis.location = { href: "", pathname: "/" };
globalThis.navigator = { userAgent: "RustCord" };
// Permissive stub: any property reads as itself, any call returns itself,
// `new` gives a plain object. Keeps Discord-module/DOM lookups from throwing
// at load; the plugin's own logic must not depend on the values.
function __makeAny() {
  const f = function() { return __any; };
  return new Proxy(f, {
    get: function(t, p) {
      if (p === Symbol.toPrimitive) return function() { return 0; };
      if (p === "then") return undefined;
      if (p === "length") return 0;
      return __any;
    },
    apply: function() { return __any; },
    construct: function() { return {}; }
  });
}
const __any = __makeAny();
for (const __name of ["MessageStore", "ChannelStore", "UserStore", "GuildStore", "SelectedChannelStore", "ReadStateStore", "MemberListStore", "PresenceStore", "VoiceStateStore", "MessageQueue", "DiscordREST", "VencordNative", "WebpackStore"]) {
  if (typeof globalThis[__name] === "undefined") globalThis[__name] = __any;
}
globalThis.document = {
  querySelector: function() { return null; },
  querySelectorAll: function() { return []; },
  getElementById: function() { return null; },
  addEventListener: function() {},
  removeEventListener: function() {},
  createElement: function() { return { style: {}, classList: { add: function() {}, remove: function() {} }, appendChild: function() {}, setAttribute: function() {} }; },
  body: { appendChild: function() {}, removeChild: function() {} },
  head: { appendChild: function() {} }
};
globalThis.window = globalThis;
globalThis.global = globalThis;
globalThis.self = globalThis;
// Vencord API surface.
globalThis.definePlugin = function(def) { globalThis.__def = def; return def; };
globalThis.OptionType = { STRING: 0, NUMBER: 1, BIGINT: 2, BOOLEAN: 3, SELECT: 4, SLIDER: 5, COMPONENT: 6, CUSTOM: 7 };
function __authorProxy() {
  return new Proxy({}, { get: function(t, p) { return { name: String(p), id: 0n }; } });
}
globalThis.Devs = __authorProxy();
globalThis.EquicordDevs = __authorProxy();
globalThis.IllegalcordDevs = __authorProxy();
globalThis.makeRange = function(start, end, step) {
  if (step === void 0) step = 1;
  const out = [];
  for (let v = start; v <= end; v += step) out.push(Math.round(v * 100) / 100);
  return out;
};
globalThis.definePluginSettings = function(def) {
  globalThis.__settingsDef = def;
  const store = {};
  for (const k in def) { try { store[k] = def[k].default; } catch (e) {} }
  const obj = { def: def, store: store };
  globalThis.__settingsObj = obj;
  return obj;
};
globalThis.FluxDispatcher = {
  subscribe: function(event, fn) { if (!__fluxSubs[event]) __fluxSubs[event] = []; __fluxSubs[event].push(fn); },
  unsubscribe: function(event, fn) { const a = __fluxSubs[event]; if (a) { const i = a.indexOf(fn); if (i >= 0) a.splice(i, 1); } },
  dispatch: function(event, payload) { const a = __fluxSubs[event] || []; for (const fn of a) { try { fn(payload); } catch (e) {} } },
  waitFor: function() { return Promise.resolve(); }
};
globalThis.React = {
  createElement: function(type, props) { return { type: type, props: props || {} }; },
  Fragment: "fragment",
  memo: function(x) { return x; },
  useState: function(v) { return [v, function() {}]; },
  useEffect: function() {},
  useRef: function(v) { return { current: v }; },
  useMemo: function(f) { return f(); },
  useCallback: function(f) { return f; },
  useContext: function(c) { return c && c._currentValue; }
};
// BetterDiscord & Rencord API surface: Data/storage persist in rencord.json; UI/Patcher/DOM/Webpack no-op with logs.
globalThis.BdApi = {
  Data: {
    load: function(plugin, key) { const ns = globalThis.__bdData[plugin] || {}; return ns[key]; },
    save: function(plugin, key, data) { if (!globalThis.__bdData[plugin]) globalThis.__bdData[plugin] = {}; globalThis.__bdData[plugin][key] = data; globalThis.__bdDirty = true; },
    delete: function(plugin, key) { if (globalThis.__bdData[plugin]) { delete globalThis.__bdData[plugin][key]; globalThis.__bdDirty = true; } }
  },
  Patcher: {
    before: function() { return function() {}; },
    after: function() { return function() {}; },
    instead: function() { return function() {}; },
    unpatchAll: function() {}
  },
  UI: {
    showToast: function(msg) { __logWith("[toast]", [msg]); },
    showConfirmationModal: function() {},
    pushNotice: function() {},
    open: function() {}
  },
  DOM: { addStyle: function() {}, removeStyle: function() {}, addElement: function() { return null; } },
  Webpack: { getModule: function() { return {}; }, getByProps: function() { return {}; }, modules: {} },
  React: globalThis.React,
  Logger: { log: __log, warn: __warn, error: __err, debug: __log }
};
globalThis.Rencord = {
  storage: {
    get: function(key) { return globalThis.BdApi.Data.load("__rencord", key); },
    set: function(key, val) { globalThis.BdApi.Data.save("__rencord", key, val); },
    delete: function(key) { globalThis.BdApi.Data.delete("__rencord", key); }
  },
  log: __log
};
globalThis.module = { exports: {} };
globalThis.exports = globalThis.module.exports;
globalThis.require = function() { return __any; };
globalThis.__syncSettings = function(json) {
  let vals = {};
  try { vals = JSON.parse(json || "{}"); } catch (e) { return; }
  const targets = [];
  if (globalThis.__settingsObj && globalThis.__settingsObj.store) targets.push(globalThis.__settingsObj.store);
  const d = globalThis.__def;
  if (d && d.settings && d.settings.store && targets.indexOf(d.settings.store) < 0) targets.push(d.settings.store);
  if (d && d.settings && d.settings.def) { /* definePluginSettings was not called; mirror defaults once */ }
  for (const t of targets) { for (const k in vals) t[k] = vals[k]; }
};
function __pluginObject() {
  if (globalThis.__def && typeof globalThis.__def === "object") return globalThis.__def;
  return globalThis.__instance || {};
}
function __callOn(obj, name, args) {
  if (obj && typeof obj[name] === "function") return obj[name].apply(obj, args);
  return void 0;
}
function __fluxCall(obj, event, arg) {
  let result = void 0;
  if (obj && obj.flux && typeof obj.flux[event] === "function") result = obj.flux[event].call(obj, arg);
  const subs = __fluxSubs[event] || [];
  for (const fn of subs) { try { const r = fn(arg); if (r !== void 0) result = r; } catch (e) { __log("flux " + event + ": " + e); } }
  return result;
}
globalThis.__rencordDispatch = function(hook) {
  const payload = JSON.parse(globalThis.__hostPayload || "{}");
  if (globalThis.__hostSettings) globalThis.__syncSettings(globalThis.__hostSettings);
  const d = __pluginObject();
  const inst = globalThis.__instance || {};
  let out = {};
  try {
    if (hook === "start") {
      let r = __callOn(d, "start", []);
      if (r === void 0 && inst !== d) r = __callOn(inst, "start", []);
    } else if (hook === "stop") {
      let r = __callOn(d, "stop", []);
      if (r === void 0 && inst !== d) r = __callOn(inst, "stop", []);
    } else if (hook === "before_send") {
      const msg = { content: payload.content, channelId: payload.channelId, tts: false, validNonShortcutEmojis: [], invalidEmojis: [] };
      const opts = { content: payload.content, channelId: payload.channelId };
      let r = __callOn(d, "onBeforeMessageSend", [payload.channelId, msg, opts, {}]);
      if (r === void 0) r = __callOn(inst, "onBeforeMessageSend", [payload.channelId, msg, opts, {}]);
      if (r && r.cancel) out.cancel = true;
      out.content = typeof msg.content === "string" ? msg.content : payload.content;
    } else if (hook === "before_edit") {
      const msg = { content: payload.content };
      let r = __callOn(d, "onBeforeMessageEdit", [payload.channelId, payload.messageId, msg]);
      if (r === void 0) r = __callOn(inst, "onBeforeMessageEdit", [payload.channelId, payload.messageId, msg]);
      if (r && r.cancel) out.cancel = true;
      out.content = typeof msg.content === "string" ? msg.content : payload.content;
    } else if (hook === "message_create") {
      const m = payload.message;
      const r = __fluxCall(d, "MESSAGE_CREATE", m);
      __callOn(d, "onMessageCreate", [m]);
      if (r && typeof r.content === "string") out.content = r.content;
      else if (m && typeof m.content === "string") out.content = m.content;
    } else if (hook === "message_update") {
      const m = payload.newMessage;
      __fluxCall(d, "MESSAGE_UPDATE", m);
      __callOn(d, "onMessageUpdate", [payload.oldMessage, m]);
      if (m && typeof m.content === "string") out.content = m.content;
    } else if (hook === "message_delete") {
      const m = payload.message;
      __fluxCall(d, "MESSAGE_DELETE", m);
      const r = __callOn(d, "onMessageDelete", [m]);
      if (r === true) out.keep = true;
    } else if (hook === "typing") {
      const r = __callOn(d, "onTyping", [payload.channelId]);
      out.allow = r !== false;
    } else if (hook === "reply_mention") {
      const r = __callOn(d, "onReplyMention", [payload.channelId, payload.authorId]);
      out.ping = r !== false;
    } else if (hook === "message_actions") {
      const m = payload.message;
      let acts = __callOn(d, "messageActions", [m]);
      if (!Array.isArray(acts)) acts = __callOn(inst, "messageActions", [m]);
      const list = [];
      if (Array.isArray(acts)) {
        for (const a of acts) {
          if (a && a.id && a.label) {
            globalThis.__lastActions[String(a.id)] = a;
            list.push({ id: String(a.id), label: String(a.label), danger: !!a.danger });
          }
        }
      }
      out.actions = list;
    } else if (hook === "run_message_action") {
      const m = payload.message;
      const stored = globalThis.__lastActions[payload.action] || {};
      let r = __callOn(d, "onMessageAction", [payload.action, m]);
      if (r === void 0) r = __callOn(inst, "onMessageAction", [payload.action, m]);
      if (r && typeof r.url === "string") out.url = r.url;
      else if (typeof stored.url === "string") out.url = stored.url;
      else if (typeof stored.urlTemplate === "string") {
        out.url = stored.urlTemplate.replace("{content}", encodeURIComponent(m.content || ""));
      }
    } else if (hook === "command") {
      const cmds = Array.isArray(d.commands) ? d.commands : (Array.isArray(inst.commands) ? inst.commands : []);
      const target = String(payload.name || "").toLowerCase();
      const cmd = cmds.find((c) => c && typeof c === "object" && typeof c.name === "string" && c.name.replace(/^\//, "").toLowerCase() === target);
      if (cmd && typeof cmd.execute === "function") {
        const res = cmd.execute(payload.args || "", { channelId: payload.channelId });
        if (typeof res === "string") out.send = res;
        else if (res && typeof res.content === "string") out.send = res.content;
        else if (res && typeof res.notice === "string") out.notice = res.notice;
      }
    }
  } catch (e) {
    __log(hook + ": " + (e && e.message ? e.message : e));
    out.error = String(e && e.message ? e.message : e);
  }
  return JSON.stringify(out);
};
"##;

/// Runs after the plugin source: builds the instance (BetterDiscord factory /
/// class) and reads back everything the Rust side needs as one JSON string.
const EXTRACT_INFO: &str = r##"
globalThis.__evalOut = (() => {
  let inst = null;
  if (typeof globalThis.__def === "function") {
    try { inst = new globalThis.__def({}); } catch (e) { inst = null; }
  }
  const exp = globalThis.module && globalThis.module.exports;
  if (!inst && typeof exp === "function") {
    try { inst = new exp({}); } catch (e) {
      try { const r = exp({}); if (r && typeof r === "object") inst = r; } catch (e2) {}
    }
  } else if (!inst && exp && typeof exp === "object" && Object.keys(exp).length > 0) {
    inst = exp;
  }
  globalThis.__instance = inst || globalThis.__instance;
  const d = (globalThis.__def && typeof globalThis.__def === "object") ? globalThis.__def : (inst || {});
  const str = (v) => (typeof v === "string" && v ? v : null);
  const call0 = (o, n) => { try { return o && typeof o[n] === "function" ? o[n].call(o) : null; } catch (e) { return null; } };
  const authors = [];
  if (Array.isArray(d.authors)) {
    for (const a of d.authors) {
      if (typeof a === "string") authors.push(a);
      else if (a && a.name) authors.push(String(a.name));
    }
  }
  if (!authors.length) {
    const ga = str(call0(inst, "getAuthor")) || str(call0(d, "getAuthor"));
    if (ga) authors.push(ga);
  }
  const settingsDef = globalThis.__settingsDef || (d.settings && d.settings.def) || null;
  return JSON.stringify({
    found: !!(globalThis.__def || inst || (exp && typeof exp === "object" && Object.keys(exp).length > 0)),
    name: str(d.name) || str(call0(inst, "getName")) || str(call0(d, "getName")),
    description: str(d.description) || str(call0(inst, "getDescription")) || str(call0(d, "getDescription")),
    version: str(d.version) || str(call0(inst, "getVersion")) || str(call0(d, "getVersion")),
    authors: authors,
    tags: Array.isArray(d.tags) ? d.tags.filter((t) => typeof t === "string") : [],
    commands: Array.isArray(d.commands) ? d.commands.map((c) => ((c && c.name) || String(c)).replace(/^\//, "")).filter((t) => typeof t === "string" && t) : [],
    executableCommands: Array.isArray(d.commands) ? d.commands.filter((c) => c && typeof c === "object" && typeof c.execute === "function" && typeof c.name === "string").map((c) => c.name.replace(/^\//, "")) : [],
    dependencies: Array.isArray(d.dependencies) ? d.dependencies.filter((t) => typeof t === "string") : [],
    enabledByDefault: !!d.enabledByDefault,
    required: !!d.required,
    patches: Array.isArray(d.patches) ? d.patches.length : 0,
    fluxKeys: d.flux && typeof d.flux === "object" ? Object.keys(d.flux) : [],
    settingsDef: settingsDef ? JSON.parse(JSON.stringify(settingsDef)) : null
  });
})()
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_strips_imports_exports_and_types() {
        let src = r#"
import definePlugin from "@utils/types";
import { Devs } from "@utils/constants";
import { OptionType } from "@utils/types";
export default definePlugin({
    name: "Sample",
    authors: [Devs.Ven],
    async onBeforeMessageSend(channelId: string, msg: { content: string }) {
        msg.content = msg.content.trim();
    },
    start() { const x: number = 1; }
});
"#;
        let out = transform_script(src);
        assert!(!out.contains("import"), "{out}");
        assert!(!out.contains("export"), "{out}");
        assert!(!out.contains(": string"), "{out}");
        assert!(out.contains("globalThis.__def = definePlugin"), "{out}");
    }

    #[test]
    fn captures_console_logs_and_runs_commands() {
        let raw = r#"
import definePlugin from "@utils/types";
export default definePlugin({
    name: "CmdLog",
    description: "Tests logs and commands",
    commands: [
        { name: "echo", execute(args) { console.warn("echoing", args); return "ECHO: " + args; } },
        { name: "peek", execute(args) { console.error("peek!"); return { notice: "peek " + args }; } }
    ],
    start() { console.log("booted"); }
});
"#;
        let mut plugin = ScriptPlugin::load(raw, "cmdlog.ts", Path::new("cmdlog.ts")).unwrap();
        let settings = crate::PluginSettings::new(plugin.settings(), Default::default());
        let cx = Cx { me: None, settings: &settings };
        plugin.start(&cx);
        assert_eq!(
            plugin.run_command(&cx, "echo", "hello", Id(1)),
            CommandOutcome::Send("ECHO: hello".into())
        );
        assert_eq!(
            plugin.run_command(&cx, "peek", "now", Id(1)),
            CommandOutcome::Notice("peek now".into())
        );
        let logs = plugin.recent_logs();
        assert!(logs.iter().any(|l| l == "[log] booted"), "{logs:?}");
        assert!(logs.iter().any(|l| l == "[warn] echoing hello"), "{logs:?}");
        assert!(logs.iter().any(|l| l == "[error] peek!"), "{logs:?}");
        plugin.clear_logs();
        assert!(plugin.recent_logs().is_empty());
    }
}
