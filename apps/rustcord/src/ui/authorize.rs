//! Discord's "authorise" window: what an app wants when it's added to a
//! server or to your account ("Add App", and links to Discord's
//! `oauth2/authorize` page). Only its button authorises anything: a link that
//! asks to go through without a word (`prompt=none`) is asked about too.

use super::button::{Button, Size};
use super::select::{option_value, Select};
use super::solvable::ApiCall;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::{bold_font, icon, icon_font, medium, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align, Align2, CursorIcon, FontId, Key, Label, Layout, Margin, Order, Rect, RichText, Sense, Stroke, Ui};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::HashMap;

/// The card, inside its padding.
const WIDTH: f32 = 432.0;
const PRIVACY: &str = "https://discord.com/privacy";

/// How an app is added (Discord's `integration_type`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Install {
    Server = 0,
    You = 1,
}

impl Install {
    fn of(n: &str) -> Option<Self> {
        match n {
            "0" => Some(Self::Server),
            "1" => Some(Self::You),
            _ => None,
        }
    }
}

/// What is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    client: Id,
    /// None: the app's own settings say.
    scopes: Vec<String>,
    permissions: u64,
    install: Option<Install>,
    guild: Option<Id>,
    channel: Option<Id>,
    /// The link picked the server for good.
    fixed_guild: bool,
    /// What only the app understands, passed on as it came.
    passed: Vec<(&'static str, String)>,
    /// "Add App" was pressed: an app that installs from its own site goes there.
    button: bool,
    /// The code of a device being linked: the answer goes to it.
    device: Option<String>,
    /// An Activity's page asked: the answer goes to it, as a code. While true,
    /// nothing shows: an app you already allowed all of this gets it at once.
    page: Option<bool>,
}

impl Ask {
    /// "Add App": the app's install settings decide what it gets.
    pub fn app(client: Id, guild: Option<Id>) -> Self {
        Self { client, guild, button: true, ..Default::default() }
    }

    /// What the device showing `code` asks for.
    pub fn device(client: Id, scopes: Vec<String>, code: String) -> Self {
        Self { client, scopes, device: Some(code), ..Default::default() }
    }

    /// What an Activity's page asks for (its AUTHORIZE command), by Discord's
    /// rules for those: no address to send you to, and never a token.
    pub fn page(client: Id, args: &Value) -> Result<Self, String> {
        if args["response_type"].as_str() == Some("token") {
            return Err("Authorization response_type \"token\" is not supported".into());
        }
        let list = |v: &Value| match v {
            Value::String(s) => s.split(' ').filter(|s| !s.is_empty()).map(String::from).collect(),
            Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
            _ => Vec::new(),
        };
        let scopes = Some(list(&args["scopes"])).filter(|l| !l.is_empty()).unwrap_or_else(|| list(&args["scope"]));
        let get = |k: &str| args[k].as_str().map(String::from);
        let mut passed = vec![("response_type", "code".to_owned())];
        passed.extend(["code_challenge", "code_challenge_method", "state", "nonce"].into_iter().filter_map(|k| Some((k, get(k)?))));
        Ok(Self { client, scopes, passed, page: Some(args["prompt"].as_str() == Some("none")), ..Default::default() })
    }

    /// The answer's address and body when a device asked.
    fn device_answer(&self, yes: bool) -> Option<(&'static str, Value)> {
        let code = self.device.as_ref()?;
        Some(("/oauth2/device/finish", json!({ "user_code": code, "result": if yes { "granted" } else { "denied" } })))
    }

    /// The same for an app that only has the old single setting.
    fn with(mut self, scopes: &Value, permissions: &Value) -> Self {
        self.scopes = scopes_of(&scopes.as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" "));
        self.permissions = permissions.as_str().and_then(|p| p.parse().ok()).unwrap_or(0);
        self
    }

    /// What a link to Discord's authorise page asks for; None for any other.
    pub fn of_link(link: &str) -> Option<Self> {
        let url = url::Url::parse(link).ok()?;
        let host = url.host_str()?.to_ascii_lowercase();
        let discords = ["discord.com", "discordapp.com"].iter().any(|d| host == *d || host.strip_suffix(d).is_some_and(|sub| sub.ends_with('.')));
        let path = url.path().trim_end_matches('/');
        if url.scheme() != "https" || !discords || !matches!(path, "/oauth2/authorize" | "/api/oauth2/authorize") {
            return None;
        }
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let get = |k: &str| query.get(k).filter(|v| !v.is_empty());
        let id = |k: &str| get(k).and_then(|v| v.parse::<u64>().ok()).filter(|n| *n > 0).map(Id);
        let passed = ["response_type", "redirect_uri", "code_challenge", "code_challenge_method", "state", "nonce"];
        Some(Self {
            client: id("client_id")?,
            scopes: get("scope").map(|s| scopes_of(s)).unwrap_or_default(),
            permissions: get("permissions").and_then(|p| p.parse().ok()).unwrap_or(0),
            install: get("integration_type").and_then(|n| Install::of(n)),
            guild: id("guild_id"),
            channel: id("channel_id"),
            fixed_guild: get("disable_guild_select").is_some_and(|v| v == "true"),
            passed: passed.into_iter().filter_map(|k| Some((k, get(k)?.clone()))).collect(),
            button: false,
            device: None,
            page: None,
        })
    }

    fn passed(&self, key: &str) -> Option<&str> {
        self.passed.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str())
    }

    /// Nothing but the app is named: its own settings are asked for.
    fn bare(&self) -> bool {
        self.scopes.is_empty() && self.install.is_none() && self.passed("redirect_uri").is_none()
    }

    /// The authorise call's address, its parameters in Discord web's order.
    fn path(&self, install: Option<Install>) -> String {
        let mut q = url::form_urlencoded::Serializer::new(String::new());
        q.append_pair("client_id", &self.client.to_string());
        for key in ["response_type", "redirect_uri", "code_challenge", "code_challenge_method"] {
            if let Some(v) = self.passed(key) {
                q.append_pair(key, v);
            }
        }
        q.append_pair("scope", &self.scopes.join(" "));
        if let Some(v) = self.passed("state") {
            q.append_pair("state", v);
        }
        if let Some(i) = install {
            q.append_pair("integration_type", &(i as u8).to_string());
        }
        if let Some(v) = self.passed("nonce") {
            q.append_pair("nonce", v);
        }
        format!("/oauth2/authorize?{}", q.finish().replace('+', "%20"))
    }

    /// A webhook is made in a channel, which is picked too.
    fn wants_channel(&self) -> bool {
        self.scopes.iter().any(|s| s == "webhook.incoming")
    }

    fn wants_guild(&self) -> bool {
        self.wants_channel() || self.scopes.iter().any(|s| s == "bot" || s == "applications.commands")
    }
}

/// The scopes a list names, as Discord's client asks for them: a bot always
/// brings its commands, and the retired `rpc.api` goes.
fn scopes_of(list: &str) -> Vec<String> {
    let mut scopes: Vec<String> = list.split([' ', '+']).filter(|s| !s.is_empty() && *s != "rpc.api").map(String::from).collect();
    let has = |scopes: &[String], s: &str| scopes.iter().any(|x| x == s);
    if has(&scopes, "bot") && !has(&scopes, "applications.commands") {
        scopes.push("applications.commands".into());
    }
    scopes
}

/// What each scope lets an app do, in Discord's order and words.
const SCOPES: &[(&str, &[&str])] = &[
    ("bot", &["Add a bot to a server"]),
    ("openid", &["Access your profile information"]),
    ("identify", &["Access your username, avatar, and banner"]),
    ("identify.premium", &["Access your Nitro status"]),
    ("email", &["Access your email address"]),
    ("connections", &["Access your third-party connections"]),
    ("messages.read", &["Read all messages"]),
    ("guilds", &["Know what servers you're in"]),
    ("guilds.join", &["Join servers for you"]),
    ("guilds.members.read", &["Read your member info (nickname, avatar, roles, etc...) for servers you belong to"]),
    ("guilds.channels.read", &["Read the channel list for servers you belong to and some channel info (name, type, sort order, etc...)"]),
    ("gdm.join", &["Join group DMs for you"]),
    ("rpc", &["Interface with your Discord client"]),
    ("rpc.notifications.read", &["Listen to notifications over your Discord client"]),
    ("rpc.voice.read", &["Read your voice settings and listen for voice events"]),
    ("rpc.voice.write", &["Alter your voice settings and use soundboard"]),
    ("rpc.video.read", &["Read your video state"]),
    ("rpc.video.write", &["Alter your video settings and start video"]),
    ("rpc.screenshare.read", &["Read your screenshare state"]),
    ("rpc.screenshare.write", &["Alter your screenshare settings and start screenshare"]),
    ("rpc.activities.write", &["Set your current activity"]),
    ("application_identities.write", &["Update your profile on Discord with your application activity"]),
    ("managed_platform.application_identities.write", &["Update your profile on Discord with your application activity"]),
    ("applications.builds.upload", &["Upload and manage builds"]),
    ("applications.builds.read", &["Read build information"]),
    ("applications.commands", &["Create commands"]),
    ("applications.commands.update", &["Update commands"]),
    ("applications.commands.permissions.update", &["Manage access to its commands in a server"]),
    ("applications.store.update", &["Manage store SKUs, listings, and assets"]),
    ("applications.entitlements", &["Manage entitlements"]),
    ("activities.invites.write", &["Send activity invites"]),
    ("activities.read", &["Access your Active Now activities"]),
    ("activities.write", &["Update your current activity"]),
    ("orbs_arcade.play", &["Spend your Orbs"]),
    ("relationships.read", &["See your friends, pending friend requests, and blocked users"]),
    ("relationships.write", &["Manage your friends and blocked users"]),
    ("voice", &["Connect to voice on your behalf and see others who are in any voice channel or call"]),
    ("dm_channels.read", &["See information about the DMs and GDMs you are in"]),
    ("dm_channels.messages.read", &["Read your direct messages"]),
    ("dm_channels.messages.write", &["Send messages in your DMs"]),
    ("personal.relationships.read", &["See your friends, pending friend requests, and blocked users"]),
    ("personal.dm_channels.read", &["See information about the DMs and GDMs you are in"]),
    ("personal.dm_channels.messages.read", &["Read your direct messages"]),
    ("personal.guilds.channels.read", &["Read the channel list for servers you belong to and some channel info (name, type, sort order, etc...)"]),
    ("personal.guilds.channels.messages.read", &["Read messages in your servers"]),
    ("personal.activities.write", &["Update your current activity"]),
    ("personal.mentions.read", &["Read messages that mention you"]),
    ("personal.guilds.messages.search", &["Search messages in your servers"]),
    ("personal.dm_channels.messages.search", &["Search your direct messages"]),
    ("role_connections.write", &["Update your connection and metadata for this application"]),
    ("presences.read", &["See who is online"]),
    ("presences.write", &["Set your online status and current activity"]),
    ("gateway.connect", &["Start a gateway session on your behalf"]),
    ("payment_sources.country_code", &["See the country associated with your Discord payment method (if you make a purchase)"]),
    (
        "sdk.social_layer_presence",
        &["Manage your Discord friends list and blocked users", "Access your Friends list and their online status", "Update your activity status on Discord", "Send and receive game invites"],
    ),
    (
        "sdk.social_layer",
        &[
            "Manage your Discord friends list and blocked users",
            "Access your server and channel membership details",
            "Access your Friends list and their online status",
            "Update your activity status on Discord",
            "Send and receive messages from Discord",
        ],
    ),
];

/// The first scope Discord doesn't know, which it refuses the whole link for:
/// what can't be put in words here must not be granted unseen.
fn unknown_scope(asked: &[String]) -> Option<&str> {
    asked.iter().map(String::as_str).find(|s| *s != "webhook.incoming" && !SCOPES.iter().any(|(known, _)| known == s))
}

/// A scope's lines, two of which depend on what else is asked for.
fn scope_lines(scope: &str, lines: &'static [&'static str], asked: &[String]) -> Vec<&'static str> {
    let has = |s: &str| asked.iter().any(|x| x == s);
    match scope {
        "guilds.members.read" if has("voice") => vec!["Read member info (nickname, avatar, roles, etc...) for servers you belong to"],
        "sdk.social_layer" | "sdk.social_layer_presence" if !has("application_identities.write") => {
            lines.iter().copied().chain(["Update your profile on Discord with your application activity"]).collect()
        }
        _ => lines.to_vec(),
    }
}

/// Discord's joke at the end of the list: what the app may not do.
const JOKES: [&str; 8] = [
    "Bake a cake",
    "Buy you a nice seafood dinner",
    "Have an existential crisis",
    "Microbrew some local kombucha",
    "Solve a mystery with Scooby and the gang",
    "Record a new mixtape",
    "Paint a happy little tree",
    "Read you a bedtime story",
];

/// The permissions a bot can ask for, in this window's order and words.
const PERMISSIONS: &[(u32, &str)] = &[
    (3, "Administrator"),
    (5, "Manage Server"),
    (28, "Manage Roles"),
    (4, "Manage Channels"),
    (1, "Kick Members"),
    (2, "Ban Members"),
    (0, "Create Invite"),
    (27, "Manage Nicknames"),
    (26, "Change Nickname"),
    (30, "Manage Expressions"),
    (43, "Create Expressions"),
    (29, "Manage Webhooks"),
    (7, "View Audit Log"),
    (10, "View Channels"),
    (33, "Manage Events"),
    (44, "Create Events"),
    (40, "Moderate Members"),
    (19, "View Server Insights"),
    (41, "View Server Subscription Insights"),
    (50, "Use External Apps"),
    (11, "Send Messages"),
    (38, "Send Messages in Threads"),
    (35, "Create Public Threads"),
    (36, "Create Private Threads"),
    (12, "Send TTS Messages"),
    (13, "Manage Messages"),
    (34, "Manage Threads"),
    (14, "Embed Links"),
    (15, "Attach Files"),
    (16, "Read Message History"),
    (17, "Mention @everyone, @here, and All Roles"),
    (6, "Add Reactions"),
    (18, "Use External Emoji"),
    (37, "Use External Stickers"),
    (31, "Use Application Commands"),
    (46, "Send Voice Message"),
    (49, "Create Polls"),
    (51, "Pin Messages"),
    (52, "Bypass Slowmode"),
    (53, "Manage Official Messages"),
    (20, "Connect"),
    (21, "Speak"),
    (22, "Mute Members"),
    (23, "Deafen Members"),
    (24, "Move Members"),
    (25, "Use Voice Activity"),
    (8, "Priority Speaker"),
    (32, "Request to Speak"),
    (9, "Video"),
    (39, "Use Activities"),
    (42, "Use Soundboard"),
    (45, "Use External Sounds"),
    (48, "Set Voice Channel Status"),
];

/// What an app that knows these scopes can do with your messages.
fn messages_line(scopes: &[String]) -> &'static str {
    let has = |list: &[&str]| scopes.iter().any(|s| list.contains(&s.as_str()));
    if has(&["dm_channels.messages.write", "sdk.social_layer"]) {
        "This application can read and send messages as you."
    } else if has(&["messages.read", "dm_channels.messages.read", "personal.dm_channels.messages.read", "personal.guilds.channels.messages.read", "personal.mentions.read", "personal.guilds.messages.search", "personal.dm_channels.messages.search"]) {
        "This application can read your messages but can not send messages as you."
    } else {
        "This application cannot read your messages or send messages as you."
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Loading,
    /// "Add to My Apps" or "Add to Server".
    Install,
    Scopes,
    /// The bot's permissions, one by one.
    Permissions,
    /// It's in: the server's name and id, if it went to one.
    Added(Option<(Id, String)>),
    Problem(String),
}

pub struct Authorize {
    ask: Ask,
    /// Part of its requests' tags: an answer to a window closed since is nobody's.
    number: u32,
    stage: Stage,
    install: Option<Install>,
    /// The app and what it asks for, as Discord has them.
    app: Value,
    info: Value,
    disclosures: Option<Value>,
    /// You have seen all of those before.
    acknowledged: bool,
    guild: Option<Id>,
    channel: Option<Id>,
    /// Channels a webhook can be made in, by server.
    channels: Option<(Id, Vec<(Id, String)>)>,
    denied: u64,
    /// The person has seen the end of the list.
    read: bool,
    joke: usize,
    /// Discord's complaints about a scope.
    complaints: HashMap<String, String>,
    /// Your yes, on its way (Discord may want a captcha first).
    going: Option<ApiCall>,
    /// Discord wants a kind of captcha only its own page can show.
    captcha: bool,
}

/// Where Discord's answer to the authorise call leads.
#[derive(Debug, PartialEq)]
enum Way {
    Added,
    Refused(String),
    /// The app's own page takes over.
    Out(String),
}

fn way(location: &str) -> Way {
    let url = match url::Url::parse(location) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => url,
        _ => return Way::Refused(tr("This app wants to go on in another program, which RustCord doesn't open.").to_owned()),
    };
    let discords = matches!(url.host_str(), Some("discord.com" | "discordapp.com" | "ptb.discord.com" | "canary.discord.com"));
    if discords && url.path() == "/oauth2/authorized" {
        return Way::Added;
    }
    if discords && url.path().starts_with("/oauth2/error") {
        let get = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
        return Way::Refused(get("error_description").or_else(|| get("error")).unwrap_or_else(|| tr("Oops, something went wrong...").to_owned()));
    }
    Way::Out(location.to_owned())
}

/// The code an Activity's page gets, or why it gets none.
fn code_of(location: &str) -> Result<String, String> {
    let url = url::Url::parse(location).map_err(|e| e.to_string())?;
    let get = |k: &str| url.query_pairs().find(|(key, _)| key == k).map(|(_, v)| v.into_owned()).filter(|v| !v.is_empty());
    match (get("error"), get("code")) {
        (Some(e), _) => Err(format!("OAuth2 Error: {e}: {}", get("error_description").unwrap_or_else(|| "unknown error".into()))),
        (None, Some(code)) => Ok(code),
        (None, None) => Err("OAuth2 Error: Unable to find auth code".into()),
    }
}

/// What's wrong, by scope if Discord says so (`{"bot": ["…"]}`).
fn complaints(body: &Value) -> Result<HashMap<String, String>, String> {
    if let Some(m) = body["message"].as_str().filter(|m| !m.is_empty()) {
        return Err(m.to_owned());
    }
    let by_scope: HashMap<String, String> = body.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v[0].as_str().or_else(|| v.as_str())?.to_owned()))).collect();
    if by_scope.is_empty() { Err(tr("Oops, something went wrong...").to_owned()) } else { Ok(by_scope) }
}

/// Discord's answer inside a failed request's error text.
fn refusal(error: &str) -> Value {
    let body = error.find('{').and_then(|at| serde_json::from_str(&error[at..]).ok());
    body.unwrap_or_else(|| json!({ "message": error }))
}

/// The ways an app can be added, by its own settings.
fn installs(app: &Value) -> Vec<Install> {
    [Install::You, Install::Server].into_iter().filter(|i| app["integration_types_config"][(*i as u8).to_string()]["oauth2_install_params"].is_object()).collect()
}

enum Act {
    Close,
    Pick(Install),
    Go(Stage),
    /// The answer: authorise, or not.
    Answer(bool),
    Channels(Id),
    OpenGuild(Id),
    Open(String),
}

impl Authorize {
    fn tag(&self, what: &str) -> String {
        format!("oauth:{:08x}:{what}", self.number)
    }

    /// Discord's own page for the same.
    fn page(&self) -> String {
        let guild = self.guild.map(|g| format!("&guild_id={g}")).unwrap_or_default();
        format!("https://discord.com{}&permissions={}{guild}", self.ask.path(self.ask.install), self.ask.permissions)
    }

    fn name(&self) -> &str {
        self.info["application"]["name"].as_str().or_else(|| self.app["name"].as_str()).unwrap_or_default()
    }

    /// Your servers as Discord lists them for this window: id, name and your
    /// permissions, those you can add apps to only.
    fn guilds(&self) -> Vec<(Id, &str, u64)> {
        let mut list: Vec<(Id, &str, u64)> = (self.info["guilds"].as_array().into_iter().flatten())
            .filter_map(|g| Some((Id(g["id"].as_str()?.parse().ok()?), g["name"].as_str()?, g["permissions"].as_str().and_then(|p| p.parse().ok()).or_else(|| g["permissions"].as_u64())?)))
            .filter(|(_, _, p)| p & discord::model::permissions::MANAGE_GUILD != 0)
            .collect();
        list.sort_by_cached_key(|(_, name, _)| name.to_lowercase());
        list
    }

    fn picks_guild(&self) -> bool {
        self.install == Some(Install::Server) && self.ask.wants_guild()
    }

    fn picks_channel(&self) -> bool {
        self.install == Some(Install::Server) && self.ask.wants_channel()
    }

    /// Everything that has to be picked is.
    fn filled(&self) -> bool {
        (!self.picks_guild() || self.guild.is_some_and(|g| self.guilds().iter().any(|(id, ..)| *id == g))) && (!self.picks_channel() || self.channel.is_some())
    }

    fn body(&self, authorize: bool, context: Value) -> Value {
        let server = self.install == Some(Install::Server);
        let mut body = json!({ "permissions": (self.ask.permissions & !self.denied).to_string(), "authorize": authorize, "location_context": context });
        if let Some(install) = self.install {
            body["integration_type"] = json!(install as u8);
        }
        match (self.guild.filter(|_| server), self.channel.filter(|_| server)) {
            (Some(g), channel) => {
                body["guild_id"] = json!(g.to_string());
                if let Some(c) = channel {
                    body["webhook_channel_id"] = json!(c.to_string());
                }
            }
            (None, Some(c)) => body["channel_id"] = json!(c.to_string()),
            (None, None) => {}
        }
        body
    }
}

fn info_of(install: Install) -> String {
    format!("info:{}", install as u8)
}

fn channels_of(guild: Id) -> String {
    format!("channels:{guild}")
}

impl RustCord {
    pub(crate) fn open_authorize(&mut self, ask: Ask) {
        self.close_authorize();
        let guild = ask.guild.or_else(|| ask.channel.and_then(|c| self.store.channels.get(&c)?.guild_id)).or(self.current_guild);
        let a = Authorize {
            number: rand::random(),
            stage: Stage::Loading,
            install: None,
            app: Value::Null,
            info: Value::Null,
            disclosures: None,
            acknowledged: false,
            guild,
            channel: ask.channel,
            channels: None,
            denied: 0,
            read: false,
            joke: rand::random::<usize>() % JOKES.len(),
            complaints: HashMap::new(),
            going: None,
            captcha: false,
            ask,
        };
        self.api_raw(&a.tag("disclosures"), Method::GET, format!("/applications/{}/disclosures", a.ask.client), None);
        if a.ask.bare() || a.ask.page.is_some() {
            self.api_raw(&a.tag("app"), Method::GET, format!("/applications/{}/public?with_guild=false", a.ask.client), None);
        }
        let start = (!a.ask.bare() && a.ask.page.is_none()).then(|| a.ask.install.unwrap_or(Install::Server));
        self.authorize = Some(a);
        if let Some(install) = start {
            self.pick_install(install);
        }
    }

    pub(crate) fn close_authorize(&mut self) {
        if let Some(a) = self.authorize.take() {
            self.api_results.retain(|tag, _| !tag.starts_with("oauth:"));
            if a.ask.page.is_some() {
                self.activity_authorized(Err("User cancelled authorization".into()));
            }
        }
    }

    /// An Activity's page that asked quietly: an app you allowed all of this
    /// before gets its code at once, any other shows what it asks for.
    fn authorize_quietly(&mut self) {
        let Some(a) = self.authorize.as_mut().filter(|a| a.ask.page == Some(true) && a.going.is_none()) else { return };
        match a.stage {
            Stage::Scopes if a.disclosures.is_none() => {}
            Stage::Scopes if a.acknowledged && a.info["authorized"].as_bool() == Some(true) => self.answer_authorize(true),
            Stage::Loading => {}
            _ => a.ask.page = Some(false),
        }
    }

    /// How it's added is known: ask Discord what that means.
    fn pick_install(&mut self, install: Install) {
        let Some(a) = self.authorize.as_mut() else { return };
        let params = &a.app["integration_types_config"][(install as u8).to_string()]["oauth2_install_params"];
        if a.ask.page.is_some() {
        } else if params.is_object() {
            a.ask = a.ask.clone().with(&params["scopes"], &params["permissions"]);
        } else if a.ask.scopes.is_empty() && a.app["install_params"].is_object() {
            let params = &a.app["install_params"];
            a.ask = a.ask.clone().with(&params["scopes"], &params["permissions"]);
        }
        (a.install, a.stage, a.info, a.denied, a.read) = (Some(install), Stage::Loading, Value::Null, 0, false);
        a.complaints.clear();
        if a.ask.scopes.is_empty() {
            a.stage = Stage::Problem("No scopes were provided.".into());
            return;
        }
        if let Some(scope) = unknown_scope(&a.ask.scopes) {
            a.stage = Stage::Problem(format!("Invalid scope: {scope}"));
            return;
        }
        let (tag, path) = (a.tag(&info_of(install)), a.ask.path(Some(install)));
        self.api_raw(&tag, Method::GET, path, None);
    }

    /// An answer to one of the window's requests: its body, or what went wrong.
    fn authorize_answer(&mut self, what: &str) -> Option<Result<Value, Value>> {
        let tag = self.authorize.as_ref()?.tag(what);
        Some(match self.api_take(&tag)? {
            Ok(mut v) if v["status"].as_u64().is_some_and(|s| s < 300) => Ok(v["body"].take()),
            Ok(mut v) => Err(v["body"].take()),
            Err(e) => Err(json!({ "message": e })),
        })
    }

    fn authorize_answers(&mut self) {
        let problem = |body: &Value| Stage::Problem(complaints(body).map_or_else(|e| e, |by| by.into_iter().next().map(|(k, v)| format!("{k}: {v}")).unwrap_or_default()));
        if let Some(answer) = self.authorize_answer("disclosures") {
            let Some(a) = self.authorize.as_mut() else { return };
            match answer {
                Ok(v) => (a.disclosures, a.acknowledged) = (Some(v["disclosures"].clone()), v["all_acked"].as_bool() == Some(true)),
                Err(e) => a.stage = problem(&e),
            }
        }
        if let Some(answer) = self.authorize_answer("app") {
            let Some(a) = self.authorize.as_mut() else { return };
            match answer {
                Ok(app) => {
                    a.app = app;
                    let own = a.app["custom_install_url"].as_str().filter(|u| a.ask.button && crate::embed_view::is_web(u)).map(String::from);
                    if let Some(url) = own {
                        self.close_authorize();
                        match Ask::of_link(&url) {
                            Some(ask) => self.open_authorize(ask),
                            None => self.ctx.open_url(egui::OpenUrl::new_tab(url)),
                        }
                        return;
                    }
                    if a.ask.page.is_some() {
                        let yours = !a.app["integration_types_config"][(Install::You as u8).to_string()].is_null();
                        self.pick_install(if yours { Install::You } else { Install::Server });
                        return;
                    }
                    match installs(&a.app)[..] {
                        [] => self.pick_install(Install::Server),
                        [only] => self.pick_install(only),
                        _ => a.stage = Stage::Install,
                    }
                }
                Err(e) => a.stage = problem(&e),
            }
        }
        // (Only the answer about what's picked now: an earlier pick's may still come.)
        let picked = self.authorize.as_ref().map(|a| (a.install, a.guild)).unwrap_or_default();
        if let Some(answer) = picked.0.and_then(|i| self.authorize_answer(&info_of(i))) {
            let Some(a) = self.authorize.as_mut() else { return };
            match answer {
                Ok(info) => {
                    a.info = info;
                    if a.guild.is_some_and(|g| !a.guilds().iter().any(|(id, ..)| *id == g)) {
                        a.guild = None;
                    }
                    // (What went wrong with another of its requests stays said.)
                    if !matches!(a.stage, Stage::Problem(_)) {
                        a.stage = Stage::Scopes;
                    }
                    if let Some(g) = a.guild.filter(|_| a.picks_channel()) {
                        self.webhook_channels(g);
                    }
                }
                Err(e) => a.stage = problem(&e),
            }
        }
        if let Some(answer) = picked.1.and_then(|g| self.authorize_answer(&channels_of(g))) {
            let Some(a) = self.authorize.as_mut() else { return };
            if let (Ok(v), Some(g)) = (answer, a.guild) {
                let mut list: Vec<(Id, String)> = v.as_array().into_iter().flatten().filter_map(|c| Some((Id(c["id"].as_str()?.parse().ok()?), c["name"].as_str()?.to_owned()))).collect();
                list.sort_by(|a, b| a.1.cmp(&b.1));
                a.channel = a.channel.filter(|c| list.iter().any(|(id, _)| id == c));
                a.channels = Some((g, list));
            }
        }
        if let Some(answer) = self.authorize_answer("cancel") {
            // (An app's page may want to know that you didn't.)
            let page = self.authorize.as_ref().is_some_and(|a| a.ask.page.is_some());
            if let Some(Way::Out(url)) = answer.ok().filter(|_| !page).and_then(|v| v["location"].as_str().map(way)) {
                self.allowed_link = Some(url.clone());
                self.ctx.open_url(egui::OpenUrl::new_tab(url));
            }
            self.close_authorize();
        }
        if let Some(mut call) = self.authorize.as_mut().and_then(|a| a.going.take()) {
            let answer = self.call_answer(&mut call);
            let Some(a) = self.authorize.as_mut() else { return };
            match answer.map(|r| r.map_err(|e| refusal(&e))) {
                None => a.going = Some(call),
                Some(Ok(v)) if a.ask.page.is_some() => {
                    if a.ask.page == Some(false) {
                        let (tag, path) = (a.tag("seen"), format!("/applications/{}/disclosures", a.ask.client));
                        let seen = json!({ "disclosures": a.disclosures.clone().unwrap_or_else(|| json!([])) });
                        self.api_raw(&tag, Method::POST, path, Some(seen));
                    }
                    self.activity_authorized(code_of(v["location"].as_str().unwrap_or_default()));
                    self.close_authorize();
                }
                Some(Ok(v)) => {
                    // (Discord's client says so after every yes.)
                    let (tag, path) = (a.tag("seen"), format!("/applications/{}/disclosures", a.ask.client));
                    let seen = json!({ "disclosures": a.disclosures.clone().unwrap_or_else(|| json!([])) });
                    let added = Stage::Added(a.guild.filter(|_| a.picks_guild()).and_then(|g| a.guilds().into_iter().find(|(id, ..)| *id == g).map(|(id, name, _)| (id, name.to_owned()))));
                    let to = v["location"].as_str().map_or(Way::Added, way);
                    a.stage = match &to {
                        Way::Refused(why) => Stage::Problem(why.clone()),
                        _ => added,
                    };
                    if a.ask.device.is_none() {
                        self.api_raw(&tag, Method::POST, path, Some(seen));
                    }
                    if let Way::Out(url) = to {
                        self.allowed_link = Some(url.clone());
                        self.ctx.open_url(egui::OpenUrl::new_tab(url));
                        self.close_authorize();
                    }
                }
                Some(Err(e)) if e["captcha_key"].is_array() => {
                    a.captcha = true;
                    a.stage = Stage::Problem(tr("Discord wants to check that you're human first, which only its own page can do.").to_owned());
                }
                Some(Err(e)) => match complaints(&e) {
                    Ok(by_scope) => (a.complaints, a.stage) = (by_scope, Stage::Scopes),
                    Err(why) => a.stage = Stage::Problem(why),
                },
            }
        }
    }

    fn webhook_channels(&mut self, guild: Id) {
        let Some(a) = self.authorize.as_mut() else { return };
        a.channels = None;
        let tag = a.tag(&channels_of(guild));
        self.api_raw(&tag, Method::GET, format!("/oauth2/authorize/webhook-channels?guild_id={guild}"), None);
    }

    pub(crate) fn authorize_ui(&mut self, ctx: &egui::Context) {
        if self.authorize.is_none() {
            return;
        }
        self.authorize_answers();
        self.authorize_quietly();
        if self.authorize.as_ref().is_none_or(|a| a.ask.page == Some(true)) {
            return;
        }
        // (A captcha and a second factor are asked for in this window's place.)
        if self.captcha.is_some() || !self.verify.is_empty() {
            return;
        }
        let Some(mut a) = self.authorize.take() else { return };
        let t = self.theme.clone();
        let busy = a.going.is_some() || self.api_busy(&a.tag("cancel"));
        let avatar = self.store.me.as_ref().map(|me| (super::avatar_uri(me, 128, false), me.display_name().to_owned()));
        let mut act = None;
        let was = a.guild;
        card(ctx, &t, |ui| match &a.stage {
            Stage::Loading => {
                let (r, _) = ui.allocate_exact_size(vec2(WIDTH, 270.0), Sense::hover());
                ui.put(Rect::from_center_size(r.center(), vec2(32.0, 32.0)), egui::Spinner::new().size(32.0).color(t.text_muted));
                buttons(ui, &t, ("Cancel", Some(Act::Close)), None, &mut act);
            }
            Stage::Problem(why) => {
                ui.label(RichText::new(tr("Error")).font(bold_font(20.0)).color(t.header_primary));
                ui.add_space(8.0);
                ui.add(Label::new(RichText::new(why).size(16.0).color(t.text_normal)).wrap());
                ui.add_space(24.0);
                let page = a.captcha.then(|| ("Open in Browser", Some(Act::Open(a.page())), false));
                buttons(ui, &t, ("Close", Some(Act::Close)), page, &mut act);
            }
            Stage::Added(_) if a.ask.device.is_some() => {
                ui.label(RichText::new(tr("You’re all set up!")).font(bold_font(20.0)).color(t.header_primary));
                ui.add_space(24.0);
                buttons(ui, &t, ("Done", Some(Act::Close)), None, &mut act);
            }
            Stage::Added(guild) => added(ui, &t, a.name(), guild.as_ref(), &mut act),
            Stage::Install => install_page(ui, &t, &a.app, &mut act),
            Stage::Scopes | Stage::Permissions => self.authorize_page(ui, &t, &mut a, avatar.as_ref(), busy, &mut act),
        });
        if a.guild != was {
            a.channel = None;
        }
        let again = a.guild.filter(|g| a.guild != was && a.picks_channel() && Some(*g) != a.channels.as_ref().map(|c| c.0));
        // (Taken, so that Escape doesn't close what's behind this window too.)
        if !ctx.memory(|m| m.any_popup_open()) && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) && !busy {
            act = Some(Act::Close);
        }
        self.authorize = Some(a);
        match act.or(again.map(Act::Channels)) {
            Some(Act::Close) => self.close_authorize(),
            Some(Act::Pick(install)) => self.pick_install(install),
            Some(Act::Go(stage)) => {
                if let Some(a) = self.authorize.as_mut() {
                    (a.stage, a.read) = (stage, false);
                }
            }
            Some(Act::Answer(yes)) => self.answer_authorize(yes),
            Some(Act::Channels(g)) => self.webhook_channels(g),
            Some(Act::OpenGuild(g)) => {
                self.close_authorize();
                self.select_guild(Some(g));
            }
            Some(Act::Open(url)) => ctx.open_url(egui::OpenUrl::new_tab(url)),
            None => {}
        }
    }

    fn answer_authorize(&mut self, yes: bool) {
        let place = self.current_channel.and_then(|c| self.store.channels.get(&c));
        let unknown = || json!("10000");
        let context = json!({
            "guild_id": place.and_then(|c| c.guild_id).map_or_else(unknown, |g| json!(g.to_string())),
            "channel_id": place.map_or_else(unknown, |c| json!(c.id.to_string())),
            "channel_type": place.map_or(10_000, |c| u64::from(c.kind)),
        });
        let Some(a) = self.authorize.as_mut() else { return };
        a.complaints.clear();
        let (path, body) = match a.ask.device_answer(yes) {
            Some((path, body)) => (path.to_string(), body),
            None => (a.ask.path(None), a.body(yes, context)),
        };
        let body = match body {
            Value::Object(mut b) if a.ask.page == Some(true) => {
                b.remove("permissions");
                Value::Object(b)
            }
            body => body,
        };
        if yes {
            let call = ApiCall::post(a.tag("go"), path, body);
            a.going = Some(call.clone());
            self.call(&call);
        } else {
            let tag = a.tag("cancel");
            self.api_raw(&tag, Method::POST, path, Some(body));
        }
    }

    /// What it may do, where it goes, and who is behind it.
    fn authorize_page(&self, ui: &mut Ui, t: &Theme, a: &mut Authorize, avatar: Option<&(String, String)>, busy: bool, act: &mut Option<Act>) {
        let room = ui.ctx().screen_rect().height() - 48.0 - 48.0 - 64.0;
        let asked: Vec<(&str, Vec<&str>)> = SCOPES.iter().filter(|(s, _)| a.ask.scopes.iter().any(|x| x == s)).map(|(s, l)| (*s, scope_lines(s, l, &a.ask.scopes))).collect();
        let permissions = a.stage == Stage::Permissions;
        // (The scroll bar goes in the card's padding, beside the content.)
        let place = Rect::from_min_size(ui.cursor().min, vec2(WIDTH + 16.0, room));
        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(place));
        let out = super::scroll::vertical().id_salt(("authorize", permissions)).max_height(room).auto_shrink([false, true]).show(&mut inside, |ui| {
            ui.set_max_width(WIDTH);
            ui.set_width(WIDTH);
            heading(ui, t, a, avatar, !asked.is_empty());
            ui.add_space(24.0);
            egui::Frame::none().fill(t.border_subtle.gamma_multiply(0.35)).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(16.0)).show(ui, |ui| {
                ui.set_width(WIDTH - 34.0);
                if permissions { permissions_list(ui, t, a) } else { scopes_list(ui, t, a, &asked) }
            });
            ui.add_space(16.0);
            details(ui, t, a, act);
        });
        ui.allocate_space(vec2(WIDTH, out.inner_rect.height()));
        // (Discord's button waits until the end has been on screen.)
        let end = out.state.offset.y + out.inner_rect.height() >= out.content_size.y - 24.0;
        if end && !a.read {
            a.read = true;
            ui.ctx().request_repaint();
        }
        ui.add_space(24.0);
        let several = installs(&a.app).len() > 1;
        let first = if permissions {
            ("Back", Some(Act::Go(Stage::Scopes)))
        } else if several {
            ("Back", Some(Act::Go(Stage::Install)))
        } else {
            ("Cancel", Some(Act::Answer(false)))
        };
        let more = !permissions && a.ask.permissions != 0 && a.ask.scopes.iter().any(|s| s == "bot");
        let (label, go) = if !a.read {
            ("Keep Scrolling...", None)
        } else if !a.filled() {
            ("You missed some fields", None)
        } else if a.disclosures.is_none() {
            ("Authorize", None)
        } else if more {
            ("Continue", Some(Act::Go(Stage::Permissions)))
        } else {
            ("Authorize", Some(Act::Answer(true)))
        };
        buttons(ui, t, (first.0, first.1.filter(|_| !busy)), Some((label, go, busy)), act);
    }
}

/// The dimmed app and the card on it.
fn card(ctx: &egui::Context, t: &Theme, body: impl FnOnce(&mut Ui)) {
    crate::style::backdrop_under(ctx, "authorize_dim", Order::Tooltip, 170, "authorize");
    egui::Area::new(egui::Id::new("authorize")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
        egui::Frame::none().fill(t.surface_high).rounding(12.0).stroke(Stroke::new(1.0_f32, super::modal_border(t))).inner_margin(Margin::same(24.0)).show(ui, |ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui);
        });
    });
}

/// The buttons across the card's foot; `second`: its label, what it does (None: greyed out) and whether it's on its way.
fn buttons(ui: &mut Ui, t: &Theme, first: (&str, Option<Act>), second: Option<(&str, Option<Act>, bool)>, act: &mut Option<Act>) {
    let (row, _) = ui.allocate_exact_size(vec2(WIDTH, Size::Md.height()), Sense::hover());
    let w = if second.is_some() { (WIDTH - 8.0) / 2.0 } else { WIDTH };
    let left = Rect::from_min_size(row.min, vec2(w, row.height()));
    if Button::secondary(first.0).enabled(first.1.is_some()).show_at(ui, t, left, egui::Id::new("authorize_first")).clicked() {
        *act = first.1;
    }
    if let Some((label, go, busy)) = second {
        let right = left.translate(vec2(w + 8.0, 0.0));
        if Button::primary(label).enabled(go.is_some()).loading(busy).show_at(ui, t, right, egui::Id::new("authorize_second")).clicked() {
            *act = go;
        }
    }
}

/// The app's picture and yours with Discord's three dots between them, and
/// what the app wants.
fn heading(ui: &mut Ui, t: &Theme, a: &Authorize, avatar: Option<&(String, String)>, account: bool) {
    let app = &a.info["application"];
    let (r, _) = ui.allocate_exact_size(vec2(WIDTH, 64.0), Sense::hover());
    let at = |dx: f32| Rect::from_center_size(pos2(r.center().x + dx, r.center().y), vec2(64.0, 64.0));
    super::paint_avatar(ui, at(-68.0), app_picture(app, 128), a.name());
    if let Some((url, name)) = avatar {
        super::paint_avatar(ui, at(68.0), Some(url.clone()), name);
    }
    for dx in [-8.0, 0.0, 8.0] {
        ui.painter().circle_filled(pos2(r.center().x + dx, r.center().y), 2.0, t.text_muted.gamma_multiply(0.5));
    }
    ui.add_space(24.0);
    let social = a.ask.scopes.iter().any(|s| s.starts_with("sdk.social_layer"));
    ui.vertical_centered(|ui| {
        let small = |s: &'static str| Label::new(RichText::new(tr(s)).size(16.0).color(t.text_normal));
        let name = Label::new(RichText::new(a.name()).font(bold_font(20.0)).color(t.header_primary)).wrap();
        if social {
            ui.add(small("Connect your Discord account to"));
            ui.add_space(8.0);
            ui.add(name);
        } else {
            ui.add(name);
            ui.add_space(8.0);
            ui.add(small(if account { "wants to access your Discord account" } else { "Connect to Discord" }));
        }
    });
}

fn app_picture(app: &Value, size: u32) -> Option<String> {
    Some(format!("https://cdn.discordapp.com/app-icons/{}/{}.png?size={size}", app["id"].as_str()?, app["icon"].as_str()?))
}

/// "✓ Read all messages", with Discord's complaint about it.
fn scope_row(ui: &mut Ui, t: &Theme, text: &str, allowed: bool, wrong: Option<&str>) {
    ui.add_space(16.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        let grey = t.text_muted.gamma_multiply(if allowed { 1.0 } else { 0.6 });
        ui.painter().circle_filled(r.center(), 9.0, grey);
        ui.painter().text(r.center(), Align2::CENTER_CENTER, if allowed { icon::CHECK } else { icon::CLOSE }, icon_font(9.0), t.surface_high);
        ui.vertical(|ui| {
            ui.add(Label::new(RichText::new(tr(text)).size(16.0).color(if allowed { t.text_normal } else { t.text_muted })).wrap());
            if let Some(e) = wrong {
                ui.add(Label::new(RichText::new(e).size(12.0).color(t.danger)).wrap());
            }
        });
    });
}

fn scopes_list(ui: &mut Ui, t: &Theme, a: &mut Authorize, asked: &[(&str, Vec<&str>)]) {
    if !asked.is_empty() {
        ui.add(Label::new(RichText::new(trf("This will allow the developer of {application} to:", &[("application", &a.name())])).font(medium(14.0)).color(t.text_normal)).wrap());
        for (scope, lines) in asked {
            for (i, line) in lines.iter().enumerate() {
                scope_row(ui, t, line, true, a.complaints.get(*scope).filter(|_| i == 0).map(String::as_str));
            }
        }
        if a.install == Some(Install::You) && a.ask.scopes.iter().any(|s| s == "applications.commands") {
            scope_row(ui, t, "Send you direct messages", true, None);
        }
        scope_row(ui, t, JOKES[a.joke], false, None);
    }
    if a.picks_guild() {
        if !asked.is_empty() {
            ui.add_space(24.0);
            let y = ui.cursor().top();
            ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
            ui.add_space(16.0);
        }
        let guilds: Vec<(Id, String)> = a.guilds().into_iter().map(|(id, name, _)| (id, name.to_owned())).collect();
        let wrong = a.complaints.get("bot").or_else(|| a.complaints.get("applications.commands")).cloned();
        let fixed = a.ask.fixed_guild && a.guild.is_some();
        ui.add_enabled_ui(!fixed, |ui| picker(ui, t, "authorize_guild", ("Add to server:", "Select a server", "This requires you to have Manage Server permission in the server."), &guilds, &mut a.guild, wrong.as_deref()));
    }
    if a.picks_channel() && a.guild.is_some() {
        ui.add_space(16.0);
        let channels = a.channels.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        let wrong = a.complaints.get("webhook.incoming").cloned();
        picker(ui, t, "authorize_channel", ("Add a webhook to:", "Select a channel", "This allows the app to send messages to a channel on Discord."), &channels, &mut a.channel, wrong.as_deref());
    }
}

/// A labelled drop-down of servers or channels (`words`: label, placeholder, help).
fn picker(ui: &mut Ui, t: &Theme, id: &str, words: (&str, &str, &str), list: &[(Id, String)], picked: &mut Option<Id>, wrong: Option<&str>) {
    ui.label(RichText::new(tr(words.0)).font(medium(16.0)).color(t.header_primary));
    ui.add_space(8.0);
    let shown = picked.and_then(|p| list.iter().find(|(id, _)| *id == p)).map(|(_, name)| name.as_str());
    let text = RichText::new(shown.unwrap_or(tr(words.1)));
    Select::from_id_salt(id).selected_text(if shown.is_some() { text } else { text.color(t.text_muted) }).show_ui(ui, |ui| {
        for (id, name) in list {
            option_value(ui, picked, Some(*id), name.as_str());
        }
    });
    ui.add_space(8.0);
    let (line, color) = wrong.map_or((tr(words.2), t.text_muted), |e| (e, t.danger));
    ui.add(Label::new(RichText::new(line).size(14.0).color(color)).wrap());
}

/// The permissions a bot asks for: those you can give, ticked, and the rest.
fn permissions_list(ui: &mut Ui, t: &Theme, a: &mut Authorize) {
    let Some((_, guild, mine)) = a.guild.and_then(|g| a.guilds().into_iter().find(|(id, ..)| *id == g)).map(|(id, name, p)| (id, name.to_owned(), p)) else { return };
    let mine = if mine & discord::model::permissions::ADMINISTRATOR != 0 { u64::MAX } else { mine };
    a.denied |= a.ask.permissions & !mine;
    let asked: Vec<(u64, &str)> = PERMISSIONS.iter().map(|(bit, name)| (1u64 << bit, *name)).filter(|(bit, _)| a.ask.permissions & bit != 0).collect();
    let (can, cannot): (Vec<_>, Vec<_>) = asked.into_iter().partition(|(bit, _)| mine & bit != 0);
    let intro = |ui: &mut Ui, text: String| {
        ui.add(Label::new(RichText::new(text).font(medium(14.0)).color(t.text_normal)).wrap());
    };
    if !can.is_empty() {
        intro(ui, trf("Confirm that you want to grant {applicationName} the following permissions on {guildName}:", &[("applicationName", &a.name()), ("guildName", &guild)]));
        for (bit, name) in &can {
            ui.add_space(12.0);
            let mut on = a.denied & bit == 0;
            if super::compose_tools::checkbox(ui, t, &mut on, name).clicked() {
                a.denied ^= bit;
            }
        }
    }
    if !cannot.is_empty() {
        if !can.is_empty() {
            ui.add_space(24.0);
        }
        intro(ui, trf("{applicationName} has also asked for the following permissions, but you can't grant them:", &[("applicationName", &a.name())]));
        for (_, name) in &cannot {
            ui.add_space(12.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let b = Rect::from_center_size(pos2(r.left() + 10.0, r.center().y), vec2(18.0, 18.0));
            ui.painter().rect_filled(b, 2.0, t.danger.gamma_multiply(0.35));
            ui.painter().text(b.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(9.0), t.header_primary);
            ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::LEFT_CENTER, tr(name), FontId::proportional(14.0), t.text_normal);
        }
    }
}

/// Text with links in it: `{name}` in `sentence` becomes `links`' text of that name.
fn sentence(ui: &mut Ui, t: &Theme, sentence: &str, links: &[(&str, &str, Option<&str>)]) -> Option<String> {
    let mut open = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let mut rest = sentence;
        while !rest.is_empty() {
            let found = links.iter().filter_map(|l| rest.find(&format!("{{{}}}", l.0)).map(|at| (at, l))).min_by_key(|(at, _)| *at);
            let Some((at, (key, text, url))) = found else {
                ui.label(RichText::new(rest).size(12.0).color(t.text_muted));
                break;
            };
            if at > 0 {
                ui.label(RichText::new(&rest[..at]).size(12.0).color(t.text_muted));
            }
            match url {
                Some(url) => {
                    let r = ui.add(Label::new(RichText::new(tr(text)).size(12.0).color(t.text_link)).selectable(false).sense(Sense::click())).on_hover_cursor(CursorIcon::PointingHand);
                    if r.clicked() {
                        open = Some((*url).to_owned());
                    }
                }
                None => {
                    ui.label(RichText::new(tr(text)).size(12.0).color(t.text_muted));
                }
            }
            rest = &rest[at + key.len() + 2..];
        }
    });
    open
}

/// The lines under the box: where it leads, whose rules apply, how old it is.
fn details(ui: &mut Ui, t: &Theme, a: &Authorize, act: &mut Option<Act>) {
    let app = &a.info["application"];
    let line = |ui: &mut Ui, glyph: &str, add: &mut dyn FnMut(&mut Ui) -> Option<String>| {
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(14.0), t.text_muted);
            ui.vertical(|ui| add(ui)).inner
        })
        .inner
    };
    let plain = |text: String| move |ui: &mut Ui| -> Option<String> {
        ui.add(Label::new(RichText::new(&text).size(12.0).color(t.text_muted)).wrap());
        None
    };
    if let Some(to) = a.info["redirect_uri"].as_str().or_else(|| a.ask.passed("redirect_uri")) {
        let origin = url::Url::parse(to).ok().map(|u| u.origin()).filter(url::Origin::is_tuple).map_or_else(|| to.to_owned(), |o| o.ascii_serialization());
        line(ui, icon::LINK, &mut plain(trf("Once you authorize, you will be redirected outside of Discord to: {origin}", &[("origin", &origin)])));
    }
    let web = |k: &str| app[k].as_str().filter(|u| crate::embed_view::is_web(u));
    let rules = trf("The developer of {application}'s {privacy} and {terms} apply to this application. Discord's {policy} applies to data it receives.", &[("application", &a.name()), ("privacy", &"{privacy}"), ("terms", &"{terms}"), ("policy", &"{policy}")]);
    let links = [("privacy", "privacy policy", web("privacy_policy_url")), ("terms", "terms of service", web("terms_of_service_url")), ("policy", "Privacy Policy", Some(PRIVACY))];
    if let Some(url) = line(ui, icon::LOCK, &mut |ui| sentence(ui, t, &rules, &links)) {
        *act = Some(Act::Open(url));
    }
    let made = crate::dates::cached((a.ask.client.timestamp_ms() / 1000) as i64, crate::dates::Shown::Format(crate::dates::Format::ShortMonthDate));
    line(ui, icon::TIMER, &mut plain(trf("Active since {date}", &[("date", &made)])));
    let servers = app["approximate_guild_count"].as_u64().or_else(|| a.info["bot"]["approximate_guild_count"].as_u64());
    if let Some(n) = servers.filter(|_| a.ask.scopes.iter().any(|s| s == "bot")) {
        line(ui, icon::ROBOT, &mut plain(trf("Used in {guildCount} servers", &[("guildCount", &super::popups::group_digits(n))])));
    }
    line(ui, icon::SHIELD, &mut plain(tr(messages_line(&a.ask.scopes)).to_owned()));
    for d in a.disclosures.iter().filter_map(Value::as_array).flatten() {
        let text = match d.as_u64() {
            Some(1) => "Developer may see your IP address while you use this application.",
            Some(2) => "Developer may show ads while you use this application.",
            _ => continue,
        };
        line(ui, icon::EYE, &mut plain(tr(text).to_owned()));
    }
}

/// "Add to My Apps" or "Add to Server".
fn install_page(ui: &mut Ui, t: &Theme, app: &Value, act: &mut Option<Act>) {
    let name = app["name"].as_str().unwrap_or_default();
    let (r, _) = ui.allocate_exact_size(vec2(WIDTH, 80.0), Sense::hover());
    super::paint_avatar(ui, Rect::from_center_size(r.center(), vec2(80.0, 80.0)), app_picture(app, 160), name);
    ui.add_space(16.0);
    ui.vertical_centered(|ui| {
        ui.add(Label::new(RichText::new(name).font(bold_font(24.0)).color(t.header_primary)).truncate());
        if let Some(about) = app["description"].as_str().filter(|d| !d.is_empty()) {
            ui.add_space(8.0);
            let short: String = about.chars().take(300).collect();
            ui.add(Label::new(RichText::new(short).font(medium(14.0)).color(t.text_normal)).wrap());
        }
    });
    ui.add_space(24.0);
    for (install, glyph, title, about) in [(Install::You, icon::USER_PLUS, "Add to My Apps", "Use this app everywhere!"), (Install::Server, icon::PEOPLE, "Add to Server", "Customize your server by adding this app")] {
        if !installs(app).contains(&install) {
            continue;
        }
        let (r, resp) = ui.allocate_exact_size(vec2(WIDTH, 64.0), Sense::click());
        super::a11y(&resp, egui::WidgetType::Button, tr(title));
        ui.painter().rect(r.shrink(0.5), 8.0, if resp.hovered() { t.bg_hover } else { egui::Color32::TRANSPARENT }, Stroke::new(1.0_f32, t.border_subtle));
        ui.painter().text(pos2(r.left() + 28.0, r.center().y), Align2::CENTER_CENTER, glyph, icon_font(20.0), t.interactive_normal);
        ui.painter().text(pos2(r.left() + 56.0, r.center().y - 9.0), Align2::LEFT_CENTER, tr(title), medium(16.0), t.header_primary);
        ui.painter().text(pos2(r.left() + 56.0, r.center().y + 11.0), Align2::LEFT_CENTER, tr(about), medium(12.0), t.text_muted);
        ui.painter().text(pos2(r.right() - 20.0, r.center().y), Align2::CENTER_CENTER, icon::CHEVRON_SMALL_RIGHT, icon_font(20.0), t.interactive_normal);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *act = Some(Act::Pick(install));
        }
        ui.add_space(8.0);
    }
    ui.add_space(16.0);
    buttons(ui, t, ("Cancel", Some(Act::Close)), None, act);
}

/// "Success!"
fn added(ui: &mut Ui, t: &Theme, name: &str, guild: Option<&(Id, String)>, act: &mut Option<Act>) {
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(vec2(WIDTH, 72.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 36.0, egui::Color32::from_rgb(0x45, 0xa3, 0x66));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(34.0), egui::Color32::WHITE);
    ui.add_space(24.0);
    let line = match guild {
        Some((_, guild)) => trf("{installedApplicationName} has been authorized and added to {guildName}.", &[("installedApplicationName", &name), ("guildName", guild)]),
        None => trf("{installedApplicationName} has been authorized and added to your apps!", &[("installedApplicationName", &name)]),
    };
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(tr("Success!")).font(bold_font(20.0)).color(t.header_primary));
        ui.add_space(16.0);
        ui.allocate_ui_with_layout(vec2(274.0, 0.0), Layout::top_down(Align::Center), |ui| ui.add(Label::new(RichText::new(line).size(16.0).color(t.text_normal)).wrap()));
    });
    ui.add_space(24.0);
    let go = guild.map(|(id, name)| (if name.chars().count() > 30 { tr("Go to Server").to_owned() } else { trf("Go to {guildName}", &[("guildName", name)]) }, *id));
    buttons(ui, t, ("Close", Some(Act::Close)), go.as_ref().map(|(label, id)| (label.as_str(), Some(Act::OpenGuild(*id)), false)), act);
}

/// The demo's made-up app; None: not one of this window's requests.
pub(crate) fn demo_answer(method: &Method, path: &str) -> Option<Value> {
    let app = json!({
        "id": "900100200300400500", "name": "Crab Counter", "icon": null, "description": "Counts the crabs in your server, day and night.",
        "approximate_guild_count": 12_840, "privacy_policy_url": "https://example.com/privacy", "terms_of_service_url": "https://example.com/terms",
        "integration_types_config": {
            "0": { "oauth2_install_params": { "scopes": ["bot", "applications.commands"], "permissions": "1099780156422" } },
            "1": { "oauth2_install_params": { "scopes": ["applications.commands"], "permissions": "0" } },
        },
    });
    if path == "/oauth2/device/verify" {
        return Some(json!({ "client_id": "900100200300400500", "scopes": ["identify", "guilds"] }));
    }
    if path == "/oauth2/device/finish" {
        return Some(json!({}));
    }
    Some(if path.contains("/public?") {
        app
    } else if path.ends_with("/disclosures") {
        json!({ "disclosures": [1] })
    } else if path.starts_with("/oauth2/authorize/webhook-channels") {
        json!([{ "id": "2001", "name": "general" }, { "id": "2002", "name": "releases" }])
    } else if !path.starts_with("/oauth2/authorize?") {
        return None;
    } else if *method == Method::POST {
        json!({ "location": "https://discord.com/oauth2/authorized" })
    } else {
        json!({ "application": app, "authorized": false, "guilds": [
            { "id": "10", "name": "Rust Lounge", "permissions": "9007199254740991" },
            { "id": "20", "name": "Crab Club", "permissions": "68608" },
            { "id": "21", "name": "Helpers of Crab Club", "permissions": "68640" },
        ] })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_gets_a_code_and_never_a_token() {
        let ask = Ask::page(Id(7), &json!({ "client_id": "7", "response_type": "code", "state": "s", "prompt": "none", "scope": ["identify", "guilds"], "redirect_uri": "https://example.com" })).unwrap();
        assert_eq!((ask.page, ask.scopes.join(" ")), (Some(true), "identify guilds".into()));
        assert_eq!(ask.path(Some(Install::You)), "/oauth2/authorize?client_id=7&response_type=code&scope=identify%20guilds&state=s&integration_type=1");
        // (`scopes` goes before `scope`, and without "none" the window shows.)
        let ask = Ask::page(Id(7), &json!({ "scopes": "identify", "scope": ["bot"] })).unwrap();
        assert_eq!((ask.page, ask.scopes.join(" ")), (Some(false), "identify".into()));
        assert!(Ask::page(Id(7), &json!({ "response_type": "token", "scope": ["identify"] })).is_err());
        assert_eq!(code_of("https://discord.com/?code=abc&state=s"), Ok("abc".into()));
        assert_eq!(code_of("https://discord.com/?error=access_denied&error_description=No"), Err("OAuth2 Error: access_denied: No".into()));
        assert!(code_of("https://discord.com/").is_err() && code_of("").is_err());
    }

    #[test]
    fn a_devices_answer_goes_to_its_code() {
        let ask = Ask::device(Id(7), vec!["identify".into()], "ABCD1234".into());
        assert_eq!(ask.device_answer(true), Some(("/oauth2/device/finish", json!({ "user_code": "ABCD1234", "result": "granted" }))));
        assert_eq!(ask.device_answer(false).map(|(_, b)| b["result"].clone()), Some(json!("denied")));
        assert_eq!(ask.path(None), "/oauth2/authorize?client_id=7&scope=identify");
        assert_eq!(Ask::app(Id(7), None).device_answer(true), None);
    }

    #[test]
    fn only_discords_own_page_is_an_authorise_link() {
        let ask = Ask::of_link("https://discord.com/oauth2/authorize?client_id=7&scope=bot+applications.commands&permissions=8&guild_id=5&disable_guild_select=true").unwrap();
        assert_eq!((ask.client, ask.guild, ask.permissions, ask.fixed_guild), (Id(7), Some(Id(5)), 8, true));
        assert_eq!(ask.scopes, ["bot", "applications.commands"]);
        assert!(Ask::of_link("https://discordapp.com/api/oauth2/authorize?client_id=7&scope=bot").is_some());
        for no in [
            "https://discord.com/oauth2/authorize",
            "https://discord.com/oauth2/authorize?client_id=abc",
            "https://discord.com/oauth2/authorized?client_id=7",
            "http://discord.com/oauth2/authorize?client_id=7",
            "https://discord.com.example.net/oauth2/authorize?client_id=7",
            "https://notdiscord.com/oauth2/authorize?client_id=7",
        ] {
            assert_eq!(Ask::of_link(no), None, "{no}");
        }
    }

    #[test]
    fn a_bot_brings_its_commands() {
        assert_eq!(scopes_of("bot"), ["bot", "applications.commands"]);
        assert_eq!(scopes_of("identify rpc.api  email"), ["identify", "email"]);
        assert!(scopes_of("").is_empty());
    }

    #[test]
    fn what_the_app_sent_goes_on_as_it_came() {
        let ask = Ask::of_link("https://discord.com/oauth2/authorize?state=a%26b&client_id=7&response_type=code&redirect_uri=https%3A%2F%2Fexample.com%2Fback%3Fx%3D1&scope=identify%20email&integration_type=1").unwrap();
        assert_eq!(ask.install, Some(Install::You));
        assert_eq!(
            ask.path(ask.install),
            "/oauth2/authorize?client_id=7&response_type=code&redirect_uri=https%3A%2F%2Fexample.com%2Fback%3Fx%3D1&scope=identify%20email&state=a%26b&integration_type=1"
        );
        assert!(!ask.path(None).contains("integration_type"));
        assert!(!ask.bare());
        assert!(Ask::app(Id(7), None).bare());
    }

    fn window(ask: Ask) -> Authorize {
        Authorize {
            ask,
            number: 1,
            stage: Stage::Scopes,
            install: Some(Install::Server),
            app: Value::Null,
            info: json!({ "guilds": [
                { "id": "5", "name": "mine", "permissions": "2147483647" },
                { "id": "6", "name": "not mine", "permissions": "1024" },
            ] }),
            disclosures: None,
            acknowledged: false,
            guild: Some(Id(5)),
            channel: None,
            channels: None,
            denied: 0,
            read: true,
            joke: 0,
            complaints: HashMap::new(),
            going: None,
            captcha: false,
        }
    }

    #[test]
    fn a_server_you_cant_manage_isnt_offered() {
        let mut a = window(Ask::of_link("https://discord.com/oauth2/authorize?client_id=7&scope=bot").unwrap());
        assert_eq!(a.guilds().iter().map(|g| g.0).collect::<Vec<_>>(), [Id(5)]);
        assert!(a.filled());
        a.guild = Some(Id(6));
        assert!(!a.filled());
        a.guild = None;
        assert!(!a.filled());
        // Your own apps need no server.
        a.install = Some(Install::You);
        assert!(a.filled());
    }

    #[test]
    fn the_answer_holds_what_was_left_ticked() {
        let mut a = window(Ask::of_link("https://discord.com/oauth2/authorize?client_id=7&scope=bot&permissions=1034&integration_type=0").unwrap());
        a.denied = 8;
        let body = a.body(true, json!({}));
        assert_eq!((&body["guild_id"], &body["permissions"], &body["authorize"], &body["integration_type"]), (&json!("5"), &json!("1026"), &json!(true), &json!(0)));
        assert!(body.get("webhook_channel_id").is_none() && body.get("channel_id").is_none());
        a.channel = Some(Id(9));
        assert_eq!(a.body(true, json!({}))["webhook_channel_id"], "9");
        a.install = Some(Install::You);
        assert!(a.body(true, json!({})).get("guild_id").is_none());
    }

    #[test]
    fn a_scope_discord_doesnt_know_is_refused_not_hidden() {
        let list = |s: &str| scopes_of(s);
        assert_eq!(unknown_scope(&list("identify account.global_name.update")), Some("account.global_name.update"));
        assert_eq!(unknown_scope(&list("bot webhook.incoming sdk.social_layer")), None);
    }

    #[test]
    fn a_scopes_words_say_all_it_allows() {
        let lines = |scope: &str, asked: &str| SCOPES.iter().find(|(s, _)| *s == scope).map(|(s, l)| scope_lines(s, l, &scopes_of(asked))).unwrap();
        let profile = "Update your profile on Discord with your application activity";
        assert!(lines("sdk.social_layer", "sdk.social_layer").contains(&profile) && lines("sdk.social_layer_presence", "sdk.social_layer_presence").contains(&profile));
        // (Said once, by the scope of its own.)
        assert!(!lines("sdk.social_layer", "sdk.social_layer application_identities.write").contains(&profile));
        assert!(lines("guilds.members.read", "guilds.members.read")[0].starts_with("Read your member info"));
        assert!(lines("guilds.members.read", "guilds.members.read voice")[0].starts_with("Read member info"));
    }

    /// Discord's client always says how the app is added, a server's app unless
    /// something says otherwise; its page is left to decide for itself.
    #[test]
    fn the_install_type_is_always_said() {
        let mut a = window(Ask::of_link("https://discord.com/oauth2/authorize?client_id=7&scope=identify&response_type=code").unwrap());
        assert_eq!(a.body(true, json!({}))["integration_type"], 0);
        assert!(!a.page().contains("integration_type"));
        a.app = json!({ "id": "7" });
        a.install = Some(Install::You);
        assert_eq!(a.body(true, json!({}))["integration_type"], 1);
    }

    #[test]
    fn a_webhook_needs_a_channel() {
        let mut a = window(Ask::of_link("https://discord.com/oauth2/authorize?client_id=7&scope=webhook.incoming&redirect_uri=https://example.com").unwrap());
        assert!(!a.filled());
        a.channel = Some(Id(9));
        assert!(a.filled());
    }

    #[test]
    fn discords_answer_says_where_it_goes() {
        assert_eq!(way("https://discord.com/oauth2/authorized"), Way::Added);
        assert_eq!(way("https://discord.com/oauth2/error?error=access_denied&error_description=No+way"), Way::Refused("No way".into()));
        assert_eq!(way("https://example.com/back?code=x"), Way::Out("https://example.com/back?code=x".into()));
        // Another program is never started, and another site isn't Discord's page.
        assert!(matches!(way("file:///etc/passwd"), Way::Refused(_)));
        assert!(matches!(way("some-game://back?code=x"), Way::Refused(_)));
        assert!(matches!(way("https://example.com/oauth2/authorized"), Way::Out(_)));
    }

    #[test]
    fn complaints_stay_with_their_scope() {
        assert_eq!(complaints(&json!({ "bot": ["You can't add this"] })).unwrap()["bot"], "You can't add this");
        assert_eq!(complaints(&json!({ "message": "Missing Access", "code": 50001 })), Err("Missing Access".into()));
        assert!(complaints(&Value::Null).is_err());
        assert_eq!(complaints(&refusal(r#"Discord returned 400: {"bot":["No"]}"#)).unwrap()["bot"], "No");
        assert_eq!(complaints(&refusal("couldn't reach Discord (timeout)")), Err("couldn't reach Discord (timeout)".into()));
    }

    #[test]
    fn an_app_says_how_it_is_added() {
        let app = json!({ "integration_types_config": { "0": { "oauth2_install_params": { "scopes": ["bot"], "permissions": "8" } }, "1": {} } });
        assert_eq!(installs(&app), [Install::Server]);
        let ask = Ask::app(Id(7), None).with(&json!(["bot"]), &json!("8"));
        assert_eq!((ask.scopes.len(), ask.permissions), (2, 8));
    }
}
