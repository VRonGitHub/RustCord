# Rencord WASM plugins — design

## Intent and why

RustCord (fork of VRonGitHub/RustCord, this repo) ships 28 native plugins under
`crates/rencord/src/plugins/`, all compiled into the binary. Adding or changing one
means editing Rust and rebuilding the whole app. The user wants a `plugins/` folder
where dropping files in (and restarting RustCord — no hot-reload needed) makes a
plugin run, the way BetterDiscord's plugin folder works, but adapted to a native,
non-web client.

The actual target list (9 plugins, after cross-checking the user's BetterDiscord
folder against what RustCord already ships natively) is, by required capability:

| Plugin | Needs |
|---|---|
| OpenSteamLinksInApp | intercept a link click, ask the host to open it externally |
| ShowBadgesInChat | per-user decoration data next to names (chat/member list/DMs) |
| HideDisabledEmojis | filter the emoji picker's list by what the user can use |
| MoreQuickReacts | extra quick-reaction buttons on a message's hover toolbar |
| UncompressedImages | rewrite an image attachment's URL before it's drawn |
| ServerActivityLog | guild member add/remove/update, ban add/remove, voice moves; its own log storage |
| VoiceMessages | record + send a voice note (host's existing mic/Opus pipeline, plugin only triggers it) |
| QuestPlayStreamCompleter | enroll in a quest, periodic heartbeat while "playing" |
| QuestVideoCompleter | enroll in a quest, periodic heartbeat while "watching" |

Five more of the user's original 14 (BetterNsfwTag, FakeNitro/YABDP4Nitro,
ShowHiddenChannels, GameActivityToggle, the base of MessageLoggerV2) already exist
as built-in Rencord plugins and need nothing — not listed above, not part of this
design.

## Goals

- A `plugins/<id>/` folder (manifest + compiled `.wasm`) that Rencord loads at
  startup alongside `plugins::builtin()`, with no changes to how `Rencord` already
  dispatches hooks (`each`, `before_send`, `message_actions`, …) to `Box<dyn Plugin>`.
- Cover the 9 plugins above without inventing capabilities they don't need.
- Keep every plugin's blast radius small: no raw network or filesystem access from
  inside a WASM module. Anything that needs the network or hardware (Discord's REST
  API, the microphone) is a named action the host performs on the plugin's behalf.
- A crash or trap in a plugin disables that plugin, like a panicking native plugin
  does today (`Entry::guarded`); it never takes the client down.

## Non-goals

- A capability-grant UI, a plugin marketplace/catalog, or signature verification.
  Out of scope — there's no appetite for it right now, and it's easy to add later
  without breaking the ABI (it would gate *loading*, not change the hook contracts).
- Hot-reload. Restarting RustCord to pick up a new or changed plugin is fine.
- Letting a WASM plugin draw arbitrary UI. Plugins return data; the host draws it
  with its own egui widgets (the same shape `message_actions` already uses for
  context-menu entries).
- Porting MessageLoggerV2's extras (attachment caching, its own backup/export
  system, its analytics beacon — the last one we wouldn't port regardless, see the
  brainstorming conversation). The base plugin already exists natively.

## Constraints

- `wasmi` (pure Rust, no JIT, no new native build dependency) over `wasmtime`: these
  plugins are short, event-driven calls, not hot loops, so the interpreter's slower
  throughput doesn't matter, and it keeps RustCord's "no extra runtime" posture.
- `rust-version.workspace` and the existing `[profile.release] lto, strip` stay as
  they are; `wasmi` is added once to `crates/rencord/Cargo.toml`.
- Plugins are built for `wasm32-unknown-unknown`. No WASI: nothing in the guest
  reaches the filesystem, clock, environment or network directly.
- Manifest and settings schema reuse what exists: `SettingDef`/`SettingValue`
  (`crates/rencord/src/settings.rs`) unchanged; a plugin's declared settings are
  just data in its manifest, parsed into the same `Vec<SettingDef>` a native plugin
  returns from `Plugin::settings`.

## Approaches considered

Covered earlier in conversation; recorded here for the written record.

- **Runtime:** `wasmi` (chosen) vs `wasmtime`. `wasmtime` is faster but adds a large
  native dependency (Cranelift) and more build time for every contributor; nothing
  here is CPU-bound enough to need it.
- **Guest entry points:** one `handle_event(json)` dispatcher (chosen against) vs.
  one optional named export per hook (chosen). Named exports mirror the existing
  `Plugin` trait 1:1 — a hook with no export behaves exactly like a trait method
  that wasn't overridden — and the host only calls exports that exist, which is
  also how it will support the host-mediated-action and storage hooks introduced
  for this batch of plugins without redesigning anything already shipped.
- **Capabilities:** a k-audric-style capability-grant system (rejected for now,
  see Non-goals) vs. a closed set of host-mediated actions sized to what these 9
  plugins actually need (chosen).

## Design

### Where plugins live

`crate::paths::config_dir()/plugins/<id>/manifest.json` and `.../plugin.wasm`,
next to the existing `rencord.json` (`apps/rustcord/src/app.rs:729`). Rencord's own
per-plugin storage (see below) lives at `.../plugins/<id>/data.json`, inside the
same folder, so removing a plugin's folder removes its data too.

### Manifest (`manifest.json`)

```json
{
  "id": "OpenSteamLinksInApp",
  "name": "Open Steam Links In App",
  "description": "Opens steam: links in Steam instead of the browser.",
  "author": "you",
  "version": "1.0.0",
  "settings": [
    { "kind": "bool", "key": "enabled", "label": "Enabled", "default": true }
  ]
}
```

`settings` uses the same shape `SettingDef` already serializes to/from
`PluginSettings`; no new schema to design. The manifest does **not** declare which
hooks it implements — the host finds that out directly from the compiled module's
exports (see below), so the manifest can't go stale against the code.

### Host↔guest ABI

Each hook is an **optional** export named `rc_<hook>` (e.g. `rc_before_send`,
`rc_tick`). A plugin exports only the ones it uses; everything else behaves as the
trait's default no-op does today.

Memory protocol (standard for a 32-bit linear-memory boundary, nothing project-specific):
- Guest exports `rc_alloc(len: i32) -> i32` and `rc_dealloc(ptr: i32, len: i32)`.
- Host serializes the hook's input to JSON, calls `rc_alloc` for that many bytes,
  writes the JSON into guest memory at the returned pointer.
- Host calls `rc_<hook>(ptr, len) -> i64`, where the returned `i64` packs
  `(out_ptr << 32) | out_len` pointing at a JSON buffer the guest allocated for its
  output.
- Host reads and deserializes that buffer, then calls `rc_dealloc` on both buffers.
- A trap (OOM, bad pointer, panic in the guest) is caught by `wasmi`'s `Result`
  return, not a Rust panic — `WasmPlugin` turns it into the hook's normal fallback
  value and marks the plugin crashed, same observable behaviour as
  `Entry::guarded` already gives native plugins.
- **Fuel-bounded calls.** Several hooks (`message_actions`, `before_send`, and the
  UI-loop-driven `rc_tick`) run synchronously on the thread that draws the UI, so a
  plugin stuck in a loop would freeze the whole client, not just itself. Every
  call sets `wasmi`'s fuel to a fixed budget first; running out is a trap, handled
  exactly like any other trap above (fallback value, plugin marked crashed). Decided
  now rather than left open, since adding it later would touch every call site.

### `WasmPlugin`: fitting into the existing trait

A new `struct WasmPlugin { store, instance, meta, exports: HashSet<&str> }` that
implements `rencord::Plugin`. Every trait method checks `exports.contains("rc_x")`
before making the ABI call; when absent, it returns the same default the trait
method would. `Rencord::load()` gets one addition: after `plugins::builtin()`, scan
`plugins/` and push a `WasmPlugin` per valid folder into the same `entries` vec nothing
else in `rencord.rs` changes.

### Hook catalog

Reused as-is (already exist): `before_send`, `before_edit`, `message_create`,
`message_update`, `message_delete`, `typing`, `reply_mention`, `message_actions`,
`run_message_action`.

New, needed by this batch:

| Hook | Used by | Shape |
|---|---|---|
| `rc_decorate_user(user, context)` | ShowBadgesInChat | returns extra badge descriptors (icon id + tooltip) the host draws next to a name |
| `rc_filter_emoji(list, can_use)` | HideDisabledEmojis | returns the subset of the picker's emoji list to show |
| `rc_quick_reactions(msg)` | MoreQuickReacts | returns extra emoji to offer on the hover toolbar |
| `rc_resolve_image_url(attachment)` | UncompressedImages | returns a replacement URL, or nothing to keep the default |
| `rc_before_open_url(url)` | OpenSteamLinksInApp | returns `Handled` (host does nothing further) or `Default` |
| `rc_member_add` / `rc_member_remove` / `rc_member_update` | ServerActivityLog | guild member gateway events, mirroring `message_create`'s shape |
| `rc_ban_add` / `rc_ban_remove` | ServerActivityLog | ditto, for bans |
| `rc_voice_state_update` | ServerActivityLog | a member's voice channel changed |
| `rc_tick` | QuestPlayStreamCompleter, QuestVideoCompleter | called every ~5s by the host's existing UI loop; input includes the current `QuestList` (RustCord already models this in `crates/discord/src/commerce.rs`, fetched from `GET /quests/@me` — nothing new to fetch, just to pass through) |
| `rc_composer_button` | VoiceMessages | called once when the composer toolbar is built; returns an optional `{ icon, tooltip }` registering a hold-to-record button. Decided: automatic, no UI, for the quest completers (see below); a press-and-hold button for VoiceMessages. |

Each new hook needs exactly one call site added where the host already has that
data (e.g. `rc_decorate_user` called from wherever usernames are drawn today). That
one-line call site per hook is the only "core" change any of this requires — it's
the cost of adding an extension point, not a special case for any one plugin.

### Host-mediated actions

A plugin never calls the network or hardware itself. Any hook (most relevantly
`rc_tick` and `rc_before_open_url`) may include a list of actions in its JSON
output, from a closed enum the host executes with its own clients:

```rust
enum HostAction {
    OpenExternal { uri: String },                        // OpenSteamLinksInApp —
                                                          // scheme allow-list only
                                                          // (https:, steam:), same
                                                          // gate the native OpenUrl
                                                          // action already uses
                                                          // (lib.rs:61, app.rs:3928)
    QuestEnroll { quest_id: Id },                         // Quest completers
    QuestHeartbeat { quest_id: Id, terminal: bool },      // PLAY_ON_DESKTOP quests
    QuestVideoProgress { quest_id: Id, timestamp_secs: u32 }, // WATCH_VIDEO quests
}
```

**Decided: quest completers are headless.** `rc_tick` sees an eligible,
unenrolled/in-progress quest and enrolls + heartbeats/video-progresses on its own —
no quest panel UI needed, matching the "automate it" point of these two plugins.

**Decided: VoiceMessages is a press-and-hold button**, not a generic
`RecordAndSendVoiceMessage` action fired once. There's nothing for the WASM guest
to do mid-gesture (it has no input access and nothing to decide while the button is
held), so it isn't a `HostAction` at all: `rc_composer_button` just registers the
button once; the press/hold-record/release-stop-and-send cycle is composer code the
host already has the pieces for (mic capture + Opus encode in `crates/voice`,
upload in the existing send pipeline), gated on this plugin being enabled. The
plugin is not called again once the button exists.

Confirmed against the real requests your own BD quest plugins make (not guessed):
- **Enroll:** `POST /quests/{id}/enroll`, body `{"location": 2}`.
- **PLAY_ON_DESKTOP:** `POST /quests/{id}/heartbeat`, body
  `{"stream_key": null, "terminal": false}` every 30s; response's
  `progress.PLAY_ON_DESKTOP.value` is the seconds reached.
- **WATCH_VIDEO:** a different endpoint, `POST /quests/{id}/video-progress`, body
  `{"timestamp": <seconds watched so far>}`, sent incrementally (your plugin paces
  it a few seconds ahead of real elapsed time, capped by task length).
- **STREAM_ON_DESKTOP** (watch-a-stream quests): unconfirmed. Your BD plugin doesn't
  call a REST endpoint for this one at all — it spoofs `ApplicationStreamingStore`
  and waits for the *official web client's own code* to notice and send the
  heartbeat. A native client has no equivalent internal sender to piggyback on.
  Likely the same `/heartbeat` endpoint with a real `stream_key` accepts a manual
  call the same way `PLAY_ON_DESKTOP` does, but that's untested — left for the
  builder to verify against a live STREAM_ON_DESKTOP quest before relying on it.

None of `commerce.rs`'s three new endpoints exist yet (it currently only reads
`GET /quests/@me`); adding them is normal `crates/discord` REST client work, not a
plugin concern.

**Simplification worth deciding now:** BetterDiscord's quest completers scan the
*web client's* rendered quest tiles for a button to inject. RustCord has no quest
panel UI at all today, so there's nothing to inject a button into. Given these are
your own plugins and the point is automation, I'd make them headless — `rc_tick`
sees an eligible, unenrolled quest and just enrolls + heartbeats on its own,
no button, no quest panel needed. Flagged in Open Questions below since it changes
scope (building a Quests panel vs. not) if you'd rather have the UI.

### Storage

A plugin that returns `true` for a (manifest-declared) `storage` flag gets a
`rc_load_storage() -> bytes` / passed its last saved bytes as part of context, and
may include a `SaveStorage(bytes)` output alongside its normal return. The host
writes it to `plugins/<id>/data.json`, capped (propose 8 MiB) so a runaway plugin
can't fill the disk. This is the only persistence `ServerActivityLog` needs; it is
not a generic filesystem API.

## What's left to the builder

- `wasmi` dependency + the ABI plumbing (`rc_alloc`/`rc_dealloc` call convention,
  `WasmPlugin`) in `crates/rencord`.
- The one call site per new hook in `apps/rustcord` (decoration hooks need drawing
  code for the returned badge/button data; gateway hooks need wiring into wherever
  RustCord already handles `GUILD_MEMBER_*`/`GUILD_BAN_*`/voice state gateway
  events today — this doc doesn't name that file, the builder should find it).
- The two new REST calls in `crates/discord/src/commerce.rs` for quest
  enroll/heartbeat.
- A small packaging script (`manifest.json` + built `.wasm` → `plugins/<id>/`), akin
  in spirit to k-audric's `extensions/pack.py` but written fresh for this ABI —
  nothing from that repo is reused.
- The 9 plugins themselves, each a small Rust crate built for
  `wasm32-unknown-unknown`, living in the separate `rustcord-plugins` workspace
  already created at `C:\Users\Zro\Desktop\rustcord-plugins`.
- A thin optional helper crate for plugin authors (macros for the alloc/dealloc
  boilerplate) — nice to have, not required for the ABI to work.

## Open questions

Both resolved: quest completers are headless/automatic (no Quests panel); VoiceMessages
is a single press-and-hold composer button, with the host owning the whole
record/stop/send gesture once `rc_composer_button` registers it (see the Hook
catalog and Host-mediated actions sections above).
