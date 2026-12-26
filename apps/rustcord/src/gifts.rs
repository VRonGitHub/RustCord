//! Gifts in messages (Nitro, a game, something from the Shop), found, looked
//! up and worded as Discord web does it (read 2026-12-24: modules 45938 and
//! 30793, the gift card in 336032, the window that opens one in 935263).
//!
//! Finding them: a gift link is `discord.gift/<code>`, `discord.com/gifts/…`
//! or `discordapp.com/gifts/…`, at the start of the text, after a space or
//! with http(s); a promotion's is `promos.discord.gg/<code>`. Three at most.
//! Discord's own gift message (type 41) names its code in its one "gift"
//! embed instead, and its text is the giver's note, which waits in the box.
//!
//! Looking them up: only for the loaded messages of the open channel and the
//! thread beside it, one at a time and a second apart. (Web asks for all of
//! them at once; channels full of made-up codes would make that a lot.)
//! Whatever Discord answered is kept for the session.
//!
//! Nothing here claims a gift: only the button in the window does. Codes are
//! as good as money, so none is ever written to the log. The card and the
//! window are drawn by `ui::gift_card`.

use discord::model::{Id, Message, User};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Discord's CUSTOM_GIFT message: a gift sent with a box and a note.
pub const CUSTOM_GIFT: u8 = 41;

/// Discord's answers to claiming a gift that didn't work (web's
/// `AbortCodes`).
pub mod refused {
    pub const UNKNOWN: u64 = 10038;
    pub const EXHAUSTED: u64 = 50050;
    pub const OWNED: u64 = 50051;
    pub const YOUR_OWN: u64 = 50054;
    pub const FRAUD: u64 = 50097;
    pub const MANAGED: u64 = 100021;
    pub const INCOMPATIBLE: u64 = 100023;
    pub const INVOICE_OPEN: u64 = 100024;
    pub const PAYMENT_SOURCE: u64 = 100060;
    pub const YOUR_OWN_SUBSCRIPTION: u64 = 100168;
}

// ---- finding gifts in messages -------------------------------------------------

/// Most gifts of a message that become cards (web: `size < 3`).
const MOST_PER_MESSAGE: usize = 3;
const GIFT_LINKS: [&str; 3] = ["discord.gift/", "discordapp.com/gifts/", "discord.com/gifts/"];
const PROMOTION_LINKS: [&str; 2] = ["discord.com/billing/promotions", "promos.discord.gg"];

/// The gift codes in a text, as Discord web's two patterns find them:
/// letters and digits only (dashes go), in order, without repeats.
pub fn gift_codes(text: &str) -> Vec<String> {
    let lower = text.to_ascii_lowercase();
    let mut codes = Vec::new();
    // Every host a gift can be on says "discord": most messages stop here.
    if !lower.contains("discord") {
        return codes;
    }
    collect(text, &lower, &mut codes, |rest| {
        let host = GIFT_LINKS.iter().find(|h| rest.starts_with(**h));
        [host.map(|h| h.len()), None]
    });
    collect(text, &lower, &mut codes, |rest| {
        let Some(host) = PROMOTION_LINKS.iter().find(|h| rest.starts_with(**h)).map(|h| h.len()) else { return [None, None] };
        let path = &rest[host..];
        let slash = usize::from(path.starts_with('/'));
        [(slash == 1).then_some(host + 1), path[slash..].starts_with("?code=").then_some(host + slash + 6)]
    });
    codes
}

/// Walk `text` (`lower` is the same, in lower case) and add the code after
/// each link `after` knows: it is given what follows a space, the start of the
/// text or "http(s)://", and answers where a code may begin.
fn collect(text: &str, lower: &str, codes: &mut Vec<String>, after: impl Fn(&str) -> [Option<usize>; 2]) {
    let mut at = 0;
    while at < lower.len() && codes.len() < MOST_PER_MESSAGE {
        let rest = &lower[at..];
        let scheme = ["https://", "http://"].iter().find(|s| rest.starts_with(**s)).map(|s| s.len());
        let leads = [rest.starts_with(' ').then_some(1), (at == 0).then_some(0), scheme];
        let found = leads.into_iter().flatten().find_map(|lead| {
            after(&rest[lead..]).into_iter().flatten().find_map(|skip| {
                let start = at + lead + skip;
                let len = lower.as_bytes()[start..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'-').count();
                (len > 0).then_some((start, start + len))
            })
        });
        match found {
            Some((start, end)) => {
                let code: String = text[start..end].chars().filter(char::is_ascii_alphanumeric).collect();
                if !code.is_empty() && !codes.contains(&code) {
                    codes.push(code);
                }
                at = end;
            }
            None => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
}

/// Discord's gift message: type 41 with its one "gift" embed. Its text is
/// the note in the box, not something to show in the chat.
pub fn is_gift_message(m: &Message) -> bool {
    m.kind == CUSTOM_GIFT && matches!(m.embeds.as_slice(), [e] if e.kind.as_deref() == Some("gift"))
}

/// The gifts of a message.
pub fn codes_of(m: &Message) -> Vec<String> {
    match m.embeds.first() {
        Some(e) if is_gift_message(m) => gift_codes(e.url.as_deref().unwrap_or_default()),
        _ => gift_codes(&m.content),
    }
}

// ---- what Discord says about a gift ----------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    Month,
    Year,
    Day,
}

/// How long a gifted subscription runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub every: Every,
    pub count: u32,
}

/// Which Nitro a gift is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    Basic,
    Classic,
    Nitro,
}

#[derive(Clone, Debug)]
pub struct Gift {
    /// What is in it ("Nitro").
    pub name: String,
    /// Its picture in the store.
    pub picture: Option<String>,
    pub giver: Option<User>,
    /// Set for a subscription. (`plan` can still be missing: a kind of plan
    /// RustCord doesn't know.)
    pub subscription: bool,
    pub plan: Option<Plan>,
    pub tier: Option<Tier>,
    pub uses: u32,
    pub max_uses: u32,
    /// Unix seconds.
    pub expires_at: Option<i64>,
    /// Claimed by you.
    pub redeemed: bool,
    /// The box it comes in (1–12).
    pub style: Option<u8>,
    pub flags: u64,
    /// A promotion's code, claimed on discord.com.
    pub promotion: bool,
    /// Something from the Shop.
    pub collectible: bool,
}

/// Gift flags: not for someone who has Nitro; not for its giver.
const NOT_WITH_NITRO: u64 = 1 << 1;
const NOT_FOR_GIVER: u64 = 1 << 2;
/// The Shop's application.
const COLLECTIBLES: &str = "1096190356233670716";

fn id_text(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

impl Gift {
    /// From `GET /entitlements/gift-codes/<code>`.
    pub fn from_json(v: &Value) -> Option<Self> {
        id_text(&v["code"])?;
        let sku = &v["store_listing"]["sku"];
        let count = |k: &str| v[k].as_u64().and_then(|n| u32::try_from(n).ok());
        let plan = &v["subscription_plan"];
        let every = match plan["interval"].as_u64() {
            Some(1) => Some(Every::Month),
            Some(2) => Some(Every::Year),
            Some(3) => Some(Every::Day),
            _ => None,
        };
        let sku_id = id_text(&v["sku_id"]).or_else(|| id_text(&sku["id"]));
        let app = id_text(&v["application_id"]).or_else(|| id_text(&sku["application_id"]));
        let picture = &v["store_listing"]["thumbnail"];
        let picture = app.zip(id_text(&picture["id"])).map(|(app, id)| {
            let kind = picture["mime_type"].as_str().and_then(|m| m.strip_prefix("image/")).filter(|k| k.bytes().all(|b| b.is_ascii_lowercase()) && !k.is_empty()).unwrap_or("png");
            format!("https://cdn.discordapp.com/app-assets/{app}/store/{id}.{kind}?size=600")
        });
        Some(Gift {
            name: id_text(&sku["name"]).or_else(|| id_text(&plan["name"])).unwrap_or(crate::i18n::tr("A gift")).to_string(),
            picture,
            giver: serde_json::from_value(v["user"].clone()).ok().filter(|u: &User| u.id != Id(0)),
            subscription: plan.is_object() || id_text(&v["subscription_plan_id"]).is_some(),
            plan: every.map(|every| Plan { every, count: plan["interval_count"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(1) }),
            tier: match sku_id {
                Some("978380684370378762") => Some(Tier::Basic),
                Some("521846918637420545") => Some(Tier::Classic),
                Some("521847234246082599") => Some(Tier::Nitro),
                _ => None,
            },
            uses: count("uses").unwrap_or(0),
            max_uses: count("max_uses").unwrap_or(1),
            expires_at: v["expires_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp()),
            redeemed: v["redeemed"].as_bool().unwrap_or(false),
            style: v["gift_style"].as_u64().and_then(|s| u8::try_from(s).ok()).filter(|s| *s > 0),
            flags: v["flags"].as_u64().unwrap_or(0),
            promotion: v["promotion"].is_object(),
            collectible: app == Some(COLLECTIBLES),
        })
    }

    /// Every copy of it is taken.
    pub fn claimed(&self) -> bool {
        self.uses >= self.max_uses
    }

    pub fn expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|at| at < now)
    }

    fn for_giver(&self) -> bool {
        self.flags & NOT_FOR_GIVER == 0
    }

    /// "1 month", "2 years".
    pub fn lasts(&self) -> Option<String> {
        let p = self.plan?;
        let (one, many) = match p.every {
            Every::Month => ("1 month", "{n} months"),
            Every::Year => ("1 year", "{n} years"),
            Every::Day => ("1 day", "{n} days"),
        };
        Some(if p.count == 1 { crate::i18n::tr(one).to_string() } else { crate::i18n::trf(many, &[("n", &p.count)]) })
    }
}

/// Where a gift stands.
#[derive(Clone, Debug)]
pub enum State {
    /// Being looked up, or waiting for its turn.
    Resolving,
    Found(Box<Gift>),
    /// Discord knows no such gift (any more).
    Gone,
    /// Discord gave no usable answer.
    Unanswered,
}

/// Discord's answer to a request about a gift: the status and body, or why
/// there is none.
pub type Answer = Result<(u16, Value), String>;

// ---- the card's words --------------------------------------------------------------

/// A run of a sentence.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Plain(String),
    Strong(String),
    /// "Verify your account": opens Settings > My Account.
    Verify(String),
}

/// `template` in RustCord's language, with `strong`'s values as their own runs.
fn sentence(template: &str, strong: &[(&str, String)], plain: &[(&str, String)]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let add = |s: &str, parts: &mut Vec<Part>| match parts.last_mut() {
        Some(Part::Plain(p)) => p.push_str(s),
        _ => parts.push(Part::Plain(s.to_string())),
    };
    for piece in crate::i18n::pieces(template) {
        match piece {
            crate::i18n::Piece::Text(s) => add(s, &mut parts),
            crate::i18n::Piece::Value(name) => match strong.iter().find(|(k, _)| *k == name) {
                Some((_, v)) => parts.push(Part::Strong(v.clone())),
                None => add(plain.iter().find(|(k, _)| *k == name).map_or("", |(_, v)| v), &mut parts),
            },
        }
    }
    parts
}

fn plain(english: &str) -> Vec<Part> {
    vec![Part::Plain(crate::i18n::tr(english).to_string())]
}

/// What the card's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Nothing: it is only there, dimmed.
    Off,
    /// The window that opens the gift.
    Open,
    /// Settings > Gift Inventory.
    Inventory,
    /// discord.com's page for the promotion.
    Promotion,
    /// Look it up again.
    Retry,
    /// "Gift Back": the checkout for a gift of your own.
    Back,
}

/// Whether a gift's card offers "Gift Back": the person this DM is with sent
/// it, and it isn't a promotion's. (One still being looked up has no button.)
pub fn gift_back(from: &User, me: Option<Id>, dm_with: Option<Id>, blocked: bool, state: &State) -> bool {
    let known = match state {
        State::Resolving => false,
        State::Found(g) => !g.promotion,
        State::Gone | State::Unanswered => true,
    };
    known && !blocked && !from.bot && dm_with == Some(from.id) && me != Some(from.id)
}

/// What a gift's card says.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub title: String,
    pub body: Vec<Part>,
    pub label: String,
    pub press: Press,
    /// Under the button's row, on the right: copies left, when it expires.
    pub notes: Vec<String>,
}

/// You, as far as a gift is concerned.
#[derive(Clone, Debug, Default)]
pub struct Viewer {
    pub id: Option<Id>,
    pub name: String,
    pub verified: bool,
    /// You have a Nitro subscription.
    pub nitro: bool,
}

/// The card for `state` under message `m` (`None`: the skeleton).
/// `giver`: the gift's giver as Discord tags them.
pub fn card(state: &State, m: &Message, me: &Viewer, giver: Option<String>, now: i64) -> Option<Card> {
    let tr = |s: &str| crate::i18n::tr(s).to_string();
    let g = match state {
        State::Resolving => return None,
        State::Unanswered => {
            return Some(Card {
                title: tr("Couldn't check this gift"),
                body: plain("Discord didn't answer. Try again in a moment."),
                label: tr("Try Again"),
                press: Press::Retry,
                notes: Vec::new(),
            })
        }
        State::Found(g) if !g.expired(now) => g,
        State::Found(_) | State::Gone => {
            let (title, body, label, press) = if me.id == Some(m.author.id) {
                ("You sent a gift, but...", "This gift link is no longer active. Don't worry—if the item is still in your inventory, you can create a new link to send again.", "Gift Inventory", Press::Inventory)
            } else {
                ("You received a gift, but...", "This gift link is no longer active. Don't worry—if the item is still in the sender's inventory, the sender can create a new link to send again.", "Accept", Press::Off)
            };
            return Some(Card { title: tr(title), body: plain(body), label: tr(label), press, notes: Vec::new() });
        }
    };
    if g.promotion {
        return Some(Card {
            title: tr("You got a promotion code!"),
            body: plain("This gift link is a promotion code. Click the button below to claim it."),
            label: tr("Claim"),
            press: Press::Promotion,
            notes: Vec::new(),
        });
    }
    let yours = me.id.is_some() && g.giver.as_ref().map(|u| u.id) == me.id;
    let with_note = m.kind == CUSTOM_GIFT;
    let title = match (with_note && !yours, g.subscription, yours) {
        (true, ..) => crate::i18n::trf("{recipientDisplayName}, you have a gift!", &[("recipientDisplayName", &me.name)]),
        (_, true, true) => tr("You gifted a subscription!"),
        (_, true, false) => tr("You've been gifted a subscription!"),
        (_, false, true) => tr("You sent a gift!"),
        (_, false, false) => tr("A wild gift appears!"),
    };
    let off = g.redeemed || g.claimed() || (yours && !g.for_giver()) || (g.flags & NOT_WITH_NITRO != 0 && me.nitro) || !me.verified;
    let label = if g.redeemed {
        "Claimed"
    } else if g.style.is_some() {
        "Open Gift"
    } else {
        "Accept"
    };
    let mut notes = Vec::new();
    if g.max_uses > 1 {
        let left: &dyn std::fmt::Display = &g.max_uses.saturating_sub(g.uses);
        let args = [("remaining", left), ("total", &g.max_uses as &dyn std::fmt::Display)];
        notes.push(crate::i18n::trf(if g.subscription { "{remaining} of {total} subscriptions left" } else { "{remaining} of {total} copies left" }, &args));
    }
    if let Some(at) = g.expires_at.filter(|_| !g.redeemed && !g.claimed()) {
        let hours = (at - now) / 3600;
        notes.push(if hours == 1 { tr("Expires in 1 hour") } else { crate::i18n::trf("Expires in {hours} hours", &[("hours", &hours)]) });
    }
    Some(Card { title, body: body(g, me, yours, with_note, giver), label: tr(label), press: if off { Press::Off } else { Press::Open }, notes })
}

fn body(g: &Gift, me: &Viewer, yours: bool, with_note: bool, giver: Option<String>) -> Vec<Part> {
    // (The box says it all: what's in it shows once it is opened.)
    if with_note && !yours && !g.redeemed {
        return Vec::new();
    }
    if g.redeemed {
        return plain("Looks like you already claimed this gift.");
    }
    if g.claimed() {
        return plain("Hmm, it seems someone already claimed this gift.");
    }
    if !me.verified {
        return crate::i18n::pieces("{link} before claiming this gift.")
            .into_iter()
            .map(|p| match p {
                crate::i18n::Piece::Text(s) => Part::Plain(s.to_string()),
                crate::i18n::Piece::Value(_) => Part::Verify(crate::i18n::tr("Verify your account").to_string()),
            })
            .collect();
    }
    let sku = ("skuName", g.name.clone());
    if yours {
        return if g.for_giver() { plain("If you want to claim this gift for yourself, go right ahead. We won't judge :)") } else { sentence("Thanks for giving the gift of {skuName}.", &[], &[sku]) };
    }
    if g.flags & NOT_WITH_NITRO != 0 {
        return plain("This gift cannot be redeemed with an existing subscription.");
    }
    if g.max_uses > 1 {
        let n = ("maxUses", g.max_uses.to_string());
        return match (giver, g.subscription) {
            (Some(u), true) => sentence("{username} is giving away {maxUses} subscriptions to {skuName}. Claim your gift before they're gone! Wahoooo!!!", &[("username", u)], &[n, sku]),
            (Some(u), false) => sentence("{username} is giving away {maxUses} copies of {skuName}. Claim your gift before they're gone!", &[("username", u)], &[n, sku]),
            (None, true) => sentence("{maxUses} copies of {skuName} are up for grabs! Claim your gift before they're gone! Wahoooo!!!", &[], &[n, sku]),
            (None, false) => sentence("{maxUses} copies of {skuName} are up for grabs! Claim your gift before they're gone!", &[], &[n, sku]),
        };
    }
    match (giver, g.lasts()) {
        (Some(u), Some(d)) => sentence("{username} has gifted you {skuName} for {duration}!", &[("username", u), ("duration", d)], &[sku]),
        (None, Some(d)) => sentence("You've been gifted {skuName} for {duration}!", &[("duration", d)], &[sku]),
        // A subscription of a length RustCord doesn't know, or something from the Shop: its name.
        (Some(u), None) if g.subscription || g.collectible => sentence("{username} has gifted you {skuName}!", &[("username", u)], &[sku]),
        (None, None) if g.subscription || g.collectible => sentence("You've been gifted {skuName}!", &[], &[sku]),
        (Some(u), None) => sentence("{username} has gifted you a game. Accept the gift to add it to your library.", &[("username", u)], &[]),
        (None, None) => plain("You've been gifted a game. Accept the gift to add it to your library."),
    }
}

// ---- the window that opens a gift -----------------------------------------------------

/// Where the window is (web's GiftCodeModal steps).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The box, still closed.
    Box,
    Confirm,
    Done,
    Failed,
}

/// The window opened from a gift's card.
#[derive(Clone, Debug, Default)]
pub struct Window {
    pub code: String,
    pub channel: Option<Id>,
    /// The giver's note (a gift message's text).
    pub note: Option<String>,
    /// What bursts out of the box, and the sound with it.
    pub emoji: Option<discord::model::ReactionEmoji>,
    pub sound: Option<Id>,
    /// When it was opened, and when the box was.
    pub since: f64,
    pub unboxed: Option<f64>,
    pub claimed: bool,
    pub failed: Option<String>,
}

impl Window {
    /// It comes in a box: with a note, or in a style of its own.
    pub fn boxed(&self, g: &Gift) -> bool {
        self.note.is_some() || g.style.is_some()
    }

    pub fn step(&self, g: &Gift, claiming: bool) -> Step {
        if self.failed.is_some() {
            Step::Failed
        } else if self.claimed {
            Step::Done
        } else if self.boxed(g) && self.unboxed.is_none() && !claiming {
            Step::Box
        } else {
            Step::Confirm
        }
    }
}

/// The window's words at a step: heading lines, text, button.
#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    pub heading: Vec<String>,
    pub body: Vec<Part>,
    pub button: String,
}

/// `me` and `giver` as display names.
pub fn words(step: Step, g: &Gift, w: &Window, me: &str, giver: Option<&str>) -> Words {
    use crate::i18n::{tr, trf};
    let someone = giver.unwrap_or(tr("Someone"));
    let sku = [("skuName", &g.name as &dyn std::fmt::Display)];
    match step {
        Step::Failed => Words { heading: vec![tr("Sad Trombone").to_string()], body: vec![Part::Plain(w.failed.clone().unwrap_or_default())], button: tr("Oh ok.").to_string() },
        Step::Box => Words {
            heading: vec![trf("To: {recipientDisplayName}", &[("recipientDisplayName", &me)]), trf("From: {sender}", &[("sender", &someone)])],
            body: Vec::new(),
            button: tr("Open gift").to_string(),
        },
        Step::Done => Words {
            heading: vec![if g.subscription { trf("You got {skuName}!", &sku) } else { tr("Noice!").to_string() }],
            body: vec![Part::Plain(thanks(g))],
            button: tr("Sweet!").to_string(),
        },
        Step::Confirm => {
            let boxed = w.boxed(g);
            let heading = match (boxed, g.lasts()) {
                (true, Some(d)) => trf("{sender} has gifted you {skuName} for {duration}!", &[("sender", &someone), ("skuName", &g.name), ("duration", &d)]),
                (true, None) => trf("{sender} has sent you a gift!", &[("sender", &someone)]),
                (false, _) if g.subscription => trf("You've been gifted {skuName}", &sku),
                (false, _) => tr("Accept this gift?").to_string(),
            };
            let body = match (boxed, g.lasts()) {
                (true, _) => Vec::new(),
                (false, Some(d)) => sentence("Once you accept you will have {skuName} for {duration}.", &[("duration", d)], &[("skuName", g.name.clone())]),
                (false, None) => vec![Part::Plain(trf("Once you accept, {skuName} will be yours FOR-EV-ERRRRRR!", &sku))],
            };
            let button = match (boxed, g.subscription) {
                (true, _) => "Woo! Accept Gift",
                (false, true) => "I accept",
                (false, false) => "Heck Yeah! Add to Library",
            };
            Words { heading: vec![heading], body, button: tr(button).to_string() }
        }
    }
}

/// What the window says once the gift is yours.
fn thanks(g: &Gift) -> String {
    use crate::i18n::{tr, trf};
    match (g.tier, g.lasts()) {
        (Some(Tier::Nitro), Some(d)) => trf("Thanks to another generous human, you now have access to enhanced chat perks and Server Boosts for {duration}.", &[("duration", &d)]),
        (Some(Tier::Classic), Some(d)) => trf("Thanks to another generous human, you now have access to enhanced chat perks for {duration}.", &[("duration", &d)]),
        _ if g.subscription || g.collectible => tr("Go forth and enjoy your gift!").to_string(),
        _ => trf("{skuName} is now available in your library. Go forth and play!", &[("skuName", &g.name)]),
    }
}

/// Why a gift couldn't be claimed, in Discord's words (web's `D`, module
/// 45938); its own message for anything else it said.
pub fn refusal(status: u16, code: Option<u64>, message: Option<&str>, classic: bool) -> String {
    use crate::i18n::{tr, trf};
    if status == 429 {
        return tr("Too fast! Wait a bit and try again.").to_string();
    }
    let known = match code {
        Some(refused::YOUR_OWN | refused::YOUR_OWN_SUBSCRIPTION) => "You can't accept this gift. You need to give this gift to someone else.",
        Some(refused::EXHAUSTED) => "You couldn't claim this gift because someone else beat you to the punch. That's jazz baby!",
        Some(refused::OWNED) => "You couldn't claim this gift because you already have it.",
        Some(refused::UNKNOWN) => "Bummer! You couldn't claim this gift because it has been revoked.",
        Some(refused::INCOMPATIBLE) => {
            let plan = if classic { "Nitro Classic" } else { "Nitro" };
            return trf("Oops! You're unable to accept this gift because you're already subscribed to {planName}.", &[("planName", &plan)]);
        }
        Some(refused::MANAGED) => "Unfortunately, since you have an active subscription through an external provider, you cannot accept Nitro gifts.",
        Some(refused::INVOICE_OPEN) => "Unfortunately, you're unable to accept this gift because your subscription has an open invoice.",
        Some(refused::FRAUD) => "Sorry, seems like something's gone wrong and you can't use that code.",
        Some(refused::PAYMENT_SOURCE) => "Sorry, this payment source cannot be used for redemption",
        _ => {
            let general = tr("Something funky happened and we failed to secure the bag...try again?");
            return match message.filter(|m| !m.is_empty()) {
                Some(m) => format!("{general} ({m})"),
                None => general.to_string(),
            };
        }
    };
    tr(known).to_string()
}

// ---- looking gifts up ------------------------------------------------------------------

/// Between two lookups.
const APART: Duration = Duration::from_secs(1);
/// How long to hold lookups when Discord says "slow down" but not for how long.
const HOLD: Duration = Duration::from_secs(30);
/// Messages read at most before the reading is started over.
const MOST_PARSED: usize = 4096;

/// Tells a message from what it is after an edit, as far as its gifts go.
fn read_from(m: &Message) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    (&m.content, m.embeds.first().map(|e| &e.url), is_gift_message(m)).hash(&mut h);
    h.finish()
}

/// A message's gift codes, read once (again after an edit).
struct Parsed {
    /// What the codes were read from ([`read_from`]).
    from: u64,
    codes: Option<Rc<[String]>>,
}

/// Everything about gifts in messages: what is known, what waits to be
/// looked up, and the window that opens one.
#[derive(Default)]
pub struct Gifts {
    known: HashMap<String, State>,
    /// The gift being checked in Settings, independent of the open chats.
    pub checked: Option<String>,
    /// Waiting for their turn, with whether to ask for the subscription
    /// agreement too (as web does for gift messages and your own).
    queue: VecDeque<(String, bool)>,
    /// Asked, not answered yet.
    asked: Option<String>,
    not_before: Option<Instant>,
    parsed: RefCell<HashMap<Id, Parsed>>,
    watching: (Option<Id>, Option<Id>),
    /// Something arrived that may have changed the channels' messages.
    pub dirty: bool,
    /// Being claimed, and whether a captcha was solved for it already.
    pub claiming: HashMap<String, bool>,
    pub window: Option<Window>,
    /// A clicked link's gift, whose window opens once Discord has said what
    /// it is.
    opening: Option<String>,
}

impl Gifts {
    pub fn new() -> Self {
        Gifts { dirty: true, ..Default::default() }
    }

    pub fn state(&self, code: &str) -> &State {
        self.known.get(code).unwrap_or(&State::Resolving)
    }

    pub fn gift(&self, code: &str) -> Option<&Gift> {
        match self.known.get(code) {
            Some(State::Found(g)) => Some(g),
            _ => None,
        }
    }

    /// A message's gifts.
    pub fn of(&self, m: &Message) -> Option<Rc<[String]>> {
        let mut parsed = self.parsed.borrow_mut();
        let from = read_from(m);
        if let Some(p) = parsed.get(&m.id).filter(|p| p.from == from) {
            return p.codes.clone();
        }
        if parsed.len() >= MOST_PARSED {
            parsed.clear();
        }
        let codes = codes_of(m);
        let codes: Option<Rc<[String]>> = (!codes.is_empty()).then(|| codes.into());
        parsed.insert(m.id, Parsed { from, codes: codes.clone() });
        codes
    }

    pub fn check_code(&mut self, code: &str) {
        if code.is_empty() || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return;
        }
        self.checked = Some(code.to_owned());
        if matches!(self.known.get(code), Some(State::Unanswered)) {
            self.known.remove(code);
        }
        self.dirty = true;
    }

    /// A gift link was clicked: look it up, then open it.
    pub fn open_code(&mut self, code: &str) {
        self.check_code(code);
        self.opening = Some(code.to_owned());
    }

    /// The clicked gift, once it is known: its code to open, or why not.
    pub fn take_opening(&mut self) -> Option<Result<String, &'static str>> {
        let answer = match self.known.get(self.opening.as_deref()?) {
            Some(State::Found(_)) => Ok(()),
            Some(State::Gone) => Err("This gift link is no longer active."),
            Some(State::Unanswered) => Err("Couldn't check this gift"),
            Some(State::Resolving) | None => return None,
        };
        self.opening.take().map(|code| answer.map(|()| code))
    }

    /// Queue the gifts of these channels' loaded messages (`me` wrote some),
    /// when they or their messages changed; the ones of channels no longer
    /// open leave the queue.
    pub fn watch<'a>(&mut self, channels: (Option<Id>, Option<Id>), me: Option<Id>, messages: impl Iterator<Item = &'a Message>) {
        if !self.dirty && channels == self.watching {
            return;
        }
        self.dirty = false;
        self.watching = channels;
        let mut wanted: VecDeque<(String, bool)> = VecDeque::new();
        for m in messages {
            let Some(codes) = self.of(m) else { continue };
            for code in codes.iter() {
                let known = self.known.contains_key(code) || self.asked.as_ref() == Some(code);
                if !known && !wanted.iter().any(|(c, _)| c == code) {
                    wanted.push_back((code.clone(), m.kind == CUSTOM_GIFT || me == Some(m.author.id)));
                }
            }
        }
        // The newest first: those are the ones on screen.
        if let Some(code) = &self.checked {
            if !self.known.contains_key(code) && self.asked.as_ref() != Some(code) {
                wanted.retain(|(c, _)| c != code);
                wanted.push_back((code.clone(), true));
            }
        }
        self.queue = wanted.into_iter().rev().collect();
    }

    /// The lookup to send now, if it is time for one, and when to ask again
    /// while others wait.
    pub fn due(&mut self, now: Instant) -> (Option<(String, bool)>, Option<Duration>) {
        if self.asked.is_some() || self.queue.is_empty() {
            return (None, None);
        }
        if let Some(wait) = self.not_before.and_then(|t| t.checked_duration_since(now)).filter(|w| !w.is_zero()) {
            return (None, Some(wait));
        }
        let next = self.queue.pop_front();
        self.asked = next.as_ref().map(|(code, _)| code.clone());
        self.not_before = Some(now + APART);
        (next, None)
    }

    /// Discord's answer to a lookup.
    pub fn looked_up(&mut self, code: &str, answer: Answer, now: Instant) {
        if self.asked.as_deref() == Some(code) {
            self.asked = None;
        }
        let state = match answer {
            Ok((200..=299, body)) => Gift::from_json(&body).map_or(State::Unanswered, |g| State::Found(Box::new(g))),
            Ok((429, body)) => {
                // Not this gift's fault: it is asked for again after the wait.
                let wait = body["retry_after"].as_f64().filter(|s| s.is_finite() && *s >= 0.0).map_or(HOLD, |s| Duration::from_secs_f64(s.min(3600.0)));
                self.not_before = Some(now + wait.max(APART));
                self.queue.push_front((code.to_string(), self.checked.as_deref() == Some(code)));
                return;
            }
            Ok((400..=499, _)) => State::Gone,
            Ok(_) | Err(_) => State::Unanswered,
        };
        // (Nothing to hide a claim behind: one made meanwhile stays.)
        if let (State::Found(new), Some(State::Found(old))) = (&state, self.known.get(code)) {
            if old.redeemed && !new.redeemed {
                return;
            }
        }
        self.known.insert(code.to_string(), state);
    }

    /// "Try Again" on a gift Discord gave no answer for.
    pub fn retry(&mut self, code: &str) {
        if matches!(self.known.get(code), Some(State::Unanswered)) {
            self.known.remove(code);
            self.queue.push_front((code.to_string(), false));
        }
    }

    /// GIFT_CODE_UPDATE: someone claimed a copy.
    pub fn uses_changed(&mut self, d: &Value) {
        let (Some(code), Some(uses)) = (d["code"].as_str(), d["uses"].as_u64()) else { return };
        if let Some(State::Found(g)) = self.known.get_mut(code) {
            g.uses = g.uses.max(u32::try_from(uses).unwrap_or(u32::MAX));
        }
    }

    /// Discord's answer to claiming a gift: whether it's yours, else why not.
    /// (A captcha is the caller's to ask for first.)
    pub fn claimed(&mut self, code: &str, answer: Answer, classic: bool) -> Result<(), String> {
        self.claiming.remove(code);
        let result = match &answer {
            Ok((200..=299, _)) => {
                if let Some(State::Found(g)) = self.known.get_mut(code) {
                    g.redeemed = true;
                    g.uses += 1;
                }
                Ok(())
            }
            Ok((status, body)) => {
                let why = body["code"].as_u64();
                match (why, self.known.get_mut(code)) {
                    (Some(refused::UNKNOWN), Some(state)) => *state = State::Gone,
                    (Some(refused::EXHAUSTED), Some(State::Found(g))) => g.uses = g.max_uses,
                    _ => {}
                }
                Err(refusal(*status, why, body["message"].as_str(), classic))
            }
            Err(e) => Err(crate::i18n::trf("Couldn't reach Discord ({e}). Nothing was claimed as far as RustCord knows.", &[("e", e)])),
        };
        if let Some(w) = self.window.as_mut().filter(|w| w.code == code) {
            match &result {
                Ok(()) => w.claimed = true,
                Err(e) => w.failed = Some(e.clone()),
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use discord::model::Embed;
    use serde_json::json;

    const ME: Id = Id(1);
    const GIVER: Id = Id(2);

    fn nitro(extra: Value) -> Value {
        let mut v = json!({
            "code": "ABCD2345EFGH6789", "sku_id": "521847234246082599", "application_id": "521842831262875670",
            "uses": 0, "max_uses": 1, "expires_at": null, "redeemed": false,
            "user": { "id": GIVER.to_string(), "username": "ferris", "global_name": "Ferris" },
            "store_listing": { "sku": { "id": "521847234246082599", "name": "Nitro" }, "thumbnail": { "id": "77", "mime_type": "image/png" } },
            "subscription_plan": { "id": "511651880837840896", "name": "Nitro Monthly", "interval": 1, "interval_count": 1 },
        });
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        v
    }

    fn gift(extra: Value) -> Gift {
        Gift::from_json(&nitro(extra)).expect("a gift")
    }

    fn message(kind: u8, author: Id, content: &str) -> Message {
        Message { id: Id(9), kind, content: content.into(), author: User { id: author, username: "ferris".into(), ..Default::default() }, ..Default::default() }
    }

    fn gift_message(url: &str) -> Message {
        let mut m = message(CUSTOM_GIFT, GIVER, "Youre awesome");
        m.embeds = vec![Embed { kind: Some("gift".into()), url: Some(url.into()), ..Default::default() }];
        m
    }

    fn me() -> Viewer {
        Viewer { id: Some(ME), name: "Clippy".into(), verified: true, nitro: false }
    }

    fn shown(g: Gift, m: &Message, me: &Viewer) -> Card {
        let giver = g.giver.as_ref().map(|u| u.username.clone());
        card(&State::Found(Box::new(g)), m, me, giver, 1_000_000).expect("a card")
    }

    fn text(parts: &[Part]) -> String {
        parts
            .iter()
            .map(|p| match p {
                Part::Plain(s) => s.clone(),
                Part::Strong(s) => format!("**{s}**"),
                Part::Verify(s) => format!("[{s}]"),
            })
            .collect()
    }

    #[test]
    fn a_friends_gift_in_a_dm_can_be_answered_with_one() {
        let friend = message(0, Id(7), "").author;
        let offer = |me, with, blocked, state: &State| gift_back(&friend, me, with, blocked, state);
        let (me, with) = (Some(Id(1)), Some(Id(7)));
        assert!(offer(me, with, false, &State::Gone));
        // Not while it loads, in a server or group, from someone blocked, or your own.
        assert!(!offer(me, with, false, &State::Resolving));
        assert!(!offer(me, None, false, &State::Gone) && !offer(me, with, true, &State::Gone) && !offer(with, with, false, &State::Gone));
        let mut bot = friend.clone();
        bot.bot = true;
        assert!(!gift_back(&bot, me, with, false, &State::Gone));
    }

    #[test]
    fn a_clicked_gift_opens_once_discord_has_answered() {
        let mut gifts = Gifts::new();
        gifts.open_code("abc");
        gifts.watch((None, None), None, std::iter::empty());
        assert_eq!(gifts.due(Instant::now()).0.map(|(c, _)| c).as_deref(), Some("abc"));
        assert_eq!(gifts.take_opening(), None);
        gifts.looked_up("abc", Ok((404, Value::Null)), Instant::now());
        assert_eq!(gifts.take_opening(), Some(Err("This gift link is no longer active.")));
        assert_eq!(gifts.take_opening(), None);
    }

    #[test]
    fn finds_gift_links_where_discord_does() {
        let one = |t: &str| gift_codes(t).join(",");
        assert_eq!(one("https://discord.gift/ABCDefgh2345"), "ABCDefgh2345");
        assert_eq!(one("discord.gift/abc"), "abc", "at the start");
        assert_eq!(one("here you go: discord.gift/abc enjoy"), "abc", "after a space");
        assert_eq!(one("HTTPS://DISCORD.GIFT/AbC"), "AbC", "any case, the code's own kept");
        assert_eq!(one("https://discord.com/gifts/WUMP-USWU-MPUS"), "WUMPUSWUMPUS", "dashes go");
        assert_eq!(one("(https://discordapp.com/gifts/x1)"), "x1");
        assert_eq!(one("https://promos.discord.gg/p1"), "p1");
        assert_eq!(one("https://discord.com/billing/promotions/p2"), "p2");
        assert_eq!(one("https://discord.com/billing/promotions?code=p3"), "p3");
        assert_eq!(one("https://promos.discord.gg/?code=p4"), "p4");
    }

    #[test]
    fn leaves_other_links_alone() {
        for t in ["", "a gift", "notdiscord.gift/abc", "x\ndiscord.gift/abc", "https://discord.gg/abc", "https://discord.gift/", "https://discord.com/giftsabc", "https://evil.com/discord.gift/abc", "ディスコード discord.gif"] {
            assert_eq!(gift_codes(t), Vec::<String>::new(), "{t}");
        }
    }

    #[test]
    fn three_gifts_at_most_and_no_repeats() {
        assert_eq!(gift_codes("https://discord.gift/a https://discord.gift/b https://discord.gift/a https://discord.gift/c https://discord.gift/d"), ["a", "b", "c"]);
        assert_eq!(gift_codes("🎁 https://discord.gift/é https://discord.gift/ok🎁"), ["ok"], "other scripts around it");
    }

    #[test]
    fn a_gift_message_names_its_code_in_the_embed() {
        let m = gift_message("https://discord.gift/box1");
        assert!(is_gift_message(&m));
        assert_eq!(codes_of(&m), ["box1"]);
        // The same embed on an ordinary message is only decoration.
        let mut fake = m.clone();
        fake.kind = 0;
        assert!(!is_gift_message(&fake) && codes_of(&fake).is_empty());
    }

    #[test]
    fn reads_what_discord_answers() {
        let g = gift(json!({ "gift_style": 5, "flags": 4, "expires_at": "2026-12-26T00:00:00+00:00" }));
        assert_eq!((g.name.as_str(), g.tier, g.lasts().as_deref()), ("Nitro", Some(Tier::Nitro), Some("1 month")));
        assert_eq!(g.picture.as_deref(), Some("https://cdn.discordapp.com/app-assets/521842831262875670/store/77.png?size=600"));
        assert_eq!((g.style, g.for_giver(), g.expires_at), (Some(5), false, Some(1_798_243_200)));
        assert_eq!(gift(json!({ "subscription_plan": { "id": "1", "interval": 2, "interval_count": 2 } })).lasts().as_deref(), Some("2 years"));
        // Anything but a gift is not one, and what's missing isn't made up.
        assert!(Gift::from_json(&json!({ "message": "Unknown Gift Code", "code": 10038 })).is_none());
        let bare = Gift::from_json(&json!({ "code": "x" })).expect("only a code");
        assert_eq!((bare.max_uses, bare.subscription, bare.giver.is_none(), bare.picture), (1, false, true, None));
    }

    #[test]
    fn a_nitro_link_reads_as_on_discord() {
        let m = message(0, GIVER, "https://discord.gift/ABCD2345EFGH6789");
        let c = shown(gift(json!({})), &m, &me());
        assert_eq!(c.title, "You've been gifted a subscription!");
        assert_eq!(text(&c.body), "**ferris** has gifted you Nitro for **1 month**!");
        assert_eq!((c.label.as_str(), c.press), ("Accept", Press::Open));
        assert!(c.notes.is_empty());
    }

    #[test]
    fn a_gift_message_keeps_its_secret_until_opened() {
        let m = gift_message("https://discord.gift/ABCD2345EFGH6789");
        let c = shown(gift(json!({ "gift_style": 4 })), &m, &me());
        assert_eq!((c.title.as_str(), c.body.len(), c.label.as_str(), c.press), ("Clippy, you have a gift!", 0, "Open Gift", Press::Open));
        let c = shown(gift(json!({ "gift_style": 4, "redeemed": true, "uses": 1 })), &m, &me());
        assert_eq!((text(&c.body).as_str(), c.label.as_str(), c.press), ("Looks like you already claimed this gift.", "Claimed", Press::Off));
    }

    #[test]
    fn your_own_gift() {
        let mine = json!({ "user": { "id": ME.to_string(), "username": "clippy" } });
        let m = message(0, ME, "https://discord.gift/x");
        let c = shown(gift(mine.clone()), &m, &me());
        assert_eq!((c.title.as_str(), c.press), ("You gifted a subscription!", Press::Open));
        assert_eq!(text(&c.body), "If you want to claim this gift for yourself, go right ahead. We won't judge :)");
        let mut strict = mine;
        strict["flags"] = json!(4);
        let c = shown(gift(strict), &m, &me());
        assert_eq!((text(&c.body).as_str(), c.press), ("Thanks for giving the gift of Nitro.", Press::Off));
    }

    #[test]
    fn what_stops_you_from_claiming() {
        let m = message(0, GIVER, "https://discord.gift/x");
        let c = shown(gift(json!({ "uses": 1 })), &m, &me());
        assert_eq!((text(&c.body).as_str(), c.press), ("Hmm, it seems someone already claimed this gift.", Press::Off));
        let c = shown(gift(json!({})), &m, &Viewer { verified: false, ..me() });
        assert_eq!((text(&c.body).as_str(), c.press), ("[Verify your account] before claiming this gift.", Press::Off));
        // Flag 2: fine without Nitro, not with it.
        assert_eq!(shown(gift(json!({ "flags": 2 })), &m, &me()).press, Press::Open);
        assert_eq!(shown(gift(json!({ "flags": 2 })), &m, &Viewer { nitro: true, ..me() }).press, Press::Off);
    }

    #[test]
    fn a_giveaway_counts_down() {
        let m = message(0, GIVER, "https://discord.gift/x");
        let at = chrono::DateTime::from_timestamp(1_000_000 + 47 * 3600 + 60, 0).expect("a time").to_rfc3339();
        let c = shown(gift(json!({ "uses": 3, "max_uses": 10, "expires_at": at })), &m, &me());
        assert_eq!(text(&c.body), "**ferris** is giving away 10 subscriptions to Nitro. Claim your gift before they're gone! Wahoooo!!!");
        assert_eq!(c.notes, ["7 of 10 subscriptions left", "Expires in 47 hours"]);
    }

    #[test]
    fn a_dead_link_says_so() {
        let from_them = message(0, GIVER, "https://discord.gift/x");
        let c = card(&State::Gone, &from_them, &me(), None, 0).expect("a card");
        assert_eq!((c.title.as_str(), c.label.as_str(), c.press), ("You received a gift, but...", "Accept", Press::Off));
        let c = card(&State::Gone, &message(0, ME, ""), &me(), None, 0).expect("a card");
        assert_eq!((c.title.as_str(), c.press), ("You sent a gift, but...", Press::Inventory));
        // One that ran out while it was on screen.
        let old = State::Found(Box::new(gift(json!({ "expires_at": "2020-01-01T00:00:00+00:00" }))));
        assert_eq!(card(&old, &from_them, &me(), None, 1_798_243_200).expect("a card").press, Press::Off);
        // No answer is not a dead gift.
        let c = card(&State::Unanswered, &from_them, &me(), None, 0).expect("a card");
        assert_eq!((c.title.as_str(), c.press), ("Couldn't check this gift", Press::Retry));
        assert!(card(&State::Resolving, &from_them, &me(), None, 0).is_none());
    }

    #[test]
    fn the_window_opens_the_box_first() {
        let g = gift(json!({ "gift_style": 4 }));
        let mut w = Window { note: Some("Youre awesome".into()), ..Default::default() };
        assert_eq!(w.step(&g, false), Step::Box);
        let s = words(Step::Box, &g, &w, "Clippy", Some("Ferris"));
        assert_eq!((s.heading, s.button.as_str()), (vec!["To: Clippy".to_string(), "From: Ferris".to_string()], "Open gift"));
        w.unboxed = Some(1.0);
        assert_eq!(w.step(&g, false), Step::Confirm);
        let s = words(Step::Confirm, &g, &w, "Clippy", Some("Ferris"));
        assert_eq!((s.heading[0].as_str(), s.button.as_str()), ("Ferris has gifted you Nitro for 1 month!", "Woo! Accept Gift"));
        w.claimed = true;
        let s = words(w.step(&g, false), &g, &w, "Clippy", Some("Ferris"));
        assert_eq!((s.heading[0].as_str(), s.button.as_str()), ("You got Nitro!", "Sweet!"));
        assert_eq!(text(&s.body), "Thanks to another generous human, you now have access to enhanced chat perks and Server Boosts for 1 month.");
        w.failed = Some("no".into());
        assert_eq!(w.step(&g, false), Step::Failed);
    }

    #[test]
    fn a_plain_link_asks_before_claiming() {
        let g = gift(json!({}));
        let w = Window::default();
        assert_eq!(w.step(&g, false), Step::Confirm);
        let s = words(Step::Confirm, &g, &w, "Clippy", None);
        assert_eq!((s.heading[0].as_str(), text(&s.body).as_str(), s.button.as_str()), ("You've been gifted Nitro", "Once you accept you will have Nitro for **1 month**.", "I accept"));
    }

    #[test]
    fn checking_a_gift_in_settings_shares_the_lookup_queue() {
        let mut gifts = Gifts::new();
        let now = Instant::now();
        gifts.check_code("");
        assert_eq!(gifts.due(now), (None, None));
        gifts.check_code("abc");
        gifts.watch((Some(Id(1)), None), None, std::iter::empty());
        assert_eq!(gifts.due(now).0, Some(("abc".into(), true)));
        gifts.check_code("abc");
        gifts.looked_up("abc", Ok((429, json!({ "retry_after": 12.0 }))), now);
        gifts.watch((Some(Id(2)), None), None, std::iter::empty());
        assert_eq!(gifts.due(now + APART).0, None);
        assert_eq!(gifts.due(now + Duration::from_secs(12)).0, Some(("abc".into(), true)));
        gifts.looked_up("abc", Ok((404, json!({}))), now);
        assert_eq!(gifts.due(now + Duration::from_secs(30)), (None, None));
    }

    #[test]
    fn lookups_go_one_at_a_time_and_stop_when_told() {
        let mut gifts = Gifts::new();
        let list = [message(0, GIVER, "https://discord.gift/a"), Message { id: Id(10), ..message(0, ME, "https://discord.gift/b https://discord.gift/a") }];
        let here = (Some(Id(5)), None);
        gifts.watch(here, Some(ME), list.iter());
        let t0 = Instant::now();
        let (first, _) = gifts.due(t0);
        assert_eq!(first, Some(("b".to_string(), true)), "the newest first, your own with its agreement");
        assert_eq!(gifts.due(t0), (None, None), "one at a time");
        gifts.looked_up("b", Ok((404, json!({ "code": 10038 }))), t0);
        assert!(matches!(gifts.state("b"), State::Gone));
        let (none, wait) = gifts.due(t0);
        assert!(none.is_none() && wait.is_some_and(|w| w <= APART), "a second apart");
        let (next, _) = gifts.due(t0 + APART);
        assert_eq!(next, Some(("a".to_string(), false)));
        // "Slow down": the same gift again, after the wait, and it isn't called dead.
        gifts.looked_up("a", Ok((429, json!({ "retry_after": 12.0 }))), t0 + APART);
        assert!(matches!(gifts.state("a"), State::Resolving));
        assert_eq!(gifts.due(t0 + APART + Duration::from_secs(11)).0, None);
        assert_eq!(gifts.due(t0 + APART + Duration::from_secs(12)).0, Some(("a".to_string(), false)));
        gifts.looked_up("a", Err("offline".into()), t0);
        assert!(matches!(gifts.state("a"), State::Unanswered));
        // Known gifts aren't asked for again, until "Try Again".
        gifts.dirty = true;
        gifts.watch(here, Some(ME), list.iter());
        assert_eq!(gifts.due(t0 + Duration::from_secs(60)), (None, None));
        gifts.retry("a");
        assert_eq!(gifts.due(t0 + Duration::from_secs(60)).0, Some(("a".to_string(), false)));
    }

    #[test]
    fn claiming_marks_the_gift_and_the_window() {
        let mut gifts = Gifts::new();
        let now = Instant::now();
        gifts.looked_up("ABCD2345EFGH6789", Ok((200, nitro(json!({})))), now);
        gifts.window = Some(Window { code: "ABCD2345EFGH6789".into(), ..Default::default() });
        gifts.claiming.insert("ABCD2345EFGH6789".into(), false);
        assert_eq!(gifts.claimed("ABCD2345EFGH6789", Ok((200, json!({}))), false), Ok(()));
        assert!(gifts.claiming.is_empty());
        assert!(gifts.window.as_ref().is_some_and(|w| w.claimed && w.failed.is_none()));
        assert!(gifts.gift("ABCD2345EFGH6789").is_some_and(|g| g.redeemed && g.claimed()));
        // An answer that was on its way when it was claimed doesn't undo that.
        gifts.looked_up("ABCD2345EFGH6789", Ok((200, nitro(json!({})))), now);
        assert!(gifts.gift("ABCD2345EFGH6789").is_some_and(|g| g.redeemed));
    }

    #[test]
    fn a_refused_claim_says_why() {
        let mut gifts = Gifts::new();
        gifts.looked_up("ABCD2345EFGH6789", Ok((200, nitro(json!({})))), Instant::now());
        gifts.window = Some(Window { code: "ABCD2345EFGH6789".into(), ..Default::default() });
        let beaten = gifts.claimed("ABCD2345EFGH6789", Ok((400, json!({ "code": 50050, "message": "x" }))), false);
        assert_eq!(beaten.unwrap_err(), "You couldn't claim this gift because someone else beat you to the punch. That's jazz baby!");
        assert!(gifts.gift("ABCD2345EFGH6789").is_some_and(|g| g.claimed() && !g.redeemed));
        assert!(gifts.window.as_ref().is_some_and(|w| w.failed.is_some() && !w.claimed));
        assert_eq!(refusal(429, None, None, false), "Too fast! Wait a bit and try again.");
        assert_eq!(refusal(400, Some(100023), None, true), "Oops! You're unable to accept this gift because you're already subscribed to Nitro Classic.");
        assert!(refusal(500, None, Some("Internal"), false).ends_with("(Internal)"), "Discord's own words aren't lost");
        assert!(gifts.claimed("ABCD2345EFGH6789", Err("timed out".into()), false).unwrap_err().contains("timed out"));
    }

    #[test]
    fn someone_else_claiming_a_copy() {
        let mut gifts = Gifts::new();
        gifts.looked_up("ABCD2345EFGH6789", Ok((200, nitro(json!({ "max_uses": 5 })))), Instant::now());
        gifts.uses_changed(&json!({ "code": "ABCD2345EFGH6789", "uses": 3 }));
        gifts.uses_changed(&json!({ "code": "ABCD2345EFGH6789", "uses": 2 }));
        gifts.uses_changed(&json!({ "code": "other", "uses": 2 }));
        gifts.uses_changed(&json!({}));
        assert_eq!(gifts.gift("ABCD2345EFGH6789").map(|g| g.uses), Some(3));
    }
}
