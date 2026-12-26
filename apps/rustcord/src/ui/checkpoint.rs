//! Checkpoint 2026, Discord's yearly recap: your stats (or everyone's when
//! privacy settings leave you none), a character built from them, and the card
//! that shares both. Fetched only when you open it.

use std::collections::HashMap;

use discord::model::{OutgoingMessage, User};
use discord::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Key, Rect, RichText, Rounding, Sense, Stroke, Ui};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::checkpoint_traits::{self as traits, Piece};
use crate::app::RustCord;
use crate::i18n::{tr, trf};

/// Discord's experiment for the whole of Checkpoint 2026: its account menu
/// row and the cards. Discord switches it off when the recap ends.
pub(crate) const EXPERIMENT: &str = "2026-09-build-a-bear";
/// And the one for the button among the servers, shown until first opened.
const INTRO_EXPERIMENT: &str = "2026-11-checkpoint-intro";
/// Its dismissed-content flag (BUILD_A_BEAR_INTRO).
const INTRO_DISMISSED: usize = 875;

const GET: &str = "checkpoint:get";
const SAVE: &str = "checkpoint:save";
const SHARE: &str = "checkpoint:share:";
const DM: &str = "checkpoint:dm";
const MESSAGE: &str = "checkpoint:message";

/// `checkpoint_card_type`: what of it is shared.
const CARD_DEFAULT: u8 = 0;
const CARD_CHARACTER: u8 = 1;
const CARD_STATS: u8 = 2;

const WHITE: Color32 = Color32::WHITE;
const BACKGROUND: Color32 = Color32::from_rgb(13, 18, 34);
const INK: Color32 = Color32::from_rgb(20, 20, 24);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rarity {
    Default,
    Common,
    Rare,
    Epic,
    Ultra,
    Nitro,
}

impl Rarity {
    fn label(self) -> &'static str {
        match self {
            Self::Default => tr("Default"),
            Self::Common => tr("Common"),
            Self::Rare => tr("Rare"),
            Self::Epic => tr("Epic"),
            Self::Ultra => tr("Ultra"),
            Self::Nitro => tr("Nitro"),
        }
    }

    fn colour(self) -> Color32 {
        match self {
            Self::Default => Color32::from_rgb(0xff, 0xe0, 0x47),
            Self::Common => Color32::from_rgb(0x35, 0xed, 0x7e),
            Self::Rare => Color32::from_rgb(0xef, 0x30, 0x54),
            Self::Epic => Color32::from_rgb(0x7d, 0x53, 0xde),
            Self::Ultra => Color32::from_rgb(0xfc, 0x7a, 0x1e),
            Self::Nitro => Color32::from_rgb(0xab, 0xac, 0xb2),
        }
    }

    /// The percentile a stat must reach to earn it (`None`: not earned by one).
    fn threshold(self) -> Option<f64> {
        match self {
            Self::Common => Some(0.0),
            Self::Rare => Some(70.0),
            Self::Epic => Some(80.0),
            Self::Ultra => Some(95.0),
            Self::Default | Self::Nitro => None,
        }
    }
}

/// A part of the character, in the order of [`Character::parts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Base,
    Outfit,
    Colourway,
    Face,
    Hat,
    Shoes,
    Wearable,
    Aura,
}

impl Part {
    /// Finalize's tabs, in Discord's order.
    const TABS: [Part; 8] = [Part::Base, Part::Colourway, Part::Outfit, Part::Aura, Part::Wearable, Part::Shoes, Part::Hat, Part::Face];

    fn pieces(self) -> &'static [Piece] {
        match self {
            Self::Base => traits::BASE,
            Self::Outfit | Self::Colourway => traits::OUTFIT,
            Self::Face => traits::FACE,
            Self::Hat => traits::HAT,
            Self::Shoes => traits::SHOES,
            Self::Wearable => traits::WEARABLE,
            Self::Aura => traits::AURA,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Base => tr("Base"),
            Self::Outfit => tr("Outfit"),
            Self::Colourway => tr("Colorway"),
            Self::Face => tr("Expression"),
            Self::Hat => tr("Headwear"),
            Self::Shoes => tr("Shoes"),
            Self::Wearable => tr("Wearable"),
            Self::Aura => tr("Aura"),
        }
    }

    /// The toast when you try to leave with a locked choice on.
    fn blocked(self) -> &'static str {
        match self {
            Self::Face => tr("Please select a non-Nitro facial expression."),
            Self::Outfit | Self::Colourway | Self::Base => tr("Please select a non-Nitro outfit."),
            Self::Hat => tr("Please select non-Nitro headwear."),
            Self::Wearable => tr("Please select a non-Nitro wearable."),
            Self::Aura => tr("Please select a non-Nitro aura."),
            Self::Shoes => tr("Please select non-Nitro shoes."),
        }
    }
}

/// The character as Discord stores it (and as `POST /checkpoint/complete`
/// takes it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Character {
    pub base: u8,
    pub shoes: u8,
    pub outfit: u8,
    pub face: u8,
    pub hat: u8,
    pub wearable: u8,
    pub aura: u8,
}

impl Default for Character {
    fn default() -> Self {
        Self { base: 1, shoes: 0, outfit: 0, face: 1, hat: 0, wearable: 0, aura: 0 }
    }
}

impl Character {
    fn get(&self, part: Part) -> u8 {
        match part {
            Part::Base => self.base,
            Part::Outfit | Part::Colourway => self.outfit,
            Part::Face => self.face,
            Part::Hat => self.hat,
            Part::Shoes => self.shoes,
            Part::Wearable => self.wearable,
            Part::Aura => self.aura,
        }
    }

    fn set(&mut self, part: Part, id: u8) {
        *match part {
            Part::Base => &mut self.base,
            Part::Outfit | Part::Colourway => &mut self.outfit,
            Part::Face => &mut self.face,
            Part::Hat => &mut self.hat,
            Part::Shoes => &mut self.shoes,
            Part::Wearable => &mut self.wearable,
            Part::Aura => &mut self.aura,
        } = id;
    }

    /// Its pictures from back to front. Wings and tails go behind the body.
    fn layers(&self) -> Vec<&'static str> {
        use Part::*;
        let behind = matches!(self.wearable, 1 | 6 | 9 | 11 | 13);
        let order = if behind { [Wearable, Base, Outfit, Shoes, Face, Hat, Aura] } else { [Base, Outfit, Shoes, Wearable, Face, Hat, Aura] };
        order.iter().filter_map(|&part| piece(part, self.get(part)).map(|p| p.layer)).filter(|l| !l.is_empty()).collect()
    }

    /// Discord's card colour for this base (its PurchaseNotification colours).
    fn palette(&self) -> u8 {
        match self.base {
            1 | 7 | 13 => 1,
            3 | 4 | 15 => 2,
            6 | 9 | 11 => 3,
            5 | 12 => 4,
            2 | 10 => 5,
            8 | 14 => 6,
            _ => 0,
        }
    }
}

/// (primary, lighter) of a card colour.
fn palette(n: u8) -> (Color32, Color32) {
    let (a, b) = match n {
        2 => (0x7d53de, 0xcfc3eb),
        3 => (0xff4cd2, 0xe9bbe9),
        4 => (0x35ed7e, 0xb5dcb3),
        5 => (0xef3054, 0xf6afbc),
        6 => (0xffe047, 0xffe0b8),
        _ => (0x34e2f1, 0xa5e3e9),
    };
    let c = |v: u32| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
    (c(a), c(b))
}

fn piece(part: Part, id: u8) -> Option<&'static Piece> {
    part.pieces().iter().find(|p| p.id == id)
}

/// The outfit `id` is a colour of.
fn outfit_of(id: u8) -> u8 {
    traits::COLOURWAYS.iter().find(|c| c.0 == id).map_or(id, |c| c.1)
}

/// The choices a tab lists: (id, name).
fn choices(part: Part, picked: &Character) -> Vec<(u8, &'static str)> {
    match part {
        Part::Outfit => traits::OUTFIT.iter().filter(|p| p.id == outfit_of(p.id)).map(|p| (p.id, p.name)).collect(),
        Part::Colourway => {
            let base = outfit_of(picked.outfit);
            traits::COLOURWAYS.iter().filter(|c| c.1 == base).map(|c| (c.0, c.2)).collect()
        }
        _ => part.pieces().iter().map(|p| (p.id, p.name)).collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lock {
    Open,
    Locked,
    NitroLocked,
}

/// Whether a choice may be saved. A common one needs a stat at all; the
/// rarer ones a high enough percentile; what you saved before stays yours.
fn lock(part: Part, id: u8, stats: Option<&Stats>, nitro: bool, saved: Option<&Character>) -> Lock {
    if saved.is_some_and(|c| c.get(part) == id) {
        return Lock::Open;
    }
    match piece(part, id).and_then(|p| p.rarity) {
        // ("None" has no rarity and is always open.)
        None if id == 0 => Lock::Open,
        None => Lock::Locked,
        Some(Rarity::Default) => Lock::Open,
        Some(Rarity::Nitro) => {
            if nitro {
                Lock::Open
            } else {
                Lock::NitroLocked
            }
        }
        Some(rarity) => {
            let have = stats.and_then(|s| s.percentile(part));
            match (have, rarity.threshold()) {
                (Some(have), Some(need)) if have >= need => Lock::Open,
                _ => Lock::Locked,
            }
        }
    }
}

/// Discord's line under a choice.
fn explain(part: Part, id: u8, lock: Lock) -> Option<String> {
    let locked = lock == Lock::Locked;
    let Some(rarity) = piece(part, id).and_then(|p| p.rarity) else {
        if id != 0 {
            return None;
        }
        return Some(
            match part {
                Part::Outfit | Part::Colourway => tr("Doesn't equip any outfit."),
                Part::Hat => tr("Doesn't equip any headwear."),
                Part::Wearable => tr("Doesn't equip any wearable."),
                Part::Aura => tr("Doesn't equip any aura."),
                Part::Shoes => tr("Doesn't equip any shoes."),
                Part::Base | Part::Face => return None,
            }
            .to_string(),
        );
    };
    match rarity {
        Rarity::Default => return Some(tr("Included in your starter kit.").to_string()),
        Rarity::Nitro if lock == Lock::NitroLocked => return Some(tr("Reserved for Nitro members.").to_string()),
        Rarity::Nitro => return Some(tr("Exclusive to Nitro members (that’s you).").to_string()),
        _ => {}
    }
    let common = rarity == Rarity::Common;
    let text = match (part, common, locked) {
        (Part::Base, ..) => return None,
        (Part::Face, true, false) => tr("For everyone who hopped in voice."),
        (Part::Face, false, false) => tr("For the top {percent}% of yappers."),
        (Part::Face, true, true) => tr("Not earned this year. For everyone who hopped in voice."),
        (Part::Face, false, true) => tr("Not earned this year. For the top {percent}% of yappers."),
        (Part::Outfit | Part::Colourway, true, false) => tr("For everyone who popped off a message."),
        (Part::Outfit | Part::Colourway, false, false) => tr("For the top {percent}% of chatters."),
        (Part::Outfit | Part::Colourway, true, true) => tr("Not earned this year. For everyone who popped off a message."),
        (Part::Outfit | Part::Colourway, false, true) => tr("Not earned this year. For the top {percent}% of chatters."),
        (Part::Hat, true, false) => tr("For everyone who hit up their top server."),
        (Part::Hat, false, false) => tr("For the top {percent}% of server visitors across Discord."),
        (Part::Hat, true, true) => tr("Not earned this year. For everyone who hit up their top server."),
        (Part::Hat, false, true) => tr("Not earned this year. For the top {percent}% of server visitors across Discord."),
        (Part::Shoes, true, false) => tr("For everyone that dropped an emoji this year."),
        (Part::Shoes, false, false) => tr("For the top {percent}% of emoji droppers."),
        (Part::Shoes, true, true) => tr("Not earned this year. For everyone that dropped an emoji this year."),
        (Part::Shoes, false, true) => tr("Not earned this year. For the top {percent}% of emoji droppers."),
        (Part::Wearable, true, false) => tr("For everyone who played at least one game."),
        (Part::Wearable, false, false) => tr("For the top {percent}% of unique games played."),
        (Part::Wearable, true, true) => tr("Not earned this year. For everyone who played at least one game."),
        (Part::Wearable, false, true) => tr("Not earned this year. For the top {percent}% of unique games played."),
        (Part::Aura, true, false) => tr("For everyone who played at least one day."),
        (Part::Aura, false, false) => tr("For the top {percent}% of days played."),
        (Part::Aura, true, true) => tr("Not earned this year. For everyone who played at least one day."),
        (Part::Aura, false, true) => tr("Not earned this year. For the top {percent}% of days played."),
    };
    let top = 100.0 - rarity.threshold().unwrap_or(0.0);
    Some(text.replace("{percent}", &(top as u32).to_string()))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Stats {
    voice: Voice,
    messages: Messages,
    guilds: Guilds,
    emojis: Emojis,
    games: Games,
    sidekick: Option<Sidekick>,
    users: Vec<Friend>,
    power: Power,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Voice {
    total_voice_minutes: f64,
    total_voice_minutes_percentile: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Messages {
    num_messages_sent: f64,
    num_messages_sent_percentile: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Guilds {
    guilds: Vec<ServerStat>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Server {
    id: Id,
    name: String,
    icon: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct ServerStat {
    guild: Server,
    num_messages_sent: f64,
    num_voice_minutes: f64,
    num_days_interacted: f64,
    num_days_interacted_percentile: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Emojis {
    num_emojis_sent: f64,
    num_emojis_sent_percentile: Option<f64>,
    emojis: Vec<Emoji>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Emoji {
    id: Option<Id>,
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Games {
    total_games_played: f64,
    total_games_played_percentile: Option<f64>,
    games: Vec<GameStat>,
    total_days_played: f64,
    total_days_played_percentile: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Game {
    id: Id,
    name: String,
    icon_hash: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GameStat {
    game: Game,
    num_sessions: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Sidekick {
    user: User,
    num_messages_sent: f64,
    num_voice_minutes: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Friend {
    user: User,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Power {
    power_level: f64,
    power_level_percentile: f64,
}

impl Stats {
    /// The stat that earns a part's choices.
    fn percentile(&self, part: Part) -> Option<f64> {
        match part {
            Part::Face => self.voice.total_voice_minutes_percentile,
            Part::Outfit | Part::Colourway => self.messages.num_messages_sent_percentile,
            Part::Hat => self.guilds.guilds.first().and_then(|g| g.num_days_interacted_percentile),
            Part::Shoes => self.emojis.num_emojis_sent_percentile,
            Part::Wearable => self.games.total_games_played_percentile,
            Part::Aura => self.games.total_days_played_percentile,
            Part::Base => None,
        }
    }

    /// Whether you did any of `cat` this year.
    fn has(&self, cat: Cat) -> bool {
        match cat {
            Cat::Voice => self.voice.total_voice_minutes.round() > 0.0,
            Cat::Messages => self.messages.num_messages_sent.round() > 0.0,
            Cat::Servers => !self.guilds.guilds.is_empty(),
            Cat::Emoji => self.emojis.num_emojis_sent.round() > 0.0 && !self.emojis.emojis.is_empty(),
            Cat::Games => self.games.total_games_played.round() > 0.0 && !self.games.games.is_empty(),
            Cat::Days => self.games.total_days_played.round() > 0.0,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Global {
    voice: GlobalVoice,
    messages: GlobalMessages,
    guilds: GlobalGuilds,
    emojis: GlobalEmojis,
    games: GlobalGames,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalVoice {
    peak_hour_utc: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalMessages {
    num_words_sent: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalGuild {
    guild: Server,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalGuilds {
    guilds_by_members: Vec<GlobalGuild>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalEmoji {
    emoji: Emoji,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalEmojis {
    num_emojis_sent: f64,
    emojis: Vec<GlobalEmoji>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct GlobalGames {
    games_by_players: Vec<GameStat>,
    new_games_by_players: Vec<GameStat>,
    indie_games_by_players: Vec<GameStat>,
    games_by_stream_watch_minutes: Vec<GameStat>,
    num_users_played_every_day: f64,
}

/// `GET /checkpoint`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Recap {
    stats: Option<Stats>,
    global_stats: Global,
    character: Option<Character>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cat {
    Voice,
    Messages,
    Servers,
    Emoji,
    Games,
    Days,
}

impl Cat {
    const ALL: [Cat; 6] = [Cat::Voice, Cat::Messages, Cat::Servers, Cat::Emoji, Cat::Games, Cat::Days];

    /// The part of the character its stats earn.
    fn part(self) -> Part {
        match self {
            Cat::Voice => Part::Face,
            Cat::Messages => Part::Outfit,
            Cat::Servers => Part::Hat,
            Cat::Emoji => Part::Shoes,
            Cat::Games => Part::Wearable,
            Cat::Days => Part::Aura,
        }
    }

    /// The "none of that for you" screen before everyone's numbers.
    fn missing(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Cat::Voice => (tr("Voice minutes"), tr("While your mic was unplugged, here's what the rest of Discord was up to...")),
            Cat::Messages => (tr("Words sent"), tr("You were busy lurking, but others had a lot to say…")),
            Cat::Servers => (tr("Servers"), tr("Servers weren’t really your scene, but some were pretty popular...")),
            Cat::Emoji => (tr("Emoji used"), tr("You kept your reactions to yourself while others blew up the chat...")),
            Cat::Games => (tr("Games played"), tr("You weren’t keeping score, but other players were locked in...")),
            Cat::Days => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Introduction,
    Missing(Cat),
    Stats(Cat),
    TopServer,
    Pick(Cat),
    Squad,
    Sidekick,
    Finalize,
    Summary,
    Share,
}

impl Page {
    /// Which step it belongs to; also what is saved to come back to.
    fn stage(self) -> &'static str {
        match self {
            Page::Home => "idle",
            Page::Introduction => "introduction",
            Page::Missing(c) | Page::Stats(c) | Page::Pick(c) => match c {
                Cat::Voice => "face",
                Cat::Messages => "outfit",
                Cat::Servers => "headwear",
                Cat::Emoji => "shoes",
                Cat::Games => "wearable",
                Cat::Days => "aura",
            },
            Page::TopServer => "headwear",
            Page::Squad | Page::Sidekick => "assembled",
            Page::Finalize => "finalize",
            Page::Summary | Page::Share => "summary",
        }
    }
}

/// The steps along the bottom: (stage, name).
fn step_name(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "face" => tr("Voice"),
        "outfit" => tr("Messages"),
        "headwear" => tr("Servers"),
        "shoes" => tr("Emoji"),
        "wearable" => tr("Games"),
        "aura" => tr("Game Days"),
        "assembled" => tr("Friends"),
        "finalize" => tr("Finalize"),
        "summary" => tr("Summary"),
        _ => return None,
    })
}

/// The pages, in order, for your stats (or none of your own).
fn pages(stats: Option<&Stats>) -> Vec<Page> {
    let mut out = vec![Page::Home, Page::Introduction];
    for cat in Cat::ALL {
        if stats.is_some_and(|s| !s.has(cat)) && cat.missing().is_some() {
            out.push(Page::Missing(cat));
        }
        out.push(Page::Stats(cat));
        if cat == Cat::Servers && stats.is_some_and(|s| s.has(cat)) {
            out.push(Page::TopServer);
        }
        out.push(Page::Pick(cat));
    }
    if let Some(s) = stats {
        if s.sidekick.is_some() && !s.users.is_empty() {
            out.push(Page::Squad);
        }
        if s.sidekick.is_some() {
            out.push(Page::Sidekick);
        }
    }
    out.extend([Page::Finalize, Page::Summary]);
    if stats.is_some() {
        out.push(Page::Share);
    }
    out
}

/// Where it opens: the summary once your character is saved, else the step
/// you left at.
fn resume(pages: &[Page], saved: bool, stage: Option<&str>) -> Page {
    let stage = if saved { Some("summary") } else { stage };
    pages.iter().copied().find(|p| Some(p.stage()) == stage).unwrap_or(Page::Home)
}

/// "You're in the top N%", only for the upper half.
fn top_percent(percentile: Option<f64>) -> Option<u32> {
    percentile.filter(|p| *p >= 50.0).map(|p| (100.0 - p).ceil().max(1.0) as u32)
}

/// Discord's long compact number ("1.2 billion").
fn compact(n: f64) -> String {
    let units = [(1e12, "{n} trillion"), (1e9, "{n} billion"), (1e6, "{n} million"), (1e3, "{n} thousand")];
    match units.iter().find(|u| n >= u.0) {
        Some(&(size, words)) => {
            let v = n / size;
            let shown = if v < 10.0 { format!("{}", (v * 10.0).round() / 10.0) } else { format!("{}", v.round()) };
            trf(words, &[("n", &shown)])
        }
        None => format!("{}", n.round()),
    }
}

fn whole(n: f64) -> String {
    super::popups::group_digits(n.round().max(0.0) as u64)
}

/// "3h", "12m", or "0 minutes".
fn duration(minutes: f64) -> String {
    let m = minutes.round().max(0.0) as u64;
    match m {
        0 => trf("{n} minutes", &[("n", &0)]),
        1..=59 => trf("{n}m", &[("n", &m)]),
        _ => trf("{n}h", &[("n", &((m as f64 / 60.0).round() as u64))]),
    }
}

fn peak_hour(hour_utc: u32) -> Option<String> {
    let at = chrono::Utc::now().date_naive().and_hms_opt(hour_utc % 24, 0, 0)?.and_utc();
    Some(crate::dates::format(&at.with_timezone(&chrono::Local), crate::dates::Format::ClockTime))
}

/// What a card says (`checkpoint_data`, and the preview before sharing).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct CardData {
    version: u8,
    character: Option<Character>,
    stats: Option<CardStats>,
    card_color_palette: u8,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct CardStats {
    total_voice_minutes: f64,
    num_messages_sent: f64,
    num_emojis_sent: f64,
    total_days_played: f64,
    top_emoji: Option<CardEmoji>,
    top_guild: Option<CardGuild>,
    top_guild_num_days_interacted: f64,
    top_game: Option<CardGame>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct CardEmoji {
    emoji_id: Option<Id>,
    emoji_name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct CardGuild {
    guild_id: Id,
    guild_name: String,
    guild_icon: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct CardGame {
    application_id: Id,
    application_name: String,
    application_image_id: Option<String>,
}

/// The card of a kind, as Discord will make it from your recap.
fn preview(kind: u8, character: Option<&Character>, stats: Option<&Stats>) -> CardData {
    let character = character.copied().filter(|_| kind != CARD_STATS);
    let stats = stats.filter(|_| kind != CARD_CHARACTER).map(|s| CardStats {
        total_voice_minutes: s.voice.total_voice_minutes,
        num_messages_sent: s.messages.num_messages_sent,
        num_emojis_sent: s.emojis.num_emojis_sent,
        total_days_played: s.games.total_days_played,
        top_emoji: s.emojis.emojis.first().map(|e| CardEmoji { emoji_id: e.id, emoji_name: e.name.clone() }),
        top_guild: s.guilds.guilds.first().map(|g| CardGuild { guild_id: g.guild.id, guild_name: g.guild.name.clone(), guild_icon: g.guild.icon.clone() }),
        top_guild_num_days_interacted: s.guilds.guilds.first().map_or(0.0, |g| g.num_days_interacted),
        top_game: s.games.games.first().map(|g| CardGame { application_id: g.game.id, application_name: g.game.name.clone(), application_image_id: g.game.icon_hash.clone() }),
    });
    let card_color_palette = character.map_or(0, |c| c.palette());
    CardData { version: 1, character, stats, card_color_palette }
}

/// The kinds that can be shared (none without stats: the summary shares the
/// character alone then).
fn share_kinds(character: bool) -> &'static [u8] {
    if character {
        &[CARD_CHARACTER, CARD_DEFAULT, CARD_STATS]
    } else {
        &[CARD_STATS]
    }
}

fn asset(hash: &str, size: u32) -> String {
    format!("https://cdn.discordapp.com/assets/content/{hash}.png?height={size}&width={size}&format=webp")
}

fn character_picture(ui: &mut Ui, rect: Rect, character: &Character) {
    for layer in character.layers() {
        egui::Image::new(asset(layer, 512)).paint_at(ui, rect);
    }
}

fn emoji_url(id: Option<Id>, name: &str) -> String {
    match id {
        Some(id) => format!("https://cdn.discordapp.com/emojis/{id}.webp?size=96"),
        None => crate::emoji::twemoji_url(name),
    }
}

fn picture(ui: &mut Ui, size: f32, url: Option<String>, name: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    super::paint_avatar(ui, rect, url, name);
}

/// A row in the middle: its width is known from the frame before (a new one
/// is laid out twice).
fn middle_row(ui: &mut Ui, id: &str, add: impl FnOnce(&mut Ui)) {
    let id = ui.id().with(id);
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let room = ui.available_width();
    ui.horizontal(|ui| {
        ui.add_space((room - known.unwrap_or(room)).max(0.0) / 2.0);
        let left = ui.cursor().left();
        add(ui);
        let width = ui.min_rect().right() - left;
        if known.is_none_or(|w| (w - width).abs() > 0.5) {
            ui.data_mut(|d| d.insert_temp(id, width));
            ui.ctx().request_discard("a Checkpoint row's width changed");
        }
    });
}

fn text(ui: &mut Ui, s: impl Into<String>, size: f32, colour: Color32) {
    ui.add(egui::Label::new(RichText::new(s).font(FontId::proportional(size)).color(colour)).wrap().selectable(false));
}

fn heading(ui: &mut Ui, s: impl Into<String>) {
    ui.add(egui::Label::new(crate::style::bold(s).size(28.0).color(WHITE)).wrap().selectable(false));
}

/// A stat: its name, the number big, and Discord's line about it.
fn big_stat(ui: &mut Ui, label: &str, value: String, line: String) {
    text(ui, label, 18.0, palette(1).0);
    ui.add(egui::Label::new(crate::style::bold(value).size(64.0).color(WHITE)).selectable(false));
    text(ui, line, 18.0, Color32::from_white_alpha(210));
    ui.add_space(20.0);
}

/// One "name ... value" row of a list, whose rows start at one line in the
/// middle of the page.
fn row(ui: &mut Ui, url: Option<String>, name: &str, detail: &str) {
    let size = vec2(ui.available_width().min(320.0), 40.0);
    ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(size.x);
        picture(ui, 40.0, url, name);
        ui.vertical(|ui| {
            text(ui, name, 16.0, WHITE);
            if !detail.is_empty() {
                text(ui, detail, 13.0, Color32::from_white_alpha(160));
            }
        });
    });
    ui.add_space(6.0);
}

fn guild_url(g: &Server) -> Option<String> {
    g.icon.as_ref().map(|hash| format!("https://cdn.discordapp.com/icons/{}/{hash}.webp?size=128", g.id))
}

fn game_url(id: Id, icon: Option<&str>) -> Option<String> {
    icon.map(|hash| format!("https://cdn.discordapp.com/app-icons/{id}/{hash}.webp?size=80"))
}

/// The card, 260 px wide. Returns whether "Launch Checkpoint" was pressed.
fn card(ui: &mut Ui, t: &crate::style::Theme, data: &CardData, launch: bool) -> bool {
    let (primary, light) = palette(data.card_color_palette);
    let mut pressed = false;
    egui::Frame::none().fill(light).rounding(16.0).stroke(Stroke::new(3.0_f32, primary)).inner_margin(12.0).show(ui, |ui| {
        ui.set_width(236.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add(egui::Label::new(crate::style::bold(tr("Checkpoint 2026")).size(18.0).color(INK)).selectable(false));
            if let Some(c) = &data.character {
                let side = if data.stats.is_some() { 150.0 } else { 236.0 };
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                    character_picture(ui, rect, c);
                });
            }
            if let Some(s) = &data.stats {
                let line = |ui: &mut Ui, url: Option<String>, what: String| {
                    ui.horizontal(|ui| {
                        if let Some(url) = url {
                            ui.add(egui::Image::new(url).fit_to_exact_size(vec2(16.0, 16.0)));
                        }
                        ui.add(egui::Label::new(RichText::new(what).font(crate::style::medium(14.0)).color(INK)).truncate().selectable(false));
                    });
                };
                line(ui, None, trf("{duration} in voice", &[("duration", &duration(s.total_voice_minutes))]));
                line(ui, None, trf("{n} messages sent", &[("n", &whole(s.num_messages_sent))]));
                if let Some(g) = &s.top_guild {
                    let url = g.guild_icon.as_ref().map(|hash| format!("https://cdn.discordapp.com/icons/{}/{hash}.webp?size=32", g.guild_id));
                    line(ui, url, g.guild_name.clone());
                    line(ui, None, trf("{n} days in top server", &[("n", &whole(s.top_guild_num_days_interacted))]));
                } else {
                    line(ui, None, tr("No top server").to_string());
                }
                line(ui, None, trf("{n} emoji used", &[("n", &whole(s.num_emojis_sent))]));
                if let Some(e) = s.top_emoji.as_ref().filter(|_| s.num_emojis_sent > 0.0) {
                    let name = if e.emoji_id.is_some() { format!(":{}:", e.emoji_name) } else { e.emoji_name.clone() };
                    line(ui, Some(emoji_url(e.emoji_id, &e.emoji_name)), name);
                }
                if s.total_days_played > 0.0 {
                    line(ui, None, trf("{n} game days", &[("n", &whole(s.total_days_played))]));
                    if let Some(g) = &s.top_game {
                        line(ui, game_url(g.application_id, g.application_image_id.as_deref()), g.application_name.clone());
                    }
                } else {
                    line(ui, None, tr("No games").to_string());
                }
            }
            if launch {
                pressed = super::button::Button::secondary("Launch Checkpoint").width(236.0).show(ui, t).clicked();
            }
        });
    });
    pressed
}

/// The window while it's open.
pub struct Checkpoint {
    /// `None` while `GET /checkpoint` is under way.
    recap: Option<Recap>,
    page: Page,
    /// The furthest page reached: the steps up to it can be clicked.
    reached: usize,
    picked: Character,
    /// The one on its way to Discord.
    sending: Option<Character>,
    tab: Part,
    emoji: usize,
    card: u8,
    note: String,
    sent: bool,
}

impl Checkpoint {
    fn new() -> Self {
        Self { recap: None, page: Page::Home, reached: 0, picked: Character::default(), sending: None, tab: Part::Face, emoji: 0, card: CARD_DEFAULT, note: String::new(), sent: false }
    }

    /// The answer came: open where it was left, keeping of an unsaved
    /// character only what is still allowed.
    fn loaded(&mut self, recap: Recap, nitro: bool, left: Option<(&str, Option<Character>)>) {
        let pages = pages(recap.stats.as_ref());
        self.page = resume(&pages, recap.character.is_some(), left.map(|l| l.0));
        self.reached = pages.iter().position(|p| *p == self.page).unwrap_or(0);
        self.picked = recap.character.unwrap_or_default();
        if let (None, Some(draft)) = (recap.character, left.and_then(|l| l.1)) {
            for part in Part::TABS {
                if lock(part, draft.get(part), recap.stats.as_ref(), nitro, None) == Lock::Open {
                    self.picked.set(part, draft.get(part));
                }
            }
        }
        self.recap = Some(recap);
        self.card = if self.recap.as_ref().is_some_and(|r| r.character.is_some()) { CARD_DEFAULT } else { CARD_STATS };
        self.tab_for_page();
    }

    /// The part a page chooses, if it chooses one.
    fn page_parts(&self) -> &'static [Part] {
        match self.page {
            Page::Pick(Cat::Voice) => &[Part::Face],
            Page::Pick(Cat::Messages) => &[Part::Outfit, Part::Colourway],
            Page::Pick(Cat::Servers) => &[Part::Hat],
            Page::Pick(Cat::Emoji) => &[Part::Shoes],
            Page::Pick(Cat::Games) => &[Part::Wearable],
            Page::Pick(Cat::Days) => &[Part::Aura],
            Page::Finalize => &Part::TABS,
            _ => &[],
        }
    }

    fn tab_for_page(&mut self) {
        match self.page {
            Page::Pick(cat) => self.tab = cat.part(),
            Page::Finalize => self.tab = Part::Base,
            _ => {}
        }
    }

    /// The part whose locked choice keeps you on this page.
    fn blocking(&self, nitro: bool) -> Option<Part> {
        let recap = self.recap.as_ref()?;
        self.page_parts().iter().copied().find(|&part| lock(part, self.picked.get(part), recap.stats.as_ref(), nitro, recap.character.as_ref()) != Lock::Open)
    }

    fn go(&mut self, page: Page) {
        let pages = pages(self.recap.as_ref().and_then(|r| r.stats.as_ref()));
        if let Some(at) = pages.iter().position(|p| *p == page) {
            self.page = page;
            self.reached = self.reached.max(at);
            self.tab_for_page();
        }
    }

    /// One page on (`1`) or back (`-1`). `None` past either end.
    fn neighbour(&self, step: isize) -> Option<Page> {
        let pages = pages(self.recap.as_ref()?.stats.as_ref());
        let at = pages.iter().position(|p| *p == self.page)?;
        pages.get(at.checked_add_signed(step)?).copied()
    }
}

enum Act {
    Close,
    Next,
    Back,
    Go(Page),
    Pick(Part, u8),
    Save,
    Share(u8),
    Message(Id),
}

impl RustCord {
    /// Whether Discord offers Checkpoint to this account now.
    pub(crate) fn checkpoint_offered(&self) -> bool {
        self.store.apex.on(EXPERIMENT)
    }

    /// Whether its button among the servers is up.
    pub(crate) fn checkpoint_in_rail(&self) -> bool {
        self.store.apex.on(INTRO_EXPERIMENT) && self.account_proto_loaded && !self.account_proto.content_dismissed(INTRO_DISMISSED)
    }

    pub(crate) fn open_checkpoint(&mut self) {
        if self.checkpoint.is_some() {
            return;
        }
        self.checkpoint = Some(Box::new(Checkpoint::new()));
        self.api(GET, Method::GET, "/checkpoint", None);
        if self.store.apex.on(INTRO_EXPERIMENT) && self.account_proto_loaded && !self.account_proto.content_dismissed(INTRO_DISMISSED) {
            match self.account_proto.set_content_dismissed(INTRO_DISMISSED, true) {
                Ok(patch) if !self.demo => self.api("us:proto", Method::PATCH, "/users/@me/settings-proto/1", Some(json!({ "settings": patch }))),
                Ok(_) => {}
                Err(e) => log::warn!("checkpoint: couldn't dismiss its button: {e}"),
            }
        }
    }

    /// Close it, remembering the step and an unsaved character for next time.
    fn close_checkpoint(&mut self) {
        let Some(c) = self.checkpoint.take() else { return };
        let Some(me) = self.store.me_id() else { return };
        let Some(recap) = &c.recap else { return };
        if recap.character.is_some() || c.page == Page::Home {
            return;
        }
        self.prefs.checkpoint = Some(crate::features::CheckpointLeft { user: me.0, stage: c.page.stage().to_string(), character: Some(c.picked) });
        self.save_prefs();
    }

    fn checkpoint_failed(&mut self, what: &str, error: &str) {
        self.toast(format!("{what} {error}"), true);
    }

    /// Answers to Checkpoint's requests (also after it was closed).
    pub(crate) fn checkpoint_tick(&mut self) {
        if let Some(answer) = self.api_take(GET) {
            let recap = answer.and_then(|v| serde_json::from_value::<Recap>(v).map_err(|e| e.to_string()));
            match recap {
                Ok(recap) => {
                    let nitro = self.has_nitro();
                    let me = self.store.me_id().map(|id| id.0);
                    let left = self.prefs.checkpoint.clone().filter(|l| Some(l.user) == me);
                    if let Some(c) = &mut self.checkpoint {
                        c.loaded(recap, nitro, left.as_ref().map(|l| (l.stage.as_str(), l.character)));
                    }
                }
                Err(e) => {
                    self.checkpoint = None;
                    self.checkpoint_failed(tr("An error occurred, please try again."), &e);
                }
            }
        }
        if let Some(answer) = self.api_take(SAVE) {
            match answer {
                Ok(_) => {
                    if let Some(c) = &mut self.checkpoint {
                        let picked = c.sending.take().unwrap_or(c.picked);
                        if let Some(recap) = &mut c.recap {
                            recap.character = Some(picked);
                        }
                        c.card = CARD_DEFAULT;
                        c.go(Page::Summary);
                    }
                }
                Err(e) => self.checkpoint_failed(tr("An error occurred, please try again."), &e),
            }
        }
        let shares: Vec<String> = self.api_results.keys().filter(|k| k.starts_with(SHARE)).cloned().collect();
        for tag in shares {
            match self.api_take(&tag) {
                Some(Ok(_)) => self.toast_success(tr("Message forwarded!")),
                Some(Err(e)) => self.checkpoint_failed(tr("Oh no! Something went wrong."), &e),
                None => {}
            }
        }
        if let Some(answer) = self.api_take(DM) {
            match answer.as_ref().ok().and_then(|v| v["id"].as_str()).and_then(|id| id.parse().ok()) {
                Some(channel) => self.send_checkpoint_message(Id(channel)),
                None => {
                    let e = answer.err().unwrap_or_default();
                    self.checkpoint_failed(tr("An error occurred, please try again."), &e);
                }
            }
        }
        if let Some(answer) = self.api_take(MESSAGE) {
            match answer {
                Ok(_) => {
                    if let Some(c) = &mut self.checkpoint {
                        c.note.clear();
                        c.sent = true;
                    }
                }
                Err(e) => self.checkpoint_failed(tr("An error occurred, please try again."), &e),
            }
        }
    }

    /// Send a card's kind to where the Forward dialog said, with its note.
    pub(crate) fn share_checkpoint(&mut self, channel: Id, kind: u8, note: &str) {
        let mut message = OutgoingMessage { channel_id: channel, content: note.trim().to_string(), checkpoint_card_type: Some(kind), location: Some("checkpoint"), ..Default::default() };
        if !message.content.is_empty() && !self.rencord.before_send(&mut message) {
            self.notify_plugin_failure();
            return;
        }
        self.api_message(&format!("{SHARE}{channel}"), &message);
    }

    fn send_checkpoint_message(&mut self, channel: Id) {
        let Some(c) = &self.checkpoint else { return };
        let mut message = OutgoingMessage { channel_id: channel, content: c.note.trim().to_string(), location: Some("checkpoint-sidekick"), ..Default::default() };
        if message.content.is_empty() {
            return;
        }
        if self.rencord.before_send(&mut message) {
            self.api_message(MESSAGE, &message);
        }
        self.notify_plugin_failure();
    }

    /// The sidekick's message: in the DM with them, opened first if need be.
    fn message_sidekick(&mut self, user: Id) {
        let dm = self.store.channels.values().find(|c| c.kind == discord::model::channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)).map(|c| c.id);
        match dm {
            Some(channel) => self.send_checkpoint_message(channel),
            None => self.api(DM, Method::POST, "/users/@me/channels", Some(json!({ "recipients": [user] }))),
        }
    }

    /// Its keys, taken before anything behind it sees them.
    pub(crate) fn checkpoint_keys(&mut self, ctx: &egui::Context) {
        if self.checkpoint.is_none() || self.forward.is_some() {
            return;
        }
        let typing = ctx.memory(|m| m.focused().is_some());
        let (escape, right, left) = ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            (i.consume_key(none, Key::Escape), !typing && i.consume_key(none, Key::ArrowRight), !typing && i.consume_key(none, Key::ArrowLeft))
        });
        if escape {
            self.close_checkpoint();
        } else if right || left {
            let act = if right { Act::Next } else { Act::Back };
            self.checkpoint_act(act);
        }
    }

    fn checkpoint_act(&mut self, act: Act) {
        let nitro = self.has_nitro();
        let Some(c) = &mut self.checkpoint else { return };
        // A locked choice is only a preview: you don't leave with it on.
        if matches!(act, Act::Next | Act::Back | Act::Go(_) | Act::Save) {
            if let Some(part) = c.blocking(nitro) {
                self.toast(part.blocked(), true);
                return;
            }
        }
        match act {
            Act::Close => self.close_checkpoint(),
            Act::Next => {
                if c.page == Page::Finalize {
                    self.checkpoint_act(Act::Save);
                } else if let Some(page) = c.neighbour(1) {
                    c.go(page);
                }
            }
            Act::Back => {
                // (The first page is the title: Back from it does nothing.)
                if let Some(page) = c.neighbour(-1) {
                    c.go(page);
                }
            }
            Act::Go(page) => c.go(page),
            Act::Pick(part, id) => c.picked.set(part, id),
            Act::Save => {
                if !self.api_pending.contains(SAVE) {
                    c.sending = Some(c.picked);
                    let body = json!(c.picked);
                    self.api(SAVE, Method::POST, "/checkpoint/complete", Some(body));
                }
            }
            Act::Share(kind) => self.start_checkpoint_share(kind),
            Act::Message(user) => {
                if !self.api_busy(DM) && !self.api_busy(MESSAGE) {
                    self.message_sidekick(user);
                }
            }
        }
    }

    pub(super) fn checkpoint_ui(&mut self, ctx: &egui::Context) {
        let Some(mut window) = self.checkpoint.take() else { return };
        let c = &mut *window;
        let me = self.store.me.as_ref().map(|u| crate::streamer::name(u).into_owned()).unwrap_or_default();
        let nitro = self.has_nitro();
        let busy = self.api_pending.contains(SAVE);
        let sending = self.api_pending.contains(DM) || self.api_pending.contains(MESSAGE);
        let theme = self.theme.clone();
        let screen = ctx.screen_rect();
        let mut act = None;
        // (Under the Forward dialog, which is drawn a level up for a card.)
        egui::Area::new(egui::Id::new("checkpoint")).order(egui::Order::Middle).fixed_pos(screen.min).show(ctx, |ui| {
            ui.allocate_rect(screen, Sense::click());
            let fill = match (c.page, c.recap.as_ref().and_then(|r| r.character)) {
                (Page::Summary | Page::Share, Some(ch)) => {
                    let (primary, _) = palette(ch.palette());
                    Color32::from_rgb(primary.r() / 6, primary.g() / 6, primary.b() / 6)
                }
                _ => BACKGROUND,
            };
            ui.painter().rect_filled(screen, Rounding::ZERO, fill);
            let close = Rect::from_min_size(pos2(screen.right() - 52.0, screen.top() + 16.0), vec2(36.0, 36.0));
            let x = ui.interact(close, egui::Id::new("checkpoint_close"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            super::a11y(&x, egui::WidgetType::Button, tr("Close"));
            if x.hovered() {
                ui.painter().rect_filled(close, 8.0, Color32::from_white_alpha(24));
            }
            ui.painter().text(close.center(), Align2::CENTER_CENTER, crate::style::icon::CLOSE, crate::style::icon_font(16.0), WHITE);
            if x.clicked() {
                act = Some(Act::Close);
            }

            let body = Rect::from_min_max(pos2(screen.left() + 16.0, screen.top() + 60.0), pos2(screen.right() - 16.0, screen.bottom() - 96.0));
            let width = body.width().min(760.0);
            let column = Rect::from_center_size(body.center(), vec2(width, body.height()));
            ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                super::scroll::vertical().id_salt(("checkpoint_page", c.page.stage())).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(width - 16.0);
                    ui.vertical_centered(|ui| {
                        // In the middle when it fits: its height is known
                        // from the frame before (a new one is laid out twice).
                        let id = egui::Id::new(("checkpoint_height", c.page.stage()));
                        let known = ui.data(|d| d.get_temp::<f32>(id));
                        ui.add_space(known.map_or(12.0, |h| ((body.height() - h) / 2.0 - ui.spacing().item_spacing.y).max(12.0)));
                        let top = ui.cursor().top();
                        if let Some(a) = page_ui(ui, &theme, c, &me, nitro, sending) {
                            act = Some(a);
                        }
                        let height = ui.min_rect().bottom() - top;
                        ui.add_space(12.0);
                        if known.is_none_or(|h| (h - height).abs() > 0.5) {
                            ui.data_mut(|d| d.insert_temp(id, height));
                            ui.ctx().request_discard("a Checkpoint page's height changed");
                        }
                    });
                });
            });

            let Some(recap) = &c.recap else { return };
            if c.page == Page::Home {
                return;
            }
            let pages = pages(recap.stats.as_ref());
            // The steps, one per stage, above the Back and Next buttons.
            let mut steps: Vec<(&str, Page, usize)> = Vec::new();
            for (at, page) in pages.iter().enumerate() {
                if step_name(page.stage()).is_some() && steps.last().is_none_or(|s| s.0 != page.stage()) {
                    steps.push((page.stage(), *page, at));
                }
            }
            if let Some(current) = steps.iter().position(|s| s.0 == c.page.stage()) {
                let font = crate::style::medium(13.0);
                let widths: Vec<f32> = steps.iter().map(|s| ui.painter().layout_no_wrap(step_name(s.0).unwrap_or_default().to_string(), font.clone(), WHITE).size().x + 16.0).collect();
                let mut x = screen.center().x - widths.iter().sum::<f32>() / 2.0;
                for (i, (step, w)) in steps.iter().zip(&widths).enumerate() {
                    let r = Rect::from_min_size(pos2(x, screen.bottom() - 40.0), vec2(*w, 28.0));
                    x += w;
                    let open = step.2 <= c.reached;
                    let resp = ui.interact(r, egui::Id::new(("checkpoint_step", i)), if open { Sense::click() } else { Sense::hover() });
                    super::a11y(&resp, egui::WidgetType::Button, step_name(step.0).unwrap_or_default());
                    let colour = if i == current { palette(1).0 } else { Color32::from_white_alpha(if open { 200 } else { 70 }) };
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, step_name(step.0).unwrap_or_default(), font.clone(), colour);
                    if i == current {
                        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 8.0, r.bottom() - 2.0), pos2(r.right() - 8.0, r.bottom())), 1.0, colour);
                    }
                    if open && resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() && i != current {
                        act = Some(Act::Go(step.1));
                    }
                }
            }
            let row = Rect::from_min_size(pos2(screen.center().x - width / 2.0, screen.bottom() - 88.0), vec2(width, 40.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
                ui.horizontal(|ui| {
                    use super::button::Button;
                    if Button::secondary("Back").arrow(true).show(ui, &theme).clicked() {
                        act = Some(Act::Back);
                    }
                    if c.page == Page::Summary && Button::secondary("Replay Checkpoint").show(ui, &theme).clicked() {
                        act = Some(Act::Go(Page::Stats(Cat::Voice)));
                        if pages.contains(&Page::Missing(Cat::Voice)) {
                            act = Some(Act::Go(Page::Missing(Cat::Voice)));
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let next = match c.page {
                            Page::Finalize => Button::primary("Save").loading(busy),
                            Page::Summary if c.neighbour(1).is_some() => Button::primary("Share"),
                            Page::Summary | Page::Share => Button::primary("Done"),
                            _ => Button::primary("Next").arrow(false),
                        };
                        if next.show(ui, &theme).clicked() {
                            act = Some(match c.page {
                                Page::Finalize => Act::Save,
                                _ if c.neighbour(1).is_none() => Act::Close,
                                Page::Share => Act::Close,
                                _ => Act::Next,
                            });
                        }
                    });
                });
            });
        });
        self.checkpoint = Some(window);
        if let Some(act) = act {
            self.checkpoint_act(act);
        }
    }

    /// The card in a chat.
    pub(super) fn checkpoint_card_ui(&self, ui: &mut Ui, data: &Value, actions: &mut Vec<super::chat::UiAction>) {
        let Ok(data) = serde_json::from_value::<CardData>(data.clone()) else {
            text(ui, tr("Checkpoint"), 14.0, self.theme.text_muted);
            return;
        };
        // (Last year's cards are pictures RustCord has no list of.)
        if data.version != 1 {
            text(ui, tr("Checkpoint 2025"), 14.0, self.theme.text_muted);
            return;
        }
        if card(ui, &self.theme, &data, self.checkpoint_offered()) {
            actions.push(super::chat::UiAction::OpenCheckpoint);
        }
    }
}

/// The middle of the window.
fn page_ui(ui: &mut Ui, t: &crate::style::Theme, c: &mut Checkpoint, me: &str, nitro: bool, sending: bool) -> Option<Act> {
    let Some(recap) = &c.recap else {
        ui.add(egui::Spinner::new().size(32.0).color(WHITE));
        ui.add_space(12.0);
        text(ui, tr("Loading Your Checkpoint"), 18.0, WHITE);
        return None;
    };
    let own = recap.stats.as_ref();
    let global = &recap.global_stats;
    let mine = |cat: Cat| own.filter(|s| s.has(cat));
    let mut act = None;
    match c.page {
        Page::Home => {
            ui.add(egui::Label::new(crate::style::bold(tr("Checkpoint")).size(64.0).color(palette(1).0)).selectable(false));
            heading(ui, trf("Let’s look back at your 2026, {username}.", &[("username", &me)]));
            ui.add_space(24.0);
            if super::button::Button::primary("Start").show(ui, t).clicked() {
                act = Some(Act::Go(Page::Introduction));
            }
            ui.add_space(32.0);
            text(ui, tr("Only you can see your Checkpoint (unless you choose to share it)"), 14.0, Color32::from_white_alpha(180));
        }
        Page::Introduction => {
            ui.add(egui::Label::new(crate::style::bold("2026").size(72.0).color(WHITE)).selectable(false));
            if own.is_some() {
                heading(ui, tr("Get cooking in the Checkpoint Lab. Discover your stats, unlock traits, and build a character based on your year."));
            } else {
                heading(ui, tr("Discover global trends and cook up a character in the Checkpoint Lab."));
                ui.add_space(12.0);
                heading(ui, tr("Your existing privacy settings mean you won’t see personalized stats."));
            }
        }
        Page::Missing(cat) => {
            if let Some((title, line)) = cat.missing() {
                heading(ui, title);
                text(ui, line, 20.0, WHITE);
            }
        }
        Page::Stats(Cat::Voice) => match (mine(Cat::Voice), global.voice.peak_hour_utc.and_then(peak_hour)) {
            (None, Some(hour)) => big_stat(ui, tr("Busiest time for voice"), hour, tr("Yapping is a round-the-clock activity for players worldwide.").into()),
            _ => {
                let v = own.map(|s| s.voice.clone()).unwrap_or_default();
                let line = match top_percent(v.total_voice_minutes_percentile) {
                    Some(p) => trf("You’re in the top {percent}% of yappers. How much of that were you muted though?", &[("percent", &p)]),
                    None => tr("How much of that were you muted though?").into(),
                };
                big_stat(ui, tr("Voice minutes"), whole(v.total_voice_minutes), line);
            }
        },
        Page::Stats(Cat::Messages) => match mine(Cat::Messages) {
            None => {
                let words = global.messages.num_words_sent;
                let line = trf(
                    "{numWords} words were sent across Discord this year? That’s like {numCopies} copies of The Odyssey in its original Greek.",
                    &[("numWords", &compact(words)), ("numCopies", &compact(words / 87765.0))],
                );
                big_stat(ui, tr("Words sent"), compact(words), line);
            }
            Some(s) => {
                let line = match top_percent(s.messages.num_messages_sent_percentile) {
                    Some(p) => trf("You’re in the top {percent}% of chatters. Not counted: number of messages that were ghosted.", &[("percent", &p)]),
                    None => tr("Not counted: number of messages that were ghosted.").into(),
                };
                big_stat(ui, tr("Messages sent"), whole(s.messages.num_messages_sent), line);
            }
        },
        Page::Stats(Cat::Servers) => match mine(Cat::Servers) {
            None => {
                heading(ui, tr("Servers"));
                text(ui, tr("A few standouts across Discord."), 18.0, WHITE);
                ui.add_space(16.0);
                for g in &global.guilds.guilds_by_members {
                    row(ui, guild_url(&g.guild), &g.guild.name, "");
                }
            }
            Some(s) => {
                heading(ui, tr("Favorite servers"));
                text(ui, tr("The hangout spots that felt like home."), 18.0, WHITE);
                ui.add_space(16.0);
                for (i, g) in s.guilds.guilds.iter().enumerate() {
                    let detail = if i == 0 {
                        trf("{messages} messages sent, {minutes} minutes in voice", &[("messages", &whole(g.num_messages_sent)), ("minutes", &whole(g.num_voice_minutes))])
                    } else {
                        format!("#{}", i + 1)
                    };
                    row(ui, guild_url(&g.guild), &g.guild.name, &detail);
                }
            }
        },
        Page::TopServer => {
            if let Some(g) = own.and_then(|s| s.guilds.guilds.first()) {
                let days = whole(g.num_days_interacted);
                let line = match top_percent(g.num_days_interacted_percentile) {
                    Some(p) if days == "1" => trf("You visited your top server 1 day. You’re in the top {percent}% of server visitors across Discord. Thanks for showing up :’)", &[("percent", &p)]),
                    Some(p) => trf("You visited your top server {numDays} days. You’re in the top {percent}% of server visitors across Discord. Thanks for showing up :’)", &[("numDays", &days), ("percent", &p)]),
                    None if days == "1" => tr("You visited your top server 1 day this year. Thanks for showing up :’)").to_string(),
                    None => trf("You visited your top server {numDays} days this year. Thanks for showing up :’)", &[("numDays", &days)]),
                };
                big_stat(ui, tr("Days in top server"), days, line);
                picture(ui, 128.0, guild_url(&g.guild), &g.guild.name);
                text(ui, g.guild.name.clone(), 20.0, WHITE);
            }
        }
        Page::Stats(Cat::Emoji) => {
            let (label_line, emojis): (String, Vec<&Emoji>) = match mine(Cat::Emoji) {
                None => (
                    trf("{numEmojis} emoji dropped across Discord this year. Here were the collective faves:", &[("numEmojis", &compact(global.emojis.num_emojis_sent))]),
                    global.emojis.emojis.iter().map(|e| &e.emoji).collect(),
                ),
                Some(s) => (
                    match top_percent(s.emojis.num_emojis_sent_percentile) {
                        Some(p) => trf("You’re in the top {percent}% of emoji droppers. Here were some of your faves:", &[("percent", &p)]),
                        None => tr("Here were some of your faves:").into(),
                    },
                    s.emojis.emojis.iter().collect(),
                ),
            };
            let total = mine(Cat::Emoji).map_or_else(|| compact(global.emojis.num_emojis_sent), |s| whole(s.emojis.num_emojis_sent));
            if let Some(e) = emojis.get(c.emoji).or(emojis.first()) {
                ui.add(egui::Image::new(emoji_url(e.id, &e.name)).fit_to_exact_size(vec2(112.0, 112.0)));
            }
            big_stat(ui, tr("Emoji used"), total, label_line);
            let count = emojis.len();
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - count as f32 * 52.0).max(0.0) / 2.0);
                for (i, e) in emojis.iter().enumerate() {
                    let image = egui::Image::new(emoji_url(e.id, &e.name)).fit_to_exact_size(vec2(32.0, 32.0));
                    let r = ui.add(egui::ImageButton::new(image).selected(i == c.emoji));
                    super::a11y(&r, egui::WidgetType::Button, &trf("{emojiName}, number {rank}", &[("emojiName", &e.name), ("rank", &(i + 1))]));
                    if r.on_hover_text(format!("#{}", i + 1)).clicked() {
                        c.emoji = i;
                    }
                }
            });
        }
        Page::Stats(Cat::Games) => match mine(Cat::Games) {
            None => {
                heading(ui, tr("Games"));
                text(ui, tr("Out of countless titles, here were a few of the certified bangers:"), 18.0, WHITE);
                ui.add_space(16.0);
                let g = &global.games;
                let lists = [
                    (&g.games_by_players, tr("Most popular")),
                    (&g.new_games_by_players, tr("Breakout hit")),
                    (&g.indie_games_by_players, tr("Biggest indie")),
                    (&g.games_by_stream_watch_minutes, tr("Most watched")),
                ];
                for (list, label) in lists {
                    if let Some(top) = list.first() {
                        row(ui, game_url(top.game.id, top.game.icon_hash.as_deref()), &top.game.name, label);
                    }
                }
            }
            Some(s) => {
                let line = match top_percent(s.games.total_games_played_percentile) {
                    Some(p) => trf("That’s in the top {percent}% of unique games played. Ranked by number of sessions, not crashouts.", &[("percent", &p)]),
                    None => tr("Ranked by number of sessions, not crashouts.").into(),
                };
                big_stat(ui, tr("Games played"), whole(s.games.total_games_played), line);
                for (i, g) in s.games.games.iter().enumerate() {
                    let detail = format!("#{} · {}", i + 1, trf("{n} sessions", &[("n", &whole(g.num_sessions))]));
                    row(ui, game_url(g.game.id, g.game.icon_hash.as_deref()), &g.game.name, &detail);
                }
            }
        },
        Page::Stats(Cat::Days) => match mine(Cat::Days) {
            None if global.games.num_users_played_every_day > 0.0 => big_stat(
                ui,
                tr("Players without skip days"),
                compact(global.games.num_users_played_every_day),
                tr("Some players never skipped a game day. If you slacked off, there’s always next year.").into(),
            ),
            _ => {
                let g = own.map(|s| s.games.clone()).unwrap_or_default();
                let days = whole(g.total_days_played);
                let line = match top_percent(g.total_days_played_percentile) {
                    Some(p) => trf("You’re in the top {percent}% of players. Congrats? Or condolences.", &[("percent", &p)]),
                    None if days == "1" => tr("You played games 1 day this year. Congrats? Or condolences.").to_string(),
                    None => trf("You played games {numDays} days this year. Congrats? Or condolences.", &[("numDays", &days)]),
                };
                big_stat(ui, tr("Game days"), days, line);
            }
        },
        Page::Pick(_) | Page::Finalize => {
            if c.page == Page::Finalize {
                heading(ui, tr("Lock in your character."));
            }
            let (preview, _) = ui.allocate_exact_size(vec2(240.0, 240.0), Sense::hover());
            character_picture(ui, preview, &c.picked);
            if let Some(a) = picker(ui, c, nitro) {
                act = Some(a);
            }
        }
        Page::Squad => {
            heading(ui, tr("Squad"));
            text(ui, tr("And we can’t forget your friends: the ones you carried, and the ones who carried you."), 16.0, WHITE);
            text(ui, tr("Cherish them. Clown them. Call them without a heads up."), 16.0, WHITE);
            ui.add_space(16.0);
            for friend in own.map(|s| s.users.as_slice()).unwrap_or_default() {
                let u = &friend.user;
                row(ui, u.avatar_url(80), &crate::streamer::name(u), "");
            }
        }
        Page::Sidekick => {
            if let Some(s) = own.and_then(|s| s.sidekick.as_ref()) {
                let name = crate::streamer::name(&s.user).into_owned();
                heading(ui, tr("Sidekick"));
                text(ui, tr("Just two pals experiencing peak friendship."), 16.0, WHITE);
                ui.add_space(16.0);
                picture(ui, 128.0, s.user.avatar_url(256), &name);
                text(ui, name.clone(), 20.0, WHITE);
                text(ui, trf("{numMessages} messages sent, {numMinutes} minutes in voice", &[("numMessages", &whole(s.num_messages_sent)), ("numMinutes", &whole(s.num_voice_minutes))]), 16.0, WHITE);
                ui.add_space(16.0);
                let hint = if c.sent { tr("Message sent!").to_string() } else { trf("Message @{name}", &[("name", &name)]) };
                let box_ = egui::TextEdit::singleline(&mut c.note).hint_text(hint).char_limit(250).desired_width(320.0).margin(vec2(8.0, 8.0));
                let typed = ui.add_enabled(!c.sent && !sending, box_);
                let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                ui.add_space(8.0);
                let ready = !c.sent && !c.note.trim().is_empty();
                if super::button::Button::primary("Send Message").enabled(ready).loading(sending).show(ui, t).clicked() || (enter && ready) {
                    act = Some(Act::Message(s.user.id));
                }
            }
        }
        Page::Summary => {
            heading(ui, tr("Summary"));
            if let Some(ch) = &recap.character {
                let (r, _) = ui.allocate_exact_size(vec2(220.0, 220.0), Sense::hover());
                character_picture(ui, r, ch);
            }
            match own {
                Some(s) => summary(ui, s),
                None => {
                    text(ui, tr("Your stats are hidden due to your privacy settings, but you can still show off your character."), 16.0, WHITE);
                    ui.add_space(16.0);
                    if let Some(ch) = &recap.character {
                        card(ui, t, &preview(CARD_CHARACTER, Some(ch), None), false);
                        ui.add_space(12.0);
                        if super::button::Button::primary("Forward").show(ui, t).clicked() {
                            act = Some(Act::Share(CARD_CHARACTER));
                        }
                    }
                }
            }
        }
        Page::Share => {
            heading(ui, tr("Share"));
            text(ui, tr("Select your format to share with friends."), 16.0, WHITE);
            ui.add_space(12.0);
            let kinds = share_kinds(recap.character.is_some());
            if !kinds.contains(&c.card) {
                c.card = kinds[0];
            }
            middle_row(ui, "formats", |ui| {
                for &kind in kinds {
                    let label = match kind {
                        CARD_CHARACTER => tr("Character"),
                        CARD_DEFAULT => tr("Character and stats"),
                        _ => tr("Stats"),
                    };
                    if ui.radio(c.card == kind, RichText::new(label).size(15.0).color(WHITE)).clicked() {
                        c.card = kind;
                    }
                }
            });
            ui.add_space(12.0);
            card(ui, t, &preview(c.card, recap.character.as_ref(), own), false);
            ui.add_space(12.0);
            if super::button::Button::primary("Forward").show(ui, t).clicked() {
                act = Some(Act::Share(c.card));
            }
        }
    }
    act
}

/// The summary's numbers.
fn summary(ui: &mut Ui, s: &Stats) {
    let none = tr("None").to_string();
    let server = s.guilds.guilds.first();
    let emoji = s.emojis.emojis.first();
    let game = s.games.games.first();
    let rows = [
        (tr("Voice Minutes"), whole(s.voice.total_voice_minutes)),
        (tr("Messages Sent"), whole(s.messages.num_messages_sent)),
        (tr("Top Server Days"), whole(server.map_or(0.0, |g| g.num_days_interacted))),
        (tr("Top Server"), server.map_or_else(|| none.clone(), |g| g.guild.name.clone())),
        (tr("Emoji Sent"), whole(s.emojis.num_emojis_sent)),
        (tr("Favorite Emoji"), emoji.map_or_else(|| none.clone(), |e| if e.id.is_some() { format!(":{}:", e.name) } else { e.name.clone() })),
        (tr("Game Days"), whole(s.games.total_days_played)),
        (tr("Most Played Game"), game.map_or_else(|| none.clone(), |g| g.game.name.clone())),
        (tr("Power Level"), whole(s.power.power_level)),
    ];
    egui::Grid::new("checkpoint_summary").num_columns(2).spacing(vec2(32.0, 8.0)).show(ui, |ui| {
        for (label, value) in rows {
            text(ui, label, 15.0, Color32::from_white_alpha(180));
            ui.add(egui::Label::new(crate::style::bold(value).size(18.0).color(WHITE)).selectable(false));
            ui.end_row();
        }
    });
    // Discord's bar of up to six blocks for how high that level is.
    let filled = ((s.power.power_level_percentile / 100.0 * 6.0).round() as usize).clamp(1, 5);
    let (bar, _) = ui.allocate_exact_size(vec2(6.0 * 22.0, 10.0), Sense::hover());
    for i in 0..6 {
        let r = Rect::from_min_size(bar.min + vec2(i as f32 * 22.0, 0.0), vec2(18.0, 10.0));
        ui.painter().rect_filled(r, 2.0, palette(1).0.gamma_multiply(if i < filled { 1.0 } else { 0.3 }));
    }
}

/// The tabs and choices of the part (or parts) a page offers.
fn picker(ui: &mut Ui, c: &mut Checkpoint, nitro: bool) -> Option<Act> {
    let parts = c.page_parts();
    let recap = c.recap.as_ref()?;
    let (stats, saved) = (recap.stats.as_ref(), recap.character.as_ref());
    if !parts.contains(&c.tab) {
        c.tab = *parts.first()?;
    }
    if let Page::Pick(cat) = c.page {
        if let Some(s) = stats {
            let value = match cat {
                Cat::Voice => (tr("Voice minutes"), s.voice.total_voice_minutes),
                Cat::Messages => (tr("Messages sent"), s.messages.num_messages_sent),
                Cat::Servers => (tr("Days in top server"), s.guilds.guilds.first().map_or(0.0, |g| g.num_days_interacted)),
                Cat::Emoji => (tr("Emoji used"), s.emojis.num_emojis_sent),
                Cat::Games => (tr("Games played"), s.games.total_games_played),
                Cat::Days => (tr("Game days"), s.games.total_days_played),
            };
            let mut line = format!("{}: {}", value.0, whole(value.1));
            if let Some(p) = top_percent(s.percentile(cat.part())) {
                line = format!("{line} · {}", trf("Top {percent}%", &[("percent", &p)]));
            }
            text(ui, line, 15.0, Color32::from_white_alpha(200));
        }
    }
    let list = choices(c.tab, &c.picked);
    let open = |id: u8| lock(c.tab, id, stats, nitro, saved);
    let mut act = None;
    let mut tab = c.tab;
    if parts.len() > 1 {
        middle_row(ui, "tabs", |ui| {
            for &part in parts {
                if ui.selectable_label(tab == part, RichText::new(part.label()).size(14.0).color(WHITE)).clicked() {
                    tab = part;
                }
            }
        });
    }
    if c.tab == Part::Colourway && list.is_empty() {
        heading(ui, tr("No Outfit Selected"));
        text(ui, tr("Pick an outfit to choose its colorway."), 15.0, WHITE);
    }
    let earned = list.iter().filter(|(id, _)| piece(c.tab, *id).is_some_and(|p| p.rarity.is_some()) && open(*id) == Lock::Open).count();
    let total = list.iter().filter(|(id, _)| piece(c.tab, *id).is_some_and(|p| p.rarity.is_some())).count();
    if total > 0 {
        let words = match c.tab {
            Part::Base => tr("{earned}/{total} Bases Earned:"),
            Part::Outfit => tr("{earned}/{total} Outfits Earned:"),
            Part::Colourway => tr("{earned}/{total} Colorways Earned:"),
            Part::Face => tr("{earned}/{total} Expressions Earned:"),
            Part::Hat => tr("{earned}/{total} Headwear Earned:"),
            Part::Shoes => tr("{earned}/{total} Shoes Earned:"),
            Part::Wearable => tr("{earned}/{total} Wearables Earned:"),
            Part::Aura => tr("{earned}/{total} Auras Earned:"),
        };
        text(ui, words.replace("{earned}", &earned.to_string()).replace("{total}", &total.to_string()), 14.0, Color32::from_white_alpha(180));
    }
    // What the picked one is, above the grid so it stays in view.
    let worn = c.picked.get(c.tab);
    if let Some(&(id, name)) = list.iter().find(|(id, _)| *id == worn || (c.tab == Part::Outfit && *id == outfit_of(worn))) {
        let state = open(id);
        middle_row(ui, "name", |ui| {
            ui.add(egui::Label::new(crate::style::bold(name).size(16.0).color(WHITE)).selectable(false));
            if let Some(r) = piece(c.tab, id).and_then(|p| p.rarity) {
                ui.add(egui::Label::new(crate::style::bold(r.label()).size(13.0).color(r.colour())).selectable(false));
            }
        });
        if let Some(line) = explain(c.tab, id, state) {
            text(ui, line, 14.0, Color32::from_white_alpha(200));
        }
    }
    ui.add_space(8.0);
    const CELL: f32 = 64.0;
    let across = ((ui.available_width() / (CELL + 8.0)) as usize).max(1);
    let mut chosen: HashMap<u8, bool> = HashMap::new();
    chosen.insert(if c.tab == Part::Outfit { outfit_of(worn) } else { worn }, true);
    for line in list.chunks(across) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space((ui.available_width() - line.len() as f32 * (CELL + 8.0) + 8.0).max(0.0) / 2.0);
            for &(id, name) in line {
                let (r, resp) = ui.allocate_exact_size(vec2(CELL, CELL), Sense::click());
                let state = open(id);
                let on = chosen.contains_key(&id);
                let edge = if on { palette(1).0 } else { Color32::from_white_alpha(40) };
                ui.painter().rect(r, 10.0, Color32::from_white_alpha(if resp.hovered() { 40 } else { 20 }), Stroke::new(if on { 2.0 } else { 1.0_f32 }, edge));
                match piece(c.tab, id).map(|p| p.thumbnail).filter(|h| !h.is_empty()) {
                    Some(hash) => {
                        let dim = if state == Lock::Open { WHITE } else { Color32::from_white_alpha(70) };
                        egui::Image::new(asset(hash, 128)).tint(dim).paint_at(ui, r.shrink(4.0));
                    }
                    None => {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, tr("None"), FontId::proportional(13.0), Color32::from_white_alpha(180));
                    }
                }
                let label = match state {
                    Lock::Open => name.to_string(),
                    Lock::Locked => format!("{name}, {}", tr("Locked")),
                    Lock::NitroLocked => format!("{name}, {}", tr("Nitro locked")),
                };
                if state != Lock::Open {
                    ui.painter().text(r.right_bottom() - vec2(4.0, 3.0), Align2::RIGHT_BOTTOM, tr("Locked"), FontId::proportional(10.0), WHITE);
                }
                super::a11y(&resp, egui::WidgetType::Button, &label);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(label).clicked() {
                    act = Some(Act::Pick(c.tab, id));
                }
            }
        });
    }
    c.tab = tab;
    act
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats() -> Stats {
        serde_json::from_value(json!({
            "voice": { "total_voice_minutes": 90, "total_voice_minutes_percentile": 96 },
            "messages": { "num_messages_sent": 40, "num_messages_sent_percentile": 75 },
            "guilds": { "guilds": [{ "guild": { "id": "1", "name": "A" }, "num_days_interacted": 12, "num_days_interacted_percentile": 40 }] },
            "emojis": { "num_emojis_sent": 0, "emojis": [] },
            "games": { "total_games_played": 3, "games": [{ "game": { "id": "2", "name": "G" }, "num_sessions": 4 }], "total_days_played": 5, "total_days_played_percentile": 80 },
            "sidekick": { "user": { "id": "3", "username": "pal" }, "num_messages_sent": 2 },
            "users": [{ "user": { "id": "3", "username": "pal" } }],
            "power": { "power_level": 9000, "power_level_percentile": 88 }
        }))
        .unwrap()
    }

    #[test]
    fn pages_follow_what_you_did() {
        let own = pages(Some(&stats()));
        // No emoji this year: the lurking screen, then everyone's numbers.
        let at = own.iter().position(|p| *p == Page::Missing(Cat::Emoji)).unwrap();
        assert_eq!(own[at + 1], Page::Stats(Cat::Emoji));
        assert!(!own.contains(&Page::Missing(Cat::Voice)));
        assert!(own.contains(&Page::TopServer) && own.contains(&Page::Squad) && own.contains(&Page::Sidekick));
        assert_eq!(own.last(), Some(&Page::Share));

        let none = pages(None);
        assert!(!none.iter().any(|p| matches!(p, Page::Missing(_) | Page::TopServer | Page::Squad | Page::Sidekick)));
        assert_eq!(none.last(), Some(&Page::Summary));

        let mut alone = stats();
        alone.sidekick = None;
        assert!(!pages(Some(&alone)).iter().any(|p| matches!(p, Page::Squad | Page::Sidekick)));
    }

    #[test]
    fn it_opens_where_it_was_left() {
        let p = pages(Some(&stats()));
        assert_eq!(resume(&p, false, None), Page::Home);
        assert_eq!(resume(&p, false, Some("shoes")), Page::Missing(Cat::Emoji));
        assert_eq!(resume(&p, true, Some("shoes")), Page::Summary);
        assert_eq!(resume(&p, false, Some("nonsense")), Page::Home);
    }

    #[test]
    fn traits_are_earned_by_their_stat() {
        let s = stats();
        let at = |part: Part, rarity: Rarity| part.pieces().iter().find(|p| p.rarity == Some(rarity)).unwrap().id;
        // Voice is in the 96th percentile: even Ultra faces.
        assert_eq!(lock(Part::Face, at(Part::Face, Rarity::Ultra), Some(&s), false, None), Lock::Open);
        // Messages in the 75th: Rare yes, Epic no.
        assert_eq!(lock(Part::Outfit, at(Part::Outfit, Rarity::Rare), Some(&s), false, None), Lock::Open);
        assert_eq!(lock(Part::Outfit, at(Part::Outfit, Rarity::Epic), Some(&s), false, None), Lock::Locked);
        // Without stats only the starter kit, "None" and (with Nitro) Nitro's.
        let common = at(Part::Face, Rarity::Common);
        assert_eq!(lock(Part::Face, common, None, false, None), Lock::Locked);
        assert_eq!(lock(Part::Face, at(Part::Face, Rarity::Default), None, false, None), Lock::Open);
        assert_eq!(lock(Part::Hat, 0, None, false, None), Lock::Open);
        let nitro = at(Part::Face, Rarity::Nitro);
        assert_eq!(lock(Part::Face, nitro, Some(&s), false, None), Lock::NitroLocked);
        assert_eq!(lock(Part::Face, nitro, None, true, None), Lock::Open);
        // What you saved stays yours.
        let saved = Character { face: nitro, ..Default::default() };
        assert_eq!(lock(Part::Face, nitro, None, false, Some(&saved)), Lock::Open);
    }

    #[test]
    fn an_unsaved_character_keeps_only_what_is_allowed() {
        let recap = Recap { stats: Some(stats()), ..Default::default() };
        let nitro_face = traits::FACE.iter().find(|p| p.rarity == Some(Rarity::Nitro)).unwrap().id;
        let draft = Character { face: nitro_face, base: 4, ..Default::default() };
        let mut c = Checkpoint::new();
        c.loaded(recap, false, Some(("finalize", Some(draft))));
        assert_eq!((c.page, c.picked.face, c.picked.base), (Page::Finalize, 1, 4));
        // A locked preview holds you on its page.
        c.picked.face = nitro_face;
        assert_eq!(c.blocking(false), Some(Part::Face));
        assert_eq!(c.blocking(true), None);
    }

    #[test]
    fn the_character_is_sent_and_layered_as_discord_does() {
        let c = Character { base: 2, shoes: 3, outfit: 4, face: 5, hat: 6, wearable: 7, aura: 8 };
        assert_eq!(json!(c), json!({ "base": 2, "shoes": 3, "outfit": 4, "face": 5, "hat": 6, "wearable": 7, "aura": 8 }));
        assert_eq!(c.layers().len(), 7);
        assert_eq!(Character::default().layers().len(), 2, "a base and a face");
        // Wings go behind the body.
        let wings = Character { wearable: 1, ..Default::default() };
        assert_eq!(wings.layers()[0], piece(Part::Wearable, 1).unwrap().layer);
    }

    #[test]
    fn every_outfit_colour_belongs_to_a_listed_outfit() {
        let listed: Vec<u8> = choices(Part::Outfit, &Character::default()).iter().map(|c| c.0).collect();
        assert_eq!(listed.len(), 15, "none and fourteen");
        assert!(traits::OUTFIT.iter().all(|p| listed.contains(&outfit_of(p.id))));
        assert!(traits::COLOURWAYS.iter().all(|c| piece(Part::Outfit, c.0).is_some()));
    }

    #[test]
    fn cards_carry_only_what_their_kind_shows() {
        let s = stats();
        let c = Character { base: 4, ..Default::default() };
        let full = preview(CARD_DEFAULT, Some(&c), Some(&s));
        assert!(full.character.is_some() && full.stats.is_some());
        assert_eq!(full.card_color_palette, 2);
        assert!(preview(CARD_CHARACTER, Some(&c), Some(&s)).stats.is_none());
        assert!(preview(CARD_STATS, Some(&c), Some(&s)).character.is_none());
    }

    #[test]
    fn numbers_read_as_discords() {
        assert_eq!(top_percent(Some(49.0)), None);
        assert_eq!(top_percent(Some(99.7)), Some(1));
        assert_eq!(top_percent(Some(88.0)), Some(12));
        assert_eq!(compact(1_250_000_000.0), "1.3 billion");
        assert_eq!(compact(42_000.0), "42 thousand");
        assert_eq!(compact(999.0), "999");
        assert_eq!(duration(0.0), "0 minutes");
        assert_eq!(duration(45.0), "45m");
        assert_eq!(duration(600.0), "10h");
    }
}
