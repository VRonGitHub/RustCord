//! # Rencord
//!
//! RustCord's built-in client-mod system: a native take on Vencord.
//!
//! Vencord plugins patch Discord's web bundle and React tree, which a native
//! client doesn't have. Rencord instead exposes typed hooks at the points
//! Vencord plugins usually patch (sending, editing, incoming messages,
//! deletions, typing and message context menus), so Vencord plugins can be
//! ported natively. Settings are declarative and rendered by the client.

pub mod plugins;
pub mod settings;
pub mod theme;
mod wasm;

pub use settings::{PluginSettings, SettingDef, SettingKind, SettingValue};

use discord::model::{Id, Message, OutgoingMessage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use wasm::manifest::Manifest;
use wasm::WasmPlugin;

#[derive(Clone, Debug)]
pub struct PluginMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub authors: &'static [&'static str],
    /// The Vencord plugin this recreates, if any.
    pub vencord_equivalent: Option<&'static str>,
    pub default_enabled: bool,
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
    pub id: &'static str,
    pub label: String,
    pub danger: bool,
    /// Also a button on the message's hover bar (Vencord's message popover
    /// buttons), drawn with this icon.
    pub hover_bar: Option<ActionIcon>,
}

/// The icons a plugin's message action can have on the hover bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionIcon {
    Translate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    Nothing,
    RemoveMessage,
    /// Open this address in the browser (the client opens https ones only).
    OpenUrl(String),
    /// Translate the message's text on this PC: from a language tag ("pt")
    /// or the one it's in (`None`), into one or RustCord's language
    /// (`None`). It takes the text's place, or with `below` shows under it.
    Translate { from: Option<String>, to: Option<String>, below: bool },
}

/// A small icon a plugin draws next to a user's name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Badge {
    pub icon: String,
    pub tooltip: String,
}

/// A button a plugin adds to the composer's toolbar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposerButton {
    pub icon: String,
    pub tooltip: String,
}

/// A plugin's answer to a link about to be opened. Part of the plugin ABI:
/// `"default"` or `{"handled":{"actions":[...]}}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UrlAction {
    /// Open the address as the client normally would.
    #[default]
    Default,
    /// The plugin dealt with it: instead of opening the address, the client
    /// carries out `actions` (which may be empty).
    Handled { actions: Vec<HostAction> },
}

/// Something a plugin asks the client to do on its behalf. Part of the plugin
/// ABI: e.g. `{"open_external":{"uri":"..."}}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostAction {
    OpenExternal { uri: String },
    QuestEnroll { quest_id: Id },
    QuestHeartbeat { quest_id: Id, terminal: bool },
    QuestVideoProgress { quest_id: Id, timestamp_secs: u32 },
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

    /// Extra badges to draw next to `user`'s name.
    fn decorate_user(&mut self, _cx: &Cx, _user: &discord::model::User) -> Vec<Badge> {
        Vec::new()
    }

    /// Narrow the emoji picker's list. Each candidate is an emoji id and
    /// whether it's usable without this plugin. Return the ids to show, or
    /// `None` to leave the list alone.
    fn filter_emoji(&mut self, _cx: &Cx, _candidates: &[(Id, bool)]) -> Option<Vec<Id>> {
        None
    }

    /// Extra emoji (names or ids) to offer on a message's hover toolbar.
    fn quick_reactions(&mut self, _cx: &Cx, _msg: &Message) -> Vec<String> {
        Vec::new()
    }

    /// A replacement address to load an attached image from.
    fn resolve_image_url(&mut self, _cx: &Cx, _attachment: &discord::model::Attachment) -> Option<String> {
        None
    }

    /// Called before a link is opened.
    fn before_open_url(&mut self, _cx: &Cx, _url: &str) -> UrlAction {
        UrlAction::Default
    }

    /// A user joined `guild`.
    fn member_add(&mut self, _cx: &Cx, _guild: Id, _member: &discord::model::GuildMember) {}

    /// A user left `guild` (or was removed from it).
    fn member_remove(&mut self, _cx: &Cx, _guild: Id, _user: &discord::model::User) {}

    /// A member of `guild` changed (nickname, roles).
    fn member_update(&mut self, _cx: &Cx, _guild: Id, _member: &discord::model::GuildMember) {}

    /// A user was banned from `guild`.
    fn ban_add(&mut self, _cx: &Cx, _guild: Id, _user: &discord::model::User) {}

    /// A user's ban from `guild` was lifted.
    fn ban_remove(&mut self, _cx: &Cx, _guild: Id, _user: &discord::model::User) {}

    /// A member joined, moved between or left (`None`) voice channels.
    fn voice_state_update(&mut self, _cx: &Cx, _guild: Id, _user: Id, _channel: Option<Id>) {}

    /// Called periodically with the current quests.
    fn tick(&mut self, _cx: &Cx, _quests: &[discord::commerce::Quest]) -> Vec<HostAction> {
        Vec::new()
    }

    /// A button to add to the composer's toolbar.
    fn composer_button(&mut self, _cx: &Cx) -> Option<ComposerButton> {
        None
    }
}

pub struct Entry {
    pub plugin: Box<dyn Plugin>,
    pub meta: PluginMeta,
    pub enabled: bool,
    pub settings: PluginSettings,
    /// Set if the plugin panicked; it is disabled until restart.
    pub crashed: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PluginConfig {
    pub enabled: bool,
    #[serde(default)]
    pub settings: BTreeMap<String, SettingValue>,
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

pub struct Rencord {
    entries: Vec<Entry>,
    path: Option<PathBuf>,
    me: Option<Id>,
    pub theme: ThemeConfig,
}

impl Entry {
    /// An entry for `plugin`, with its saved state from `file` (or its defaults).
    fn new(plugin: Box<dyn Plugin>, file: &ConfigFile) -> Entry {
        let meta = plugin.meta();
        let saved = file.plugins.get(meta.id);
        Entry {
            enabled: saved.map(|s| s.enabled).unwrap_or(meta.default_enabled),
            settings: PluginSettings::new(plugin.settings(), saved.map(|s| s.settings.clone()).unwrap_or_default()),
            plugin,
            meta,
            crashed: None,
        }
    }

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

/// The plugin in `folder` (its `manifest.json` and `plugin.wasm`).
fn load_wasm_plugin(folder: &Path) -> Result<WasmPlugin, String> {
    let manifest = Manifest::load(&folder.join("manifest.json"))?;
    let wasm = folder.join("plugin.wasm");
    let bytes = std::fs::read(&wasm).map_err(|e| format!("couldn't read {}: {e}", wasm.display()))?;
    WasmPlugin::load(&bytes, &manifest)
}

/// Append the plugin in each subfolder of `dir`, in path order. A folder that
/// doesn't load, or repeats an id already taken, is logged and skipped.
fn add_wasm_plugins(entries: &mut Vec<Entry>, dir: &Path, file: &ConfigFile) {
    let read = match std::fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => return log::error!("couldn't read {}: {e}", dir.display()),
    };
    let mut folders: Vec<PathBuf> = read.filter_map(|f| f.ok()).map(|f| f.path()).filter(|p| p.is_dir()).collect();
    folders.sort();
    for folder in folders {
        match load_wasm_plugin(&folder) {
            Ok(plugin) => {
                let entry = Entry::new(Box::new(plugin), file);
                if entries.iter().any(|e| e.meta.id == entry.meta.id) {
                    log::warn!("skipped {}: plugin id {} is already taken", folder.display(), entry.meta.id);
                } else {
                    entries.push(entry);
                }
            }
            Err(e) => log::warn!("skipped {}: {e}", folder.display()),
        }
    }
}

impl Rencord {
    /// A `Rencord` holding just these plugins, all enabled, saving nowhere.
    #[cfg(test)]
    pub(crate) fn from_entries(plugins: Vec<Box<dyn Plugin>>) -> Rencord {
        let entries = plugins
            .into_iter()
            .map(|plugin| Entry {
                meta: plugin.meta(),
                settings: PluginSettings::new(plugin.settings(), BTreeMap::new()),
                plugin,
                enabled: true,
                crashed: None,
            })
            .collect();
        Self { entries, path: None, me: None, theme: ThemeConfig::default() }
    }

    /// Load built-in plugins, the WASM plugins in the `plugins` folder next to
    /// `path`, and the saved settings from `path` (if any).
    pub fn load(path: Option<PathBuf>) -> Self {
        let file: ConfigFile = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();

        let mut entries: Vec<Entry> =
            plugins::builtin().into_iter().map(|plugin| Entry::new(plugin, &file)).collect();
        if let Some(path) = &path {
            add_wasm_plugins(&mut entries, &path.with_file_name("plugins"), &file);
        }

        let mut r = Self { entries, path, me: None, theme: file.theme };
        let me = r.me;
        for e in r.entries.iter_mut().filter(|e| e.enabled) {
            e.guarded(me, (), |p, cx| p.start(cx));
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
                        PluginConfig { enabled: e.enabled, settings: e.settings.values().clone() },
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
    }

    pub fn set_setting(&mut self, index: usize, key: &str, value: SettingValue) {
        if let Some(e) = self.entries.get_mut(index) {
            e.settings.set(key, value);
            self.save();
        }
    }

    /// Run `f` for every enabled plugin, isolating panics: a crashing plugin
    /// is disabled instead of taking the client down.
    fn each(&mut self, mut f: impl FnMut(&mut dyn Plugin, &Cx) -> bool) -> bool {
        let me = self.me;
        for e in self.entries.iter_mut().filter(|e| e.enabled) {
            if !e.guarded(me, true, &mut f) {
                return false;
            }
        }
        true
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
        match self.entries.get_mut(index) {
            Some(e) if e.enabled => e.guarded(me, ActionOutcome::Nothing, |p, cx| p.run_message_action(cx, action, msg)),
            _ => ActionOutcome::Nothing,
        }
    }

    pub fn decorate_user(&mut self, user: &discord::model::User) -> Vec<Badge> {
        let mut badges = Vec::new();
        self.each(|p, cx| {
            badges.extend(p.decorate_user(cx, user));
            true
        });
        badges
    }

    /// The ids every filtering plugin agrees to show (each one sees what the
    /// ones before it left), or `None` if no plugin filtered.
    pub fn filter_emoji(&mut self, candidates: &[(Id, bool)]) -> Option<Vec<Id>> {
        let mut left = candidates.to_vec();
        let mut filtered = false;
        self.each(|p, cx| {
            if let Some(ids) = p.filter_emoji(cx, &left) {
                let ids: HashSet<Id> = ids.into_iter().collect();
                left.retain(|(id, _)| ids.contains(id));
                filtered = true;
            }
            true
        });
        filtered.then(|| left.into_iter().map(|(id, _)| id).collect())
    }

    pub fn quick_reactions(&mut self, msg: &Message) -> Vec<String> {
        let mut emoji = Vec::new();
        self.each(|p, cx| {
            emoji.extend(p.quick_reactions(cx, msg));
            true
        });
        emoji
    }

    /// The first replacement any plugin offers.
    pub fn resolve_image_url(&mut self, attachment: &discord::model::Attachment) -> Option<String> {
        let mut url = None;
        self.each(|p, cx| {
            url = p.resolve_image_url(cx, attachment);
            url.is_none()
        });
        url
    }

    /// `Handled`, with that plugin's actions, as soon as one plugin handles it;
    /// later ones aren't asked.
    pub fn before_open_url(&mut self, url: &str) -> UrlAction {
        let mut action = UrlAction::Default;
        self.each(|p, cx| {
            action = p.before_open_url(cx, url);
            action == UrlAction::Default
        });
        action
    }

    pub fn member_add(&mut self, guild: Id, member: &discord::model::GuildMember) {
        self.each(|p, cx| {
            p.member_add(cx, guild, member);
            true
        });
    }

    pub fn member_remove(&mut self, guild: Id, user: &discord::model::User) {
        self.each(|p, cx| {
            p.member_remove(cx, guild, user);
            true
        });
    }

    pub fn member_update(&mut self, guild: Id, member: &discord::model::GuildMember) {
        self.each(|p, cx| {
            p.member_update(cx, guild, member);
            true
        });
    }

    pub fn ban_add(&mut self, guild: Id, user: &discord::model::User) {
        self.each(|p, cx| {
            p.ban_add(cx, guild, user);
            true
        });
    }

    pub fn ban_remove(&mut self, guild: Id, user: &discord::model::User) {
        self.each(|p, cx| {
            p.ban_remove(cx, guild, user);
            true
        });
    }

    pub fn voice_state_update(&mut self, guild: Id, user: Id, channel: Option<Id>) {
        self.each(|p, cx| {
            p.voice_state_update(cx, guild, user, channel);
            true
        });
    }

    pub fn tick(&mut self, quests: &[discord::commerce::Quest]) -> Vec<HostAction> {
        let mut actions = Vec::new();
        self.each(|p, cx| {
            actions.extend(p.tick(cx, quests));
            true
        });
        actions
    }

    /// (plugin index, button) pairs for the composer's toolbar.
    pub fn composer_buttons(&mut self) -> Vec<(usize, ComposerButton)> {
        let me = self.me;
        self.entries
            .iter_mut()
            .enumerate()
            .filter(|(_, e)| e.enabled)
            .filter_map(|(i, e)| e.guarded(me, None, |p, cx| p.composer_button(cx)).map(|b| (i, b)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::plugin::tests::{guest, wat_module};
    use crate::wasm::storage::tests::tempdir;

    const VALID_MANIFEST: &str = r#"{"id":"Good","name":"Good","description":"","author":"a","version":"1",
        "settings":[{"kind":"bool","key":"loud","label":"Loud","default":false}]}"#;
    const DUPLICATE_ID_MANIFEST: &str = r#"{"id":"Dup","name":"Dup","description":"","author":"a","version":"1"}"#;

    fn write_plugin_folder(folder: &Path, manifest: &str, wasm: &[u8]) {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("manifest.json"), manifest).unwrap();
        std::fs::write(folder.join("plugin.wasm"), wasm).unwrap();
    }

    #[test]
    fn load_finds_a_valid_plugin_folder_and_skips_an_invalid_one() {
        let dir = tempdir();
        let plugins = dir.path().join("plugins");
        write_plugin_folder(&plugins.join("Good"), VALID_MANIFEST, &wat_module(&guest("")));
        std::fs::create_dir_all(plugins.join("Bad")).unwrap(); // no manifest.json at all
        write_plugin_folder(&plugins.join("Broken"), DUPLICATE_ID_MANIFEST, b"not wasm");
        let r = Rencord::load(Some(dir.path().join("rencord.json")));
        assert!(r.entries().iter().any(|e| e.meta.id == "Good"));
        assert_eq!(r.entries().iter().filter(|e| e.meta.id == "Bad").count(), 0);
        assert_eq!(r.entries().len(), plugins::builtin().len() + 1);
    }

    #[test]
    fn load_skips_the_second_plugin_folder_with_a_duplicate_id() {
        let dir = tempdir();
        let plugins = dir.path().join("plugins");
        write_plugin_folder(&plugins.join("First"), DUPLICATE_ID_MANIFEST, &wat_module(&guest("")));
        write_plugin_folder(&plugins.join("Second"), DUPLICATE_ID_MANIFEST, &wat_module(&guest("")));
        let r = Rencord::load(Some(dir.path().join("rencord.json")));
        assert_eq!(r.entries().iter().filter(|e| e.meta.id == "Dup").count(), 1);
    }

    #[test]
    fn load_applies_a_wasm_plugins_saved_config_and_starts_it() {
        let dir = tempdir();
        let config = dir.path().join("rencord.json");
        // `rc_start` traps, so a crash shows that the plugin was really started.
        let trapping = guest(r#"(func (export "rc_start") (param i32 i32) (result i64) unreachable)"#);
        write_plugin_folder(&dir.path().join("plugins").join("Good"), VALID_MANIFEST, &wat_module(&trapping));
        let good = |r: &Rencord| {
            let e = r.entries().iter().find(|e| e.meta.id == "Good").unwrap();
            (e.enabled, e.settings.get("loud"), e.crashed.is_some())
        };

        // Nothing saved: disabled, with the manifest's default.
        assert_eq!(good(&Rencord::load(Some(config.clone()))), (false, SettingValue::Bool(false), false));

        let saved = PluginConfig { enabled: true, settings: [("loud".into(), SettingValue::Bool(true))].into() };
        let file = ConfigFile { plugins: [("Good".into(), saved)].into(), ..Default::default() };
        std::fs::write(&config, serde_json::to_string(&file).unwrap()).unwrap();
        assert_eq!(good(&Rencord::load(Some(config))), (false, SettingValue::Bool(true), true));
    }

    fn meta() -> PluginMeta {
        PluginMeta { id: "Probe", name: "Probe", description: "", authors: &[], vencord_equivalent: None, default_enabled: true }
    }

    #[test]
    fn decorate_user_is_dispatched_to_every_enabled_plugin() {
        struct Probe;
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn decorate_user(&mut self, _cx: &Cx, _user: &discord::model::User) -> Vec<Badge> {
                vec![Badge { icon: "x".into(), tooltip: "y".into() }]
            }
        }
        let mut r = Rencord::from_entries(vec![Box::new(Probe), Box::new(Probe), Box::new(Probe)]);
        r.entries[1].enabled = false;
        let badges = r.decorate_user(&discord::model::User::default());
        assert_eq!(badges.len(), 2);
    }

    #[test]
    fn member_add_reaches_every_enabled_plugin() {
        struct Probe(std::sync::Arc<std::sync::Mutex<Vec<(Id, Id)>>>);
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn member_add(&mut self, _cx: &Cx, guild: Id, member: &discord::model::GuildMember) {
                self.0.lock().unwrap().push((guild, member.user.id));
            }
        }
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut r = Rencord::from_entries(vec![Box::new(Probe(seen.clone())), Box::new(Probe(seen.clone()))]);
        let mut member = discord::model::GuildMember::default();
        member.user.id = Id(2);
        r.member_add(Id(1), &member);
        assert_eq!(*seen.lock().unwrap(), vec![(Id(1), Id(2)); 2]);
    }

    #[test]
    fn tick_collects_host_actions_from_every_enabled_plugin() {
        struct Probe;
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn tick(&mut self, _cx: &Cx, _quests: &[discord::commerce::Quest]) -> Vec<HostAction> {
                vec![HostAction::QuestEnroll { quest_id: Id(1) }]
            }
        }
        let mut r = Rencord::from_entries(vec![Box::new(Probe)]);
        assert_eq!(r.tick(&[]), vec![HostAction::QuestEnroll { quest_id: Id(1) }]);
    }

    #[test]
    fn filter_emoji_narrows_the_candidates_plugin_by_plugin() {
        /// Hides the first candidate it's given.
        struct Probe;
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn filter_emoji(&mut self, _cx: &Cx, candidates: &[(Id, bool)]) -> Option<Vec<Id>> {
                Some(candidates.iter().skip(1).map(|c| c.0).collect())
            }
        }
        let candidates = [(Id(1), true), (Id(2), false), (Id(3), true)];
        let mut r = Rencord::from_entries(vec![Box::new(Probe), Box::new(Probe)]);
        assert_eq!(r.filter_emoji(&candidates), Some(vec![Id(3)]));
        let mut r = Rencord::from_entries(Vec::new());
        assert_eq!(r.filter_emoji(&candidates), None);
    }

    #[test]
    fn before_open_url_stops_at_the_first_plugin_that_handles_it() {
        struct Probe(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn before_open_url(&mut self, _cx: &Cx, _url: &str) -> UrlAction {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                UrlAction::Handled { actions: vec![] }
            }
        }
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut r = Rencord::from_entries(vec![Box::new(Probe(calls.clone())), Box::new(Probe(calls.clone()))]);
        assert_eq!(r.before_open_url("https://example.com"), UrlAction::Handled { actions: vec![] });
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn composer_buttons_carry_their_plugin_index_and_skip_a_crashing_plugin() {
        struct Probe(bool);
        impl Plugin for Probe {
            fn meta(&self) -> PluginMeta {
                meta()
            }
            fn composer_button(&mut self, _cx: &Cx) -> Option<ComposerButton> {
                assert!(!self.0, "probe crash");
                Some(ComposerButton { icon: "mic".into(), tooltip: "Record".into() })
            }
        }
        let mut r = Rencord::from_entries(vec![Box::new(Probe(true)), Box::new(Probe(false))]);
        let buttons = r.composer_buttons();
        assert_eq!(buttons.len(), 1);
        assert_eq!(buttons[0].0, 1);
        assert!(!r.entries[0].enabled);
    }
}
