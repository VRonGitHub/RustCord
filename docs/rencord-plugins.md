# Rencord plugin formats

RustCord loads external plugins from `~/.config/rustcord/plugins/` (Settings →
Rencord Plugins → *Install Plugin…* / *Open Plugins Folder*). Four formats are
supported, matching what Illegalcord (a Vencord/Equicord fork) accepts:

| Format | Files | Runs? |
| --- | --- | --- |
| Declarative JSON | `name.rencord.json`, `plugin.json`, folder entry `plugin.json` | Fully, natively |
| Vencord / Equicord / Illegalcord `definePlugin` | `name.ts` / `.tsx` / `.js` / `.mjs` / `.cjs` / `.jsx`, or a folder with `index.ts(x)/js/jsx/mjs` (scoped names like `name.desktop.ts` and `name.desktop/` folders work too) | Yes, in a sandboxed QuickJS subset (see below) |
| BetterDiscord | `name.plugin.js` (also plain `.js` with the BD shape) | Yes, same subset |
| CSS themes | any `.css` with a BetterDiscord/Vencord `@meta` banner | Keys under Settings → Themes (themes are not plugins) |

A plugin's settings, on/off state and favourite star persist in
`rencord.json` next to the plugins folder, whatever the format.

## Declarative JSON (recommended)

No JavaScript needed. Hooks are value-rewrites:

```json
{
  "name": "ShrugPlus",
  "description": "Replaces :shrug: and adds a search action.",
  "authors": ["you"],
  "default_enabled": true,
  "commands": ["shrugplus"],
  "settings": [
    { "key": "face", "label": "Shrug face", "type": "text", "default": "¯\\_(ツ)_/¯" }
  ],
  "hooks": {
    "before_send_replace": [{ "find": ":shrug:", "replace": "{setting:face}" }],
    "before_edit_replace": [{ "find": "teh", "replace": "the" }],
    "message_create_replace": [{ "find": "teh", "replace": "the" }],
    "before_send_suffix": "!",
    "before_send_block_patterns": [{ "pattern": "SECRET_TOKEN" }],
    "suppress_typing": true,
    "disable_reply_mention": true,
    "keep_deleted_messages": true,
    "message_actions": [
      { "id": "search", "label": "Search the web",
        "url_template": "https://duckduckgo.com/?q={content_url}", "require_text": true }
    ]
  }
}
```

Replace rules may set `"regex": true` (with `"case_insensitive": true`). Action
URLs support `{content_url}`, `{author_id}`, `{channel_id}`, `{message_id}`,
`{guild_id}` and `{setting:key}`, and must be `https://`. `commands` accept
either plain names or `{ "name", "description", "output", "notice" }` objects
for `/name args` slash commands (`output` sends text with `{args}` and
`{setting:key}` expansion; `notice` shows a local toast without sending).

## definePlugin (Vencord / Equicord / Illegalcord)

Plugins run in an embedded QuickJS sandbox: a memory cap (32 MB), a short
wall-clock deadline per hook, and no filesystem, network or timers. TypeScript
is handled by a conservative transform (imports/exports/types stripped);
anything it cannot parse (JSX bodies, exotic types) still loads as a
non-runnable "JS subset failed" entry showing its metadata and the reason.

What works:

- `start()` / `stop()`
- `onBeforeMessageSend(channelId, messageObj, options)` — mutate
  `messageObj.content`, or return `{ cancel: true }`
- `onBeforeMessageEdit(channelId, messageId, messageObj)` — same
- `flux.MESSAGE_CREATE` / `MESSAGE_UPDATE` / `MESSAGE_DELETE` — the message
  object (camelCase ids as strings) may be mutated; `content` is written back
- `settings` via `definePluginSettings({ key: { type: OptionType.X, … } })`,
  read live as `settings.store.key` (values you save in RustCord are synced in
  before every hook)
- `dependencies: ["OtherPlugin"]` — enabling this plugin enables its deps
- `required: true` — always on, cannot be switched off
- `enabledByDefault`, `tags`, `authors` (`Devs.*` / `EquicordDevs.*` /
  `IllegalcordDevs.*` included)
- `commands: [{ name, description, execute(args, ctx) }]` — `/name args`
  returning a string or `{ content }` sends it; returning `{ notice }` shows a
  local toast
- `FluxDispatcher.subscribe(...)` from inside `start()`
- `Rencord.storage.get/set/delete` and `console.log`/`warn`/`error` (shown in
  the card's **Console / Dev Info** section)

What does not work — and is listed in the plugin's *Partial compatibility*
notes in the Plugins tab: webpack `patches` (RustCord has no Discord web
bundle to patch), React rendering and DOM access (stubbed as no-ops),
Discord stores/modules (`MessageStore`, `@webpack/common`, … — permissive
stubs), `setTimeout`/`setInterval`/`fetch`, folder extras `native.ts`
(desktop IPC) and `style.css` (no CSS engine). Async handlers run only as far
as QuickJS microtasks take them during the call.

```ts
import definePlugin from "@utils/types";
import { definePluginSettings } from "@api/Settings";
import { OptionType } from "@utils/types";

const settings = definePluginSettings({
    suffix: { type: OptionType.STRING, description: "Suffix", default: "!" },
});

export default definePlugin({
    name: "MyPlugin",
    description: "Adds a suffix to my messages",
    authors: [Devs.Me],
    settings,
    onBeforeMessageSend(channelId, msg) {
        msg.content += settings.store.suffix;
    },
});
```

## BetterDiscord

`module.exports = class …` (or a factory returning one). `start()` / `stop()`,
`getName()` / `getAuthor()` / `getVersion()` / `getDescription()` (or the
`@meta` comment) for metadata, and `BdApi.Data.load/save/delete` — persisted in
`rencord.json`. `BdApi.UI.showToast` writes into the plugin's **Console / Dev
Info** log; `BdApi.Patcher`, `BdApi.DOM`, `BdApi.Webpack` and modal surfaces
are stubbed no-ops and noted when used.

## Developing plugins in RustCord

In **Settings → Rencord Plugins**:

- **New Plugin…** scaffolds a starter Declarative JSON, TypeScript (`definePlugin`,
  with `rencord.d.ts` ambient types written alongside it), or BetterDiscord
  `.plugin.js` file and opens it.
- **Auto-Reload** watches the plugins folder while the tab is open and reloads
  when you save your file.
- **Install Folder…** installs an Illegalcord-style plugin folder recursively.
- Each external plugin card has **Open File** and a **Console / Dev Info**
  collapsible showing its path, `console.*`/`BdApi.UI.showToast` output, and
  hook errors.

```js
/**
 * @name MyPlugin
 * @description Says hi once
 * @author Me
 * @version 1.0.0
 */
module.exports = class MyPlugin {
    start() {
        if (!BdApi.Data.load("MyPlugin", "seen")) {
            BdApi.Data.save("MyPlugin", "seen", true);
            BdApi.UI.showToast("Hi!");
        }
    }
};
```

## Folder plugins

An Illegalcord-style folder works: the entry point is `plugin.json` if
present, else `index.ts`, `index.tsx`, `index.js`, `index.jsx`, `index.mjs`,
then the first `*.plugin.js` / `*.rencord.json` / single script file.
Installing a folder copies it recursively (component subfolders included).
A sibling `style.css` isn't applied (no CSS engine) and `native.ts` is
reported unsupported — both show up in the plugin's compatibility notes.

## Compatibility badges

- **Full** — everything the plugin uses is supported.
- **Partial** — the listed features are stubbed or ignored; the rest runs.
- **JS subset failed** — the file could not run in the sandbox (reason
  shown); it is listed with its metadata but cannot be enabled. Usually JSX
  or TypeScript the transform doesn't understand — porting those hooks to
  declarative JSON or the native `rencord::Plugin` trait is the fix.
