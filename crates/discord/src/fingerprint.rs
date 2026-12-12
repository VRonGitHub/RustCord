//! Client identity presented to Discord over REST and the gateway.
//!
//! Adapted from Serein (crates/client-core/src/fingerprint.rs),
//! Copyright (c) Serein contributors, MIT OR Apache-2.0.
//!
//! Discord's anti-spam classifies user sessions by their client fingerprint. A
//! custom user agent with no super-properties reads as an automated tool and can
//! get the account restricted, so RustCord presents the same browser-shaped
//! identity as Discord's web client, consistently on every transport. Nothing
//! here carries account data, and of the PC only what a browser tells every
//! site: its language and time zone (see below).
//!
//! What this is not: a disguise. It names the client the way the web client
//! names itself and nothing more. The web client's integrity fields
//! (`has_client_mods`, `launch_signature`, its launch ID) are reproduced
//! below, and reproduced from Discord's own code, not invented: the launch
//! signature is what libdiscore — Discord's Rust core compiled to
//! WebAssembly — computes for the web client at startup, and [`launch_signature`]
//! is that computation, checked byte for byte against the module discord.com
//! served on 2026-12-12 (every one of 2558 random inputs identical). The
//! launch ID is a fresh UUIDv4 per run, as the web client's is per page load.
//! The mod check reports what is true here: RustCord loads no client mods, so
//! it says so, as the web client does in a plain browser. The analytics
//! telemetry (`client_heartbeat_session_id`, `client_app_state`: whether the
//! window is focused) is still not imitated. Keep it that way: the values
//! below are read from the live web client or derived from its own code,
//! never invented.
//!
//! What a browser adds to every request on its own is sent too, because
//! requests without it read as a script borrowing a browser's name: the
//! client hints ([`client_hints`], which only restate the user agent's
//! browser and version), the fetch metadata of a page calling its own API,
//! and HTTP/2, which browsers use wherever the server offers it.
//!
//! So is the connection itself, for Discord's API: the TLS handshake and
//! HTTP/2 settings of the browser named ([`browser_emulation`]). Fresh logins
//! were ended about half a second after RustCord's first API request, even
//! with all of the above (#153, #301), while the connection was still the
//! system's (SChannel on Windows, OpenSSL on Linux) under a Chrome user agent:
//! the one thing left that a browser's requests never look like. (The
//! maintainer's decision, 2026-12-10; until then the connection was left as
//! the system makes it.)
//!
//! A stale identity stands out too: Discord ships a new web build every day
//! or two, and a client still claiming last month's build is a custom one.
//! So the build number is looked up from discord.com now and then
//! ([`fetch_client_build_number`], kept between runs by the app), and on
//! Windows the version follows the PC's own WebView2, which updates along
//! with Edge and Chrome. The constants below are only the floor.
//!
//! On Windows the browser named is that WebView2 (Microsoft Edge), the one
//! the login page really runs in, because the page's client hints can't be
//! made to say anything else (#153).
//!
//! Language and time zone are the PC's, as a browser on it reports them
//! ([`set_languages`], [`set_timezone`]), because Discord's own login page
//! sends exactly those. A login that says pt-BR and America/Sao_Paulo at
//! sign-in and en-US and UTC a second later looks like a login changing
//! hands, and Discord ended such logins at once on every non-English PC that
//! reported it (#153). Until the app sets them: en-US, no zone.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rand::RngCore;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

/// Chrome version advertised on Windows and Linux when the PC's own isn't
/// known (stable on 2026-11-22).
const CHROME_MAJOR: u32 = 156;
/// Safari version advertised on macOS (and whose handshake
/// [`browser_emulation`] uses there: change both together).
const SAFARI_VERSION: &str = "18.5";
/// Build number of the official web client when no newer one has been
/// looked up (the stable web client's on 2026-12-10).
pub const CLIENT_BUILD_NUMBER: u64 = 692_354;
/// What IDENTIFY says this client can read (`capabilities`), as the web
/// client sends it (2026-11-27). What each bit asks for, and what RustCord
/// does with it, is listed in [`crate::gateway`].
pub const CAPABILITIES: u64 = 1_767_421;
/// `X-Debug-Options`: the web client's developer options that are on, and
/// out of the box that is only the bug reporter (2026-12-03).
pub const DEBUG_OPTIONS: &str = "bugReporterEnabled";

/// Newer values found at startup (0: use the constants).
static LIVE_CHROME: AtomicU32 = AtomicU32::new(0);
static LIVE_BUILD: AtomicU64 = AtomicU64::new(0);

/// The browser's `navigator.languages` (empty: en-US, en) and its time zone
/// (`Intl.DateTimeFormat().resolvedOptions().timeZone`).
static LANGUAGES: RwLock<Vec<String>> = RwLock::new(Vec::new());
static ZONE: RwLock<Option<String>> = RwLock::new(None);

/// Discord's interface languages, in the order of web's language list (its
/// `languages.json`, 2026-12-06): the order decides "es-MX" → es-419.
const DISCORD_LOCALES: &[&str] = &[
    "en-US", "en-GB", "zh-CN", "zh-TW", "cs", "da", "nl", "fr", "de", "el", "hu", "it", "ja", "ko", "pl", "pt-BR", "ru", "es-419", "es-ES", "sv-SE", "tr", "bg", "uk", "fi", "no",
    "hr", "ro", "lt", "th", "vi", "hi",
];

/// A language tag as browsers write them ("pt-BR", "zh-Hant-TW", "es-419").
fn language_tag(tag: &str) -> bool {
    (2..=35).contains(&tag.len()) && tag.split('-').all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Use the browser's languages, most wanted first (`navigator.languages`).
/// Anything that isn't a list of language tags is ignored. Call before the
/// session's first request: the identity must not change mid-session.
pub fn set_languages(languages: &[String]) -> bool {
    let ok = !languages.is_empty() && languages.len() <= 16 && languages.iter().all(|l| language_tag(l));
    if ok {
        *LANGUAGES.write().unwrap_or_else(std::sync::PoisonError::into_inner) = languages.to_vec();
    }
    ok
}

pub fn languages() -> Vec<String> {
    let l = LANGUAGES.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    if l.is_empty() {
        vec!["en-US".into(), "en".into()]
    } else {
        l.clone()
    }
}

/// `system_locale`: web's `navigator.languages[0]`.
pub fn system_locale() -> String {
    languages().swap_remove(0)
}

/// The `Accept-Language` a Chromium browser sends for [`languages`]:
/// "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7".
pub fn accept_language() -> String {
    languages()
        .iter()
        .enumerate()
        .map(|(i, l)| if i == 0 { l.clone() } else { format!("{l};q=0.{}", 10usize.saturating_sub(i).max(1)) })
        .collect::<Vec<_>>()
        .join(",")
}

/// Use the PC's time zone, an IANA name ("America/Sao_Paulo").
pub fn set_timezone(zone: &str) -> bool {
    let ok = (1..=64).contains(&zone.len()) && zone.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-+".contains(&b));
    if ok {
        *ZONE.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(zone.to_owned());
    }
    ok
}

/// `X-Discord-Timezone`; web leaves the header out when it has no zone.
pub fn timezone() -> Option<String> {
    ZONE.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
}

/// `X-Discord-Locale` until the account's own language is known: the
/// Discord language web picks for the browser's (its `getLocale` match:
/// the tag itself, its language, "es" → es-ES, "nb"/"nn" → no, Traditional
/// Chinese → zh-TW, else the first with the same language; en-US failing all).
pub fn discord_locale() -> &'static str {
    discord_locale_for(&system_locale())
}

fn discord_locale_for(tag: &str) -> &'static str {
    let known = |t: &str| DISCORD_LOCALES.iter().copied().find(|l| l.eq_ignore_ascii_case(t));
    let parts: Vec<&str> = tag.split('-').collect();
    let alias = match (parts.len(), parts[0]) {
        (1, "es") => Some("es-ES"),
        (1, "nb" | "nn") => Some("no"),
        _ => None,
    };
    known(tag)
        .or_else(|| known(parts[0]))
        .or_else(|| alias.and_then(known))
        .or_else(|| (parts[0] == "zh" && parts.get(1) == Some(&"Hant")).then_some("zh-TW"))
        .or_else(|| DISCORD_LOCALES.iter().copied().find(|l| l.split('-').next() == Some(parts[0])))
        .unwrap_or("en-US")
}

/// Use the Chromium version this PC has (`158.0.4370.33`, WebView2's on
/// Windows) when it's newer than [`CHROME_MAJOR`]. Call at startup, before
/// the first request: the identity must not change mid-session.
pub fn set_chrome_version(version: &str) {
    let major = version.split('.').next().and_then(|m| m.parse::<u32>().ok()).unwrap_or(0);
    // A major version every 4 weeks; anything far ahead is garbage.
    if major > CHROME_MAJOR && major < CHROME_MAJOR + 40 {
        LIVE_CHROME.store(major, Ordering::Relaxed);
    }
}

/// Use a newer web client build number (see [`fetch_client_build_number`]).
/// Call at startup, before the first request.
pub fn set_client_build_number(build: u64) {
    if plausible_build(build) {
        LIVE_BUILD.store(build, Ordering::Relaxed);
    }
}

/// A build web could be on: the built-in one (web hasn't moved on since this
/// release) or a newer one, within reason.
fn plausible_build(build: u64) -> bool {
    build >= CLIENT_BUILD_NUMBER && build < CLIENT_BUILD_NUMBER + 1_000_000
}

pub fn client_build_number() -> u64 {
    CLIENT_BUILD_NUMBER.max(LIVE_BUILD.load(Ordering::Relaxed))
}

fn chrome_major() -> u32 {
    CHROME_MAJOR.max(LIVE_CHROME.load(Ordering::Relaxed))
}

pub fn os_name() -> &'static str {
    match std::env::consts::OS {
        "macos" => "Mac OS X",
        "windows" => "Windows",
        _ => "Linux",
    }
}

fn platform_token() -> &'static str {
    match std::env::consts::OS {
        "macos" => "Macintosh; Intel Mac OS X 10_15_7",
        "windows" => "Windows NT 10.0; Win64; x64",
        _ => "X11; Linux x86_64",
    }
}

/// The OS version as the web client reads it out of the user agent.
fn os_version() -> &'static str {
    match std::env::consts::OS {
        "macos" => "10.15.7",
        "windows" => "10",
        _ => "",
    }
}

/// `browser` as web reads it: "Edge" when the client hints name Microsoft
/// Edge, else from the user agent.
pub fn browser() -> &'static str {
    if cfg!(target_os = "macos") {
        "Safari"
    } else if cfg!(windows) {
        "Edge"
    } else {
        "Chrome"
    }
}

pub fn browser_version() -> String {
    if cfg!(target_os = "macos") {
        SAFARI_VERSION.to_owned()
    } else {
        format!("{}.0.0.0", chrome_major())
    }
}

/// `User-Agent` shared by REST and the login webview: WebView2's own on
/// Windows (Edge's, which ends in `Edg/`).
pub fn user_agent() -> String {
    if cfg!(target_os = "macos") {
        format!(
            "Mozilla/5.0 ({}) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{SAFARI_VERSION} Safari/605.1.15",
            platform_token()
        )
    } else {
        let v = browser_version();
        let edge = if cfg!(windows) { format!(" Edg/{v}") } else { String::new() };
        format!("Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{v} Safari/537.36{edge}", platform_token())
    }
}

/// The client hints Chromium attaches to every request (`Sec-CH-UA`,
/// `-Mobile`, `-Platform`), for the version [`user_agent`] names. None on
/// macOS, where RustCord says it is Safari, which sends none.
pub fn client_hints() -> Option<[(&'static str, String); 3]> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let platform = match std::env::consts::OS {
        "windows" => "\"Windows\"",
        _ => "\"Linux\"",
    };
    Some([("sec-ch-ua", browser_brands(chrome_major())), ("sec-ch-ua-mobile", "?0".into()), ("sec-ch-ua-platform", platform.into())])
}

/// `Sec-CH-UA` of the browser [`user_agent`] names, version `major`.
///
/// On Windows that is the login page's own browser, WebView2, which names
/// itself Microsoft Edge and adds a WebView2 brand. RustCord says the same,
/// so a login keeps one browser from sign-in to its own requests (#153: the
/// page sent Edge's client hints under a Chrome user agent, then RustCord's
/// requests named Google Chrome).
fn browser_brands(major: u32) -> String {
    if cfg!(windows) {
        chromium_brands(major, "Microsoft Edge", Some("Microsoft Edge WebView2"))
    } else {
        chromium_brands(major, "Google Chrome", None)
    }
}

/// `Sec-CH-UA` as Chromium builds it
/// (components/embedder_support/user_agent_utils.cc): a made-up "GREASE"
/// brand, Chromium, the browser's brand and an embedder's extra one, whose
/// GREASE name, version and order all follow from the major version (the
/// order is the `seed % n!`th permutation, in lexicographic order).
fn chromium_brands(major: u32, brand: &str, extra: Option<&str>) -> String {
    const CHARS: [&str; 11] = [" ", "(", ":", "-", ".", "/", ")", ";", "=", "?", "_"];
    const VERSIONS: [&str; 3] = ["8", "99", "24"];
    let seed = major as usize;
    let mut list = vec![
        format!("\"Not{}A{}Brand\";v=\"{}\"", CHARS[seed % 11], CHARS[(seed + 1) % 11], VERSIONS[seed % 3]),
        format!("\"Chromium\";v=\"{major}\""),
        format!("\"{brand}\";v=\"{major}\""),
    ];
    list.extend(extra.map(|e| format!("\"{e}\";v=\"{major}\"")));
    // The permutation's digits in the factorial number system.
    let n = list.len();
    let mut rank = seed % (1..=n).product::<usize>();
    let mut free: Vec<usize> = (0..n).collect();
    let mut out = vec![String::new(); n];
    for (i, item) in list.into_iter().enumerate() {
        let block = (1..n - i).product::<usize>();
        out[free.remove(rank / block)] = item;
        rank %= block;
    }
    out.join(", ")
}

/// The web client's `launch_signature`: what libdiscore — Discord's Rust core
/// compiled to WebAssembly — computes once at startup and sends with every
/// request after it. The module takes 16 random bytes (`crypto.getRandomValues`),
/// reads them back to front, clears the bits that are not the client's own,
/// sets the version and variant bits a UUID carries, and writes the result as
/// a UUID-shaped string. This is that computation. (The module also looks for
/// 26 client-mod globals — BetterDiscord, Vendetta, Vencord, and the rest —
/// and sets a bit per family it finds; RustCord loads no mods, so those bits
/// stay clear, matching `has_client_mods` below.)
///
/// Checked byte for byte against the module discord.com served on 2026-12-12:
/// every one of 2558 random inputs, and the fixed ones in the tests below,
/// identical. The web client computes its signature once per page load and
/// keeps it; so does this, once per run.
pub fn launch_signature() -> &'static str {
    static SIGNATURE: OnceLock<String> = OnceLock::new();
    SIGNATURE.get_or_init(|| {
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        launch_signature_from(&bytes)
    })
}

/// [`launch_signature`] from given random bytes, so the tests can feed it the
/// bytes the WebAssembly module was fed and compare.
fn launch_signature_from(bytes: &[u8; 16]) -> String {
    let mut b = [0u8; 16];
    for (i, byte) in b.iter_mut().enumerate() {
        *byte = bytes[15 - i];
    }
    // The bits the module clears: the version and variant positions keep only
    // what a UUID may carry there, the rest are bits the module reserves.
    b[1] &= 0x7f;
    b[2] &= 0xef;
    b[3] &= 0xef;
    b[4] &= 0xf7;
    b[5] &= 0xef;
    b[6] = (b[6] & 0x07) | 0x40;
    b[8] = (b[8] & 0x1f) | 0x80;
    b[9] &= 0x7e;
    b[11] &= 0xbf;
    b[12] &= 0xfe;
    b[14] &= 0xf7;
    uuid_string(&b)
}

/// The web client's `client_launch_id`: a fresh UUIDv4 per page load. This is
/// one per run, made the way the web client's id generator makes it (version
/// and variant bits set, lowercase hex).
pub fn client_launch_id() -> &'static str {
    static LAUNCH_ID: OnceLock<String> = OnceLock::new();
    LAUNCH_ID.get_or_init(|| {
        let mut bytes = [0u8; 16];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        uuid_string(&bytes)
    })
}

/// 32 lowercase hex digits with the dashes of a UUID.
fn uuid_string(bytes: &[u8; 16]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// Gateway `identify.d.properties`, and the decoded `X-Super-Properties`.
pub fn properties() -> serde_json::Value {
    serde_json::json!({
        "os": os_name(),
        "browser": browser(),
        "device": "",
        "device_model_name": "",
        "system_locale": system_locale(),
        "browser_user_agent": user_agent(),
        "browser_version": browser_version(),
        "os_version": os_version(),
        "referrer": "",
        "referring_domain": "",
        "referrer_current": "",
        "referring_domain_current": "",
        "release_channel": "stable",
        "client_build_number": client_build_number(),
        "client_event_source": null,
        // What the web client's base properties carry (read from its code):
        // no client mods are loaded here, and the launch identity is this
        // run's (see [`launch_signature`], [`client_launch_id`]).
        "has_client_mods": false,
        "client_launch_id": client_launch_id(),
        "launch_signature": launch_signature(),
    })
}

/// `X-Super-Properties` header value: standard base64 of [`properties`].
pub fn super_properties() -> String {
    STANDARD.encode(properties().to_string())
}

/// The `Accept-Encoding` of the browser [`user_agent`] names: Safari has no
/// zstd.
pub fn accept_encoding() -> &'static str {
    if cfg!(target_os = "macos") {
        "gzip, deflate, br"
    } else {
        "gzip, deflate, br, zstd"
    }
}

/// Headers a browser sends when it opens the gateway's WebSocket from
/// discord.com (besides the handshake's own).
pub fn websocket_headers() -> [(&'static str, String); 6] {
    [
        ("Pragma", "no-cache".into()),
        ("Cache-Control", "no-cache".into()),
        ("User-Agent", user_agent()),
        ("Origin", "https://discord.com".into()),
        ("Accept-Encoding", accept_encoding().into()),
        ("Accept-Language", accept_language()),
    ]
}

/// The order and spelling of the gateway handshake's headers, as Chrome
/// writes them over HTTP/1.1, the handshake's own included. Cloudflare in
/// front of the gateway answers 403 to a handshake from origin discord.com
/// whose headers come in another order (Host last, as the HTTP library
/// writes them by default), whatever the TLS handshake.
pub const WEBSOCKET_HEADER_ORDER: [&str; 11] = [
    "Host",
    "Connection",
    "Pragma",
    "Cache-Control",
    "User-Agent",
    "Upgrade",
    "Origin",
    "Sec-WebSocket-Version",
    "Accept-Encoding",
    "Accept-Language",
    "Sec-WebSocket-Key",
];

/// The TLS handshake and HTTP/2 settings of the browser [`user_agent`]
/// names, for connections to discord.com: Edge's on Windows, Chrome's on
/// Linux, Safari's on macOS (Edge's and Chrome's are the same handshake). The profile's own headers are left out: RustCord sends
/// the web client's, with the version it names.
///
/// Chrome 149 is wreq-util's newest profile; every one of its Chrome profiles
/// since 132 has the same handshake and settings, which is why one that is
/// a few versions behind the user agent still matches it.
pub(crate) fn browser_emulation() -> wreq_util::Emulation {
    use wreq_util::{Emulation, Platform, Profile};
    let (profile, platform) = if cfg!(target_os = "macos") {
        (Profile::Safari18_5, Platform::MacOS)
    } else if cfg!(target_os = "linux") {
        (Profile::Chrome149, Platform::Linux)
    } else {
        (Profile::Edge148, Platform::Windows)
    };
    Emulation::builder().profile(profile).platform(platform).headers(false).build()
}

/// The current stable web client's build number, read the way a browser
/// loading Discord gets it: the app page names its scripts, and the small
/// error-reporting one carries the build number. No token, nothing about
/// the account; about 80 KB.
pub async fn fetch_client_build_number() -> anyhow::Result<u64> {
    let client = wreq::Client::builder()
        .emulation(browser_emulation())
        .user_agent(user_agent())
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let get = |url: String| {
        let req = client.get(url).header("accept-language", accept_language());
        async move { anyhow::Ok(req.send().await?.error_for_status()?.text().await?) }
    };
    let html = get("https://discord.com/app".into()).await?;
    let script = asset_path(&html, "sentry.").ok_or_else(|| anyhow::anyhow!("the app page names no build-info script"))?;
    let js = get(format!("https://discord.com{script}")).await?;
    build_number_in(&js).filter(|b| plausible_build(*b)).ok_or_else(|| anyhow::anyhow!("no build number in {script}"))
}

/// `/assets/<prefix><hash>.js` as the app page names it.
fn asset_path<'a>(html: &'a str, prefix: &str) -> Option<&'a str> {
    let start = html.find(&format!("\"/assets/{prefix}"))? + 1;
    let len = html[start..].find('"')?;
    let path = &html[start..start + len];
    let clean = path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    (clean && path.ends_with(".js")).then_some(path)
}

/// The number in `"buildNumber","681625"`.
fn build_number_in(js: &str) -> Option<u64> {
    const KEY: &str = "\"buildNumber\",\"";
    let start = js.find(KEY)? + KEY.len();
    let len = js[start..].find('"')?;
    js[start..start + len].parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The identity's languages and zone are process-wide, and tests run in
    /// parallel: those that change them or compare two snapshots of the
    /// identity take turns.
    fn identity_turn() -> std::sync::MutexGuard<'static, ()> {
        static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[test]
    fn the_connection_is_the_named_browsers() {
        // browser_emulation picks wreq-util's Safari 18.5 profile on macOS.
        assert_eq!(SAFARI_VERSION, "18.5", "browser_emulation's Safari profile names another version");
    }

    #[test]
    fn the_gateway_handshake_has_every_header_in_the_browsers_order() {
        // A header left out of the order would be written after Host and the
        // rest, in the library's own place.
        assert_eq!(WEBSOCKET_HEADER_ORDER[0], "Host");
        for (name, _) in websocket_headers() {
            assert!(WEBSOCKET_HEADER_ORDER.contains(&name), "{name} has no place in the handshake's order");
        }
    }

    #[test]
    fn the_identity_is_consistent_with_itself() {
        let _turn = identity_turn();
        let p = properties();
        // One user agent everywhere, and the version in it is the version claimed.
        assert_eq!(p["browser_user_agent"], user_agent());
        assert!(user_agent().contains(&browser_version()));
        assert_eq!(p["client_build_number"], client_build_number());
        // The header is the same object, base64.
        let decoded: serde_json::Value = serde_json::from_slice(&STANDARD.decode(super_properties()).unwrap()).unwrap();
        assert_eq!(decoded, p);
        // The web client's integrity fields are sent, in the shape it sends them.
        assert_eq!(p["has_client_mods"], false, "has_client_mods");
        assert_uuid_shaped(p["client_launch_id"].as_str().unwrap(), b"89ab");
        assert_uuid_shaped(p["launch_signature"].as_str().unwrap(), b"89");
        // The launch identity is this run's: the same on every call, as the
        // web client's is for the whole page load.
        assert_eq!(launch_signature(), p["launch_signature"].as_str().unwrap());
        assert_eq!(client_launch_id(), p["client_launch_id"].as_str().unwrap());
        assert_eq!(launch_signature(), launch_signature());
        assert_eq!(client_launch_id(), client_launch_id());
        assert_ne!(launch_signature(), client_launch_id());
    }

    /// A UUID's shape: 8-4-4-4-12 lowercase hex. Both ids carry the version
    /// nibble (4); the variant nibble is 8, 9, a or b in a UUIDv4, and only
    /// 8 or 9 in the launch signature (the module clears the other bits).
    fn assert_uuid_shaped(s: &str, variant_nibbles: &[u8]) {
        assert_eq!(s.len(), 36, "{s}");
        let dashed = [8usize, 13, 18, 23];
        let hex: String = s.chars().enumerate().filter(|(i, c)| !dashed.contains(i) && *c != '-').map(|(_, c)| c).collect();
        assert_eq!(hex.len(), 32, "{s}");
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()), "{s}");
        assert_eq!(s.as_bytes()[14], b'4', "{s}");
        assert!(variant_nibbles.contains(&s.as_bytes()[19]), "{s}");
    }

    #[test]
    fn the_launch_signature_is_what_libdiscore_computes() {
        // Bytes fed to Discord's libdiscore WebAssembly module (the one
        // discord.com served on 2026-12-12) through a controlled
        // `getRandomValues`, and the signature it returned for them. The
        // reimplementation above must give the same, byte for byte.
        let vectors: [(&[u8], &str); 7] = [
            (&[0u8; 16], "00000000-0000-4000-8000-000000000000"),
            (&[0xff; 16], "ff7fefef-f7ef-47ff-9f7e-ffbffefff7ff"),
            (&{
                let mut b = [0u8; 16];
                for (i, x) in b.iter_mut().enumerate() { *x = i as u8; }
                b
            }, "0f0e0d0c-030a-4108-8706-050402020100"),
            (&{
                let mut b = [0u8; 16];
                for (i, x) in b.iter_mut().enumerate() { *x = 255 - i as u8; }
                b
            }, "f071e2e3-f4e5-46f7-9878-fabbfcfdf6ff"),
            (&[0xde, 0xad, 0xbe, 0xef, 0xfe, 0xed, 0xba, 0xbe, 0x01, 0x02, 0x03, 0x05, 0x08, 0x0d, 0x15, 0x22], "22150d08-0503-4201-9e3a-edbeeebea5de"),
            (&{
                let mut b = [0u8; 16];
                b[15] = 1;
                b
            }, "01000000-0000-4000-8000-000000000000"),
            (&{
                let mut b = [0u8; 16];
                b[0] = 1;
                b
            }, "00000000-0000-4000-8000-000000000001"),
        ];
        for (bytes, want) in vectors {
            let mut b = [0u8; 16];
            b.copy_from_slice(bytes);
            let hex: String = bytes.iter().map(|x| format!("{x:02x}")).collect();
            assert_eq!(launch_signature_from(&b), want, "for {hex}");
        }
    }

    #[test]
    fn the_build_number_is_read_from_the_app_page() {
        let html = r#"<script src="/assets/fast-connect.2acbe61f.js"></script><script defer src="/assets/sentry.f0c1db4720a1a128.js"></script>"#;
        assert_eq!(asset_path(html, "sentry."), Some("/assets/sentry.f0c1db4720a1a128.js"));
        assert_eq!(asset_path(r#"src="/assets/sentry.x.js?a=<b>""#, "sentry."), None);
        let js = r#"allowUrls:[/discord\.com/,/betterdiscord:\/\//]}),a.NA("buildNumber","685495"),a.NA("builtAt",String("1796285950288"#;
        assert_eq!(build_number_in(js), Some(685_495));
        assert!(plausible_build(CLIENT_BUILD_NUMBER) && plausible_build(CLIENT_BUILD_NUMBER + 1));
        assert!(!plausible_build(CLIENT_BUILD_NUMBER - 1) && !plausible_build(1) && !plausible_build(u64::MAX));
    }

    #[test]
    fn only_newer_versions_are_taken() {
        set_chrome_version("12.0.1");
        set_chrome_version("not a version");
        assert_eq!(chrome_major(), CHROME_MAJOR);
        set_client_build_number(5);
        assert_eq!(client_build_number(), CLIENT_BUILD_NUMBER);
    }

    #[test]
    fn language_and_zone_are_the_browsers() {
        let _turn = identity_turn();
        // Until the app sets them: en-US, and no zone (as web without one).
        assert_eq!(accept_language(), "en-US,en;q=0.9");
        assert_eq!((discord_locale(), timezone()), ("en-US", None));
        assert!(!set_languages(&[]) && !set_languages(&["pt BR".into()]) && !set_timezone("Europe/../x y"));
        let langs: Vec<String> = ["pt-BR", "pt", "en-US", "en"].map(String::from).to_vec();
        assert!(set_languages(&langs) && set_timezone("America/Sao_Paulo"));
        assert_eq!(accept_language(), "pt-BR,pt;q=0.9,en-US;q=0.8,en;q=0.7");
        assert_eq!(properties()["system_locale"], "pt-BR");
        assert_eq!((discord_locale(), timezone().as_deref()), ("pt-BR", Some("America/Sao_Paulo")));
        // Back to the defaults for the other tests.
        LANGUAGES.write().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
        *ZONE.write().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    #[test]
    fn discord_language_is_picked_like_web() {
        for (tag, want) in [
            ("pt-BR", "pt-BR"),
            ("fr-FR", "fr"),
            ("ru", "ru"),
            ("es-MX", "es-419"),
            ("es", "es-ES"),
            ("pt-PT", "pt-BR"),
            ("en-AU", "en-US"),
            ("en-GB", "en-GB"),
            ("nb", "no"),
            ("zh-Hant-HK", "zh-TW"),
            ("zh-HK", "zh-CN"),
            ("he", "en-US"),
        ] {
            assert_eq!(discord_locale_for(tag), want, "{tag}");
        }
    }

    #[test]
    fn client_hint_brands_are_chromiums() {
        // What Chrome 120, 124 and 131 sent, and the GREASE brand Chromium 156
        // names (read from the browser pane, 2026-12-07).
        let chrome = |major| chromium_brands(major, "Google Chrome", None);
        assert_eq!(chrome(120), r#""Not_A Brand";v="8", "Chromium";v="120", "Google Chrome";v="120""#);
        assert_eq!(chrome(124), r#""Chromium";v="124", "Google Chrome";v="124", "Not-A.Brand";v="99""#);
        assert_eq!(chrome(131), r#""Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24""#);
        assert_eq!(chrome(156), r#""Not:A-Brand";v="8", "Chromium";v="156", "Google Chrome";v="156""#);
        // Edge 147 and 148 (wreq-util's profiles), and what WebView2 158.0.4370.61
        // sent from a local page (2026-12-12), its own brand last.
        assert_eq!(chromium_brands(147, "Microsoft Edge", None), r#""Microsoft Edge";v="147", "Not.A/Brand";v="8", "Chromium";v="147""#);
        assert_eq!(chromium_brands(148, "Microsoft Edge", None), r#""Chromium";v="148", "Microsoft Edge";v="148", "Not/A)Brand";v="99""#);
        assert_eq!(
            chromium_brands(158, "Microsoft Edge", Some("Microsoft Edge WebView2")),
            r#""Microsoft Edge";v="158", "Chromium";v="158", "Not.A/Brand";v="24", "Microsoft Edge WebView2";v="158""#
        );
    }

    #[test]
    fn one_browser_from_login_to_requests() {
        // The browser the user agent, the client hints and the super
        // properties name is the one the login page runs in.
        let p = properties();
        let hints = client_hints().map(|h| h[0].1.clone());
        let ua = user_agent();
        if cfg!(windows) {
            // WebView2's own user agent, as it sends it with no override.
            let v = browser_version();
            assert_eq!(ua, format!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{v} Safari/537.36 Edg/{v}"));
            assert_eq!(p["browser"], "Edge");
            let hints = hints.unwrap();
            assert!(hints.contains("\"Microsoft Edge\";v=") && hints.contains("\"Microsoft Edge WebView2\";v="), "{hints}");
            assert!(!hints.contains("Google Chrome"));
        } else if cfg!(target_os = "macos") {
            assert_eq!((p["browser"].as_str(), hints), (Some("Safari"), None));
        } else {
            assert!(!ua.contains("Edg/"));
            assert_eq!(p["browser"], "Chrome");
            assert!(hints.unwrap().contains("\"Google Chrome\";v="));
        }
    }
}
