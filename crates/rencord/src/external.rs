//! External plugin discovery, declarative JSON runtime, and multi-source
//! JS/TS metadata inspection for `~/.config/rustcord/plugins/`.

use crate::{
    ActionOutcome, CommandOutcome, CompatStatus, Cx, DeleteAction, MessageAction, Plugin,
    PluginMeta, PluginSource, SettingDef,
};
use discord::model::{Id, Message, OutgoingMessage};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub type LoadedPlugins = Vec<(Box<dyn Plugin>, PathBuf)>;

/// Load all valid plugins from `dir`, skipping any whose ID collides with
/// `reserved_ids` (built-in IDs or earlier external plugins).
pub fn load_dir(
    dir: &Path,
    reserved_ids: &HashSet<String>,
) -> (LoadedPlugins, Vec<String>) {
    let mut loaded = Vec::new();
    let mut errors = Vec::new();
    let mut seen = reserved_ids.clone();

    let entries = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(e) => {
            errors.push(format!("{}: {e}", dir.display()));
            return (loaded, errors);
        }
    };

    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        let target = if path.is_dir() {
            match resolve_dir_entry(&path) {
                Some(entry) => entry,
                None => continue,
            }
        } else if is_plugin_file(&path) {
            path.clone()
        } else {
            continue;
        };

        match load_plugin_file(&target) {
            Ok(plugin) => {
                let id = plugin.meta().id.into_owned();
                if id.trim().is_empty() {
                    errors.push(format!("{}: plugin has an empty id", target.display()));
                    continue;
                }
                if !seen.insert(id.clone()) {
                    errors.push(format!(
                        "{}: duplicate plugin id '{id}' (already loaded)",
                        target.display()
                    ));
                    continue;
                }
                loaded.push((plugin, path));
            }
            Err(e) => errors.push(format!("{}: {e}", target.display())),
        }
    }

    (loaded, errors)
}

fn is_plugin_file(path: &Path) -> bool {
    if path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".d.ts"))
    {
        return false;
    }
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
        Some("json" | "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx")
    )
}

fn resolve_dir_entry(dir: &Path) -> Option<PathBuf> {
    for candidate in ["plugin.json", "index.ts", "index.tsx", "index.js", "index.jsx", "index.mjs"] {
        let p = dir.join(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        n.ends_with(".plugin.js")
                            || n.ends_with(".rencord.json")
                            || is_plugin_file(p)
                    })
        })
        .collect();
    files.sort();
    files.into_iter().next()
}

fn load_plugin_file(path: &Path) -> Result<Box<dyn Plugin>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "json" {
        let plugin = parse_json_plugin(&raw)?;
        Ok(Box::new(plugin))
    } else {
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin.js");
        // Run it in the sandboxed QuickJS subset first; a file the subset
        // cannot handle (JSX, exotic TS, timeout) still lists as a preview
        // entry with the reason, instead of failing to load at all.
        match crate::script::ScriptPlugin::load(&raw, filename, path) {
            Ok(plugin) => Ok(Box::new(plugin)),
            Err(e) => {
                let mut preview = inspect_script_plugin(&raw, filename, path);
                if let CompatStatus::PendingRuntime(s) = &mut preview.meta.compat {
                    s.push_str(&format!(" Could not run in the JS runtime: {e}"));
                }
                Ok(Box::new(preview))
            }
        }
    }
}

/// Install a plugin file (`.json`/`.js`/`.mjs`/`.cjs`/`.ts`/`.tsx`/`.jsx`) or
/// a plugin folder (Illegalcord-style, copied recursively) into `plugins_dir`.
pub fn install_file(src: &Path, plugins_dir: &Path) -> Result<String, String> {
    let fname = src
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.contains('\\') && *n != "." && *n != "..")
        .ok_or_else(|| "Invalid plugin file name.".to_string())?;

    if src.is_dir() {
        let entry = resolve_dir_entry(src)
            .ok_or_else(|| "Folder has no plugin.json, index.ts/js, or *.plugin.js.".to_string())?;
        let _ = load_plugin_file(&entry)?;
        let dest_dir = plugins_dir.join(fname);
        std::fs::create_dir_all(&dest_dir)
            .map_err(|e| format!("couldn't create {}: {e}", dest_dir.display()))?;
        copy_plugin_tree(src, &dest_dir, 0)?;
        return Ok(fname.to_string());
    }

    if !src.is_file() {
        return Err("Selected path is not a file or plugin folder.".into());
    }
    if !is_plugin_file(src) {
        return Err("Supported plugin files are .json, .js, .mjs, .cjs, .ts, .tsx, and .jsx.".into());
    }
    let _ = load_plugin_file(src)?;
    let dest = plugins_dir.join(fname);
    std::fs::copy(src, &dest).map_err(|e| format!("couldn't copy plugin: {e}"))?;
    Ok(fname.to_string())
}

/// Recursively copy a plugin folder (Illegalcord plugins have component
/// subfolders), skipping VCS/dependency dirs.
fn copy_plugin_tree(src: &Path, dest: &Path, depth: usize) -> Result<(), String> {
    if depth > 4 {
        return Err("plugin folder is nested too deeply".into());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("couldn't create {}: {e}", dest.display()))?;
    for item in std::fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let p = item.path();
        let name = item.file_name();
        if name.to_str().is_some_and(|n| n == ".git" || n == "node_modules") {
            continue;
        }
        if p.is_dir() {
            copy_plugin_tree(&p, &dest.join(name), depth + 1)?;
        } else if p.is_file() {
            std::fs::copy(&p, dest.join(name))
                .map_err(|e| format!("couldn't copy {}: {e}", p.display()))?;
        }
    }
    Ok(())
}

// ---- Declarative JSON plugins -----------------------------------------------

#[derive(Deserialize)]
struct JsonPluginFile {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    source: Option<PluginSource>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    default_enabled: bool,
    #[serde(default)]
    settings: Vec<JsonSetting>,
    #[serde(default)]
    hooks: JsonHooks,
    /// Slash commands this plugin registers (`"name"` or `{ "name", "output", "notice" }`).
    #[serde(default)]
    commands: Vec<JsonCommandEntry>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum JsonCommandEntry {
    Name(String),
    Full(JsonCommand),
}

#[derive(Clone, Deserialize)]
struct JsonCommand {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    output: Option<String>,
    #[serde(default)]
    notice: Option<String>,
}

#[derive(Deserialize)]
struct JsonSetting {
    key: String,
    label: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    default: serde_json::Value,
    #[serde(default)]
    multiline: bool,
    #[serde(default)]
    placeholder: String,
    #[serde(default)]
    min: Option<f64>,
    #[serde(default)]
    max: Option<f64>,
    #[serde(default)]
    options: Vec<(String, String)>,
}

#[derive(Default, Deserialize)]
struct JsonHooks {
    #[serde(default)]
    before_send_replace: Vec<ReplaceRule>,
    #[serde(default)]
    before_edit_replace: Vec<ReplaceRule>,
    #[serde(default)]
    before_send_prefix: Option<String>,
    #[serde(default)]
    before_send_suffix: Option<String>,
    #[serde(default)]
    before_send_block_patterns: Vec<BlockRule>,
    #[serde(default)]
    suppress_typing: bool,
    #[serde(default)]
    suppress_typing_setting: Option<String>,
    #[serde(default)]
    disable_reply_mention: bool,
    #[serde(default)]
    disable_reply_mention_setting: Option<String>,
    #[serde(default)]
    keep_deleted_messages: bool,
    #[serde(default)]
    keep_deleted_messages_setting: Option<String>,
    #[serde(default)]
    message_actions: Vec<ActionRule>,
    #[serde(default)]
    message_create_replace: Vec<ReplaceRule>,
}

#[derive(Deserialize)]
struct ReplaceRule {
    find: String,
    replace: String,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case_insensitive: bool,
}

#[derive(Deserialize)]
struct BlockRule {
    pattern: String,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case_insensitive: bool,
}

#[derive(Clone, Deserialize)]
struct ActionRule {
    id: String,
    label: String,
    url_template: String,
    #[serde(default)]
    danger: bool,
    #[serde(default)]
    require_text: bool,
}

struct CompiledReplace {
    find: String,
    replace: String,
    regex: Option<Regex>,
    case_insensitive: bool,
}

struct CompiledBlock {
    pattern: String,
    regex: Option<Regex>,
    case_insensitive: bool,
}

pub struct DeclarativePlugin {
    meta: PluginMeta,
    settings: Vec<SettingDef>,
    send_replace: Vec<CompiledReplace>,
    create_replace: Vec<CompiledReplace>,
    edit_replace: Vec<CompiledReplace>,
    send_prefix: Option<String>,
    send_suffix: Option<String>,
    block_patterns: Vec<CompiledBlock>,
    suppress_typing: bool,
    suppress_typing_setting: Option<String>,
    disable_reply_mention: bool,
    disable_reply_mention_setting: Option<String>,
    keep_deleted_messages: bool,
    keep_deleted_messages_setting: Option<String>,
    message_actions: Vec<ActionRule>,
    commands: Vec<JsonCommand>,
}

fn compile_replace(rule: ReplaceRule) -> Result<CompiledReplace, String> {
    let regex = if rule.regex {
        Some(
            RegexBuilder::new(&rule.find)
                .case_insensitive(rule.case_insensitive)
                .build()
                .map_err(|e| format!("invalid replace regex {:?}: {e}", rule.find))?,
        )
    } else {
        None
    };
    Ok(CompiledReplace {
        find: rule.find,
        replace: rule.replace,
        regex,
        case_insensitive: rule.case_insensitive,
    })
}

fn compile_block(rule: BlockRule) -> Result<CompiledBlock, String> {
    let regex = if rule.regex {
        Some(
            RegexBuilder::new(&rule.pattern)
                .case_insensitive(rule.case_insensitive)
                .build()
                .map_err(|e| format!("invalid block regex {:?}: {e}", rule.pattern))?,
        )
    } else {
        None
    };
    Ok(CompiledBlock {
        pattern: rule.pattern,
        regex,
        case_insensitive: rule.case_insensitive,
    })
}

fn convert_setting(s: JsonSetting) -> Result<SettingDef, String> {
    match s.kind.to_ascii_lowercase().as_str() {
        "bool" | "boolean" => Ok(SettingDef::bool_dyn(
            s.key,
            s.label,
            s.description,
            s.default.as_bool().unwrap_or(false),
        )),
        "text" | "string" => {
            let def = s.default.as_str().unwrap_or("").to_string();
            Ok(SettingDef::text_dyn(
                s.key,
                s.label,
                s.description,
                def,
                s.placeholder,
                s.multiline,
            ))
        }
        "number" | "slider" => {
            let min = s.min.unwrap_or(0.0);
            let max = s.max.unwrap_or(100.0).max(min);
            let def = s.default.as_f64().unwrap_or(min).clamp(min, max);
            Ok(SettingDef::number_dyn(
                s.key,
                s.label,
                s.description,
                def,
                min,
                max,
            ))
        }
        "select" => {
            let def = s
                .default
                .as_str()
                .map(str::to_string)
                .or_else(|| s.options.first().map(|(v, _)| v.clone()))
                .unwrap_or_default();
            Ok(SettingDef::select_dyn(
                s.key,
                s.label,
                s.description,
                def,
                s.options,
            ))
        }
        other => Err(format!("unknown setting type '{other}' for '{}'", s.key)),
    }
}

pub fn parse_json_plugin(raw: &str) -> Result<DeclarativePlugin, String> {
    let parsed: JsonPluginFile =
        serde_json::from_str(raw).map_err(|e| format!("invalid plugin JSON: {e}"))?;
    let name = parsed.name.trim().to_string();
    if name.is_empty() {
        return Err("plugin JSON must have a non-empty 'name'".into());
    }
    let id = parsed
        .id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| name.clone());

    let settings = parsed
        .settings
        .into_iter()
        .map(convert_setting)
        .collect::<Result<Vec<_>, _>>()?;

    let send_replace = parsed
        .hooks
        .before_send_replace
        .into_iter()
        .map(compile_replace)
        .collect::<Result<Vec<_>, _>>()?;
    let edit_replace = parsed
        .hooks
        .before_edit_replace
        .into_iter()
        .map(compile_replace)
        .collect::<Result<Vec<_>, _>>()?;
    let create_replace = parsed
        .hooks
        .message_create_replace
        .into_iter()
        .map(compile_replace)
        .collect::<Result<Vec<_>, _>>()?;
    let block_patterns = parsed
        .hooks
        .before_send_block_patterns
        .into_iter()
        .map(compile_block)
        .collect::<Result<Vec<_>, _>>()?;

    let authors = if parsed.authors.is_empty() {
        vec![Cow::Borrowed("Unknown")]
    } else {
        parsed.authors.into_iter().map(Cow::Owned).collect()
    };

    let commands: Vec<JsonCommand> = parsed
        .commands
        .into_iter()
        .map(|c| match c {
            JsonCommandEntry::Name(name) => JsonCommand {
                name,
                description: String::new(),
                output: None,
                notice: None,
            },
            JsonCommandEntry::Full(cmd) => cmd,
        })
        .filter(|c| !c.name.trim().is_empty())
        .collect();
    let command_names: Vec<Cow<'static, str>> = commands
        .iter()
        .map(|c| Cow::Owned(c.name.trim().trim_start_matches('/').to_string()))
        .collect();

    let meta = PluginMeta {
        id: Cow::Owned(id),
        name: Cow::Owned(name),
        description: Cow::Owned(parsed.description),
        authors,
        vencord_equivalent: None,
        default_enabled: parsed.default_enabled,
        source: parsed.source.unwrap_or(PluginSource::User),
        version: parsed.version.map(Cow::Owned),
        tags: parsed.tags.into_iter().map(Cow::Owned).collect(),
        compat: CompatStatus::Full,
        commands: command_names,
        required: false,
        dependencies: Vec::new(),
    };

    Ok(DeclarativePlugin {
        meta,
        settings,
        send_replace,
        create_replace,
        edit_replace,
        send_prefix: parsed.hooks.before_send_prefix,
        send_suffix: parsed.hooks.before_send_suffix,
        block_patterns,
        suppress_typing: parsed.hooks.suppress_typing,
        suppress_typing_setting: parsed.hooks.suppress_typing_setting,
        disable_reply_mention: parsed.hooks.disable_reply_mention,
        disable_reply_mention_setting: parsed.hooks.disable_reply_mention_setting,
        keep_deleted_messages: parsed.hooks.keep_deleted_messages,
        keep_deleted_messages_setting: parsed.hooks.keep_deleted_messages_setting,
        message_actions: parsed.hooks.message_actions,
        commands,
    })
}

fn interpolate_settings(template: &str, cx: &Cx) -> String {
    let mut out = template.to_string();
    let mut start = 0usize;
    while let Some(rel) = out[start..].find("{setting:") {
        let idx = start + rel;
        let rest = &out[idx + "{setting:".len()..];
        let Some(end_rel) = rest.find('}') else { break };
        let key = &rest[..end_rel];
        let val = cx.settings.text(key);
        let full_end = idx + "{setting:".len() + end_rel + 1;
        out.replace_range(idx..full_end, &val);
        start = idx + val.len();
    }
    out
}

fn apply_replaces(text: &mut String, rules: &[CompiledReplace], cx: &Cx) {
    for r in rules {
        let rep = interpolate_settings(&r.replace, cx);
        if let Some(re) = &r.regex {
            *text = re.replace_all(text, rep.as_str()).into_owned();
        } else if r.case_insensitive && !r.find.is_empty() {
            if let Ok(re) = RegexBuilder::new(&regex::escape(&r.find))
                .case_insensitive(true)
                .build()
            {
                *text = re.replace_all(text, rep.as_str()).into_owned();
            }
        } else if !r.find.is_empty() {
            *text = text.replace(&r.find, &rep);
        }
    }
}

fn is_blocked(text: &str, rules: &[CompiledBlock]) -> bool {
    for r in rules {
        if let Some(re) = &r.regex {
            if re.is_match(text) {
                return true;
            }
        } else if !r.pattern.is_empty() {
            if r.case_insensitive {
                if text
                    .to_ascii_lowercase()
                    .contains(&r.pattern.to_ascii_lowercase())
                {
                    return true;
                }
            } else if text.contains(&r.pattern) {
                return true;
            }
        }
    }
    false
}

fn flag_active(base: bool, setting: Option<&str>, cx: &Cx) -> bool {
    match setting {
        Some(key) => cx.settings.bool(key),
        None => base,
    }
}

impl Plugin for DeclarativePlugin {
    fn meta(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn settings(&self) -> Vec<SettingDef> {
        self.settings.clone()
    }

    fn before_send(&mut self, cx: &Cx, msg: &mut OutgoingMessage) -> bool {
        if is_blocked(&msg.content, &self.block_patterns) {
            return false;
        }
        apply_replaces(&mut msg.content, &self.send_replace, cx);
        if let Some(prefix) = &self.send_prefix {
            let p = interpolate_settings(prefix, cx);
            if !p.is_empty() {
                msg.content.insert_str(0, &p);
            }
        }
        if let Some(suffix) = &self.send_suffix {
            let s = interpolate_settings(suffix, cx);
            if !s.is_empty() {
                msg.content.push_str(&s);
            }
        }
        !is_blocked(&msg.content, &self.block_patterns)
    }

    fn before_edit(&mut self, cx: &Cx, _channel: Id, content: &mut String) -> bool {
        apply_replaces(content, &self.edit_replace, cx);
        !is_blocked(content, &self.block_patterns)
    }

    fn message_create(&mut self, cx: &Cx, msg: &mut Message) {
        apply_replaces(&mut msg.content, &self.create_replace, cx);
    }

    fn message_delete(&mut self, cx: &Cx, msg: &mut Message) -> DeleteAction {
        if !msg.meta.pending
            && flag_active(
                self.keep_deleted_messages,
                self.keep_deleted_messages_setting.as_deref(),
                cx,
            )
        {
            msg.meta.deleted = true;
            DeleteAction::Keep
        } else {
            DeleteAction::Remove
        }
    }

    fn typing(&mut self, cx: &Cx, _channel: Id) -> bool {
        !flag_active(
            self.suppress_typing,
            self.suppress_typing_setting.as_deref(),
            cx,
        )
    }

    fn reply_mention(&mut self, cx: &Cx, _channel: Id, _author: Id) -> bool {
        !flag_active(
            self.disable_reply_mention,
            self.disable_reply_mention_setting.as_deref(),
            cx,
        )
    }

    fn message_actions(&self, _cx: &Cx, msg: &Message) -> Vec<MessageAction> {
        self.message_actions
            .iter()
            .filter(|a| !a.require_text || !msg.content.trim().is_empty())
            .map(|a| MessageAction::new(a.id.clone(), a.label.clone(), a.danger))
            .collect()
    }

    fn run_message_action(&mut self, cx: &Cx, action: &str, msg: &mut Message) -> ActionOutcome {
        let Some(rule) = self.message_actions.iter().find(|a| a.id == action) else {
            return ActionOutcome::Nothing;
        };
        if rule.require_text && msg.content.trim().is_empty() {
            return ActionOutcome::Nothing;
        }
        let encoded_content: String =
            url::form_urlencoded::byte_serialize(msg.content.as_bytes()).collect();
        let guild = msg.guild_id.map(|g| g.0.to_string()).unwrap_or_default();
        let mut url = interpolate_settings(&rule.url_template, cx);
        url = url
            .replace("{content_url}", &encoded_content)
            .replace("{author_id}", &msg.author.id.0.to_string())
            .replace("{channel_id}", &msg.channel_id.0.to_string())
            .replace("{message_id}", &msg.id.0.to_string())
            .replace("{guild_id}", &guild);
        if url.starts_with("https://") {
            ActionOutcome::OpenUrl(url)
        } else {
            ActionOutcome::Nothing
        }
    }

    fn run_command(&mut self, cx: &Cx, name: &str, args: &str, _channel: Id) -> CommandOutcome {
        let Some(cmd) = self
            .commands
            .iter()
            .find(|c| c.name.trim_start_matches('/').eq_ignore_ascii_case(name))
        else {
            return CommandOutcome::NotHandled;
        };
        if let Some(output) = &cmd.output {
            let text = interpolate_settings(output, cx).replace("{args}", args);
            return CommandOutcome::Send(text.trim().to_string());
        }
        if let Some(notice) = &cmd.notice {
            let text = interpolate_settings(notice, cx).replace("{args}", args);
            return CommandOutcome::Notice(text);
        }
        let _ = &cmd.description;
        CommandOutcome::NotHandled
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateKind {
    DeclarativeJson,
    VencordScript,
    BetterDiscord,
}

impl TemplateKind {
    pub const ALL: [Self; 3] = [Self::DeclarativeJson, Self::VencordScript, Self::BetterDiscord];

    pub fn label(self) -> &'static str {
        match self {
            Self::DeclarativeJson => "Declarative JSON (.rencord.json)",
            Self::VencordScript => "Vencord / Rencord TypeScript (.ts)",
            Self::BetterDiscord => "BetterDiscord (.plugin.js)",
        }
    }
}

/// TypeScript ambient declarations placed alongside scaffolded `.ts` plugins.
pub const RENCORD_DTS: &str = r#"declare const OptionType: {
    readonly STRING: 0;
    readonly NUMBER: 1;
    readonly BIGINT: 2;
    readonly BOOLEAN: 3;
    readonly SELECT: 4;
    readonly SLIDER: 5;
};

declare function definePluginSettings<T extends Record<string, { type: number; description?: string; default?: unknown; options?: Array<{ label: string; value: unknown; default?: boolean }> }>>(
    def: T,
): { def: T; store: { [K in keyof T]: any } };

declare function definePlugin(def: {
    name: string;
    description: string;
    authors?: Array<string | { name: string }>;
    version?: string;
    tags?: string[];
    dependencies?: string[];
    required?: boolean;
    enabledByDefault?: boolean;
    settings?: { def: unknown; store: Record<string, any> };
    commands?: Array<string | { name: string; description?: string; execute?: (args: string, ctx: { channelId: string }) => string | { content?: string; notice?: string } | void }>;
    start?: () => void;
    stop?: () => void;
    onBeforeMessageSend?: (channelId: string, msg: { content: string }, opts?: unknown) => { cancel?: boolean } | void;
    onBeforeMessageEdit?: (channelId: string, messageId: string, msg: { content: string }) => { cancel?: boolean } | void;
    flux?: {
        MESSAGE_CREATE?: (msg: { id: string; channel_id: string; content: string; author?: { id: string; username: string } }) => void;
        MESSAGE_UPDATE?: (msg: { id: string; channel_id: string; content: string }) => void;
        MESSAGE_DELETE?: (msg: { id: string; channel_id: string }) => void;
    };
}): unknown;

declare const Devs: Record<string, { name: string }>;
declare const FluxDispatcher: {
    subscribe(event: string, fn: (payload: any) => void): void;
    unsubscribe(event: string, fn: (payload: any) => void): void;
};
declare const BdApi: {
    Data: { load(plugin: string, key: string): any; save(plugin: string, key: string, data: any): void; delete(plugin: string, key: string): void };
    UI: { showToast(message: string): void };
    Logger: { log(...args: any[]): void; warn(...args: any[]): void; error(...args: any[]): void };
};
declare const Rencord: {
    storage: { get(key: string): any; set(key: string, value: any): void; delete(key: string): void };
    log(...args: any[]): void;
};
"#;

pub fn create_template_plugin(
    plugins_dir: &Path,
    name: &str,
    kind: TemplateKind,
) -> Result<PathBuf, String> {
    let display_name = name.trim();
    if display_name.is_empty() {
        return Err("Plugin name cannot be empty.".into());
    }
    let slug: String = display_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() || slug == "." || slug == ".." {
        return Err("Plugin name must contain letters or digits.".into());
    }
    let cmd_slug = slug.to_ascii_lowercase();
    std::fs::create_dir_all(plugins_dir)
        .map_err(|e| format!("couldn't create plugins folder: {e}"))?;

    let (filename, body) = match kind {
        TemplateKind::DeclarativeJson => (
            format!("{slug}.rencord.json"),
            serde_json::to_string_pretty(&serde_json::json!({
                "name": display_name,
                "description": "Custom declarative Rencord plugin.",
                "authors": ["You"],
                "version": "1.0.0",
                "default_enabled": true,
                "commands": [
                    {
                        "name": cmd_slug,
                        "description": "Send a greeting or transform args",
                        "output": "{args} {setting:suffix}"
                    }
                ],
                "settings": [
                    { "key": "suffix", "label": "Suffix", "type": "text", "default": "✨" }
                ],
                "hooks": {
                    "before_send_replace": [{ "find": ":wave:", "replace": "👋" }]
                }
            }))
            .map_err(|e| e.to_string())?,
        ),
        TemplateKind::VencordScript => {
            let dts_path = plugins_dir.join("rencord.d.ts");
            if !dts_path.exists() {
                let _ = std::fs::write(&dts_path, RENCORD_DTS);
            }
            (
                format!("{slug}.ts"),
                format!(
                    r#"/// <reference path="./rencord.d.ts" />
import definePlugin, {{ OptionType }} from "@utils/types";
import {{ definePluginSettings }} from "@api/Settings";

const settings = definePluginSettings({{
    suffix: {{ type: OptionType.STRING, description: "Text appended by /{cmd_slug}", default: "✨" }},
}});

export default definePlugin({{
    name: {name_json},
    description: "Custom Rencord TypeScript plugin.",
    authors: ["You"],
    version: "1.0.0",
    enabledByDefault: true,
    settings,
    commands: [
        {{
            name: {cmd_json},
            description: "Format text with your configured suffix",
            execute(args) {{
                console.log("Running /{cmd_slug} with:", args);
                return {{ content: (args || "Hello") + " " + settings.store.suffix }};
            }},
        }},
    ],
    start() {{
        console.log("{slug} started");
    }},
    onBeforeMessageSend(_channelId, msg) {{
        // Mutate msg.content or return {{ cancel: true }}
    }},
}});
"#,
                    name_json = serde_json::to_string(display_name).unwrap_or_else(|_| "\"MyPlugin\"".into()),
                    cmd_json = serde_json::to_string(&cmd_slug).unwrap_or_else(|_| "\"myplugin\"".into()),
                ),
            )
        }
        TemplateKind::BetterDiscord => (
            format!("{slug}.plugin.js"),
            format!(
                r#"/**
 * @name {display_name}
 * @description Custom BetterDiscord-compatible Rencord plugin.
 * @author You
 * @version 1.0.0
 */
module.exports = class {ident} {{
    start() {{
        const runs = (BdApi.Data.load({name_json}, "runs") || 0) + 1;
        BdApi.Data.save({name_json}, "runs", runs);
        BdApi.UI.showToast("{display_name} started (run #" + runs + ")");
    }}

    stop() {{
        console.log("{display_name} stopped");
    }}
}};
"#,
                ident = slug.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect::<String>(),
                name_json = serde_json::to_string(display_name).unwrap_or_else(|_| "\"MyPlugin\"".into()),
            ),
        ),
    };

    let dest = plugins_dir.join(&filename);
    if dest.exists() {
        return Err(format!("'{}' already exists.", dest.display()));
    }
    std::fs::write(&dest, body).map_err(|e| format!("couldn't write plugin template: {e}"))?;
    Ok(dest)
}

// ---- Multi-source JS/TS inspector (fallback preview when the JS subset
// cannot run a file — JSX, exotic TS; see crate::script) ---------------------

pub struct ScriptPreviewPlugin {
    meta: PluginMeta,
}

impl Plugin for ScriptPreviewPlugin {
    fn meta(&self) -> PluginMeta {
        self.meta.clone()
    }
}

pub(crate) fn detect_script_source(src: &str, filename: &str) -> PluginSource {
    if (filename.ends_with(".plugin.js") || src.contains("BdApi") || src.contains("module.exports"))
        && (src.contains("@name") || src.contains("BdApi"))
    {
        return PluginSource::BetterDiscord;
    }
    if src.contains("IllegalcordDevs")
        || src.contains("illegalcordplugins")
        || src.contains("@illegalcord")
    {
        return PluginSource::Illegalcord;
    }
    if src.contains("EquicordDevs")
        || src.contains("equicordplugins")
        || src.contains("@equicord")
    {
        return PluginSource::Equicord;
    }
    if src.contains("definePlugin(")
        || src.contains("Devs.")
        || src.contains("@utils/types")
        || src.contains("@api/")
    {
        return PluginSource::Vencord;
    }
    PluginSource::User
}

pub(crate) fn jsdoc_tag(src: &str, tag: &str) -> Option<String> {
    let needle = format!("@{tag}");
    for line in src.lines().take(60) {
        let trimmed = line.trim().trim_start_matches('*').trim();
        if let Some(rest) = trimmed.strip_prefix(&needle) {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let val = rest.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn extract_js_string_prop(src: &str, prop: &str) -> Option<String> {
    let pattern = format!(
        r#"(?m)\b{prop}\s*:\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|`((?:\\.|[^`\\])*)`)"#
    );
    let re = Regex::new(&pattern).ok()?;
    let caps = re.captures(src)?;
    let raw = caps
        .get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))?
        .as_str()
        .trim();
    (!raw.is_empty()).then(|| raw.replace("\\\"", "\"").replace("\\'", "'"))
}

pub(crate) fn extract_authors(src: &str) -> Vec<Cow<'static, str>> {
    if let Some(author) = jsdoc_tag(src, "author") {
        let list: Vec<Cow<'static, str>> = author
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Cow::Owned(s.to_string()))
            .collect();
        if !list.is_empty() {
            return list;
        }
    }
    if let Ok(re) = Regex::new(r"(?s)\bauthors\s*:\s*\[(.*?)\]") {
        if let Some(caps) = re.captures(src) {
            let inner = caps.get(1).map_or("", |m| m.as_str());
            let mut out = Vec::new();
            for part in inner.split(',') {
                let p = part.trim().trim_matches(|c| c == '"' || c == '\'');
                let p = p
                    .strip_prefix("Devs.")
                    .or_else(|| p.strip_prefix("EquicordDevs."))
                    .or_else(|| p.strip_prefix("IllegalcordDevs."))
                    .unwrap_or(p)
                    .trim();
                if !p.is_empty() {
                    out.push(Cow::Owned(p.to_string()));
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }
    vec![Cow::Borrowed("External JS/TS")]
}

pub fn inspect_script_plugin(src: &str, filename: &str, path: &Path) -> ScriptPreviewPlugin {
    let source = detect_script_source(src, filename);
    let fallback_name = if filename.starts_with("index.") {
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or(filename)
    } else {
        filename
            .strip_suffix(".plugin.js")
            .or_else(|| filename.strip_suffix(".tsx"))
            .or_else(|| filename.strip_suffix(".ts"))
            .or_else(|| filename.strip_suffix(".js"))
            .unwrap_or(filename)
    };

    let name = jsdoc_tag(src, "name")
        .or_else(|| extract_js_string_prop(src, "name"))
        .unwrap_or_else(|| fallback_name.to_string());
    let description = jsdoc_tag(src, "description")
        .or_else(|| extract_js_string_prop(src, "description"))
        .unwrap_or_else(|| format!("{} JS/TS plugin detected in plugins folder.", source.label()));
    let version = jsdoc_tag(src, "version").or_else(|| extract_js_string_prop(src, "version"));
    let authors = extract_authors(src);

    let mut detected_hooks = Vec::new();
    for (needle, label) in [
        ("onBeforeMessageSend", "before_send"),
        ("onBeforeMessageEdit", "before_edit"),
        ("flux:", "flux"),
        ("commands:", "commands"),
        ("definePluginSettings", "settings"),
        ("BdApi.Data", "DataStore"),
        ("BdApi.UI", "UI"),
        ("addMessagePopoverButton", "message_actions"),
        ("addContextMenuPatch", "context_menu"),
    ] {
        if src.contains(needle) {
            detected_hooks.push(label);
        }
    }

    let mut dom_internals = Vec::new();
    for (needle, label) in [
        ("patches:", "webpack patches"),
        ("findByProps", "webpack findByProps"),
        ("findStore", "webpack findStore"),
        ("document.", "DOM access"),
        ("window.", "window global"),
        ("React.createElement", "React UI"),
        ("BdApi.DOM", "BetterDiscord DOM"),
        ("BdApi.Patcher", "BetterDiscord Patcher"),
    ] {
        if src.contains(needle) {
            dom_internals.push(label);
        }
    }

    let mut summary = String::from("This plugin needs JS features the RustCord subset runtime does not support.");
    if !detected_hooks.is_empty() {
        summary.push_str(&format!(" Detected hooks: {}.", detected_hooks.join(", ")));
    }
    if !dom_internals.is_empty() {
        summary.push_str(&format!(
            " Uses browser/DOM APIs ({}) that require shims or native ports.",
            dom_internals.join(", ")
        ));
    }

    ScriptPreviewPlugin {
        meta: PluginMeta {
            id: Cow::Owned(name.clone()),
            name: Cow::Owned(name),
            description: Cow::Owned(description),
            authors,
            vencord_equivalent: None,
            default_enabled: false,
            source,
            version: version.map(Cow::Owned),
            tags: Vec::new(),
            compat: CompatStatus::PendingRuntime(summary),
            commands: Vec::new(),
            required: false,
            dependencies: Vec::new(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PluginConfig, Rencord, SettingValue};

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "rencord-test-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn msg_with(content: &str) -> Message {
        let mut m = Message {
            id: Id(99),
            channel_id: Id(10),
            guild_id: Some(Id(20)),
            content: content.into(),
            timestamp: "2026-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        m.author.id = Id(42);
        m.author.username = "alice".into();
        m
    }

    #[test]
    fn declarative_json_plugin_executes_hooks_and_settings() {
        let json = r#"{
            "id": "UserShrugPlus",
            "name": "ShrugPlus",
            "description": "Replaces /shrug and adds a search action.",
            "authors": ["cicalooo"],
            "version": "1.0.0",
            "source": "user",
            "tags": ["chat", "utility"],
            "default_enabled": true,
            "settings": [
                {
                    "key": "face",
                    "label": "Shrug face",
                    "type": "text",
                    "default": "¯\\_(ツ)_/¯"
                },
                {
                    "key": "silentTyping",
                    "label": "Hide typing",
                    "type": "bool",
                    "default": true
                }
            ],
            "hooks": {
                "before_send_replace": [
                    { "find": ":shrug:", "replace": "{setting:face}" },
                    { "find": "\\b(foo)+\\b", "replace": "bar", "regex": true, "case_insensitive": true }
                ],
                "before_edit_replace": [
                    { "find": "teh", "replace": "the" }
                ],
                "before_send_suffix": "!",
                "before_send_block_patterns": [
                    { "pattern": "SECRET_TOKEN", "case_insensitive": false }
                ],
                "suppress_typing_setting": "silentTyping",
                "disable_reply_mention": true,
                "keep_deleted_messages": true,
                "message_actions": [
                    {
                        "id": "duck",
                        "label": "Search DuckDuckGo",
                        "url_template": "https://duckduckgo.com/?q={content_url}",
                        "require_text": true
                    },
                    {
                        "id": "bad",
                        "label": "Bad scheme",
                        "url_template": "javascript:alert(1)",
                        "require_text": true
                    }
                ]
            }
        }"#;

        let dir = TempDir::new("json-hooks");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(plugins_dir.join("shrug.rencord.json"), json).unwrap();

        let cfg = dir.0.join("rencord.json");
        let mut r = Rencord::load_with_plugins_dir(Some(cfg.clone()), Some(plugins_dir.clone()));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());

        let idx = r
            .entries()
            .iter()
            .position(|e| e.meta.id == "UserShrugPlus")
            .expect("external plugin loaded");
        assert!(r.entries()[idx].enabled);
        assert_eq!(r.entries()[idx].meta.source, PluginSource::User);
        assert_eq!(r.entries()[idx].meta.compat, CompatStatus::Full);

        let mut out = OutgoingMessage {
            channel_id: Id(10),
            content: "hello :shrug: FOOfoo".into(),
            ..Default::default()
        };
        assert!(r.before_send(&mut out));
        assert_eq!(out.content, "hello ¯\\_(ツ)_/¯ bar!");

        let mut blocked = OutgoingMessage {
            channel_id: Id(10),
            content: "leak SECRET_TOKEN here".into(),
            ..Default::default()
        };
        assert!(!r.before_send(&mut blocked));

        let mut edit = "teh typo".to_string();
        assert!(r.before_edit(Id(1), &mut edit));
        assert_eq!(edit, "the typo");

        assert!(!r.typing(Id(1)));
        assert!(!r.reply_mention(Id(1), Id(2)));

        let mut m = msg_with("rust & cargo");
        assert_eq!(r.message_delete(&mut m), DeleteAction::Keep);
        assert!(m.meta.deleted);

        let actions = r.message_actions(&m);
        assert!(actions.iter().any(|(i, a)| *i == idx && a.id == "duck"));
        assert_eq!(
            r.run_message_action(idx, "duck", &mut m),
            ActionOutcome::OpenUrl("https://duckduckgo.com/?q=rust+%26+cargo".into())
        );
        assert_eq!(
            r.run_message_action(idx, "bad", &mut m),
            ActionOutcome::Nothing
        );

        // Favorite persistence and disable_all
        r.set_favorite(idx, true);
        r.set_setting(idx, "face", SettingValue::Text("xd".into()));
        let r2 = Rencord::load_with_plugins_dir(Some(cfg.clone()), Some(plugins_dir));
        let idx2 = r2
            .entries()
            .iter()
            .position(|e| e.meta.id == "UserShrugPlus")
            .unwrap();
        assert!(r2.entries()[idx2].favorite);
        assert_eq!(r2.entries()[idx2].settings.text("face"), "xd");
    }

    #[test]
    fn install_reload_remove_and_collision_handling() {
        let dir = TempDir::new("install-remove");
        let plugins_dir = dir.0.join("plugins");
        let staging = dir.0.join("staging");
        std::fs::create_dir_all(&staging).unwrap();

        let cfg = dir.0.join("rencord.json");
        let mut r = Rencord::load_with_plugins_dir(Some(cfg), Some(plugins_dir.clone()));

        let plugin_file = staging.join("custom.rencord.json");
        std::fs::write(
            &plugin_file,
            r#"{"name":"MyCustom","description":"test","hooks":{"suppress_typing":true}}"#,
        )
        .unwrap();

        let installed = r.install_plugin_file(&plugin_file).unwrap();
        assert_eq!(installed, "custom.rencord.json");
        assert!(plugins_dir.join("custom.rencord.json").is_file());
        assert!(r.entries().iter().any(|e| e.meta.id == "MyCustom"));

        // Duplicate built-in ID is rejected cleanly into load_errors
        std::fs::write(
            plugins_dir.join("dup.rencord.json"),
            r#"{"id":"ClearURLs","name":"DupClear"}"#,
        )
        .unwrap();
        // Invalid JSON reports error without breaking existing plugins
        std::fs::write(plugins_dir.join("broken.json"), "{ not valid").unwrap();

        let report = r.reload_external();
        assert_eq!(report.loaded, 1);
        assert_eq!(report.errors.len(), 2);

        let idx = r
            .entries()
            .iter()
            .position(|e| e.meta.id == "MyCustom")
            .unwrap();
        r.set_enabled(idx, true);
        assert!(r.entries()[idx].enabled);
        r.disable_all();
        assert!(r.entries().iter().all(|e| !e.enabled));

        let removed_name = r.remove_external(idx).unwrap();
        assert_eq!(removed_name, "MyCustom");
        assert!(!plugins_dir.join("custom.rencord.json").exists());
        assert!(!r.entries().iter().any(|e| e.meta.id == "MyCustom"));
    }

    #[test]
    fn multi_source_js_ts_inspection() {
        let dir = TempDir::new("scripts");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();

        // Vencord plugin
        std::fs::write(
            plugins_dir.join("vc.ts"),
            r#"
            import definePlugin from "@utils/types";
            export default definePlugin({
                name: "VencordSample",
                description: "Sends modified messages",
                authors: [Devs.Ven],
                patches: [{ find: "foo", replacement: {} }],
                onBeforeMessageSend() {}
            });
            "#,
        )
        .unwrap();

        // Equicord plugin
        std::fs::write(
            plugins_dir.join("eq.ts"),
            r#"
            import { EquicordDevs } from "@utils/constants";
            export default definePlugin({
                name: "EquicordSample",
                description: "Equicord sample plugin",
                authors: [EquicordDevs.thororen]
            });
            "#,
        )
        .unwrap();

        // Illegalcord plugin
        std::fs::write(
            plugins_dir.join("il.ts"),
            r#"
            import { IllegalcordDevs } from "@utils/constants";
            export default definePlugin({
                name: "IllegalSample",
                description: "Illegalcord sample plugin",
                authors: [IllegalcordDevs.Hisako],
                commands: []
            });
            "#,
        )
        .unwrap();

        // BetterDiscord plugin
        std::fs::write(
            plugins_dir.join("bd.plugin.js"),
            r#"/**
             * @name BdSample
             * @description BetterDiscord sample plugin
             * @author Someone
             * @version 2.1.0
             */
            module.exports = class BdSample {
                start() { BdApi.Data.load("BdSample", "k"); }
            };
            "#,
        )
        .unwrap();

        let mut r = Rencord::load_with_plugins_dir(None, Some(plugins_dir));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());

        let find = |name: &str| {
            r.entries()
                .iter()
                .position(|e| e.meta.name == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };

        // All four formats now run in the JS subset runtime; VencordSample is
        // Partial only because its webpack patches cannot apply.
        let vc = &r.entries()[find("VencordSample")];
        assert_eq!(vc.meta.source, PluginSource::Vencord);
        assert!(vc.runnable());
        assert_eq!(vc.meta.authors, vec!["Ven"]);
        assert!(matches!(&vc.meta.compat, CompatStatus::Partial(notes) if notes.iter().any(|n| n.contains("webpack patches"))));

        let eq = &r.entries()[find("EquicordSample")];
        assert_eq!(eq.meta.source, PluginSource::Equicord);
        assert!(eq.runnable());

        let il = &r.entries()[find("IllegalSample")];
        assert_eq!(il.meta.source, PluginSource::Illegalcord);
        assert!(il.runnable());

        let bd_idx = find("BdSample");
        let bd = &r.entries()[bd_idx];
        assert_eq!(bd.meta.source, PluginSource::BetterDiscord);
        assert_eq!(bd.meta.version.as_deref(), Some("2.1.0"));
        assert!(bd.runnable());

        // BetterDiscord samples enable and their start() runs against BdApi.
        r.set_enabled(bd_idx, true);
        assert!(r.entries()[bd_idx].enabled);
        r.set_enabled(bd_idx, false);
        assert!(!r.entries()[bd_idx].enabled);
    }

    #[test]
    fn js_ts_plugin_hooks_settings_and_flux() {
        let dir = TempDir::new("js-hooks");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            plugins_dir.join("hooksample.ts"),
            r#"
            import definePlugin from "@utils/types";
            import { definePluginSettings } from "@api/Settings";
            import { OptionType } from "@utils/types";
            interface SendOpts { content: string }
            const settings = definePluginSettings({
                suffix: { type: OptionType.STRING, description: "Suffix", default: "!" },
                shout: { type: OptionType.BOOLEAN, description: "Shout", default: false },
                mode: { type: OptionType.SELECT, description: "Mode", default: "a", options: [{ label: "A", value: "a" }, { label: "B", value: "b" }] }
            });
            export default definePlugin({
                name: "HookSample",
                description: "Exercises hooks, settings and flux",
                authors: [Devs.Ven],
                settings: settings,
                flux: {
                    MESSAGE_CREATE(msg: any) {
                        if (msg.content.includes("hi")) msg.content = msg.content.replace("hi", "hello");
                    }
                },
                onBeforeMessageSend(channelId: string, msg: SendOpts) {
                    if (msg.content === "cancelme") return { cancel: true };
                    msg.content += settings.store.suffix;
                    if (settings.store.shout) msg.content = msg.content.toUpperCase();
                }
            });
            "#,
        )
        .unwrap();

        let cfg = dir.0.join("rencord.json");
        let mut r = Rencord::load_with_plugins_dir(Some(cfg.clone()), Some(plugins_dir.clone()));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());
        let idx = r
            .entries()
            .iter()
            .position(|e| e.meta.name == "HookSample")
            .expect("JS plugin loaded");
        assert!(r.entries()[idx].runnable(), "{:?}", r.entries()[idx].meta.compat);
        assert_eq!(r.entries()[idx].settings.defs().len(), 3);
        assert_eq!(r.entries()[idx].settings.text("suffix"), "!");

        r.set_enabled(idx, true);
        let send = |r: &mut Rencord, text: &str| {
            let mut out = OutgoingMessage { channel_id: Id(10), content: text.into(), ..Default::default() };
            let ok = r.before_send(&mut out);
            (ok, out.content)
        };
        assert_eq!(send(&mut r, "hi"), (true, "hi!".to_string()));
        assert_eq!(send(&mut r, "cancelme"), (false, "cancelme".to_string()));

        // Persisted settings reach settings.store on the next dispatch.
        r.set_setting(idx, "suffix", SettingValue::Text("?".into()));
        r.set_setting(idx, "shout", SettingValue::Bool(true));
        assert_eq!(send(&mut r, "hi"), (true, "HI?".to_string()));

        // Flux MESSAGE_CREATE mutates the incoming message copy.
        let mut m = msg_with("say hi there");
        r.message_create(&mut m);
        assert_eq!(m.content, "say hello there");
    }

    #[test]
    fn betterdiscord_plugin_start_stop_and_data() {
        let dir = TempDir::new("bd-hooks");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            plugins_dir.join("bdhook.plugin.js"),
            r#"
            module.exports = class BdHook {
                start() {
                    BdApi.Data.save("BdHook", "greeting", "hi");
                    this.greeting = BdApi.Data.load("BdHook", "greeting");
                    BdApi.UI.showToast("started");
                }
                stop() { this.greeting = null; }
                getName() { return "BdHook"; }
                getAuthor() { return "Tester"; }
                getVersion() { return "3.0.0"; }
                getDescription() { return "BD lifecycle sample"; }
            };
            "#,
        )
        .unwrap();

        let mut r = Rencord::load_with_plugins_dir(None, Some(plugins_dir));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());
        let idx = r
            .entries()
            .iter()
            .position(|e| e.meta.name == "BdHook")
            .expect("BD plugin loaded");
        assert!(r.entries()[idx].runnable(), "{:?}", r.entries()[idx].meta.compat);
        assert_eq!(r.entries()[idx].meta.version.as_deref(), Some("3.0.0"));
        assert_eq!(r.entries()[idx].meta.authors, vec!["Tester"]);

        r.set_enabled(idx, true);
        assert!(r.entries()[idx].enabled);
        r.set_enabled(idx, false);
        assert!(!r.entries()[idx].enabled);
    }

    #[test]
    fn jsx_folder_falls_back_to_preview_and_plain_folder_runs() {
        let dir = TempDir::new("folders");
        let plugins_dir = dir.0.join("plugins");
        let jsx_dir = plugins_dir.join("jsxplug");
        std::fs::create_dir_all(&jsx_dir).unwrap();
        std::fs::write(
            jsx_dir.join("index.tsx"),
            r#"
            export default definePlugin({
                name: "JsxPlug",
                description: "Has JSX the subset cannot parse",
                render() { return <div>hello</div>; }
            });
            "#,
        )
        .unwrap();
        let plain_dir = plugins_dir.join("plainplug");
        std::fs::create_dir_all(&plain_dir).unwrap();
        std::fs::write(
            plain_dir.join("index.ts"),
            r#"
            export default definePlugin({
                name: "PlainPlug",
                description: "Folder plugin",
                onBeforeMessageSend(channelId: string, msg: any) { msg.content = msg.content + " [plain]"; }
            });
            "#,
        )
        .unwrap();

        let mut r = Rencord::load_with_plugins_dir(None, Some(plugins_dir));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());

        let jsx = r.entries().iter().position(|e| e.meta.name == "JsxPlug").expect("JSX plugin listed");
        assert!(!r.entries()[jsx].runnable());
        assert!(matches!(r.entries()[jsx].meta.compat, CompatStatus::PendingRuntime(_)));
        r.set_enabled(jsx, true);
        assert!(!r.entries()[jsx].enabled);

        let plain = r.entries().iter().position(|e| e.meta.name == "PlainPlug").expect("folder plugin loaded");
        assert!(r.entries()[plain].runnable(), "{:?}", r.entries()[plain].meta.compat);
        r.set_enabled(plain, true);
        let mut out = OutgoingMessage { channel_id: Id(10), content: "hey".into(), ..Default::default() };
        assert!(r.before_send(&mut out));
        assert_eq!(out.content, "hey [plain]");
    }

    #[test]
    fn infinite_loop_plugin_does_not_hang_loading() {
        let dir = TempDir::new("loop");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            plugins_dir.join("loop.ts"),
            "export default definePlugin({ name: \"LoopPlug\" });\nwhile (true) {}\n",
        )
        .unwrap();

        let started = std::time::Instant::now();
        let r = Rencord::load_with_plugins_dir(None, Some(plugins_dir));
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "load hung: {:?}", started.elapsed());
        let idx = r.entries().iter().position(|e| e.meta.name == "LoopPlug").expect("loop plugin listed as preview");
        assert!(!r.entries()[idx].runnable());
    }

    #[test]
    fn declarative_message_create_replace_and_commands() {
        let dir = TempDir::new("json-create");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            plugins_dir.join("fixer.rencord.json"),
            r#"{
                "name": "Fixer",
                "description": "Fixes received typos",
                "default_enabled": true,
                "commands": ["fixme"],
                "hooks": {
                    "message_create_replace": [{ "find": "teh", "replace": "the" }]
                }
            }"#,
        )
        .unwrap();

        let mut r = Rencord::load_with_plugins_dir(None, Some(plugins_dir));
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());
        let idx = r.entries().iter().position(|e| e.meta.name == "Fixer").expect("loaded");
        assert_eq!(r.entries()[idx].meta.commands, vec!["fixme"]);
        assert!(r.entries()[idx].enabled);
        let mut m = msg_with("teh cat");
        r.message_create(&mut m);
        assert_eq!(m.content, "the cat");
    }

    #[test]
    fn existing_config_loads_and_preserves_defaults() {
        let dir = TempDir::new("compat-cfg");
        let cfg = dir.0.join("rencord.json");
        let mut map = std::collections::BTreeMap::new();
        map.insert(
            "AlwaysTrust".to_string(),
            PluginConfig {
                enabled: true,
                favorite: false,
                settings: Default::default(),
                data: Default::default(),
            },
        );
        std::fs::write(
            &cfg,
            serde_json::to_string(&crate::ConfigFile {
                plugins: map,
                theme: Default::default(),
            })
            .unwrap(),
        )
        .unwrap();

        let r = Rencord::load_with_plugins_dir(Some(cfg), None);
        assert!(r.enabled("AlwaysTrust").is_some());
    }

    #[test]
    fn scaffolds_create_load_and_run_commands_and_persist_data() {
        let dir = TempDir::new("scaffolds");
        let plugins_dir = dir.0.join("plugins");
        let cfg = dir.0.join("rencord.json");

        let mut r = Rencord::load_with_plugins_dir(Some(cfg.clone()), Some(plugins_dir.clone()));

        let json_path = r.create_template_plugin("JsonStarter", TemplateKind::DeclarativeJson).unwrap();
        assert!(json_path.is_file());
        let ts_path = r.create_template_plugin("TsStarter", TemplateKind::VencordScript).unwrap();
        assert!(ts_path.is_file());
        assert!(plugins_dir.join("rencord.d.ts").is_file(), "rencord.d.ts should be created");
        let bd_path = r.create_template_plugin("BdStarter", TemplateKind::BetterDiscord).unwrap();
        assert!(bd_path.is_file());
        assert!(r.load_errors().is_empty(), "{:?}", r.load_errors());

        // Declarative command
        assert_eq!(
            r.run_command(Id(1), "jsonstarter", "hi"),
            CommandOutcome::Send("hi ✨".into())
        );
        // QuickJS command
        assert_eq!(
            r.run_command(Id(1), "tsstarter", "world"),
            CommandOutcome::Send("world ✨".into())
        );
        assert_eq!(
            r.run_command(Id(1), "unknowncmd", ""),
            CommandOutcome::NotHandled
        );

        // BdStarter writes run count into BdApi.Data on start(); enabling & reloading persists it
        let bd_idx = r.entries().iter().position(|e| e.meta.id == "BdStarter").unwrap();
        r.set_enabled(bd_idx, true);
        let bd_logs = r.plugin_logs(bd_idx);
        assert!(bd_logs.iter().any(|l| l.contains("run #1")), "{bd_logs:?}");

        let mut r2 = Rencord::load_with_plugins_dir(Some(cfg), Some(plugins_dir));
        let bd_idx2 = r2.entries().iter().position(|e| e.meta.id == "BdStarter").unwrap();
        let bd_logs2 = r2.plugin_logs(bd_idx2);
        assert!(bd_logs2.iter().any(|l| l.contains("run #2")), "{bd_logs2:?}");
        r2.clear_plugin_logs(bd_idx2);
        assert!(r2.plugin_logs(bd_idx2).is_empty());
    }

    #[test]
    fn declarative_notice_command_and_invalid_scaffold_name() {
        let dir = TempDir::new("json-cmd");
        let plugins_dir = dir.0.join("plugins");
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::write(
            plugins_dir.join("ping.rencord.json"),
            r#"{
                "name": "PingCmd",
                "default_enabled": true,
                "commands": [{ "name": "ping", "notice": "pong {args}" }]
            }"#,
        )
        .unwrap();

        let mut r = Rencord::load_with_plugins_dir(None, Some(plugins_dir.clone()));
        assert_eq!(
            r.run_command(Id(1), "ping", "42"),
            CommandOutcome::Notice("pong 42".into())
        );
        assert!(r.create_template_plugin("///", TemplateKind::DeclarativeJson).is_err());
    }
}
