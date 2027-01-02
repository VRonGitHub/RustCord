//! Voice regions. A voice channel whose region is set shows a pill with its
//! country's flag and two letters, whether you have joined or not. One on
//! Automatic gets a region as its call starts, and Discord tells only those in
//! the call which: there the pill shows while you are in it.
//!
//! Whoever may edit the channel picks another region from the pill, or under
//! Region in the channel's menu.

use super::channel_menu::ChannelAct;
use super::guild_menu::Row;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::style::Theme;
use discord::model::{Channel, Id};
use eframe::egui::{self, pos2, vec2, Align2, CursorIcon, Rect, Response, Sense, Stroke, Ui, WidgetType};

/// Discord's answer with its regions.
pub(super) const TAG: &str = "ss:voice-regions";
const MANAGE_CHANNELS: u64 = 1 << 4;

/// The pill's width, and the room it takes from the row's end.
const WIDTH: f32 = 44.0;
pub(super) const ROOM: f32 = WIDTH + 6.0;

/// Discord's regions as it names them, until it has answered with its list.
const REGIONS: &[(&str, &str)] = &[
    ("brazil", "Brazil"),
    ("hongkong", "Hong Kong"),
    ("india", "India"),
    ("japan", "Japan"),
    ("rotterdam", "Rotterdam"),
    ("singapore", "Singapore"),
    ("southafrica", "South Africa"),
    ("sydney", "Sydney"),
    ("us-central", "US Central"),
    ("us-east", "US East"),
    ("us-south", "US South"),
    ("us-west", "US West"),
];

/// The country a region is in, by its ID ("us-east") or by the name of a
/// voice server there ("rotterdam1234", "c-lhr09-6118dde8": by airport).
fn country(name: &str) -> Option<&'static str> {
    let place = name.strip_prefix("c-").and_then(|rest| rest.get(..3)).unwrap_or(name).trim_end_matches(|c: char| c.is_ascii_digit());
    Some(match place {
        "us-central" | "us-east" | "us-south" | "us-west" | "atlanta" | "newark" | "oregon" | "santa-clara" | "seattle" => "US",
        "atl" | "dfw" | "den" | "ewr" | "iad" | "lax" | "mia" | "ord" | "pdx" | "phx" | "sea" | "sjc" => "US",
        "brazil" | "gru" => "BR",
        "buenos-aires" | "eze" => "AR",
        "santiago" | "scl" => "CL",
        "montreal" | "yul" | "yyz" => "CA",
        "rotterdam" | "amsterdam" | "ams" | "rtm" => "NL",
        "frankfurt" | "fra" => "DE",
        "london" | "lhr" => "GB",
        "madrid" | "mad" => "ES",
        "milan" | "mxp" => "IT",
        "bucharest" | "otp" => "RO",
        "stockholm" | "arn" => "SE",
        "finland" | "hel" => "FI",
        "warsaw" | "waw" => "PL",
        "paris" | "cdg" => "FR",
        "russia" | "st-pete" | "led" | "dme" => "RU",
        "dubai" | "dxb" | "fjr" => "AE",
        "dammam" | "dmm" | "jed" => "SA",
        "tel-aviv" | "tlv" => "IL",
        "southafrica" | "jnb" => "ZA",
        "india" | "bom" | "del" | "maa" => "IN",
        "japan" | "nrt" | "kix" => "JP",
        "south-korea" | "icn" => "KR",
        "hongkong" | "hkg" => "HK",
        "singapore" | "sin" => "SG",
        "jakarta" | "cgk" => "ID",
        "sydney" | "syd" => "AU",
        _ => return None,
    })
}

/// The picture of a country's flag.
fn flag(country: &str) -> String {
    let letters: String = country.bytes().filter_map(|b| char::from_u32(0x1F1E6 + u32::from(b.wrapping_sub(b'A')))).collect();
    crate::emoji::twemoji_url(&letters)
}

/// What a voice channel's pill shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pill {
    country: &'static str,
    /// The region's name; None on Automatic.
    region: Option<String>,
}

impl RustCord {
    fn region_name<'a>(&'a self, id: &'a str) -> &'a str {
        let told = match self.api_result(TAG) {
            Some(Ok(serde_json::Value::Array(list))) => list.iter().find(|r| r["id"] == id).and_then(|r| r["name"].as_str()),
            _ => None,
        };
        told.or_else(|| REGIONS.iter().find(|r| r.0 == id).map(|r| r.1)).unwrap_or(id)
    }

    /// The regions to pick from: ID and name.
    fn regions(&self) -> Vec<(String, String)> {
        let told: Vec<_> = match self.api_result(TAG) {
            Some(Ok(serde_json::Value::Array(list))) => list
                .iter()
                .filter(|r| r["deprecated"] != true)
                .filter_map(|r| Some((r["id"].as_str()?.to_owned(), r["name"].as_str()?.to_owned())))
                .collect(),
            _ => Vec::new(),
        };
        if told.is_empty() { REGIONS.iter().map(|(id, name)| (id.to_string(), name.to_string())).collect() } else { told }
    }

    pub(super) fn region_pill(&self, c: &Channel) -> Option<Pill> {
        if let Some(region) = c.rtc_region.as_deref() {
            return Some(Pill { country: country(region)?, region: Some(self.region_name(region).to_owned()) });
        }
        let server = self.voice.as_ref().filter(|v| v.channel == c.id).and_then(|v| v.server.as_ref())?;
        Some(Pill { country: country(&crate::voice_call::endpoint_name(&server.1))?, region: None })
    }

    fn may_set_region(&self, c: &Channel) -> bool {
        self.store.channel_perms(c).is_some_and(|p| p & MANAGE_CHANNELS != 0)
    }

    /// The regions are about to be listed for `ch`: Discord's own list, once.
    pub(super) fn regions_wanted(&mut self, ch: Id) {
        if self.store.channels.get(&ch).is_some_and(|c| discord::model::channel_kind::is_voice(c.kind) && self.may_set_region(c)) {
            self.api_get_once(TAG, "/voice/regions");
        }
    }

    /// The pill at the end of `row`, and where its list opens.
    pub(super) fn region_pill_ui(&self, ui: &mut Ui, t: &Theme, row: Rect, ch: Id, pill: &Pill) -> (Response, egui::Pos2) {
        let at = Rect::from_min_size(pos2(row.right() - 16.0 - WIDTH, row.center().y - 9.0), vec2(WIDTH, 18.0));
        let may = self.store.channels.get(&ch).is_some_and(|c| self.may_set_region(c));
        // (Without the permission a click is the row's: it joins.)
        let mut resp = ui.interact(at, egui::Id::new(("region_pill", ch.0)), if may { Sense::click() } else { Sense::hover() });
        let about = trf("Region: {name}", &[("name", &pill.region.as_deref().unwrap_or_else(|| tr("Automatic")))]);
        if may {
            resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            super::a11y(&resp, WidgetType::Button, &about);
        }
        let p = ui.painter();
        p.rect(at.shrink(0.5), 9.0, if may && resp.hovered() { t.bg_hover } else { t.bg_secondary_alt }, Stroke::new(1.0_f32, t.controls.active));
        let picture = Rect::from_center_size(pos2(at.left() + 13.0, at.center().y), vec2(14.0, 14.0));
        egui::Image::new(flag(pill.country)).texture_options(super::SMOOTH).paint_at(ui, picture);
        p.text(pos2(at.left() + 31.0, at.center().y), Align2::CENTER_CENTER, pill.country, crate::style::medium(11.0), super::badges::subtle(t));
        (resp.on_hover_text(about), at.left_bottom() + vec2(0.0, 4.0))
    }

    /// The pill's list: the channel's menu with nothing but its regions.
    pub(super) fn open_region_menu(&mut self, ch: Id, at: egui::Pos2) {
        self.open_channel_menu(ch, at);
        self.ctx.data_mut(|d| d.insert_temp(menu_id(), true));
    }

    /// Automatic, then every region.
    pub(super) fn region_rows(&self, c: &Channel) -> Vec<Row<ChannelAct>> {
        let now = c.rtc_region.as_deref();
        let mut rows = vec![Row::Radio { label: tr("Automatic").into(), sub: None, on: now.is_none(), act: ChannelAct::Region(None) }, Row::Sep];
        rows.extend(self.regions().into_iter().zip(0..).map(|((id, label), n)| Row::Picture {
            image: country(&id).map(flag),
            label,
            on: now == Some(&id),
            act: ChannelAct::Region(Some(n)),
        }));
        rows
    }

    /// "Region ▸" for the channel's menu, if you may set it.
    pub(super) fn region_row(&self, c: &Channel) -> Option<Row<ChannelAct>> {
        if !discord::model::channel_kind::is_voice(c.kind) || !self.may_set_region(c) {
            return None;
        }
        let now = c.rtc_region.as_deref().map_or(tr("Automatic"), |id| self.region_name(id));
        Some(Row::Sub { glyph: None, label: tr("Region").into(), sub: Some(now.into()), rows: self.region_rows(c) })
    }

    pub(super) fn set_region(&mut self, ch: Id, n: Option<u8>) {
        let region = n.and_then(|n| self.regions().into_iter().nth(n.into())).map(|(id, _)| id);
        if n.is_some() != region.is_some() || self.store.channels.get(&ch).is_none_or(|c| c.rtc_region == region) {
            return;
        }
        self.backend.send(crate::backend::Command::EditChannel { channel: ch, patch: serde_json::json!({ "rtc_region": region }) });
    }
}

/// Set while the channel's menu is the pill's list.
pub(super) fn menu_id() -> egui::Id {
    egui::Id::new("channel_region_menu")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_and_a_voice_server_name_their_country() {
        for (id, name) in REGIONS {
            assert!(country(id).is_some(), "{name}");
        }
        assert_eq!((country("us-east"), country("rotterdam1234"), country("c-lhr09-6118dde8")), (Some("US"), Some("NL"), Some("GB")));
        // (None known: no pill.)
        assert_eq!((country("atlantis"), country("c-"), country("c-é1")), (None, None, None));
    }

    #[test]
    fn two_letters_make_a_flag() {
        assert_eq!(flag("NL"), crate::emoji::twemoji_url("\u{1F1F3}\u{1F1F1}"));
    }
}
