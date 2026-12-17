//! `WasmPlugin`: a guest module behind the [`Plugin`] trait.
//!
//! Each hook calls the guest's `rc_<hook>` export, if it has one, with a JSON
//! object: `"cx"` (`me` and the settings' values) plus the hook's arguments.
//! The guest answers with JSON too (see the `*Reply` types and each hook).
//!
//! A trap, running out of fuel or an unreadable answer panics, so that
//! `Entry::guarded` disables the plugin like a native one that panicked.
//! Re-enabling it starts over with a fresh instance.
//!
//! The answer must be a separate allocation from the input: the host frees both.
//! An answer over 1 MiB counts as unreadable.

use crate::wasm::abi::{unpack_ptr_len, FUEL_BUDGET};
use crate::wasm::manifest::Manifest;
use crate::{
    ActionOutcome, Badge, ComposerButton, Cx, DeleteAction, HostAction, MessageAction, Plugin, PluginMeta, SettingDef,
    SettingValue, UrlAction,
};
use discord::commerce::Quest;
use discord::model::{Attachment, GuildMember, Id, Message, OutgoingMessage, User};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use wasmi::{Config, Engine, Linker, Memory, Module, Store, StoreLimits, StoreLimitsBuilder, TypedFunc};

/// The most linear memory a guest may hold.
const MEMORY_LIMIT: usize = 64 * 1024 * 1024;
/// The most entries a guest's (single) function table may hold.
const TABLE_LIMIT: usize = 100_000;
/// Menu action ids are leaked (`MessageAction::id` is `'static`), so a plugin
/// only gets this many distinct ones, each this long at most.
const MAX_ACTION_IDS: usize = 64;
const MAX_ACTION_ID_LEN: usize = 64;
/// The longest answer the host reads. Fuel bounds the guest's work, not the
/// host's work parsing what it returns.
const MAX_OUTPUT_LEN: usize = 1024 * 1024;

pub struct WasmPlugin {
    meta: PluginMeta,
    setting_defs: Vec<SettingDef>,
    exports: HashSet<String>,
    /// Kept to replace a broken instance.
    engine: Engine,
    module: Module,
    /// In a `RefCell` because `message_actions` only gets `&self`.
    guest: RefCell<Guest>,
    action_ids: RefCell<HashSet<&'static str>>,
}

struct Guest {
    store: Store<StoreLimits>,
    memory: Memory,
    alloc: TypedFunc<i32, i32>,
    dealloc: TypedFunc<(i32, i32), ()>,
    instance: wasmi::Instance,
    /// Set while a call runs, and left set if it fails: the guest's memory
    /// can't be trusted after a trap. Only `start` replaces the instance.
    broken: bool,
}

/// `before_send` and `before_edit`.
#[derive(Deserialize)]
struct SubmitReply {
    allow: bool,
    content: Option<String>,
}

/// `message_create` and `message_update`.
#[derive(Deserialize)]
struct ContentReply {
    content: Option<String>,
}

#[derive(Deserialize)]
struct ActionReply {
    id: String,
    label: String,
    #[serde(default)]
    danger: bool,
}

#[derive(Deserialize)]
struct RunActionReply {
    outcome: Outcome,
    content: Option<String>,
}

/// `"nothing"`, `"remove_message"` or `{"open_url": "..."}`.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Nothing,
    RemoveMessage,
    OpenUrl(String),
}

fn context(cx: &Cx) -> serde_json::Value {
    let settings: BTreeMap<&str, SettingValue> =
        cx.settings.defs().iter().map(|d| (d.key, cx.settings.get(d.key))).collect();
    json!({ "me": cx.me, "settings": settings })
}

impl WasmPlugin {
    /// Instantiates the module, which runs its `start` section if it has one.
    /// This happens for every installed plugin, including disabled ones (within
    /// the same fuel and memory limits, and with no imports).
    pub fn load(wasm_bytes: &[u8], manifest: &Manifest) -> Result<WasmPlugin, String> {
        let engine = Engine::new(Config::default().consume_fuel(true));
        let module = Module::new(&engine, wasm_bytes).map_err(|e| format!("invalid module: {e}"))?;

        let guest = Guest::new(&engine, &module)?;

        Ok(WasmPlugin {
            meta: manifest.to_plugin_meta(),
            setting_defs: manifest.setting_defs(),
            exports: module.exports().map(|e| e.name().to_owned()).collect(),
            engine,
            module,
            guest: RefCell::new(guest),
            action_ids: RefCell::default(),
        })
    }

    /// Call the export `name` with `input`; `None` if the guest doesn't have it.
    /// Panics if the call fails (see the module docs).
    fn call_hook<I: Serialize, O: DeserializeOwned>(&self, name: &str, input: &I) -> Option<O> {
        let mut guest = self.guest.borrow_mut();
        assert!(!guest.broken, "WASM plugin {} already failed", self.meta.id);
        if !self.exports.contains(name) {
            return None;
        }
        guest.broken = true;
        match guest.call(name, input) {
            Ok(output) => {
                guest.broken = false;
                Some(output)
            }
            Err(e) => panic!("WASM plugin {}: {name} failed: {e}", self.meta.id),
        }
    }

    fn intern_action_id(&self, id: &str) -> &'static str {
        let mut ids = self.action_ids.borrow_mut();
        if let Some(known) = ids.get(id) {
            return known;
        }
        if ids.len() >= MAX_ACTION_IDS || id.len() > MAX_ACTION_ID_LEN {
            // `lib.rs` can't disable a plugin from `message_actions`; being
            // broken makes its next hook do so.
            self.guest.borrow_mut().broken = true;
            panic!("WASM plugin {} has too many or too long action ids", self.meta.id);
        }
        let id: &'static str = Box::leak(id.into());
        ids.insert(id);
        id
    }
}

impl Guest {
    fn new(engine: &Engine, module: &Module) -> Result<Guest, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_LIMIT)
            .memories(1)
            .table_elements(TABLE_LIMIT)
            .tables(1)
            .trap_on_grow_failure(true)
            .build();
        let mut store = Store::new(engine, limits);
        store.limiter(|limits| limits);
        // A `start` section runs during instantiation.
        store.set_fuel(FUEL_BUDGET).map_err(|e| e.to_string())?;
        // Nothing is defined in the linker: a module with imports fails here.
        let instance = Linker::new(engine)
            .instantiate_and_start(&mut store, module)
            .map_err(|e| format!("couldn't instantiate: {e}"))?;

        let memory = instance.get_memory(&store, "memory").ok_or("missing export `memory`")?;
        let alloc = instance
            .get_typed_func(&store, "rc_alloc")
            .map_err(|e| format!("bad export `rc_alloc`: {e}"))?;
        let dealloc = instance
            .get_typed_func(&store, "rc_dealloc")
            .map_err(|e| format!("bad export `rc_dealloc`: {e}"))?;

        Ok(Guest { store, memory, alloc, dealloc, instance, broken: false })
    }

    /// One hook call; the fuel budget covers allocating, running and freeing.
    fn call<I: Serialize, O: DeserializeOwned>(&mut self, name: &str, input: &I) -> Result<O, String> {
        let err = |e: wasmi::Error| e.to_string();
        let input = serde_json::to_vec(input).map_err(|e| e.to_string())?;
        let input_len = i32::try_from(input.len()).map_err(|e| e.to_string())?;

        self.store.set_fuel(FUEL_BUDGET).map_err(err)?;
        let hook = self.instance.get_typed_func::<(i32, i32), i64>(&self.store, name).map_err(err)?;
        let input_ptr = self.alloc.call(&mut self.store, input_len).map_err(err)?;
        self.memory
            .write(&mut self.store, input_ptr as u32 as usize, &input)
            .map_err(|e| e.to_string())?;

        let (ptr, len) = unpack_ptr_len(hook.call(&mut self.store, (input_ptr, input_len)).map_err(err)?);
        if len as usize > MAX_OUTPUT_LEN {
            return Err(format!("output is {len} bytes, over the {MAX_OUTPUT_LEN}-byte limit"));
        }
        let bytes = self
            .memory
            .data(&self.store)
            .get(ptr as usize..)
            .and_then(|rest| rest.get(..len as usize))
            .ok_or("output is out of bounds")?;
        let output = serde_json::from_slice(bytes).map_err(|e| format!("bad output: {e}"))?;

        self.dealloc.call(&mut self.store, (input_ptr, input_len)).map_err(err)?;
        self.dealloc.call(&mut self.store, (ptr as i32, len as i32)).map_err(err)?;
        Ok(output)
    }
}

impl Plugin for WasmPlugin {
    fn meta(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn settings(&self) -> Vec<SettingDef> {
        self.setting_defs.clone()
    }

    fn start(&mut self, cx: &Cx) {
        let guest = self.guest.get_mut();
        if guest.broken {
            match Guest::new(&self.engine, &self.module) {
                Ok(fresh) => *guest = fresh,
                Err(e) => panic!("WASM plugin {} couldn't restart: {e}", self.meta.id),
            }
        }
        self.call_hook::<_, IgnoredAny>("rc_start", &json!({ "cx": context(cx) }));
    }

    fn stop(&mut self, cx: &Cx) {
        self.call_hook::<_, IgnoredAny>("rc_stop", &json!({ "cx": context(cx) }));
    }

    fn before_send(&mut self, cx: &Cx, msg: &mut OutgoingMessage) -> bool {
        // `channel_id` isn't part of the message's own serialization.
        let input = json!({ "cx": context(cx), "channel": msg.channel_id, "message": msg });
        let Some(reply) = self.call_hook::<_, SubmitReply>("rc_before_send", &input) else { return true };
        if let Some(content) = reply.content {
            msg.content = content;
        }
        reply.allow
    }

    fn before_edit(&mut self, cx: &Cx, channel: Id, content: &mut String) -> bool {
        let input = json!({ "cx": context(cx), "channel": channel, "content": content });
        let Some(reply) = self.call_hook::<_, SubmitReply>("rc_before_edit", &input) else { return true };
        if let Some(new) = reply.content {
            *content = new;
        }
        reply.allow
    }

    fn message_create(&mut self, cx: &Cx, msg: &mut Message) {
        let input = json!({ "cx": context(cx), "message": msg });
        if let Some(ContentReply { content: Some(content) }) = self.call_hook("rc_message_create", &input) {
            msg.content = content;
        }
    }

    fn message_update(&mut self, cx: &Cx, old: &Message, new: &mut Message) {
        let input = json!({ "cx": context(cx), "old": old, "new": new });
        if let Some(ContentReply { content: Some(content) }) = self.call_hook("rc_message_update", &input) {
            new.content = content;
        }
    }

    /// The guest answers `true` to keep the message.
    fn message_delete(&mut self, cx: &Cx, msg: &mut Message) -> DeleteAction {
        let input = json!({ "cx": context(cx), "message": msg });
        if self.call_hook("rc_message_delete", &input) == Some(true) {
            msg.meta.deleted = true;
            DeleteAction::Keep
        } else {
            DeleteAction::Remove
        }
    }

    fn typing(&mut self, cx: &Cx, channel: Id) -> bool {
        let input = json!({ "cx": context(cx), "channel": channel });
        self.call_hook("rc_typing", &input).unwrap_or(true)
    }

    fn reply_mention(&mut self, cx: &Cx, channel: Id, author: Id) -> bool {
        let input = json!({ "cx": context(cx), "channel": channel, "author": author });
        self.call_hook("rc_reply_mention", &input).unwrap_or(true)
    }

    fn message_actions(&self, cx: &Cx, msg: &Message) -> Vec<MessageAction> {
        let input = json!({ "cx": context(cx), "message": msg });
        self.call_hook::<_, Vec<ActionReply>>("rc_message_actions", &input)
            .unwrap_or_default()
            .into_iter()
            .map(|a| MessageAction { id: self.intern_action_id(&a.id), label: a.label, danger: a.danger })
            .collect()
    }

    fn run_message_action(&mut self, cx: &Cx, action: &str, msg: &mut Message) -> ActionOutcome {
        let input = json!({ "cx": context(cx), "action": action, "message": msg });
        let Some(reply) = self.call_hook::<_, RunActionReply>("rc_run_message_action", &input) else {
            return ActionOutcome::Nothing;
        };
        if let Some(content) = reply.content {
            msg.content = content;
        }
        match reply.outcome {
            Outcome::Nothing => ActionOutcome::Nothing,
            Outcome::RemoveMessage => ActionOutcome::RemoveMessage,
            Outcome::OpenUrl(url) => ActionOutcome::OpenUrl(url),
        }
    }

    fn decorate_user(&mut self, cx: &Cx, user: &User) -> Vec<Badge> {
        let input = json!({ "cx": context(cx), "user": user });
        self.call_hook("rc_decorate_user", &input).unwrap_or_default()
    }

    /// `candidates` arrive as `[id, usable]` pairs; `null` leaves the list alone.
    fn filter_emoji(&mut self, cx: &Cx, candidates: &[(Id, bool)]) -> Option<Vec<Id>> {
        let input = json!({ "cx": context(cx), "candidates": candidates });
        self.call_hook("rc_filter_emoji", &input).flatten()
    }

    fn quick_reactions(&mut self, cx: &Cx, msg: &Message) -> Vec<String> {
        let input = json!({ "cx": context(cx), "message": msg });
        self.call_hook("rc_quick_reactions", &input).unwrap_or_default()
    }

    fn resolve_image_url(&mut self, cx: &Cx, attachment: &Attachment) -> Option<String> {
        let input = json!({ "cx": context(cx), "attachment": attachment });
        self.call_hook("rc_resolve_image_url", &input).flatten()
    }

    fn before_open_url(&mut self, cx: &Cx, url: &str) -> UrlAction {
        let input = json!({ "cx": context(cx), "url": url });
        self.call_hook("rc_before_open_url", &input).unwrap_or_default()
    }

    fn member_add(&mut self, cx: &Cx, guild: Id, member: &GuildMember) {
        let input = json!({ "cx": context(cx), "guild": guild, "member": member });
        self.call_hook::<_, IgnoredAny>("rc_member_add", &input);
    }

    fn member_remove(&mut self, cx: &Cx, guild: Id, user: &User) {
        let input = json!({ "cx": context(cx), "guild": guild, "user": user });
        self.call_hook::<_, IgnoredAny>("rc_member_remove", &input);
    }

    fn member_update(&mut self, cx: &Cx, guild: Id, member: &GuildMember) {
        let input = json!({ "cx": context(cx), "guild": guild, "member": member });
        self.call_hook::<_, IgnoredAny>("rc_member_update", &input);
    }

    fn ban_add(&mut self, cx: &Cx, guild: Id, user: &User) {
        let input = json!({ "cx": context(cx), "guild": guild, "user": user });
        self.call_hook::<_, IgnoredAny>("rc_ban_add", &input);
    }

    fn ban_remove(&mut self, cx: &Cx, guild: Id, user: &User) {
        let input = json!({ "cx": context(cx), "guild": guild, "user": user });
        self.call_hook::<_, IgnoredAny>("rc_ban_remove", &input);
    }

    fn voice_state_update(&mut self, cx: &Cx, guild: Id, user: Id, channel: Option<Id>) {
        let input = json!({ "cx": context(cx), "guild": guild, "user": user, "channel": channel });
        self.call_hook::<_, IgnoredAny>("rc_voice_state_update", &input);
    }

    fn tick(&mut self, cx: &Cx, quests: &[Quest]) -> Vec<HostAction> {
        let input = json!({ "cx": context(cx), "quests": quests });
        self.call_hook("rc_tick", &input).unwrap_or_default()
    }

    fn composer_button(&mut self, cx: &Cx) -> Option<ComposerButton> {
        let input = json!({ "cx": context(cx) });
        self.call_hook("rc_composer_button", &input).flatten()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::settings::PluginSettings;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    const BARE: &str = r#"{"id":"x","name":"x","description":"","author":"","version":"0"}"#;

    pub(crate) fn wat_module(src: &str) -> Vec<u8> {
        wat::parse_str(src).unwrap()
    }

    fn manifest(json: &str) -> Manifest {
        serde_json::from_str(json).unwrap()
    }

    fn load(src: &str) -> WasmPlugin {
        WasmPlugin::load(&wat_module(src), &manifest(BARE)).unwrap()
    }

    fn settings() -> PluginSettings {
        PluginSettings::new(vec![], Default::default())
    }

    /// A guest with the required exports plus `body`.
    pub(crate) fn guest(body: &str) -> String {
        format!(
            r#"(module
                (memory (export "memory") 1)
                (func (export "rc_alloc") (param i32) (result i32) (i32.const 4096))
                (func (export "rc_dealloc") (param i32 i32))
                {body}
            )"#
        )
    }

    /// A guest whose `rc_<hook>` ignores its input and answers `reply`.
    fn replying(hook: &str, reply: &str) -> WasmPlugin {
        let data = reply.replace('\\', "\\\\").replace('"', "\\\"");
        load(&guest(&format!(
            r#"(data (i32.const 0) "{data}")
               (func (export "rc_{hook}") (param i32 i32) (result i64) (i64.const {}))"#,
            reply.len()
        )))
    }

    fn panics<R>(f: impl FnOnce() -> R) -> bool {
        catch_unwind(AssertUnwindSafe(f)).is_err()
    }

    #[test]
    fn a_plugin_with_no_exports_behaves_like_an_unimplemented_native_hook() {
        let bytes = wat_module(
            r#"(module
            (memory (export "memory") 1)
            (func (export "rc_alloc") (param i32) (result i32) (i32.const 1024))
            (func (export "rc_dealloc") (param i32 i32))
        )"#,
        );
        let mut p = WasmPlugin::load(&bytes, &manifest(BARE)).unwrap();
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(p.typing(&cx, Id(1))); // trait default: true
        assert!(p.reply_mention(&cx, Id(1), Id(2)));
        assert_eq!(p.message_delete(&cx, &mut Message::default()), DeleteAction::Remove);
        assert!(p.message_actions(&cx, &Message::default()).is_empty());
        assert_eq!(p.run_message_action(&cx, "a", &mut Message::default()), ActionOutcome::Nothing);
    }

    #[test]
    fn a_trapping_hook_panics_instead_of_returning() {
        let mut p = load(&guest(r#"(func (export "rc_typing") (param i32 i32) (result i64) unreachable)"#));
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(panics(|| p.typing(&cx, Id(1))));
    }

    #[test]
    fn a_module_missing_rc_alloc_fails_to_load() {
        let bytes = wat_module(r#"(module (memory (export "memory") 1))"#);
        assert!(WasmPlugin::load(&bytes, &manifest(BARE)).is_err());
    }

    #[test]
    fn a_module_missing_rc_dealloc_or_memory_fails_to_load() {
        for src in [
            r#"(module (memory (export "memory") 1)
                 (func (export "rc_alloc") (param i32) (result i32) (i32.const 0)))"#,
            r#"(module
                 (func (export "rc_alloc") (param i32) (result i32) (i32.const 0))
                 (func (export "rc_dealloc") (param i32 i32)))"#,
        ] {
            assert!(WasmPlugin::load(&wat_module(src), &manifest(BARE)).is_err());
        }
    }

    #[test]
    fn a_module_that_allocates_past_the_memory_limit_traps_instead_of_hanging_the_host() {
        // a guest that tries to grow memory far past what one plugin should need
        let bytes = wat_module(
            r#"(module
            (memory (export "memory") 1)
            (func (export "rc_alloc") (param i32) (result i32) (drop (memory.grow (i32.const 20000))) (i32.const 0))
            (func (export "rc_dealloc") (param i32 i32))
            (func (export "rc_typing") (param i32 i32) (result i64) (i64.const 0))
        )"#,
        );
        let mut p = WasmPlugin::load(&bytes, &manifest(BARE)).unwrap();
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(panics(|| p.typing(&cx, Id(1))));
    }

    /// Answers `true` after growing memory by `pages` (64 KiB each).
    fn growing(pages: u32) -> WasmPlugin {
        load(&guest(&format!(
            r#"(data (i32.const 0) "true")
               (func (export "rc_typing") (param i32 i32) (result i64)
                 (drop (memory.grow (i32.const {pages})))
                 (i64.const 4))"#
        )))
    }

    #[test]
    fn memory_is_capped_at_64_mib() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        // 1 initial page + 1023 = exactly 64 MiB; one more is over.
        assert!(growing(1023).typing(&cx, Id(1)));
        assert!(panics(|| growing(1024).typing(&cx, Id(1))));

        let big = guest("").replace(r#"(export "memory") 1"#, r#"(export "memory") 1025"#);
        assert!(WasmPlugin::load(&wat_module(&big), &manifest(BARE)).is_err());
    }

    #[test]
    fn tables_and_extra_memories_are_bounded_too() {
        for extra in ["(table 100001 funcref)", "(memory 1)"] {
            assert!(WasmPlugin::load(&wat_module(&guest(extra)), &manifest(BARE)).is_err(), "{extra}");
        }
    }

    #[test]
    fn an_endless_loop_runs_out_of_fuel() {
        let mut p = load(&guest(
            r#"(func (export "rc_typing") (param i32 i32) (result i64) (loop (br 0)) (i64.const 0))"#,
        ));
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(panics(|| p.typing(&cx, Id(1))));
    }

    #[test]
    fn an_endless_start_section_is_a_load_error() {
        let bytes = wat_module(&guest("(func $spin (loop (br 0))) (start $spin)"));
        assert!(WasmPlugin::load(&bytes, &manifest(BARE)).is_err());
    }

    #[test]
    fn each_call_gets_a_fresh_fuel_budget() {
        // Over a million instructions a call: 20 calls only fit if fuel is reset.
        let mut p = load(&guest(
            r#"(data (i32.const 0) "true")
               (func (export "rc_typing") (param i32 i32) (result i64)
                 (local i32)
                 (local.set 2 (i32.const 1000000))
                 (loop (br_if 0 (local.tee 2 (i32.sub (local.get 2) (i32.const 1)))))
                 (i64.const 4))"#,
        ));
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        for _ in 0..20 {
            assert!(p.typing(&cx, Id(1)));
        }
    }

    #[test]
    fn a_plugin_that_has_trapped_fails_every_hook_until_restarted() {
        // lib.rs can't disable a plugin from `message_actions`; its next hook must.
        let mut p = load(&guest(
            r#"(func (export "rc_message_actions") (param i32 i32) (result i64) unreachable)"#,
        ));
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(panics(|| p.message_actions(&cx, &Message::default())));
        assert!(panics(|| p.typing(&cx, Id(1))));
    }

    /// A `Rencord` with `plugin` as its last, enabled entry.
    fn hosting(plugin: WasmPlugin) -> (crate::Rencord, usize) {
        let mut r = crate::Rencord::load(None);
        let meta = plugin.meta();
        r.entries.push(crate::Entry {
            plugin: Box::new(plugin),
            meta,
            enabled: true,
            settings: settings(),
            crashed: None,
        });
        let index = r.entries.len() - 1;
        (r, index)
    }

    /// `rc_typing` traps; `rc_reply_mention` answers `false`; no `rc_start`.
    const HALF_BROKEN: &str = r#"(data (i32.const 0) "false")
        (func (export "rc_typing") (param i32 i32) (result i64) unreachable)
        (func (export "rc_reply_mention") (param i32 i32) (result i64) (i64.const 5))"#;

    #[test]
    fn re_enabling_a_trapped_plugin_gives_it_a_fresh_instance() {
        let (mut r, i) = hosting(load(&guest(HALF_BROKEN)));
        r.typing(Id(1));
        assert!(!r.entries[i].enabled);

        r.set_enabled(i, true);
        assert!(r.entries[i].enabled, "re-enabling crashed it again");
        assert!(!r.reply_mention(Id(1), Id(2)));
        assert!(r.entries[i].enabled && r.entries[i].crashed.is_none());

        // The hook that really is broken still disables it.
        r.typing(Id(1));
        assert!(!r.entries[i].enabled);
    }

    #[test]
    fn too_many_action_ids_breaks_the_plugin_until_it_is_re_enabled() {
        let ids: Vec<_> = (0..=MAX_ACTION_IDS).map(|i| json!({ "id": format!("cap{i}"), "label": "l" })).collect();
        let reply = serde_json::to_string(&ids).unwrap().replace('"', "\\\"");
        let len = serde_json::to_string(&ids).unwrap().len();
        let (mut r, i) = hosting(load(&guest(&format!(
            r#"(data (i32.const 0) "false")
               (data (i32.const 8) "{reply}")
               (func (export "rc_reply_mention") (param i32 i32) (result i64) (i64.const 5))
               (func (export "rc_message_actions") (param i32 i32) (result i64)
                 (i64.const {packed}))"#,
            packed = crate::wasm::abi::pack_ptr_len(8, len as u32)
        ))));

        assert!(r.message_actions(&Message::default()).iter().all(|(owner, _)| *owner != i));
        r.typing(Id(1)); // not exported, but the plugin is broken
        assert!(!r.entries[i].enabled);
        assert!(r.entries[i].crashed.is_some());

        r.set_enabled(i, true);
        assert!(!r.reply_mention(Id(1), Id(2)));
        assert!(r.entries[i].enabled);
    }

    #[test]
    fn malformed_output_panics() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(panics(|| replying("typing", "nope").typing(&cx, Id(1))));
        let mut out_of_bounds =
            load(&guest(r#"(func (export "rc_typing") (param i32 i32) (result i64) (i64.const -1))"#));
        assert!(panics(|| out_of_bounds.typing(&cx, Id(1))));
    }

    #[test]
    fn the_guest_receives_the_input_as_json() {
        let p = load(&guest(
            r#"(func (export "rc_echo") (param i32 i32) (result i64)
                 (i64.or (i64.shl (i64.extend_i32_u (local.get 0)) (i64.const 32))
                         (i64.extend_i32_u (local.get 1))))"#,
        ));
        let input = json!({ "text": "héllo", "n": 3 });
        assert_eq!(p.call_hook::<_, serde_json::Value>("rc_echo", &input), Some(input.clone()));
        assert_eq!(p.call_hook::<_, serde_json::Value>("rc_absent", &input), None);
    }

    #[test]
    fn the_context_carries_me_and_every_setting_with_its_default() {
        let m = manifest(
            r#"{"id":"x","name":"x","description":"","author":"","version":"0",
                "settings":[{"kind":"bool","key":"a","label":"A","default":true},
                            {"kind":"text","key":"b","label":"B","default":"d"}]}"#,
        );
        let s = PluginSettings::new(m.setting_defs(), [("b".to_string(), SettingValue::Text("set".into()))].into());
        let cx = Cx { me: Some(Id(7)), settings: &s };
        assert_eq!(context(&cx), json!({ "me": "7", "settings": { "a": true, "b": "set" } }));
    }

    #[test]
    fn meta_and_settings_are_leaked_once_and_cloned_after() {
        let m = manifest(
            r#"{"id":"Cached","name":"n","description":"","author":"a","version":"0",
                "settings":[{"kind":"bool","key":"a","label":"A","default":true}]}"#,
        );
        let p = WasmPlugin::load(&wat_module(&guest("")), &m).unwrap();
        assert!(std::ptr::eq(p.meta().id, p.meta().id));
        assert!(std::ptr::eq(p.settings()[0].key, p.settings()[0].key));
        assert_eq!(p.meta().id, "Cached");
    }

    #[test]
    fn before_send_and_before_edit_apply_the_reply() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut msg = OutgoingMessage { content: "old".into(), nonce: "n".into(), ..Default::default() };
        assert!(replying("before_send", r#"{"allow":true,"content":"new"}"#).before_send(&cx, &mut msg));
        assert_eq!((msg.content.as_str(), msg.nonce.as_str()), ("new", "n"));
        assert!(!replying("before_send", r#"{"allow":false}"#).before_send(&cx, &mut msg));
        assert_eq!(msg.content, "new");

        let mut content = String::from("old");
        assert!(replying("before_edit", r#"{"allow":true,"content":"edited"}"#).before_edit(&cx, Id(1), &mut content));
        assert_eq!(content, "edited");
    }

    #[test]
    fn message_hooks_change_the_content_and_keep_local_state() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut msg = Message { id: Id(5), content: "old".into(), ..Default::default() };
        msg.meta.pending = true;

        replying("message_create", r#"{"content":"created"}"#).message_create(&cx, &mut msg);
        assert_eq!(msg.content, "created");
        let old = msg.clone();
        replying("message_update", r#"{"content":"updated"}"#).message_update(&cx, &old, &mut msg);
        assert_eq!(msg.content, "updated");
        replying("message_update", "{}").message_update(&cx, &old, &mut msg);
        assert_eq!((msg.content.as_str(), msg.id, msg.meta.pending), ("updated", Id(5), true));
    }

    #[test]
    fn keeping_a_deleted_message_marks_it_deleted() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut msg = Message::default();
        assert_eq!(replying("message_delete", "false").message_delete(&cx, &mut msg), DeleteAction::Remove);
        assert!(!msg.meta.deleted);
        assert_eq!(replying("message_delete", "true").message_delete(&cx, &mut msg), DeleteAction::Keep);
        assert!(msg.meta.deleted);
    }

    #[test]
    fn message_actions_reuse_their_ids_and_limit_how_many_there_are() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let p = replying("message_actions", r#"[{"id":"copy","label":"Copy"}]"#);
        let first = p.message_actions(&cx, &Message::default());
        let second = p.message_actions(&cx, &Message::default());
        assert_eq!((first[0].id, first[0].label.as_str(), first[0].danger), ("copy", "Copy", false));
        assert!(std::ptr::eq(first[0].id, second[0].id));

        let ids: Vec<_> = (0..=MAX_ACTION_IDS).map(|i| json!({ "id": i.to_string(), "label": "l" })).collect();
        let many = replying("message_actions", &serde_json::to_string(&ids).unwrap());
        assert!(panics(|| many.message_actions(&cx, &Message::default())));
    }

    #[test]
    fn run_message_action_maps_each_outcome() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut msg = Message::default();
        let mut run = |reply: &str| replying("run_message_action", reply).run_message_action(&cx, "a", &mut msg);
        assert_eq!(run(r#"{"outcome":"nothing","content":"changed"}"#), ActionOutcome::Nothing);
        assert_eq!(run(r#"{"outcome":"remove_message"}"#), ActionOutcome::RemoveMessage);
        assert_eq!(run(r#"{"outcome":{"open_url":"https://a.b"}}"#), ActionOutcome::OpenUrl("https://a.b".into()));
        assert_eq!(msg.content, "changed");
    }

    #[test]
    fn start_and_stop_call_the_guest() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        replying("start", "null").start(&cx);
        replying("stop", "null").stop(&cx);
        assert!(panics(|| replying("start", "x").start(&cx)));
        assert!(panics(|| replying("stop", "x").stop(&cx)));
    }

    #[test]
    fn rc_decorate_user_returns_badges_from_the_guest() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut p = replying("decorate_user", r#"[{"icon":"star","tooltip":"Friend"}]"#);
        let badge = Badge { icon: "star".into(), tooltip: "Friend".into() };
        assert_eq!(p.decorate_user(&cx, &User::default()), vec![badge]);
    }

    #[test]
    fn rc_tick_returns_host_actions_from_the_guest() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let mut p = replying("tick", r#"[{"quest_enroll":{"quest_id":1}}]"#);
        assert_eq!(p.tick(&cx, &[Quest::default()]), vec![HostAction::QuestEnroll { quest_id: Id(1) }]);
    }

    #[test]
    fn rc_composer_button_absent_export_returns_none() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert_eq!(load(&guest("")).composer_button(&cx), None);
    }

    #[test]
    fn rc_composer_button_returns_the_guests_button_or_none() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let button = ComposerButton { icon: "mic".into(), tooltip: "Record".into() };
        let mut p = replying("composer_button", r#"{"icon":"mic","tooltip":"Record"}"#);
        assert_eq!(p.composer_button(&cx), Some(button));
        assert_eq!(replying("composer_button", "null").composer_button(&cx), None);
    }

    #[test]
    fn the_other_data_hooks_return_the_guests_answer() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let candidates = [(Id(1), true), (Id(2), false)];
        assert_eq!(replying("filter_emoji", r#"["2"]"#).filter_emoji(&cx, &candidates), Some(vec![Id(2)]));
        assert_eq!(replying("filter_emoji", "null").filter_emoji(&cx, &candidates), None);
        assert_eq!(replying("quick_reactions", r#"["👍"]"#).quick_reactions(&cx, &Message::default()), ["👍"]);
        assert_eq!(
            replying("resolve_image_url", r#""https://a.b""#).resolve_image_url(&cx, &Attachment::default()),
            Some("https://a.b".into())
        );
        assert_eq!(
            replying("before_open_url", r#"{"handled":{"actions":[]}}"#).before_open_url(&cx, "u"),
            UrlAction::Handled { actions: vec![] }
        );
    }

    #[test]
    fn a_plugin_without_the_newer_exports_gets_their_defaults() {
        let mut p = load(&guest(""));
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(p.decorate_user(&cx, &User::default()).is_empty());
        assert_eq!(p.filter_emoji(&cx, &[(Id(1), true)]), None);
        assert!(p.quick_reactions(&cx, &Message::default()).is_empty());
        assert_eq!(p.resolve_image_url(&cx, &Attachment::default()), None);
        assert_eq!(p.before_open_url(&cx, "u"), UrlAction::Default);
        assert!(p.tick(&cx, &[]).is_empty());
    }

    #[test]
    fn notification_hooks_call_the_guest() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let (member, user) = (GuildMember::default(), User::default());
        type Call<'a> = &'a dyn Fn(&mut WasmPlugin);
        let hooks: [(&str, Call); 6] = [
            ("member_add", &|p| p.member_add(&cx, Id(1), &member)),
            ("member_update", &|p| p.member_update(&cx, Id(1), &member)),
            ("member_remove", &|p| p.member_remove(&cx, Id(1), &user)),
            ("ban_add", &|p| p.ban_add(&cx, Id(1), &user)),
            ("ban_remove", &|p| p.ban_remove(&cx, Id(1), &user)),
            ("voice_state_update", &|p| p.voice_state_update(&cx, Id(1), Id(2), None)),
        ];
        for (hook, call) in hooks {
            call(&mut replying(hook, "null"));
            // An unreadable answer only panics if the export was really called.
            assert!(panics(|| call(&mut replying(hook, "x"))), "{hook}");
        }
    }

    /// A guest whose `rc_<hook>` traps unless its input is byte for byte
    /// `input`, and then answers `reply`.
    fn expecting(hook: &str, input: &str, reply: &str) -> WasmPlugin {
        let escape = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        load(&guest(&format!(
            r#"(data (i32.const 8192) "{expected}")
               (data (i32.const 16384) "{answer}")
               (func (export "rc_{hook}") (param $ptr i32) (param $len i32) (result i64)
                 (local $i i32)
                 (if (i32.ne (local.get $len) (i32.const {input_len})) (then unreachable))
                 (loop $next
                   (if (i32.ne (i32.load8_u (i32.add (local.get $ptr) (local.get $i)))
                               (i32.load8_u (i32.add (i32.const 8192) (local.get $i))))
                     (then unreachable))
                   (local.set $i (i32.add (local.get $i) (i32.const 1)))
                   (br_if $next (i32.lt_u (local.get $i) (local.get $len))))
                 (i64.const {packed}))"#,
            expected = escape(input),
            answer = escape(reply),
            input_len = input.len(),
            packed = crate::wasm::abi::pack_ptr_len(16384, reply.len() as u32),
        )))
    }

    /// The plugin ABI: changing any of these strings breaks published plugins.
    #[test]
    fn the_tick_wire_format_is_pinned() {
        let input = concat!(
            r#"{"cx":{"me":"7","settings":{}},"quests":[{"config":{"#,
            r#""application":{"id":"0","link":null,"name":""},"#,
            r#""assets":{"game_tile_dark":null,"hero":null,"logotype_dark":null},"#,
            r#""cta_config":null,"expires_at":"","#,
            r#""messages":{"game_publisher":"","game_title":"","quest_name":""},"#,
            r#""rewards_config":{"rewards":[],"rewards_expire_at":null},"#,
            r#""starts_at":"","task_config_v2":null},"#,
            r#""id":"5","traffic_metadata_sealed":null,"user_status":null}]}"#,
        );
        let reply = concat!(
            r#"[{"open_external":{"uri":"https://a.b"}},"#,
            r#"{"quest_enroll":{"quest_id":"5"}},"#,
            r#"{"quest_heartbeat":{"quest_id":"5","terminal":true}},"#,
            r#"{"quest_video_progress":{"quest_id":"5","timestamp_secs":9}}]"#,
        );
        let s = settings();
        let cx = Cx { me: Some(Id(7)), settings: &s };
        let quest = Quest { id: Id(5), ..Default::default() };
        assert_eq!(
            expecting("tick", input, reply).tick(&cx, &[quest]),
            vec![
                HostAction::OpenExternal { uri: "https://a.b".into() },
                HostAction::QuestEnroll { quest_id: Id(5) },
                HostAction::QuestHeartbeat { quest_id: Id(5), terminal: true },
                HostAction::QuestVideoProgress { quest_id: Id(5), timestamp_secs: 9 },
            ]
        );
    }

    #[test]
    fn the_before_open_url_wire_format_is_pinned() {
        let input = r#"{"cx":{"me":null,"settings":{}},"url":"https://a.b"}"#;
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        let open = |reply: &str| expecting("before_open_url", input, reply).before_open_url(&cx, "https://a.b");
        assert_eq!(open(r#""default""#), UrlAction::Default);
        assert_eq!(
            open(r#"{"handled":{"actions":[{"open_external":{"uri":"steam://x"}}]}}"#),
            UrlAction::Handled { actions: vec![HostAction::OpenExternal { uri: "steam://x".into() }] }
        );
    }

    #[test]
    fn a_handled_url_can_ask_the_host_to_open_something_else() {
        let uri = "steam://openurl/https://steamcommunity.com/";
        let reply = format!(r#"{{"handled":{{"actions":[{{"open_external":{{"uri":"{uri}"}}}}]}}}}"#);
        let (mut r, _) = hosting(replying("before_open_url", &reply));
        assert_eq!(
            r.before_open_url("https://steamcommunity.com/"),
            UrlAction::Handled { actions: vec![HostAction::OpenExternal { uri: uri.into() }] }
        );
    }

    #[test]
    fn a_text_format_module_is_not_accepted() {
        assert!(WasmPlugin::load(guest("").as_bytes(), &manifest(BARE)).is_err());
    }

    /// Answers `true`, padded with spaces to `len` bytes.
    fn answering_with_length(len: usize) -> WasmPlugin {
        let body = format!(
            r#"(func (export "rc_typing") (param i32 i32) (result i64)
                 (memory.fill (i32.const 65536) (i32.const 32) (i32.const {len}))
                 (i32.store (i32.const 65536) (i32.const 0x65757274))
                 (i64.const {packed}))"#,
            packed = crate::wasm::abi::pack_ptr_len(65536, len as u32)
        );
        load(&guest(&body).replace(r#"(export "memory") 1"#, r#"(export "memory") 32"#))
    }

    #[test]
    fn output_over_1_mib_panics() {
        let s = settings();
        let cx = Cx { me: None, settings: &s };
        assert!(answering_with_length(1024 * 1024).typing(&cx, Id(1)));
        assert!(panics(|| answering_with_length(1024 * 1024 + 1).typing(&cx, Id(1))));
    }
}
