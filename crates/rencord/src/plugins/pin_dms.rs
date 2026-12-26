//! Local PinDMs categories. Native Discord pins live on the account independently.

use crate::{Category as PluginCategory, Plugin, PluginMeta, PluginSettings, SettingDef, SettingValue};
use discord::model::Id;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

pub const ID: &str = "PinDMs";
pub const CATEGORIES: &str = "categories";
pub const DM_COLLAPSED: &str = "dmSectionCollapsed";

pub struct PinDMs;

impl Plugin for PinDMs {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: ID,
            name: ID,
            description: "Right-click DMs and group DMs to pin them in categories above Direct Messages. Right-click a category to edit or reorder it.",
            authors: &["RustCord", "Vendicated", "Aria"],
            vencord_equivalent: Some(ID),
            default_enabled: false,
            category: PluginCategory::FriendsAndProfiles,
        }
    }

    fn settings(&self) -> Vec<SettingDef> {
        vec![
            SettingDef::select(
                "pinOrder", "Pin order", "How to order DMs inside each category.", "LastMessage",
                &[("LastMessage", "Most recent message"), ("Custom", "Custom (right-click DMs to reorder)")],
            ),
            SettingDef::bool("canCollapseDmSection", "Allow collapsing Direct Messages", "Click Direct Messages to hide or show uncategorised DMs.", false),
        ]
    }
}

#[derive(Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub color: u32,
    pub channels: Vec<Id>,
    #[serde(default)]
    pub collapsed: bool,
}

#[derive(Default)]
pub struct Pins {
    pub categories: Vec<Category>,
    pub custom: bool,
    pub dm_collapsed: Option<bool>,
    me: String,
    other: BTreeMap<String, Value>,
}

#[derive(Debug, PartialEq)]
pub enum DmRow {
    Category(usize),
    Direct,
    Channel(Id),
}

/// The groups as the plugin's first version kept them, for an account whose
/// list hasn't been saved since.
fn first_version(settings: &PluginSettings, me: &str) -> Result<Vec<Category>, &'static str> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Group {
        name: String,
        color: u32,
        channels: Vec<Id>,
        collapsed: bool,
    }
    let groups: Vec<Group> = match settings.values().get(&format!("groups:{me}")) {
        None => return Ok(Vec::new()),
        Some(SettingValue::Text(raw)) => serde_json::from_str(raw).map_err(|_| "PinDMs: invalid groups for this account")?,
        _ => return Err("PinDMs: invalid groups for this account"),
    };
    let category = |(i, g): (usize, Group)| Category { id: format!("group-{i}"), name: g.name, color: g.color, channels: g.channels, collapsed: g.collapsed };
    Ok(groups.into_iter().enumerate().map(category).collect())
}

impl Pins {
    /// Only decode the current account. Never replace an unreadable list with an empty one.
    pub fn load(settings: &PluginSettings, me: Id) -> Result<Self, &'static str> {
        let me = me.to_string();
        let mut other: BTreeMap<String, Value> = match settings.values().get(CATEGORIES) {
            None => BTreeMap::new(),
            Some(SettingValue::Text(raw)) => serde_json::from_str(raw).map_err(|_| "PinDMs: invalid category data")?,
            _ => return Err("PinDMs: invalid category data"),
        };
        let categories = match other.remove(&me) {
            Some(list) => serde_json::from_value(list).map_err(|_| "PinDMs: invalid categories for this account")?,
            None => first_version(settings, &me)?,
        };
        Ok(Self {
            categories,
            custom: settings.text("pinOrder") == "Custom",
            dm_collapsed: settings.bool("canCollapseDmSection").then(|| settings.bool(DM_COLLAPSED)),
            me,
            other,
        })
    }

    pub fn encode(mut self) -> serde_json::Result<SettingValue> {
        self.other.insert(self.me, serde_json::to_value(self.categories)?);
        serde_json::to_string(&self.other).map(SettingValue::Text)
    }

    pub fn pin(&mut self, channel: Id, target: Option<usize>) {
        if target.is_some_and(|i| i >= self.categories.len() || self.categories[i].channels.contains(&channel)) {
            return;
        }
        for category in &mut self.categories {
            category.channels.retain(|&id| id != channel);
        }
        if let Some(i) = target {
            self.categories[i].channels.push(channel);
        }
    }

    /// `dms` is the store's newest-first list. Stale pins never resurrect closed DMs or requests.
    /// What's collapsed still shows the DMs `needed` picks (the open one, those with new messages).
    pub fn rows(&self, mut dms: Vec<Id>, native: &HashSet<Id>, needed: impl Fn(Id) -> bool) -> Vec<DmRow> {
        let mut rows = Vec::with_capacity(dms.len() + self.categories.len() + 1);
        if !self.categories.is_empty() {
            let mut remaining: HashMap<_, _> = dms.iter().enumerate().map(|(i, &id)| (id, i)).collect();
            for (i, category) in self.categories.iter().enumerate() {
                rows.push(DmRow::Category(i));
                let mut pins = Vec::new();
                for &id in &category.channels {
                    if let Some(rank) = remaining.remove(&id) {
                        if !category.collapsed || needed(id) {
                            pins.push((rank, id));
                        }
                    }
                }
                if !self.custom {
                    pins.sort_unstable();
                }
                rows.extend(pins.into_iter().map(|(_, id)| DmRow::Channel(id)));
            }
            dms.retain(|id| remaining.contains_key(id));
        }
        rows.push(DmRow::Direct);
        if self.dm_collapsed == Some(true) {
            dms.retain(|id| needed(*id));
        }
        dms.sort_by_key(|id| !native.contains(id));
        rows.extend(dms.into_iter().map(DmRow::Channel));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DmRow::{Category, Channel, Direct};

    const IMPORT: &str = r#"{
        "1":[{"id":"a","name":"Team","color":123,"channels":["3","9","2"]},
             {"id":"b","name":"Other","color":0,"channels":[],"collapsed":true}],
        "2":[{"id":"c","name":"Study","color":45,"channels":["7"]}]
    }"#;

    fn settings() -> PluginSettings {
        let plugin = crate::plugins::builtin().into_iter().find(|p| p.meta().id == "PinDMs").unwrap();
        let mut s = PluginSettings::new(plugin.settings(), Default::default());
        s.set("categories", SettingValue::Text(IMPORT.into()));
        s
    }

    #[test]
    fn missing_data_is_new_but_corrupt_data_cannot_be_overwritten() {
        let mut s = PluginSettings::default();
        assert!(Pins::load(&s, Id(1)).unwrap().categories.is_empty());
        for raw in ["", "[]", "null", "{", r#"{"1":[{}]}"#] {
            s.set("categories", SettingValue::Text(raw.into()));
            assert!(Pins::load(&s, Id(1)).is_err());
        }
    }

    #[test]
    fn last_message_and_custom_use_only_open_dms_and_keep_native_pins_first() {
        let mut s = settings();
        assert_eq!(s.text("pinOrder"), "LastMessage");
        let dms = vec![Id(1), Id(2), Id(3), Id(4)];
        let native = HashSet::from([Id(3), Id(4)]);
        let pins = Pins::load(&s, Id(1)).unwrap();
        assert_eq!(pins.rows(dms.clone(), &native, |_| false), [
            Category(0), Channel(Id(2)), Channel(Id(3)), Category(1), Direct, Channel(Id(4)), Channel(Id(1))
        ]);
        s.set("pinOrder", SettingValue::Text("Custom".into()));
        let pins = Pins::load(&s, Id(1)).unwrap();
        assert_eq!(pins.rows(dms, &native, |_| false), [
            Category(0), Channel(Id(3)), Channel(Id(2)), Category(1), Direct, Channel(Id(4)), Channel(Id(1))
        ]);
    }

    #[test]
    fn collapsed_pins_keep_what_is_needed_and_direct_collapse_is_opt_in() {
        let mut s = settings();
        s.set("dmSectionCollapsed", SettingValue::Bool(true));
        let mut pins = Pins::load(&s, Id(1)).unwrap();
        pins.categories[0].collapsed = true;
        let dms = vec![Id(1), Id(2), Id(3)];
        assert_eq!(pins.rows(dms.clone(), &HashSet::new(), |id| id == Id(3)), [
            Category(0), Channel(Id(3)), Category(1), Direct, Channel(Id(1))
        ]);
        s.set("categories", pins.encode().unwrap());
        s.set("canCollapseDmSection", SettingValue::Bool(true));
        s.set("dmSectionCollapsed", SettingValue::Bool(true));
        let pins = Pins::load(&s, Id(1)).unwrap();
        assert_eq!(pins.rows(dms.clone(), &HashSet::new(), |_| false), [Category(0), Category(1), Direct]);
        assert_eq!(pins.rows(dms, &HashSet::new(), |id| id == Id(1)), [Category(0), Category(1), Direct, Channel(Id(1))]);
    }

    #[test]
    fn groups_of_the_plugins_first_version_are_carried_over() {
        let mut s = PluginSettings::default();
        s.set("groups:1", SettingValue::Text(r#"[{"name":"Crabs","color":3447003,"channels":["7","5"],"collapsed":true},{"name":"Work","channels":["9"]}]"#.into()));
        let mut pins = Pins::load(&s, Id(1)).unwrap();
        let seen: Vec<_> = pins.categories.iter().map(|c| (c.name.as_str(), c.color, c.channels.clone(), c.collapsed)).collect();
        assert_eq!(seen, [("Crabs", 3447003, vec![Id(7), Id(5)], true), ("Work", 0, vec![Id(9)], false)]);
        assert_ne!(pins.categories[0].id, pins.categories[1].id);
        assert!(Pins::load(&s, Id(2)).unwrap().categories.is_empty(), "another account's stay its own");
        // Once saved, the new list counts, also when it has been emptied.
        pins.categories.clear();
        s.set(CATEGORIES, pins.encode().unwrap());
        assert!(Pins::load(&s, Id(1)).unwrap().categories.is_empty());
        // One that can't be read is said, not replaced.
        s.set("groups:3", SettingValue::Text("{".into()));
        assert!(Pins::load(&s, Id(3)).is_err());
    }

    #[test]
    fn changes_are_private_to_the_active_account() {
        let mut s = settings();
        let mut pins = Pins::load(&s, Id(1)).unwrap();
        pins.pin(Id(3), Some(1));
        pins.pin(Id(4), Some(1));
        pins.pin(Id(4), Some(1));
        pins.pin(Id(2), None);
        pins.categories[1].channels.swap(0, 1);
        pins.categories.swap(0, 1);
        s.set("categories", pins.encode().unwrap());
        let pins = Pins::load(&s, Id(1)).unwrap();
        assert_eq!(pins.categories[0].channels, [Id(4), Id(3)]);
        assert_eq!(pins.categories[1].channels, [Id(9)]);
        assert_eq!(Pins::load(&s, Id(2)).unwrap().categories[0].channels, [Id(7)]);
        assert!(Pins::load(&s, Id(3)).unwrap().categories.is_empty());
    }
}
