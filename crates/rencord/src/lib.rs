//! # Rencord
//!
//! RustCord's built-in client-mod system: a native take on Vencord.
//!
//! Vencord plugins patch Discord's web bundle and React tree, which a native
//! client doesn't have. Rencord instead exposes typed hooks at the points
//! Vencord plugins usually patch (sending, editing, incoming messages,
//! deletions, typing and message context menus), so Vencord plugins can be
//! ported natively. Settings are declarative and rendered by the client.

pub mod external;
pub mod plugins;
pub mod script;
pub mod settings;
pub mod theme;

pub use external::TemplateKind;
pub use settings::{PluginSettings, SettingDef, SettingKind, SettingValue};

use discord::model::{Id, Message, OutgoingMessage};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PluginSource {
    #[default]
    BuiltIn,
    Vencord,
    Equicord,
    Illegalcord,
    BetterDiscord,
    User,
}

impl PluginSource {
    pub fn label(self) -> &'static str {
        match self {
            PluginSource::BuiltIn => "Rencord",
            PluginSource::Vencord => "Vencord",
            PluginSource::Equicord => "Equicord",
            PluginSource::Illegalcord => "Illegalcord",
            PluginSource::BetterDiscord => "BetterDiscord",
            PluginSource::User => "User",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum CompatStatus {
    #[default]
    Native,
    Full,
    Partial(Vec<String>),
    PendingRuntime(String),
    Unsupported(String),
}

impl CompatStatus {
    pub fn runnable(&self) -> bool {
        matches!(self, CompatStatus::Native | CompatStatus::Full | CompatStatus::Partial(_))
    }

    pub fn badge(&self) -> Option<&'static str> {
        match self {
            CompatStatus::Native => None,
            CompatStatus::Full => Some("Full"),
            CompatStatus::Partial(_) => Some("Partial"),
            CompatStatus::PendingRuntime(_) => Some("JS subset failed"),
            CompatStatus::Unsupported(_) => Some("Unsupported"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PluginMeta {
    pub id: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub description: Cow<'static, str>,
    pub authors: Vec<Cow<'static, str>>,
    /// The Vencord plugin this recreates, if any.
    pub vencord_equivalent: Option<Cow<'static, str>>,
    pub default_enabled: bool,
    pub source: PluginSource,
    pub version: Option<Cow<'static, str>>,
    pub tags: Vec<Cow<'static, str>>,
    pub compat: CompatStatus,
    /// Slash-command names a JS/BetterDiscord plugin registers. RustCord has
    /// no plugin command dispatch yet, so these are recorded metadata (shown
    /// in the Plugins tab), not runnable commands.
    pub commands: Vec<Cow<'static, str>>,
    /// Illegalcord/Vencord `required`: always on, the user cannot disable it.
    pub required: bool,
    /// Plugin names/ids this plugin depends on (Illegalcord `dependencies`):
    /// enabling this plugin enables them first.
    pub dependencies: Vec<Cow<'static, str>>,
}

impl PluginMeta {
    pub fn builtin(
        id: &'static str,
        name: &'static str,
        description: &'static str,
        authors: &'static [&'static str],
        vencord_equivalent: Option<&'static str>,
        default_enabled: bool,
    ) -> Self {
        Self {
            id: Cow::Borrowed(id),
            name: Cow::Borrowed(name),
            description: Cow::Borrowed(description),
            authors: authors.iter().copied().map(Cow::Borrowed).collect(),
            vencord_equivalent: vencord_equivalent.map(Cow::Borrowed),
            default_enabled,
            source: PluginSource::BuiltIn,
            version: None,
            tags: Vec::new(),
            compat: CompatStatus::Native,
            commands: Vec::new(),
            required: false,
            dependencies: Vec::new(),
        }
    }
}

/// Context handed to every hook.
pub struct Cx<'a> {
    /// The logged-in user's id.
    pub me: Option<Id>,
    pub settings: &'a PluginSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteAction {
    /// Drop the message from the client (default Discord behaviour).
    Remove,
    /// Keep the message; the plugin has marked it in `msg.meta`.
    Keep,
}

#[derive(Clone, Debug)]
pub struct MessageAction {
    pub id: Cow<'static, str>,
    pub label: String,
    pub danger: bool,
}

impl MessageAction {
    pub fn new(id: impl Into<Cow<'static, str>>, label: impl Into<String>, danger: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            danger,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Nothing,
    RemoveMessage,
    /// Open this address in the browser (the client opens https ones only).
    OpenUrl(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandOutcome {
    NotHandled,
    Send(String),
    Notice(String),
}

/// A Rencord plugin. Every hook has a no-op default, so a plugin only
/// implements what it needs.
pub trait Plugin: Send {
    fn meta(&self) -> PluginMeta;

    fn settings(&self) -> Vec<SettingDef> {
        Vec::new()
    }

    fn start(&mut self, _cx: &Cx) {}
    fn stop(&mut self, _cx: &Cx) {}

    /// Called before a message is sent. Mutate it, or return `false` to cancel.
    fn before_send(&mut self, _cx: &Cx, _msg: &mut OutgoingMessage) -> bool {
        true
    }

    /// Called before an edit is submitted. Return `false` to cancel.
    fn before_edit(&mut self, _cx: &Cx, _channel: Id, _content: &mut String) -> bool {
        true
    }

    /// A message arrived over the gateway.
    fn message_create(&mut self, _cx: &Cx, _msg: &mut Message) {}

    /// A message was edited. `new` starts as a copy of `old` with the update applied.
    fn message_update(&mut self, _cx: &Cx, _old: &Message, _new: &mut Message) {}

    /// A message was deleted.
    fn message_delete(&mut self, _cx: &Cx, _msg: &mut Message) -> DeleteAction {
        DeleteAction::Remove
    }

    /// RustCord is about to send a typing indicator. Return `false` to suppress it.
    fn typing(&mut self, _cx: &Cx, _channel: Id) -> bool {
        true
    }

    /// A reply to `author`'s message in `channel` is being started. Return
    /// `false` to start it with the reply bar's "@" (ping the author) off;
    /// the bar's toggle still has the last word.
    fn reply_mention(&mut self, _cx: &Cx, _channel: Id, _author: Id) -> bool {
        true
    }

    /// Extra entries for a message's context menu.
    fn message_actions(&self, _cx: &Cx, _msg: &Message) -> Vec<MessageAction> {
        Vec::new()
    }

    fn run_message_action(&mut self, _cx: &Cx, _action: &str, _msg: &mut Message) -> ActionOutcome {
        ActionOutcome::Nothing
    }

    /// Slash command `/name args` dispatched before sending a message.
    fn run_command(&mut self, _cx: &Cx, _name: &str, _args: &str, _channel: Id) -> CommandOutcome {
        CommandOutcome::NotHandled
    }

    /// Captured `console.*`, toast, and hook error lines for the developer view.
    fn recent_logs(&self) -> Vec<String> {
        Vec::new()
    }

    fn clear_logs(&mut self) {}

    /// Persistent key-value storage (`BdApi.Data` / `Rencord.storage`).
    fn snapshot_data(&self) -> Option<BTreeMap<String, serde_json::Value>> {
        None
    }

    fn restore_data(&mut self, _data: &BTreeMap<String, serde_json::Value>) {}

    fn take_data_dirty(&mut self) -> bool {
        false
    }
}

pub struct Entry {
    pub plugin: Box<dyn Plugin>,
    pub meta: PluginMeta,
    pub enabled: bool,
    pub favorite: bool,
    pub settings: PluginSettings,
    /// Set if the plugin panicked; it is disabled until restart.
    pub crashed: Option<String>,
    /// File or directory on disk for externally loaded plugins (`None` for built-in).
    pub origin_path: Option<PathBuf>,
}

impl Entry {
    pub fn is_external(&self) -> bool {
        self.origin_path.is_some()
    }

    pub fn runnable(&self) -> bool {
        self.meta.compat.runnable()
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PluginConfig {
    pub enabled: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingValue>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub data: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThemeConfig {
    /// URL or local file path of the active theme.
    #[serde(default)]
    pub source: Option<String>,
    /// QuickCSS, translated after the theme so it wins.
    #[serde(default)]
    pub quick_css: String,
    /// Base appearance: "dark" (default), "ash" or "onyx".
    #[serde(default)]
    pub base: String,
}

#[derive(Default, Serialize, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    plugins: BTreeMap<String, PluginConfig>,
    #[serde(default)]
    theme: ThemeConfig,
}

#[derive(Clone, Debug, Default)]
pub struct ReloadReport {
    pub loaded: usize,
    pub errors: Vec<String>,
}

pub struct Rencord {
    entries: Vec<Entry>,
    path: Option<PathBuf>,
    plugins_dir: Option<PathBuf>,
    load_errors: Vec<String>,
    me: Option<Id>,
    pub theme: ThemeConfig,
}

impl Entry {
    /// Run one of the plugin's hooks. A plugin that panics is disabled
    /// instead of taking the client down, and the hook gives `fallback`.
    fn guarded<R>(&mut self, me: Option<Id>, fallback: R, f: impl FnOnce(&mut dyn Plugin, &Cx) -> R) -> R {
        let cx = Cx { me, settings: &self.settings };
        let plugin = self.plugin.as_mut();
        match catch_unwind(AssertUnwindSafe(|| f(plugin, &cx))) {
            Ok(r) => r,
            Err(_) => {
                log::error!("Rencord plugin {} panicked and was disabled", self.meta.id);
                self.enabled = false;
                self.crashed = Some("This plugin crashed and was disabled.".into());
                fallback
            }
        }
    }
}

fn entry_from_plugin(
    mut plugin: Box<dyn Plugin>,
    saved: Option<&PluginConfig>,
    origin_path: Option<PathBuf>,
) -> Entry {
    if let Some(data) = saved.map(|s| &s.data).filter(|d| !d.is_empty()) {
        plugin.restore_data(data);
    }
    let meta = plugin.meta();
    let runnable = meta.compat.runnable();
    let enabled = runnable && (meta.required || saved.map(|s| s.enabled).unwrap_or(meta.default_enabled));
    Entry {
        enabled,
        favorite: saved.map(|s| s.favorite).unwrap_or(false),
        settings: PluginSettings::new(
            plugin.settings(),
            saved.map(|s| s.settings.clone()).unwrap_or_default(),
        ),
        plugin,
        meta,
        crashed: None,
        origin_path,
    }
}

impl Rencord {
    /// Load built-in plugins, external plugins from `<config_dir>/plugins/`, and saved settings from `path` (if any).
    pub fn load(path: Option<PathBuf>) -> Self {
        let plugins_dir = path
            .as_deref()
            .and_then(Path::parent)
            .map(|p| p.join("plugins"));
        Self::load_with_plugins_dir(path, plugins_dir)
    }

    /// Load built-in and external plugins using an explicit `plugins_dir`.
    pub fn load_with_plugins_dir(path: Option<PathBuf>, plugins_dir: Option<PathBuf>) -> Self {
        let file: ConfigFile = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let mut entries: Vec<Entry> = plugins::builtin()
            .into_iter()
            .map(|plugin| {
                let id = plugin.meta().id;
                entry_from_plugin(plugin, file.plugins.get(id.as_ref()), None)
            })
            .collect();

        let mut load_errors = Vec::new();
        if let Some(dir) = plugins_dir.as_deref().filter(|d| d.exists()) {
            let reserved: HashSet<String> = entries
                .iter()
                .map(|e| e.meta.id.as_ref().to_string())
                .collect();
            let (ext, errors) = external::load_dir(dir, &reserved);
            load_errors = errors;
            for (plugin, origin) in ext {
                let id = plugin.meta().id;
                entries.push(entry_from_plugin(
                    plugin,
                    file.plugins.get(id.as_ref()),
                    Some(origin),
                ));
            }
        }

        let mut r = Self {
            entries,
            path,
            plugins_dir,
            load_errors,
            me: None,
            theme: file.theme,
        };
        let me = r.me;
        let mut dirty = false;
        for e in r.entries.iter_mut().filter(|e| e.enabled) {
            e.guarded(me, (), |p, cx| p.start(cx));
            dirty |= e.plugin.take_data_dirty();
        }
        if dirty {
            r.save();
        }
        r
    }

    pub fn save(&self) {
        let Some(path) = &self.path else { return };
        let file = ConfigFile {
            plugins: self
                .entries
                .iter()
                .map(|e| {
                    (
                        e.meta.id.to_string(),
                        PluginConfig {
                            enabled: e.enabled,
                            favorite: e.favorite,
                            settings: e.settings.values().clone(),
                            data: e.plugin.snapshot_data().unwrap_or_default(),
                        },
                    )
                })
                .collect(),
            theme: self.theme.clone(),
        };
        match serde_json::to_string_pretty(&file) {
            Ok(json) => {
                if let Some(dir) = path.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                if let Err(e) = std::fs::write(path, json) {
                    log::error!("couldn't save Rencord config: {e}");
                }
            }
            Err(e) => log::error!("couldn't serialize Rencord config: {e}"),
        }
    }

    pub fn plugins_dir(&self) -> Option<&Path> {
        self.plugins_dir.as_deref()
    }

    pub fn load_errors(&self) -> &[String] {
        &self.load_errors
    }

    pub fn set_me(&mut self, me: Option<Id>) {
        self.me = me;
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The plugin with this id, if it's enabled (for features the client
    /// implements itself, like MessageSelect).
    pub fn enabled(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.enabled && e.meta.id == id)
    }

    pub fn set_enabled(&mut self, index: usize, enabled: bool) {
        let me = self.me;
        let Some(e) = self.entries.get_mut(index) else { return };
        if enabled && !e.runnable() {
            return;
        }
        // Illegalcord `required` plugins cannot be turned off.
        if !enabled && e.meta.required {
            return;
        }
        if e.enabled == enabled {
            return;
        }
        e.enabled = enabled;
        if enabled {
            e.crashed = None;
        }
        if enabled {
            e.guarded(me, (), |p, cx| p.start(cx));
        } else {
            e.guarded(me, (), |p, cx| p.stop(cx));
        }
        self.save();
        if enabled {
            // Illegalcord `dependencies`: enabling a plugin enables (and
            // starts) the plugins it names, recursively.
            let deps: Vec<String> = self.entries[index]
                .meta
                .dependencies
                .iter()
                .map(|d| d.to_string())
                .collect();
            for dep in deps {
                if let Some(di) = self
                    .entries
                    .iter()
                    .position(|e| e.meta.name == dep || e.meta.id == dep)
                {
                    if di != index {
                        self.set_enabled(di, true);
                    }
                }
            }
        }
    }

    pub fn set_favorite(&mut self, index: usize, favorite: bool) {
        let Some(e) = self.entries.get_mut(index) else { return };
        if e.favorite == favorite {
            return;
        }
        e.favorite = favorite;
        self.save();
    }

    pub fn disable_all(&mut self) {
        let me = self.me;
        let mut changed = false;
        for e in self.entries.iter_mut() {
            if e.enabled && !e.meta.required {
                e.enabled = false;
                e.guarded(me, (), |p, cx| p.stop(cx));
                changed = true;
            }
        }
        if changed {
            self.save();
        }
    }

    pub fn set_setting(&mut self, index: usize, key: &str, value: SettingValue) {
        if let Some(e) = self.entries.get_mut(index) {
            e.settings.set(key, value);
            self.save();
        }
    }

    /// Stop external plugins, rescan `plugins_dir`, and start newly loaded enabled plugins.
    pub fn reload_external(&mut self) -> ReloadReport {
        let me = self.me;
        let mut saved: BTreeMap<String, PluginConfig> = self
            .path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<ConfigFile>(&s).ok())
            .map(|f| f.plugins)
            .unwrap_or_default();

        for e in self.entries.iter_mut() {
            saved.insert(
                e.meta.id.to_string(),
                PluginConfig {
                    enabled: e.enabled,
                    favorite: e.favorite,
                    settings: e.settings.values().clone(),
                    data: e.plugin.snapshot_data().unwrap_or_default(),
                },
            );
            if e.is_external() && e.enabled {
                e.enabled = false;
                e.guarded(me, (), |p, cx| p.stop(cx));
            }
        }

        self.entries.retain(|e| !e.is_external());
        self.load_errors.clear();

        let mut loaded = 0usize;
        if let Some(dir) = self.plugins_dir.as_deref() {
            if dir.exists() {
                let reserved: HashSet<String> = self
                    .entries
                    .iter()
                    .map(|e| e.meta.id.as_ref().to_string())
                    .collect();
                let (ext, errors) = external::load_dir(dir, &reserved);
                self.load_errors = errors;
                for (plugin, origin) in ext {
                    let id = plugin.meta().id;
                    let mut entry =
                        entry_from_plugin(plugin, saved.get(id.as_ref()), Some(origin));
                    if entry.enabled {
                        entry.guarded(me, (), |p, cx| p.start(cx));
                    }
                    self.entries.push(entry);
                    loaded += 1;
                }
            }
        }

        ReloadReport {
            loaded,
            errors: self.load_errors.clone(),
        }
    }

    pub fn install_plugin_file(&mut self, src: &Path) -> Result<String, String> {
        let dir = self
            .plugins_dir
            .clone()
            .ok_or_else(|| "No plugins folder is available.".to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create plugins folder: {e}"))?;
        let installed = external::install_file(src, &dir)?;
        self.reload_external();
        Ok(installed)
    }

    pub fn create_template_plugin(
        &mut self,
        name: &str,
        kind: TemplateKind,
    ) -> Result<PathBuf, String> {
        let dir = self
            .plugins_dir
            .clone()
            .ok_or_else(|| "No plugins folder is available.".to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't create plugins folder: {e}"))?;
        let created = external::create_template_plugin(&dir, name, kind)?;
        self.reload_external();
        Ok(created)
    }

    pub fn remove_external(&mut self, index: usize) -> Result<String, String> {
        let dir = self
            .plugins_dir
            .as_ref()
            .ok_or_else(|| "No plugins folder is available.".to_string())?;
        let dir_canon =
            std::fs::canonicalize(dir).map_err(|e| format!("couldn't locate plugins folder: {e}"))?;
        let origin = self
            .entries
            .get(index)
            .and_then(|e| e.origin_path.clone())
            .ok_or_else(|| "Built-in plugins cannot be removed.".to_string())?;
        let origin_canon = std::fs::canonicalize(&origin)
            .map_err(|e| format!("couldn't locate plugin on disk: {e}"))?;
        if origin_canon == dir_canon || !origin_canon.starts_with(&dir_canon) {
            return Err("Refusing to remove a file outside the plugins folder.".into());
        }

        let me = self.me;
        if let Some(e) = self.entries.get_mut(index) {
            if e.enabled {
                e.enabled = false;
                e.guarded(me, (), |p, cx| p.stop(cx));
            }
        }

        if origin_canon.is_dir() {
            std::fs::remove_dir_all(&origin_canon)
                .map_err(|e| format!("couldn't remove plugin folder: {e}"))?;
        } else {
            std::fs::remove_file(&origin_canon)
                .map_err(|e| format!("couldn't remove plugin file: {e}"))?;
        }

        let removed = self.entries.remove(index);
        self.save();
        Ok(removed.meta.name.into_owned())
    }

    /// Run `f` for every enabled plugin, isolating panics: a crashing plugin
    /// is disabled instead of taking the client down.
    fn each(&mut self, mut f: impl FnMut(&mut dyn Plugin, &Cx) -> bool) -> bool {
        let me = self.me;
        let mut keep = true;
        let mut dirty = false;
        for e in self.entries.iter_mut().filter(|e| e.enabled) {
            let r = e.guarded(me, true, &mut f);
            dirty |= e.plugin.take_data_dirty();
            if !r {
                keep = false;
                break;
            }
        }
        if dirty {
            self.save();
        }
        keep
    }

    pub fn before_send(&mut self, msg: &mut OutgoingMessage) -> bool {
        self.each(|p, cx| p.before_send(cx, msg))
    }

    pub fn before_edit(&mut self, channel: Id, content: &mut String) -> bool {
        self.each(|p, cx| p.before_edit(cx, channel, content))
    }

    pub fn message_create(&mut self, msg: &mut Message) {
        self.each(|p, cx| {
            p.message_create(cx, msg);
            true
        });
    }

    pub fn message_update(&mut self, old: &Message, new: &mut Message) {
        self.each(|p, cx| {
            p.message_update(cx, old, new);
            true
        });
    }

    /// `Keep` if any plugin wants to keep the message.
    pub fn message_delete(&mut self, msg: &mut Message) -> DeleteAction {
        let mut action = DeleteAction::Remove;
        self.each(|p, cx| {
            if p.message_delete(cx, msg) == DeleteAction::Keep {
                action = DeleteAction::Keep;
            }
            true
        });
        action
    }

    pub fn typing(&mut self, channel: Id) -> bool {
        self.each(|p, cx| p.typing(cx, channel))
    }

    /// Whether a new reply to `author` starts with its ping on.
    pub fn reply_mention(&mut self, channel: Id, author: Id) -> bool {
        self.each(|p, cx| p.reply_mention(cx, channel, author))
    }

    /// (plugin index, action) pairs for a message's context menu.
    pub fn message_actions(&self, msg: &Message) -> Vec<(usize, MessageAction)> {
        let me = self.me;
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.enabled)
            .flat_map(|(i, e)| {
                let cx = Cx { me, settings: &e.settings };
                // (A menu is drawn from `&self`: a plugin that panics here
                // just offers nothing, and is disabled by its next hook.)
                catch_unwind(AssertUnwindSafe(|| e.plugin.message_actions(&cx, msg)))
                    .unwrap_or_default()
                    .into_iter()
                    .map(move |a| (i, a))
            })
            .collect()
    }

    pub fn run_message_action(&mut self, index: usize, action: &str, msg: &mut Message) -> ActionOutcome {
        let me = self.me;
        let (out, dirty) = match self.entries.get_mut(index) {
            Some(e) if e.enabled => {
                let out = e.guarded(me, ActionOutcome::Nothing, |p, cx| p.run_message_action(cx, action, msg));
                (out, e.plugin.take_data_dirty())
            }
            _ => (ActionOutcome::Nothing, false),
        };
        if dirty {
            self.save();
        }
        out
    }

    pub fn run_command(&mut self, channel: Id, name: &str, args: &str) -> CommandOutcome {
        let me = self.me;
        let mut dirty = false;
        let mut outcome = CommandOutcome::NotHandled;
        for e in self.entries.iter_mut().filter(|e| e.enabled) {
            if !e.meta.commands.iter().any(|c| c.eq_ignore_ascii_case(name)) {
                continue;
            }
            let r = e.guarded(me, CommandOutcome::NotHandled, |p, cx| p.run_command(cx, name, args, channel));
            dirty |= e.plugin.take_data_dirty();
            if r != CommandOutcome::NotHandled {
                outcome = r;
                break;
            }
        }
        if dirty {
            self.save();
        }
        outcome
    }

    pub fn plugin_logs(&self, index: usize) -> Vec<String> {
        self.entries
            .get(index)
            .map(|e| e.plugin.recent_logs())
            .unwrap_or_default()
    }

    pub fn clear_plugin_logs(&mut self, index: usize) {
        if let Some(e) = self.entries.get_mut(index) {
            e.plugin.clear_logs();
        }
    }
}
