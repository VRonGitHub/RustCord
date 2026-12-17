# Rencord WASM Plugin Infrastructure Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let Rencord load plugins from `plugins/<id>/` (a `manifest.json` + a `.wasm` module) at startup, dispatched through the same `Plugin` trait and `Rencord` entry list that `plugins::builtin()` already uses, with no change to existing native plugins.

**Architecture:** A `WasmPlugin` adapter wraps a `wasmi` instance and implements `rencord::Plugin`; each trait method calls an optionally-exported `rc_<hook>` guest function over a JSON/linear-memory ABI, or returns the trait's existing default when the export is absent. `Rencord::load()` gains one step: scan `plugins/` and push a `WasmPlugin` per valid folder into the same `entries` vec it already builds from `plugins::builtin()`.

**Tech Stack:** Rust, `wasmi` (pure-Rust WASM interpreter, no JIT), `wat` (dev-dependency, compiles inline WAT text to wasm bytes for tests — no `wasm32-unknown-unknown` toolchain needed to test this plan), `serde_json`.

**Spec:** `docs/superpowers/specs/2026-12-14-rencord-wasm-plugins-design.md`

## Global Constraints

- `wasmi`, not `wasmtime` (spec: Constraints/Approaches — no JIT, no new native build dependency).
- No WASI, no host imports beyond what this plan defines. A guest module gets no filesystem, clock, environment, or network access (spec: Constraints).
- Every hook call is fuel-bounded; running out of fuel is a trap (spec: Fuel-bounded calls).
- A trap, a missing required export mismatch, or malformed guest output disables that plugin without affecting the client or other plugins — achieved by having `WasmPlugin`'s trait methods `panic!` on those conditions, so the existing `Entry::guarded`'s `catch_unwind` (already in `crates/rencord/src/lib.rs`, unmodified) disables it exactly as it does a panicking native plugin today.
- `SettingDef`'s `key`/`label`/`description`/text fields are `&'static str`. Manifest-loaded strings become `&'static str` via `Box::leak` once per plugin load (not per hook call) — an accepted one-time leak, not a per-call cost.
- Plugin storage is capped at 8 MiB per plugin (spec: Storage).
- `OpenExternal`'s URI scheme is allow-listed to `https:` and `steam:` only (spec: Host-mediated actions), matching the existing native `OpenUrl` action's https-only gate (`crates/rencord/src/lib.rs:61`, `apps/rustcord/src/app.rs:3928`).

## Review Focus

- A `manifest.json` that's missing a required field or isn't valid JSON must make `Rencord::load()` skip that one plugin folder (logged), not panic or stop loading the rest. (Task 7)
- Two plugin folders declaring the same manifest `id` must not both end up enabled with the same id colliding in saved settings — the second one loaded is skipped (logged), the first wins. (Task 7)
- A guest module that allocates far more memory than a normal plugin needs (not just an infinite loop) must be bounded too, not only fuel — `wasmi`'s `Store` needs a memory limit set alongside the fuel budget. (Task 3)
- `OpenExternal`'s scheme check must reject case variants, surrounding whitespace, and non-matching schemes (`HTTPS://…`, ` javascript:…`, `steam:/../https://evil`) — a naive `starts_with("https://")` is not enough. (Task 6)
- Saving plugin storage that exceeds the 8 MiB cap must leave the previously saved data on disk untouched (reject-and-keep-old), not write a truncated or partial file. (Task 6)

---

## File Structure

- Create: `crates/rencord/src/wasm/mod.rs` — module root, re-exports.
- Create: `crates/rencord/src/wasm/abi.rs` — pointer/length packing, fuel budget constant.
- Create: `crates/rencord/src/wasm/manifest.rs` — `Manifest`, loading, conversion to `SettingDef`.
- Create: `crates/rencord/src/wasm/plugin.rs` — `WasmPlugin`, the `Plugin` impl for existing + new hooks.
- Create: `crates/rencord/src/wasm/actions.rs` — `HostAction`, the `OpenExternal` scheme allow-list.
- Create: `crates/rencord/src/wasm/storage.rs` — capped per-plugin load/save.
- Modify: `crates/rencord/Cargo.toml` — add `wasmi`, dev-dep `wat`.
- Modify: `crates/rencord/src/lib.rs` — new `Plugin` trait hooks (defaulted), new `Rencord` dispatch methods, `Rencord::load()` scans `plugins/`.

## Task 1: ABI packing + fuel budget

**Files:**
- Create: `crates/rencord/src/wasm/abi.rs`
- Modify: `crates/rencord/Cargo.toml` (add `wasmi = "0.47"` — pin to whatever is current when implementing)

**Interfaces:**
- Produces: `pub const FUEL_BUDGET: u64`; `pub fn pack_ptr_len(ptr: u32, len: u32) -> i64`; `pub fn unpack_ptr_len(packed: i64) -> (u32, u32)`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn packs_and_unpacks_a_pointer_and_length() {
    assert_eq!(unpack_ptr_len(pack_ptr_len(0, 0)), (0, 0));
    assert_eq!(unpack_ptr_len(pack_ptr_len(1234, 5678)), (1234, 5678));
    assert_eq!(unpack_ptr_len(pack_ptr_len(u32::MAX, u32::MAX)), (u32::MAX, u32::MAX));
}
```

- [ ] **Step 2: Run test to verify it fails** — `cargo test -p rencord packs_and_unpacks` — expected: FAIL, `pack_ptr_len` not found.
- [ ] **Step 3: Implement `pack_ptr_len`/`unpack_ptr_len`/`FUEL_BUDGET = 10_000_000` in `crates/rencord/src/wasm/abi.rs`.** Pack as `((ptr as u64) << 32) | len as u64`, bit-cast to `i64`.
- [ ] **Step 4: Run test to verify it passes** — same command — expected: PASS.
- [ ] **Step 5: Commit.**

## Task 2: Manifest loading

**Files:**
- Create: `crates/rencord/src/wasm/manifest.rs`

**Interfaces:**
- Consumes: `rencord::settings::{SettingDef, SettingKind}` (existing).
- Produces: `pub struct Manifest { pub id: String, pub name: String, pub description: String, pub author: String, pub version: String, pub storage: bool, settings: Vec<ManifestSetting> }`; `pub fn Manifest::load(path: &std::path::Path) -> Result<Manifest, String>`; `pub fn Manifest::setting_defs(&self) -> Vec<SettingDef>`; `pub fn Manifest::to_plugin_meta(&self) -> PluginMeta` — builds the full `PluginMeta` a `Plugin::meta()` impl needs: `id`/`name`/`description` are `Box::leak`ed once each into `&'static str`; `authors` is a single-element `Box::leak`ed `&'static [&'static str]` holding just `self.author`; `vencord_equivalent` is always `None` (a WASM plugin isn't a Vencord port by definition); `default_enabled` is always `false` (a newly dropped-in plugin starts off, same reasoning `FakeNitro` already uses for anything that changes send/stream behavior — the user turns it on once they've reviewed it).

- [ ] **Step 1: Write the failing tests**

```rust
const SAMPLE: &str = r#"{
  "id": "OpenSteamLinksInApp",
  "name": "Open Steam Links In App",
  "description": "Opens steam: links in Steam instead of the browser.",
  "author": "you",
  "version": "1.0.0",
  "settings": [
    { "kind": "bool", "key": "enabled", "label": "Enabled", "description": "", "default": true }
  ]
}"#;

#[test]
fn loads_a_manifest_from_json() {
    let m: Manifest = serde_json::from_str(SAMPLE).unwrap();
    assert_eq!(m.id, "OpenSteamLinksInApp");
    assert_eq!(m.settings_defs().len(), 1);
}

#[test]
fn a_missing_required_field_is_a_load_error() {
    assert!(serde_json::from_str::<Manifest>(r#"{"name": "no id"}"#).is_err());
}

#[test]
fn to_plugin_meta_leaks_the_strings_and_fills_in_the_rest() {
    let m: Manifest = serde_json::from_str(SAMPLE).unwrap();
    let meta = m.to_plugin_meta();
    assert_eq!(meta.id, "OpenSteamLinksInApp");
    assert_eq!(meta.name, "Open Steam Links In App");
    assert_eq!(meta.authors, &["you"]);
    assert_eq!(meta.vencord_equivalent, None);
    assert!(!meta.default_enabled);
}
```

- [ ] **Step 2: Run tests to verify they fail** — `cargo test -p rencord manifest` — expected: FAIL (types don't exist).
- [ ] **Step 3: Implement `Manifest`, `ManifestSetting` (mirroring `SettingKind`'s variants: `bool`, `text`, `number`, `select`), `load`, `setting_defs`, `leak_meta`** in `crates/rencord/src/wasm/manifest.rs`. `id`/`name`/`description`/`author`/`version` are required (no `#[serde(default)]`); `settings` and `storage` default to empty/false.
- [ ] **Step 4: Run tests to verify they pass** — expected: PASS.
- [ ] **Step 5: Commit.**

## Task 3: `WasmPlugin` core — instantiate, call existing hooks, fuel + memory bounds

**Files:**
- Create: `crates/rencord/src/wasm/plugin.rs`
- Modify: `crates/rencord/src/wasm/mod.rs` (re-export `WasmPlugin`)
- Modify: `crates/rencord/Cargo.toml` (dev-dependency `wat = "1"`)

**Interfaces:**
- Consumes: `crate::wasm::abi::{FUEL_BUDGET, pack_ptr_len, unpack_ptr_len}`, `crate::wasm::manifest::Manifest`, `crate::{Plugin, PluginMeta, Cx, SettingDef, ...}` (existing trait from `lib.rs`).
- Produces: `pub struct WasmPlugin`; `pub fn WasmPlugin::load(wasm_bytes: &[u8], manifest: &Manifest) -> Result<WasmPlugin, String>`; implements `Plugin` for the hooks that already exist on the trait today (`before_send`, `before_edit`, `message_create`, `message_update`, `message_delete`, `typing`, `reply_mention`, `message_actions`, `run_message_action`, `meta`, `settings`, `start`, `stop`). Each delegates to a private `fn call_hook<I: serde::Serialize, O: serde::de::DeserializeOwned>(&mut self, name: &str, input: &I) -> Option<O>` that returns `None` when `name` isn't exported, and otherwise writes `input` as JSON into guest memory via the guest's `rc_alloc`, calls `rc_<name>`, reads/parses the JSON result, calls `rc_dealloc` on both buffers, and **panics** (not `Result`) on any trap, fuel exhaustion, or JSON that fails to parse — relying on `Entry::guarded`'s existing `catch_unwind` (unchanged) to turn that into "plugin disabled", matching a panicking native plugin today.
- Guest contract required for `WasmPlugin::load` to succeed: exports `memory`, `rc_alloc(i32) -> i32`, `rc_dealloc(i32, i32)`. Missing any of these three is a load error, not a panic later.

- [ ] **Step 1: Write the failing tests**

Build tiny guest modules inline with the `wat` crate — no `wasm32-unknown-unknown` toolchain needed:

```rust
fn wat_module(src: &str) -> Vec<u8> { wat::parse_str(src).unwrap() }

#[test]
fn a_plugin_with_no_exports_behaves_like_an_unimplemented_native_hook() {
    let bytes = wat_module(r#"(module
        (memory (export "memory") 1)
        (func (export "rc_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "rc_dealloc") (param i32 i32))
    )"#);
    let manifest: Manifest = serde_json::from_str(r#"{"id":"x","name":"x","description":"","author":"","version":"0"}"#).unwrap();
    let mut p = WasmPlugin::load(&bytes, &manifest).unwrap();
    let cx = Cx { me: None, settings: &PluginSettings::new(vec![], Default::default()) };
    assert!(p.typing(&cx, Id(1))); // trait default: true
}

#[test]
fn a_trapping_hook_panics_instead_of_returning() {
    let bytes = wat_module(r#"(module
        (memory (export "memory") 1)
        (func (export "rc_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "rc_dealloc") (param i32 i32))
        (func (export "rc_typing") (param i32 i32) (result i64) unreachable)
    )"#);
    let manifest: Manifest = serde_json::from_str(r#"{"id":"x","name":"x","description":"","author":"","version":"0"}"#).unwrap();
    let mut p = WasmPlugin::load(&bytes, &manifest).unwrap();
    let cx = Cx { me: None, settings: &PluginSettings::new(vec![], Default::default()) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| p.typing(&cx, Id(1))));
    assert!(result.is_err());
}

#[test]
fn a_module_missing_rc_alloc_fails_to_load() {
    let bytes = wat_module(r#"(module (memory (export "memory") 1))"#);
    let manifest: Manifest = serde_json::from_str(r#"{"id":"x","name":"x","description":"","author":"","version":"0"}"#).unwrap();
    assert!(WasmPlugin::load(&bytes, &manifest).is_err());
}

#[test]
fn a_module_that_allocates_past_the_memory_limit_traps_instead_of_hanging_the_host() {
    // a guest that tries to grow memory far past what one plugin should need
    let bytes = wat_module(r#"(module
        (memory (export "memory") 1)
        (func (export "rc_alloc") (param i32) (result i32) (drop (memory.grow (i32.const 20000))) (i32.const 0))
        (func (export "rc_dealloc") (param i32 i32))
        (func (export "rc_typing") (param i32 i32) (result i64) (i64.const 0))
    )"#);
    let manifest: Manifest = serde_json::from_str(r#"{"id":"x","name":"x","description":"","author":"","version":"0"}"#).unwrap();
    let mut p = WasmPlugin::load(&bytes, &manifest).unwrap();
    let cx = Cx { me: None, settings: &PluginSettings::new(vec![], Default::default()) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| p.typing(&cx, Id(1))));
    assert!(result.is_err());
}
```

- [ ] **Step 2: Run tests to verify they fail** — `cargo test -p rencord wasm::plugin` — expected: FAIL, `WasmPlugin` not found.
- [ ] **Step 3: Implement `WasmPlugin`.** Engine config: `Config::default().consume_fuel(true)`; `StoreLimitsBuilder::new().memory_size(64 * 1024 * 1024).build()` installed via `Store::limiter` so a guest can't grow memory past 64 MiB. `load()` instantiates, reads the export list into a `HashSet<String>`, fetches typed `rc_alloc`/`rc_dealloc`, errors if any required export/the memory export is absent. `call_hook` sets `store.set_fuel(FUEL_BUDGET)` before every call.
- [ ] **Step 4: Run tests to verify they pass** — expected: PASS.
- [ ] **Step 5: Commit.**

## Task 4: New `Plugin` trait hooks + `Rencord` dispatch methods

**Files:**
- Modify: `crates/rencord/src/lib.rs`

**Interfaces:**
- Produces, all with a default no-op/empty return (added to the existing `pub trait Plugin`): `decorate_user(&mut self, cx: &Cx, user: &discord::model::User) -> Vec<Badge>`; `filter_emoji(&mut self, cx: &Cx, candidates: &[(Id, bool)]) -> Option<Vec<Id>>` (each pair is an emoji id and whether it's already usable without this plugin — the caller resolves that before calling in, so no closure/function pointer has to cross the JSON ABI boundary in Task 5); `quick_reactions(&mut self, cx: &Cx, msg: &Message) -> Vec<String>` (emoji names/ids as strings); `resolve_image_url(&mut self, cx: &Cx, attachment: &discord::model::Attachment) -> Option<String>`; `before_open_url(&mut self, cx: &Cx, url: &str) -> UrlAction` (new enum: `Default`, `Handled`); `member_add`/`member_update(&mut self, cx: &Cx, guild: Id, member: &discord::model::GuildMember)` and `member_remove(&mut self, cx: &Cx, guild: Id, user: &discord::model::User)` (Discord's real `GUILD_MEMBER_REMOVE` gateway event carries only the guild and the user, not a full member — no nick/roles to give). `discord::model::GuildMember` doesn't exist yet; add it to `crates/discord/src/model.rs` as `{ pub user: User, pub nick: Option<String>, pub roles: Vec<Id> }`, `#[derive(Clone, Debug, Default, Deserialize, Serialize)] #[serde(default)]`, matching the style of the existing `PartialMember`/`ProfileMember` structs there. `ban_add`/`ban_remove(&mut self, cx: &Cx, guild: Id, user: &discord::model::User)`; `voice_state_update(&mut self, cx: &Cx, guild: Id, user: Id, channel: Option<Id>)`; `tick(&mut self, cx: &Cx, quests: &[discord::commerce::Quest]) -> Vec<HostAction>` (the spec requires `rc_tick` to see the current quest list; `discord::commerce::{Quest, QuestList, ...}` currently derive `Deserialize` only — add `Serialize` to that derive list too, a mechanical one-line change, no design decision); `composer_button(&mut self, cx: &Cx) -> Option<ComposerButton>` (new struct: `icon: String, tooltip: String`).
- Produces on `impl Rencord`, one per hook above, following the exact shape `before_send`/`message_actions` already use (iterate enabled `entries`, `guarded`, aggregate): `decorate_user`, `filter_emoji`, `quick_reactions`, `resolve_image_url`, `before_open_url`, `member_add`, `member_remove`, `member_update`, `ban_add`, `ban_remove`, `voice_state_update`, `tick(&mut self, quests: &[discord::commerce::Quest]) -> Vec<HostAction>`, `composer_buttons` (plural: `Vec<(usize, ComposerButton)>`, mirroring `message_actions`'s `(index, …)` pairing).
- `Badge { icon: String, tooltip: String }` — new, exported from `lib.rs`.

- [ ] **Step 1: Write the failing tests**

In `crates/rencord/src/lib.rs`'s existing `#[cfg(test)]` area (create one if absent), add a tiny test-only `struct Probe` implementing only `meta()` and one overridden hook, then:

```rust
#[test]
fn decorate_user_is_dispatched_to_every_enabled_plugin() {
    struct Probe;
    impl Plugin for Probe {
        fn meta(&self) -> PluginMeta { PluginMeta { id: "Probe", name: "Probe", description: "", authors: &[], vencord_equivalent: None, default_enabled: true } }
        fn decorate_user(&mut self, _cx: &Cx, _user: &discord::model::User) -> Vec<Badge> {
            vec![Badge { icon: "x".into(), tooltip: "y".into() }]
        }
    }
    let mut r = Rencord::from_entries(vec![Box::new(Probe)]); // test-only constructor, see Step 3
    let badges = r.decorate_user(&discord::model::User::default());
    assert_eq!(badges.len(), 1);
}

#[test]
fn tick_collects_host_actions_from_every_enabled_plugin() {
    struct Probe;
    impl Plugin for Probe {
        fn meta(&self) -> PluginMeta { PluginMeta { id: "Probe", name: "Probe", description: "", authors: &[], vencord_equivalent: None, default_enabled: true } }
        fn tick(&mut self, _cx: &Cx, _quests: &[discord::commerce::Quest]) -> Vec<HostAction> { vec![HostAction::QuestEnroll { quest_id: Id(1) }] }
    }
    let mut r = Rencord::from_entries(vec![Box::new(Probe)]);
    assert_eq!(r.tick(&[]).len(), 1);
}
```

- [ ] **Step 2: Run tests to verify they fail** — `cargo test -p rencord dispatched_to_every_enabled` — expected: FAIL (methods don't exist).
- [ ] **Step 3: Implement.** Add the trait methods (defaults as specified above — empty `Vec`, `None`, `UrlAction::Default`, or doing nothing) and the `Rencord` dispatch methods, each copying `before_send`'s/`message_actions`'s existing iteration-over-enabled-entries shape. `Rencord`'s own fields (`entries`, `path`, `me`, `theme`) are private, so add a `#[cfg(test)] pub(crate) fn from_entries(plugins: Vec<Box<dyn Plugin>>) -> Rencord` test-only constructor that builds one `Entry` per plugin with `enabled: true` (the `Entry` struct's fields are already `pub`).
- [ ] **Step 4: Run tests to verify they pass** — expected: PASS.
- [ ] **Step 5: Commit.**

## Task 5: Wire the new hooks into `WasmPlugin`

**Files:**
- Modify: `crates/rencord/src/wasm/plugin.rs`

**Interfaces:**
- Consumes: Task 4's trait methods; Task 3's `call_hook`.
- Produces: `WasmPlugin`'s implementations of every Task-4 hook, each calling `call_hook("rc_<name>", &input).unwrap_or_default()` (or the hook's specific empty/default value when `call_hook` returns `None`).

- [ ] **Step 1: Write the failing tests** — one WAT module per hook family is excessive; cover the three distinct *shapes* (plain data-in/data-out, the `Vec<HostAction>` shape, and the `Option<ComposerButton>` shape) since the rest are mechanically identical to Task 3's pattern:

```rust
#[test]
fn rc_decorate_user_returns_badges_from_the_guest() {
    // a guest whose rc_decorate_user ignores input and returns one fixed badge JSON
    // assert WasmPlugin::decorate_user(...) == that badge
}

#[test]
fn rc_tick_returns_host_actions_from_the_guest() {
    // guest's rc_tick returns `[{"QuestEnroll":{"quest_id":1}}]`
    // assert WasmPlugin::tick(...) == vec![HostAction::QuestEnroll { quest_id: Id(1) }]
}

#[test]
fn rc_composer_button_absent_export_returns_none() {
    // the Task 3 "no exports" module; assert WasmPlugin::composer_button(...) is None
}
```

- [ ] **Step 2: Run tests to verify they fail.**
- [ ] **Step 3: Implement the remaining `Plugin` methods on `WasmPlugin`** (mechanical repetition of Task 3's `call_hook` pattern for each Task-4 hook).
- [ ] **Step 4: Run tests to verify they pass.**
- [ ] **Step 5: Commit.**

## Task 6: `HostAction`, the `OpenExternal` allow-list, and capped storage

**Files:**
- Create: `crates/rencord/src/wasm/actions.rs`
- Create: `crates/rencord/src/wasm/storage.rs`

**Interfaces:**
- Consumes: `crate::HostAction` — already defined in `crates/rencord/src/lib.rs` by Task 4 (needed early for `tick`'s return type), with exactly this plan's intended shape (`OpenExternal { uri: String }`, `QuestEnroll { quest_id: Id }`, `QuestHeartbeat { quest_id: Id, terminal: bool }`, `QuestVideoProgress { quest_id: Id, timestamp_secs: u32 }`, deriving `Serialize`/`Deserialize`). **Do not redefine it in `wasm/actions.rs` — this task only adds the allow-list function and storage, both of which operate on or alongside the existing `HostAction`, not a new one.**
- Produces: `pub fn allowed_external_uri(uri: &str) -> bool`; `pub const STORAGE_CAP_BYTES: usize = 8 * 1024 * 1024`; `pub fn load_storage(dir: &Path, plugin_id: &str) -> Vec<u8>` (empty `Vec` if absent/unreadable); `pub fn save_storage(dir: &Path, plugin_id: &str, data: &[u8]) -> Result<(), String>` (errors, and writes nothing, when `data.len() > STORAGE_CAP_BYTES`).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn allows_https_and_steam_only() {
    assert!(allowed_external_uri("https://example.com"));
    assert!(allowed_external_uri("steam://openurl/https://example.com"));
    assert!(!allowed_external_uri("http://example.com"));
    assert!(!allowed_external_uri("file:///etc/passwd"));
    assert!(!allowed_external_uri("javascript:alert(1)"));
}

#[test]
fn scheme_check_is_not_fooled_by_case_or_leading_whitespace() {
    assert!(allowed_external_uri("HTTPS://example.com"));
    assert!(!allowed_external_uri(" javascript:alert(1)"));
    assert!(!allowed_external_uri("\tjavascript:alert(1)"));
}

#[test]
fn storage_round_trips_through_save_and_load() {
    let dir = tempdir();
    save_storage(dir.path(), "demo", b"hello").unwrap();
    assert_eq!(load_storage(dir.path(), "demo"), b"hello");
}

#[test]
fn storage_over_the_cap_is_rejected_and_old_data_kept() {
    let dir = tempdir();
    save_storage(dir.path(), "demo", b"hello").unwrap();
    let huge = vec![0u8; STORAGE_CAP_BYTES + 1];
    assert!(save_storage(dir.path(), "demo", &huge).is_err());
    assert_eq!(load_storage(dir.path(), "demo"), b"hello");
}
```

- [ ] **Step 2: Run tests to verify they fail.**
- [ ] **Step 3: Implement.** `allowed_external_uri`: trim the input, lowercase only the scheme portion (up to the first `:`), compare against `["https", "steam"]`. `save_storage`/`load_storage`: plain file at `dir/<plugin_id>.json`; use the `tempfile` crate (or `std::env::temp_dir` + a unique suffix) for the test helper `tempdir()` if the workspace doesn't already depend on `tempfile` — check first and reuse what's there.
- [ ] **Step 4: Run tests to verify they pass.**
- [ ] **Step 5: Commit.**

## Task 7: `Rencord::load()` scans `plugins/`

**Files:**
- Modify: `crates/rencord/src/lib.rs` (`Rencord::load`)

**Interfaces:**
- Consumes: `crate::wasm::{Manifest, WasmPlugin}`.
- Produces: `Rencord::load`'s existing signature is unchanged (`pub fn load(path: Option<PathBuf>) -> Self`); it now also looks for a `plugins` directory as a sibling of `path` (when `path` is `Some`) and appends one `WasmPlugin` per valid subfolder to `entries`, after the builtins.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn load_finds_a_valid_plugin_folder_and_skips_an_invalid_one() {
    let dir = tempdir();
    let plugins = dir.path().join("plugins");
    write_plugin_folder(&plugins.join("Good"), VALID_MANIFEST, &wat_module(MINIMAL_GUEST));
    std::fs::create_dir_all(plugins.join("Bad")).unwrap(); // no manifest.json at all
    let r = Rencord::load(Some(dir.path().join("rencord.json")));
    assert!(r.entries().iter().any(|e| e.meta.id == "Good"));
    assert_eq!(r.entries().iter().filter(|e| e.meta.id == "Bad").count(), 0);
}

#[test]
fn load_skips_the_second_plugin_folder_with_a_duplicate_id() {
    let dir = tempdir();
    let plugins = dir.path().join("plugins");
    write_plugin_folder(&plugins.join("First"), DUPLICATE_ID_MANIFEST, &wat_module(MINIMAL_GUEST));
    write_plugin_folder(&plugins.join("Second"), DUPLICATE_ID_MANIFEST, &wat_module(MINIMAL_GUEST));
    let r = Rencord::load(Some(dir.path().join("rencord.json")));
    assert_eq!(r.entries().iter().filter(|e| e.meta.id == "Dup").count(), 1);
}
```

- [ ] **Step 2: Run tests to verify they fail.**
- [ ] **Step 3: Implement the scan in `Rencord::load`.** For each entry in `plugins/*`: read `manifest.json` (skip + log on error), read `plugin.wasm`, `WasmPlugin::load` (skip + log on error), skip (+ log) if `meta.id` already present in `entries`, otherwise push with the saved `enabled`/`settings` from `rencord.json` the same way builtins already get theirs.
- [ ] **Step 4: Run tests to verify they pass.**
- [ ] **Step 5: Commit.**

---

## What's next (not in this plan)

- `apps/rustcord` call sites for the new hooks (drawing badges/buttons, firing `rc_tick` from the UI loop, wiring gateway member/ban/voice events through to `Rencord`), **including actually consuming `HostAction`** (checking `allowed_external_uri` before opening anything, making the quest REST calls) — `allowed_external_uri` and the `HostAction` variants exist and are tested, but nothing in this plan calls them; that's intentional, not an oversight, same treatment as everything else in this list.
- The 3 new `crates/discord` REST methods for quest enroll/heartbeat/video-progress.
- The 9 plugins themselves (`rustcord-plugins` workspace), and a packaging script.
- **Gap found during implementation (Task 7), not covered by any task in this plan:** Task 6 built `load_storage`/`save_storage`, fully reviewed and safe, but no task ever specified *how a guest actually uses them* — there's no hook export for "give me my saved bytes" and no output shape for "please save these bytes", so `WasmPlugin` never calls either function. Designing that (likely: `WasmPlugin::load` calls `load_storage` once and passes the bytes as part of every hook's `cx`, and hook outputs gain an optional `save: Option<Vec<u8>>` that `call_hook` writes back out via `save_storage` when present) belongs in the same follow-up plan as the items above, not retrofitted here.
- **Minor, deferred:** if a plugin's folder fails to load on one run (bad manifest, corrupt `.wasm`), its previously saved settings in `rencord.json` are dropped the next time anything calls `Rencord::save()`, since the entry no longer exists to be written back out. Native plugins can't hit this (their id list is fixed by the binary); WASM plugins can, since their files can disappear or break between runs. A fix would keep the loaded `ConfigFile`'s untouched entries around and merge them back in on save, rather than reconstructing the file purely from current `entries`.
- **Security requirement for whoever wires `HostAction`/`resolve_image_url` into `apps/rustcord` (from the final whole-branch review, not fixed in this plan since nothing consumes these yet):** `resolve_image_url`'s replacement URL is an unrestricted outbound channel — a plugin sees every message and can encode its content into a URL's query string, which the host then fetches. Restrict accepted replacement URLs to Discord's own CDN hosts over `https:`. Separately, `allowed_external_uri`'s `steam:` allowance is wider than it needs to be for `OpenSteamLinksInApp` (the spec's own example of an attempted bypass, `steam:/../https://evil`, is accepted as written, because it's a syntactically valid `steam:` URI, which is what the function is deliberately checking at the scheme level only) — narrow it to `steam://openurl/https://…` specifically, and have the opener use the *trimmed* string the check validated, not the original untrimmed one.
- **Minor, deferred, from the final review:** `Manifest::load` doesn't apply storage's id rules (reject empty/`.`/`..`/separators/NUL/`:`/reserved names, and a length cap — storage's hex-encoding roughly halves the usable budget before OS filename limits, so cap around 64 bytes) at manifest-load time, so a plugin with a bad id loads fine and only fails later, silently, the first time it tries to save. Apply the same check `storage.rs` already has, earlier.
- **Minor, deferred:** `mod wasm` in `crates/rencord/src/lib.rs` is private; whoever wires `apps/rustcord` to actually call `allowed_external_uri` or consume `HostAction` will need to re-export what's needed (not make the whole module public pre-emptively).
- **Minor, deferred:** `save_storage`/`load_storage` take a directory as a parameter; the spec's own stated convention is `plugins/<id>/data.json` (so deleting a plugin's folder deletes its data too) — whoever wires storage to a guest (also still-undesigned, see above) should pass `plugins/<id>/` as that directory, not a shared one.
- **Minor, deferred:** `decorate_user` and similarly-shaped hooks build their JSON input before checking whether the guest even exports that hook, and nothing caches a hook's result across frames — a hook like `decorate_user` that runs once per visible name per frame has no backoff. Worth a cache or a tick-scoped budget once real UI call sites exist.
- **Minor, deferred:** `plugin.wasm` is read from disk with no size cap before being handed to `wasmi::Module::new`; `PluginMeta` doesn't carry the manifest's `version` (so there's nothing to show in a future plugin list UI, though it's a valid field in the manifest).

These need this infrastructure to exist and be reviewed first; plan them next once this lands.
