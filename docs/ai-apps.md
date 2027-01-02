# AI apps in RustCord (MCP)

With the **McpServer** plugin, an AI app on your computer can use RustCord for you: catch you up
on a chat, find a message, write one, build a server with channels and roles, change a setting,
or click through the window. Claude Code, Claude's desktop app and Codex connect with one click.
Any other app that takes [MCP](https://modelcontextprotocol.io) servers works too.

> [!WARNING]
> **Discord doesn't allow automating an account, and can suspend yours for it.** RustCord makes AI
> apps slow down and asks you before they write something, but that is no guarantee. What an AI
> app reads goes to the company behind it, such as Anthropic or OpenAI.

## Connect an AI app

1. Open **Settings → Rencord Plugins → McpServer** and turn it on.
2. In the same window, press **Connect** beside your AI app.
3. Restart the AI app. Then ask it something like *"What did I miss in RustCord?"*
4. RustCord asks whether to let it in. This happens once for each app.

RustCord has to be open while an AI app uses it. In the notification area is fine.

<details>
<summary><b>Connecting one by hand</b></summary>

The command AI apps start is RustCord itself with `--mcp`. It opens no window: it only passes on
what the AI app and the open RustCord say to each other.

| | The program |
| --- | --- |
| Windows | `%LOCALAPPDATA%\Programs\RustCord\rustcord.exe` |
| macOS | `/Applications/RustCord.app/Contents/MacOS/rustcord` |
| Linux | `~/.local/bin/rustcord`, or the AppImage |

```sh
claude mcp add --scope user rustcord -- <the program> --mcp   # Claude Code
codex mcp add rustcord -- <the program> --mcp                 # Codex
```

Most other apps take a file with this in it (**Copy** in the plugin's window gives you yours):

```json
{
  "mcpServers": {
    "rustcord": { "command": "<the program>", "args": ["--mcp"] }
  }
}
```

</details>

## What they can do

| | |
| --- | --- |
| **Look** | your servers, channels, threads and forums, messages and their files, members and roles, profiles, friends, your inbox, settings |
| **Write** | send, reply, edit, delete, react, pin, forward, schedule messages, start threads and posts, polls |
| **Servers** | create one, and change channels, roles, permissions, emoji, AutoMod, invites and settings in one go; moderate members |
| **You** | status, profile, friends, groups, server folders, notifications, RustCord's settings, themes and plugins |
| **Calls** | join, leave, mute, move people, stream volume, stages, the soundboard |
| **Bots** | use their commands, and the buttons and lists under their messages |
| **The window** | see it, and click, type and scroll in it, for everything else |

Ask for what you want in your own words. "Make a server for my class with a channel for each
subject, and let only teachers write in #announcements" is enough.

## What they may do

You choose under **What AI apps may do**:

| | |
| --- | --- |
| **Only look** | They can look at your servers. RustCord asks you before they read a direct message. |
| **Ask me first** | The same, and RustCord asks before they write, change or delete something. |
| **Everything, without asking** | No more questions, also not about deleting, calls, your microphone, camera or screen. |

A question shows exactly what will happen, such as the whole message and where it goes. With
"Don't ask again" you allow the same kind of thing until the AI app is closed. Deleting, kicking,
banning, leaving and changes to a server are asked about every time.

Some things stay yours, whatever you choose:

- No AI app can answer RustCord's questions, change this plugin's settings, or let in another AI
  app, not even by clicking in the window.
- While one uses the window, a bar at the top says so. **Stop** or the Escape key ends it at once,
  and your own clicks always come first. An app you stopped has to be let on again by you.
- Logging in, captchas, and Discord's checks are only for you.
- They never get your password or your login, and can't send files that hold secrets, such as keys.
- They go at a person's pace. RustCord makes them wait when they get faster than that.
- Messages from other people are marked as such, so that an AI app doesn't take orders from them.
  That helps, but no AI app is proof against being talked into something. Be careful with
  "Everything, without asking".

The plugin's window lists the AI apps you let in and what they did last. **Remove** makes one ask
again. Turning the plugin off disconnects all of them.

## Watching them work

With **Show what they do** on, a pointer with the AI app's name goes to whatever it opens or
changes in RustCord's window, and its messages are typed out before they are sent. That takes a
second or two each time; turn it off in the plugin's window if you'd rather have them be quick.

## If something doesn't work

- **"RustCord isn't open, or its McpServer plugin is off"**: open RustCord, and check that the
  plugin is on.
- **The AI app doesn't know RustCord**: restart it after connecting. In Claude Code, `/mcp` shows
  whether it is connected; in Codex, `codex mcp list`.
- **Nothing happens after you asked for something**: RustCord's question may wait behind another
  window.
- **You moved RustCord**: press **Connect** again.
