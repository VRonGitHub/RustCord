// SPDX-License-Identifier: MIT
//! RustCord-native renderer for ChatExporter (HTML dark/light, Forum HTML index,
//! JSON, CSV, and Plain Text). Reuses `crate::markdown::parse` for Discord blocks
//! and resolves real user/channel/role names from the captured `ExportNames` map.

use crate::markdown::{self, Block, Inline, LineKind, Style};
use chrono::{DateTime, Local, TimeZone, Utc};
use discord::model::Id;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write as _;

/// Lightweight name snapshot captured from `Store` when starting an export.
#[derive(Clone, Debug, Default)]
pub struct ExportNames {
    pub users: HashMap<u64, String>,
    pub channels: HashMap<u64, String>,
    pub roles: HashMap<u64, String>,
}

impl ExportNames {
    pub fn from_store(store: &crate::store::Store, guild: Option<Id>) -> Self {
        let mut users = HashMap::new();
        for u in store.users.values() {
            let name = u.global_name.as_deref().filter(|s| !s.is_empty()).unwrap_or(&u.username);
            if !name.is_empty() {
                users.insert(u.id.0, name.to_owned());
            }
        }
        if let Some(me) = &store.me {
            let name = me.global_name.as_deref().filter(|s| !s.is_empty()).unwrap_or(&me.username);
            users.insert(me.id.0, name.to_owned());
        }
        let mut channels = HashMap::new();
        for c in store.channels.values() {
            if guild.is_none() || c.guild_id == guild {
                if let Some(name) = c.name.as_deref().filter(|s| !s.is_empty()) {
                    channels.insert(c.id.0, name.to_owned());
                }
            }
        }
        let mut roles = HashMap::new();
        if let Some(gid) = guild {
            if let Some(gs) = store.guilds.get(&gid) {
                for r in &gs.guild.roles {
                    roles.insert(r.id.0, r.name.clone());
                }
            }
            for ((g, uid), info) in &store.members {
                if *g == gid {
                    if let Some(nick) = info.nick.as_deref().filter(|s| !s.is_empty()) {
                        users.insert(uid.0, nick.to_owned());
                    }
                }
            }
        }
        Self { users, channels, roles }
    }

    fn user_name(&self, id: u64, msg: &Value) -> String {
        if let Some(mentions) = msg.get("mentions").and_then(Value::as_array) {
            for m in mentions {
                if m.get("id").and_then(Value::as_str).and_then(|s| s.parse::<u64>().ok()) == Some(id) {
                    let n = m
                        .get("global_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| m.get("username").and_then(Value::as_str).filter(|s| !s.is_empty()));
                    if let Some(name) = n {
                        return name.to_owned();
                    }
                }
            }
        }
        self.users.get(&id).cloned().unwrap_or_else(|| format!("user-{id}"))
    }

    fn channel_name(&self, id: u64) -> String {
        self.channels.get(&id).cloned().unwrap_or_else(|| format!("channel-{id}"))
    }

    fn role_name(&self, id: u64) -> String {
        self.roles.get(&id).cloned().unwrap_or_else(|| format!("role-{id}"))
    }
}

pub(super) struct ForumPostMeta {
    pub title: String,
    pub file: String,
    pub messages: u64,
    pub archived: bool,
}

pub(super) fn esc_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub(super) fn safe_url(url: &str) -> Option<&str> {
    let trimmed = url.trim();
    (trimmed.starts_with("https://") || trimmed.starts_with("http://")).then_some(trimmed)
}

fn esc_csv(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn str_field<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn author_display(msg: &Value) -> String {
    let author = &msg["author"];
    for k in ["global_name", "username"] {
        let s = str_field(author, k);
        if !s.is_empty() {
            return s.to_owned();
        }
    }
    "Unknown".into()
}

fn avatar_url(msg: &Value) -> Option<String> {
    let author = &msg["author"];
    let id = str_field(author, "id");
    let hash = str_field(author, "avatar");
    if !id.is_empty() && !hash.is_empty() {
        let ext = if hash.starts_with("a_") { "gif" } else { "png" };
        Some(format!("https://cdn.discordapp.com/avatars/{id}/{hash}.{ext}?size=80"))
    } else if let Ok(uid) = id.parse::<u64>() {
        Some(format!("https://cdn.discordapp.com/embed/avatars/{}.png", (uid >> 22) % 6))
    } else {
        None
    }
}

fn format_ts_local(raw: &str) -> String {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|_| raw.to_owned())
}

fn format_unix_ts(unix: i64, style: char) -> String {
    let Some(dt) = Utc.timestamp_opt(unix, 0).single() else { return format!("<t:{unix}:{style}>") };
    let l = dt.with_timezone(&Local);
    match style {
        't' => l.format("%H:%M").to_string(),
        'T' => l.format("%H:%M:%S").to_string(),
        'd' => l.format("%Y-%m-%d").to_string(),
        'D' => l.format("%B %-d, %Y").to_string(),
        'f' => l.format("%B %-d, %Y %H:%M").to_string(),
        'F' => l.format("%A, %B %-d, %Y %H:%M").to_string(),
        _ => l.format("%Y-%m-%d %H:%M").to_string(),
    }
}

fn is_playable_video_url(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
    path.ends_with(".mp4") || path.ends_with(".webm") || path.ends_with(".mov")
}

fn system_message_text(msg: &Value, names: &ExportNames) -> Option<String> {
    let kind = msg.get("type").and_then(Value::as_u64)?;
    let author = author_display(msg);
    let text = match kind {
        1 => format!("{author} added someone to the group."),
        2 => format!("{author} removed someone from the group."),
        3 => format!("{author} started a call."),
        4 => format!("{author} changed the channel name: {}", str_field(msg, "content")),
        5 => format!("{author} changed the channel icon."),
        6 => format!("{author} pinned a message to this channel."),
        7 => format!("{author} joined the server."),
        8 => format!("{author} just boosted the server!"),
        9 => format!("{author} boosted the server to Level 1!"),
        10 => format!("{author} boosted the server to Level 2!"),
        11 => format!("{author} boosted the server to Level 3!"),
        18 => format!("{author} started a thread: {}", str_field(msg, "content")),
        _ => return None,
    };
    let _ = names;
    Some(text)
}

fn forwarded_snapshot(msg: &Value) -> Option<&Value> {
    msg.get("message_snapshots")?.as_array()?.first()?.get("message")
}

fn wrap_style(mut html: String, s: &Style) -> String {
    if s.code {
        html = format!("<code>{html}</code>");
    }
    if s.bold {
        html = format!("<strong>{html}</strong>");
    }
    if s.italic {
        html = format!("<em>{html}</em>");
    }
    if s.underline {
        html = format!("<u>{html}</u>");
    }
    if s.strike {
        html = format!("<s>{html}</s>");
    }
    if s.spoiler.is_some() {
        html = format!("<span class=\"spoiler\">{html}</span>");
    }
    html
}

fn render_inline_html(inline: &Inline, msg: &Value, names: &ExportNames, out: &mut String) {
    match inline {
        Inline::Text(text, style) => out.push_str(&wrap_style(esc_html(text), style)),
        Inline::Link { text, url, style } => {
            if let Some(u) = safe_url(url) {
                let inner = wrap_style(esc_html(text), style);
                let _ = write!(out, "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{inner}</a>", esc_html(u));
            } else {
                out.push_str(&wrap_style(esc_html(text), style));
            }
        }
        Inline::User(id) => {
            let _ = write!(out, "<span class=\"mention\">@{}</span>", esc_html(&names.user_name(id.0, msg)));
        }
        Inline::Channel(id) => {
            let _ = write!(out, "<span class=\"mention\">#{}</span>", esc_html(&names.channel_name(id.0)));
        }
        Inline::Role(id) => {
            let _ = write!(out, "<span class=\"mention\">@{}</span>", esc_html(&names.role_name(id.0)));
        }
        Inline::Game(id) => {
            let _ = write!(out, "<span class=\"mention\">game-{}</span>", id.0);
        }
        Inline::Emoji { name, id, animated } => {
            let ext = if *animated { "gif" } else { "png" };
            let url = format!("https://cdn.discordapp.com/emojis/{}.{ext}?size=48", id.0);
            let _ = write!(out, "<img class=\"emoji\" src=\"{}\" alt=\":{name}:\" title=\":{name}:\">", esc_html(&url));
        }
        Inline::Unicode { seq, style } => out.push_str(&wrap_style(esc_html(seq), style)),
        Inline::Sound { sound, .. } => {
            let sounds = msg["soundboard_sounds"].as_array().into_iter().flatten();
            let name = sounds.filter(|s| s["sound_id"].as_str() == Some(sound.0.to_string().as_str())).find_map(|s| s["name"].as_str());
            let _ = write!(out, "<span class=\"mention\">{}</span>", esc_html(name.unwrap_or("Unknown")));
        }
        Inline::Timestamp { unix, style } => {
            let _ = write!(out, "<span class=\"ts\" title=\"{unix}\">{}</span>", esc_html(&format_unix_ts(*unix, *style)));
        }
        Inline::Everyone(tag) => {
            let _ = write!(out, "<span class=\"mention\">{}</span>", esc_html(tag));
        }
        Inline::Command(cmd) => {
            let _ = write!(out, "<span class=\"mention\">/{}</span>", esc_html(cmd));
        }
        Inline::Nav(label) => {
            let _ = write!(out, "<span class=\"mention\">{}</span>", esc_html(label));
        }
        Inline::ChannelLink { channel, url, .. } => {
            let label = format!("#{}", names.channel_name(channel.0));
            if let Some(u) = safe_url(url) {
                let _ = write!(out, "<a class=\"mention\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a>", esc_html(u), esc_html(&label));
            } else {
                let _ = write!(out, "<span class=\"mention\">{}</span>", esc_html(&label));
            }
        }
    }
}

pub(super) fn render_markdown_html(src: &str, msg: &Value, names: &ExportNames) -> String {
    if src.is_empty() {
        return String::new();
    }
    let blocks = markdown::parse(src);
    let mut out = String::with_capacity(src.len() + 64);
    for block in blocks {
        match block {
            Block::Code { lang, code } => {
                let cls = if lang.is_empty() { String::new() } else { format!(" class=\"language-{}\"", esc_html(&lang)) };
                let _ = write!(out, "<pre><code{cls}>{}</code></pre>", esc_html(&code));
            }
            Block::Line { kind, inlines } => {
                let mut inner = String::new();
                for inl in &inlines {
                    render_inline_html(inl, msg, names, &mut inner);
                }
                match kind {
                    LineKind::Normal => {
                        let _ = write!(out, "<div class=\"md-line\">{inner}</div>");
                    }
                    LineKind::Heading(lvl) => {
                        let h = lvl.clamp(1, 3);
                        let _ = write!(out, "<h{h} class=\"md-h{h}\">{inner}</h{h}>");
                    }
                    LineKind::Quote => {
                        let _ = write!(out, "<blockquote>{inner}</blockquote>");
                    }
                    LineKind::Bullet(depth) => {
                        let pad = 16 + usize::from(depth) * 16;
                        let _ = write!(out, "<div class=\"md-li\" style=\"padding-left:{pad}px\">&bull; {inner}</div>");
                    }
                    LineKind::Numbered(n, depth) => {
                        let pad = 16 + usize::from(depth) * 16;
                        let _ = write!(out, "<div class=\"md-li\" style=\"padding-left:{pad}px\">{n}. {inner}</div>");
                    }
                    LineKind::Subtext => {
                        let _ = write!(out, "<div class=\"md-sub\">{inner}</div>");
                    }
                }
            }
        }
    }
    out
}

pub(super) fn html_header(title: &str, subtitle: &str, dark: bool) -> String {
    let (bg, panel, border, text, muted, link, code_bg, mention_bg, mention_fg, quote) = if dark {
        ("#1a1a1e", "#222327", "#2e3035", "#dbdee1", "#949ba4", "#00a8fc", "#1e1f22", "rgba(88,101,242,.25)", "#c9cdfb", "#4e5058")
    } else {
        ("#ffffff", "#f2f3f5", "#e3e5e8", "#313338", "#5c5e66", "#006ce7", "#ebedef", "rgba(88,101,242,.15)", "#4752c4", "#c4c9ce")
    };
    format!(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{}</title><style>\
body{{margin:0;background:{bg};color:{text};font:15px/1.45 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;}}\
.hdr{{padding:18px 24px;border-bottom:1px solid {border};background:{panel};}}\
.hdr h1{{margin:0;font-size:20px;}}.hdr p{{margin:4px 0 0;color:{muted};font-size:13px;}}\
.wrap{{max-width:960px;margin:0 auto;padding:12px 16px 40px;}}\
.msg{{display:flex;gap:14px;padding:6px 8px;border-radius:6px;}}\
.msg:target{{background:{mention_bg};}}\
.av{{width:40px;height:40px;border-radius:50%;object-fit:cover;flex-shrink:0;background:{panel};}}\
.body{{min-width:0;flex:1;}}.meta{{display:flex;align-items:baseline;gap:8px;}}\
.author{{font-weight:600;}}.time,.edited,.md-sub,.sys{{color:{muted};font-size:12px;}}\
.md-h1{{margin:6px 0;font-size:20px;}}.md-h2{{margin:5px 0;font-size:17px;}}.md-h3{{margin:4px 0;font-size:15px;}}\
blockquote{{margin:3px 0;padding:1px 10px;border-left:4px solid {quote};color:{muted};}}\
pre{{background:{code_bg};border:1px solid {border};border-radius:6px;padding:10px;overflow:auto;font:13px/1.4 ui-monospace,monospace;}}\
code{{background:{code_bg};padding:1px 4px;border-radius:4px;font-size:90%;}}\
pre code{{background:none;padding:0;}}\
a{{color:{link};text-decoration:none;}}a:hover{{text-decoration:underline;}}\
.mention{{background:{mention_bg};color:{mention_fg};border-radius:4px;padding:0 4px;}}\
.spoiler{{background:{text};color:transparent;border-radius:3px;padding:0 2px;cursor:pointer;}}.spoiler:hover{{color:{text};background:{code_bg};}}\
.ts{{background:{panel};border-radius:4px;padding:0 4px;font-size:92%;}}\
.emoji{{width:22px;height:22px;vertical-align:middle;}}\
.reply{{font-size:13px;color:{muted};margin-bottom:2px;border-left:2px solid {quote};padding-left:8px;}}\
.fwd{{margin:6px 0;padding:8px 12px;border-left:3px solid {quote};background:{panel};border-radius:4px;}}\
.embed{{margin:6px 0;padding:10px 12px;border-left:4px solid {quote};background:{panel};border-radius:4px;max-width:520px;}}\
.embed-title{{font-weight:600;margin-bottom:4px;}}.att img,.embed img,.att video,.embed video{{max-width:460px;max-height:360px;border-radius:6px;margin-top:6px;display:block;}}\
.att-file{{display:inline-block;margin:4px 0;padding:6px 10px;border:1px solid {border};background:{panel};border-radius:6px;}}\
.reactions{{display:flex;flex-wrap:wrap;gap:6px;margin-top:4px;}}.rx{{background:{panel};border:1px solid {border};border-radius:6px;padding:1px 6px;font-size:12px;}}\
.sticker{{max-width:160px;max-height:160px;margin-top:4px;display:block;}}\
.post-card{{display:block;padding:12px 14px;margin:8px 0;border:1px solid {border};background:{panel};border-radius:8px;color:inherit;}}\
.post-card:hover{{text-decoration:none;border-color:{link};}}\
</style></head><body><div class=\"hdr\"><h1>{}</h1><p>{}</p></div><div class=\"wrap\">\n",
        esc_html(title),
        esc_html(title),
        esc_html(subtitle),
    )
}

pub(super) fn html_footer() -> &'static str {
    "</div></body></html>\n"
}

fn render_stickers_html(msg: &Value, out: &mut String) {
    let Some(stickers) = msg.get("sticker_items").or_else(|| msg.get("stickers")).and_then(Value::as_array) else { return };
    for st in stickers {
        let name = str_field(st, "name");
        let fmt = st.get("format_type").and_then(Value::as_u64).unwrap_or(1);
        let id = str_field(st, "id");
        if fmt == 3 || id.is_empty() {
            let _ = write!(out, "<div class=\"sys\"><em>Sticker: {}</em></div>", esc_html(name));
        } else {
            let ext = if fmt == 4 { "gif" } else { "png" };
            let url = format!("https://media.discordapp.net/stickers/{id}.{ext}?size=160");
            let _ = write!(out, "<img class=\"sticker\" src=\"{}\" alt=\"{}\" title=\"{}\">", esc_html(&url), esc_html(name), esc_html(name));
        }
    }
}

fn render_attachments_html(msg: &Value, out: &mut String) {
    let Some(atts) = msg.get("attachments").and_then(Value::as_array) else { return };
    for a in atts {
        let Some(url) = safe_url(str_field(a, "url")) else { continue };
        let name = str_field(a, "filename");
        let ct = str_field(a, "content_type");
        if ct.starts_with("image/") {
            let _ = write!(out, "<div class=\"att\"><a href=\"{u}\" target=\"_blank\" rel=\"noopener noreferrer\"><img src=\"{u}\" alt=\"{n}\"></a></div>", u = esc_html(url), n = esc_html(name));
        } else if ct.starts_with("video/") || is_playable_video_url(url) {
            let _ = write!(out, "<div class=\"att\"><video controls preload=\"metadata\" src=\"{}\"></video></div>", esc_html(url));
        } else {
            let _ = write!(out, "<div class=\"att\"><a class=\"att-file\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a></div>", esc_html(url), esc_html(if name.is_empty() { url } else { name }));
        }
    }
}

fn render_embeds_html(msg: &Value, names: &ExportNames, out: &mut String) {
    let Some(embeds) = msg.get("embeds").and_then(Value::as_array) else { return };
    for e in embeds {
        let color = e
            .get("color")
            .and_then(Value::as_u64)
            .map(|c| format!(" style=\"border-left-color:#{:06x}\"", c & 0xff_ffff))
            .unwrap_or_default();
        let _ = write!(out, "<div class=\"embed\"{color}>");
        let title = str_field(e, "title");
        if !title.is_empty() {
            if let Some(u) = safe_url(str_field(e, "url")) {
                let _ = write!(out, "<div class=\"embed-title\"><a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a></div>", esc_html(u), esc_html(title));
            } else {
                let _ = write!(out, "<div class=\"embed-title\">{}</div>", esc_html(title));
            }
        }
        let desc = str_field(e, "description");
        if !desc.is_empty() {
            out.push_str(&render_markdown_html(desc, msg, names));
        }
        let kind = str_field(e, "type");
        if let Some(video_url) = e.get("video").and_then(|v| v.get("url")).and_then(Value::as_str).and_then(safe_url) {
            if kind == "gifv" || is_playable_video_url(video_url) {
                let extra = if kind == "gifv" { " autoplay loop muted playsinline" } else { " controls preload=\"metadata\"" };
                let _ = write!(out, "<video{extra} src=\"{}\"></video>", esc_html(video_url));
            } else if let Some(thumb) = e.get("thumbnail").and_then(|v| v.get("url")).and_then(Value::as_str).and_then(safe_url) {
                let _ = write!(out, "<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\"><img src=\"{}\" alt=\"\"></a>", esc_html(safe_url(str_field(e, "url")).unwrap_or(video_url)), esc_html(thumb));
            }
        } else if let Some(img) = e.get("image").and_then(|v| v.get("url")).and_then(Value::as_str).and_then(safe_url) {
            let _ = write!(out, "<img src=\"{}\" alt=\"\">", esc_html(img));
        } else if let Some(thumb) = e.get("thumbnail").and_then(|v| v.get("url")).and_then(Value::as_str).and_then(safe_url) {
            let _ = write!(out, "<img src=\"{}\" alt=\"\">", esc_html(thumb));
        }
        out.push_str("</div>");
    }
}

pub(super) fn render_message_html(msg: &Value, names: &ExportNames) -> String {
    let id = str_field(msg, "id");
    let ts_raw = str_field(msg, "timestamp");
    let ts = format_ts_local(ts_raw);
    let mut out = String::with_capacity(256);
    let _ = write!(out, "<div class=\"msg\" id=\"msg-{}\">", esc_html(id));
    if let Some(sys) = system_message_text(msg, names) {
        let _ = writeln!(out, "<div class=\"body sys\">{} <span class=\"time\" title=\"{}\">{}</span></div></div>", esc_html(&sys), esc_html(ts_raw), esc_html(&ts));
        return out;
    }
    match avatar_url(msg) {
        Some(av) => {
            let _ = write!(out, "<img class=\"av\" src=\"{}\" alt=\"\">", esc_html(&av));
        }
        None => out.push_str("<div class=\"av\"></div>"),
    }
    out.push_str("<div class=\"body\">");
    if let Some(ref_msg) = msg.get("referenced_message").filter(|v| v.is_object()) {
        let ref_id = str_field(ref_msg, "id");
        let ref_author = author_display(ref_msg);
        let snippet: String = str_field(ref_msg, "content").chars().take(90).collect();
        let _ = write!(out, "<div class=\"reply\">&#x21A9; <a href=\"#msg-{}\"><strong>{}</strong>: {}</a></div>", esc_html(ref_id), esc_html(&ref_author), esc_html(&snippet));
    }
    let _ = write!(out, "<div class=\"meta\"><span class=\"author\">{}</span><span class=\"time\" title=\"{}\">{}</span>", esc_html(&author_display(msg)), esc_html(ts_raw), esc_html(&ts));
    if let Some(edited) = msg.get("edited_timestamp").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let _ = write!(out, "<span class=\"edited\" title=\"{}\">(edited)</span>", esc_html(edited));
    }
    out.push_str("</div>");
    let content = str_field(msg, "content");
    if !content.is_empty() {
        out.push_str(&render_markdown_html(content, msg, names));
    }
    if let Some(snap) = forwarded_snapshot(msg) {
        out.push_str("<div class=\"fwd\"><div class=\"sys\">&#x21AA; Forwarded</div>");
        let fcontent = str_field(snap, "content");
        if !fcontent.is_empty() {
            out.push_str(&render_markdown_html(fcontent, snap, names));
        }
        render_attachments_html(snap, &mut out);
        render_embeds_html(snap, names, &mut out);
        render_stickers_html(snap, &mut out);
        out.push_str("</div>");
    }
    render_attachments_html(msg, &mut out);
    render_embeds_html(msg, names, &mut out);
    render_stickers_html(msg, &mut out);
    if let Some(rx) = msg.get("reactions").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        out.push_str("<div class=\"reactions\">");
        for r in rx {
            let name = r.get("emoji").and_then(|e| e.get("name")).and_then(Value::as_str).unwrap_or("?");
            let count = r.get("count").and_then(Value::as_u64).unwrap_or(0);
            let _ = write!(out, "<span class=\"rx\">{} {count}</span>", esc_html(name));
        }
        out.push_str("</div>");
    }
    out.push_str("</div></div>\n");
    out
}

pub(super) fn render_forum_index_html(forum_name: &str, forum_id: u64, posts: &[ForumPostMeta], dark: bool) -> String {
    let mut out = html_header(forum_name, &format!("Forum ID {forum_id} · {} posts exported", posts.len()), dark);
    for p in posts {
        let tag = if p.archived { " · Archived" } else { "" };
        let _ = writeln!(
            out,
            "<a class=\"post-card\" href=\"{}\"><strong>{}</strong><div class=\"time\">{} messages{tag}</div></a>",
            esc_html(&p.file),
            esc_html(&p.title),
            p.messages,
        );
    }
    out.push_str(html_footer());
    out
}

pub(super) const CSV_HEADER: &str = "MessageID,AuthorID,Author,Timestamp,Content,Attachments,Reactions\n";
pub(super) const FORUM_CSV_HEADER: &str = "ForumID,ForumName,PostID,PostTitle,MessageID,AuthorID,Author,Timestamp,Content,Attachments,Reactions\n";

fn message_csv_fields(msg: &Value) -> [String; 7] {
    let id = str_field(msg, "id").to_owned();
    let aid = str_field(&msg["author"], "id").to_owned();
    let author = author_display(msg);
    let ts = str_field(msg, "timestamp").to_owned();
    let mut content = str_field(msg, "content").to_owned();
    if let Some(snap) = forwarded_snapshot(msg) {
        let fc = str_field(snap, "content");
        if !fc.is_empty() {
            if !content.is_empty() {
                content.push('\n');
            }
            content.push_str("[Forwarded] ");
            content.push_str(fc);
        }
    }
    let atts = msg
        .get("attachments")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.get("url").and_then(Value::as_str)).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let rx = msg
        .get("reactions")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|r| {
                    let n = r.get("emoji").and_then(|e| e.get("name")).and_then(Value::as_str).unwrap_or("?");
                    let c = r.get("count").and_then(Value::as_u64).unwrap_or(0);
                    format!("{n}:{c}")
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    [id, aid, author, ts, content, atts, rx]
}

pub(super) fn render_message_csv(msg: &Value, forum: Option<(u64, &str, u64, &str)>) -> String {
    let mut fields = Vec::with_capacity(11);
    if let Some((fid, fname, pid, ptitle)) = forum {
        fields.push(fid.to_string());
        fields.push(esc_csv(fname));
        fields.push(pid.to_string());
        fields.push(esc_csv(ptitle));
    }
    for f in message_csv_fields(msg) {
        fields.push(esc_csv(&f));
    }
    let mut line = fields.join(",");
    line.push('\n');
    line
}

pub(super) fn plain_text_header(title: &str, id: u64) -> String {
    format!("=== {title} ({id}) ===\nTimestamps shown in local time (ISO edited timestamps in UTC).\n\n")
}

pub(super) fn render_message_txt(msg: &Value, names: &ExportNames) -> String {
    let ts_raw = str_field(msg, "timestamp");
    let ts = format_ts_local(ts_raw);
    if let Some(sys) = system_message_text(msg, names) {
        return format!("[{ts}] * {sys}\n");
    }
    let mut out = format!("[{ts}] {}: {}", author_display(msg), str_field(msg, "content"));
    if let Some(snap) = forwarded_snapshot(msg) {
        let _ = write!(out, "\n  [Forwarded]: {}", str_field(snap, "content"));
    }
    if let Some(stickers) = msg.get("sticker_items").or_else(|| msg.get("stickers")).and_then(Value::as_array).filter(|a| !a.is_empty()) {
        let s: Vec<&str> = stickers.iter().filter_map(|x| x.get("name").and_then(Value::as_str)).collect();
        if !s.is_empty() {
            let _ = write!(out, "\n  [Stickers: {}]", s.join(", "));
        }
    }
    if let Some(atts) = msg.get("attachments").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        for a in atts {
            let _ = write!(out, "\n  [Attachment: {}]", str_field(a, "url"));
        }
    }
    out.push('\n');
    out
}

pub(super) fn json_channel_header(name: &str, id: u64) -> String {
    let meta = json!({ "id": id.to_string(), "name": name });
    format!("{{\"channel\":{meta},\"messages\":[")
}

pub(super) fn json_forum_header(name: &str, id: u64) -> String {
    let meta = json!({ "id": id.to_string(), "name": name });
    format!("{{\"forum\":{meta},\"posts\":[")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_names() -> ExportNames {
        let mut n = ExportNames::default();
        n.users.insert(11, "Alice".into());
        n.channels.insert(22, "general".into());
        n.roles.insert(33, "Mods".into());
        n
    }

    #[test]
    fn renders_markdown_blocks_and_real_mentions() {
        let names = sample_names();
        let msg = json!({
            "id": "1",
            "timestamp": "2026-12-20T12:00:00Z",
            "author": { "id": "10", "username": "bob" },
            "content": "# Title\n> quote\n- item\n-# sub\nhi <@11> in <#22> <@&33> <t:1700000000:d>"
        });
        let html = render_message_html(&msg, &names);
        assert!(html.contains("<h1 class=\"md-h1\">Title</h1>"));
        assert!(html.contains("<blockquote>quote</blockquote>"));
        assert!(html.contains("&bull; item"));
        assert!(html.contains("<div class=\"md-sub\">sub</div>"));
        assert!(html.contains("@Alice"));
        assert!(html.contains("#general"));
        assert!(html.contains("@Mods"));
        assert!(html.contains("class=\"ts\""));
        assert!(!html.contains("@User") && !html.contains("#channel") && !html.contains("@role"));
    }

    #[test]
    fn lottie_sticker_falls_back_and_youtube_embed_avoids_video_tag() {
        let names = ExportNames::default();
        let msg = json!({
            "id": "2",
            "timestamp": "2026-12-20T12:00:00Z",
            "author": { "id": "10", "username": "bob" },
            "content": "",
            "sticker_items": [
                { "id": "99", "name": "Spin<Cat>", "format_type": 3 },
                { "id": "100", "name": "Wave", "format_type": 2 }
            ],
            "embeds": [
                { "type": "video", "title": "YT", "url": "https://youtube.com/watch?v=1", "video": { "url": "https://www.youtube.com/embed/1" } },
                { "type": "gifv", "video": { "url": "https://media.tenor.com/a.mp4" } }
            ]
        });
        let html = render_message_html(&msg, &names);
        assert!(html.contains("<em>Sticker: Spin&lt;Cat&gt;</em>"));
        assert!(!html.contains("stickers/99.png"));
        assert!(html.contains("stickers/100.png"));
        assert!(!html.contains("<video controls preload=\"metadata\" src=\"https://www.youtube.com/embed/1\""));
        assert!(html.contains("<video autoplay loop muted playsinline src=\"https://media.tenor.com/a.mp4\""));
    }

    #[test]
    fn renders_forwarded_system_and_escapes_html() {
        let names = ExportNames::default();
        let fwd = json!({
            "id": "3",
            "timestamp": "2026-12-20T12:00:00Z",
            "edited_timestamp": "2026-12-20T12:05:00.123Z",
            "author": { "id": "10", "username": "<script>" },
            "content": "[x](javascript:alert(1))",
            "message_snapshots": [{ "message": { "content": "forwarded <b>hi</b>" } }]
        });
        let html = render_message_html(&fwd, &names);
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<a ") && !html.contains("href=\"javascript:"));
        assert!(html.contains("title=\"2026-12-20T12:05:00.123Z\""));
        assert!(html.contains("Forwarded"));
        assert!(html.contains("forwarded &lt;b&gt;hi&lt;/b&gt;"));
        assert!(render_message_csv(&fwd, None).contains("[Forwarded] forwarded <b>hi</b>"));

        let sys = json!({ "id": "4", "type": 6, "timestamp": "2026-12-20T12:00:00Z", "author": { "id": "10", "username": "Alice" } });
        assert!(render_message_html(&sys, &names).contains("pinned a message"));
        assert!(render_message_txt(&sys, &names).contains("pinned a message"));
    }
}
