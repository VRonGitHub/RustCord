//! Discord's "apex" experiments: which variant of each experiment the
//! signed-in account is in. READY brings them (`apex_experiments`), keyed by
//! a murmur3 hash of the experiment's name, and Discord web decides with them
//! what its pages show (the Nitro Home's cards, for one). RustCord reads the
//! same assignments, so it shows what web shows; it never asks for more.
//! Experiments run per server come with each server (`experiments`), and
//! count only while the account is let in on them too.

use crate::store::murmur3;
use discord::Id;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Apex units: experiments assigned per account (installations are `2`).
const USER_UNIT: &str = "1";

/// The account's assignment opens a per-server experiment to it.
const USE_AS_ELIGIBILITY: u64 = 8;

/// Variants by the hash of the experiment's name.
type Variants = HashMap<u32, i32>;

#[derive(Default)]
pub struct Experiments {
    mine: Variants,
    /// The per-server experiments this account may see.
    eligible: HashSet<u32>,
    guilds: HashMap<Id, Variants>,
}

/// `[[hash, variant, flags, revision, …], …]`, as (hash, variant, flags).
fn assignments(v: &Value) -> impl Iterator<Item = (u32, i32, u64)> + '_ {
    v["assignments"].as_array().into_iter().flatten().filter_map(|a| {
        // Hashes are unsigned, but take a signed spelling too.
        let hash = a[0].as_u64().map(|h| h as u32).or_else(|| a[0].as_i64().map(|h| h as u32))?;
        Some((hash, i32::try_from(a[1].as_i64()?).ok()?, a[2].as_u64().unwrap_or(0)))
    })
}

impl Experiments {
    /// READY's `apex_experiments`:
    /// `{"assignments": {"1": {"<user id>": {"assignments": [[hash, variant, flags, revision, …], …]}}}}`.
    pub fn from_ready(v: &Value, me: Option<Id>) -> Self {
        let units = &v["assignments"][USER_UNIT];
        let mine = me.and_then(|me| units.get(me.to_string())).or_else(|| units.as_object().and_then(|u| u.values().next()));
        let mut out = Self::default();
        for (hash, variant, flags) in mine.into_iter().flat_map(assignments) {
            out.mine.insert(hash, variant);
            if flags & USE_AS_ELIGIBILITY != 0 {
                out.eligible.insert(hash);
            }
        }
        if !v.is_null() {
            // (Numbers of Discord's own, nothing about the account.)
            let mut on: Vec<String> = out.mine.iter().filter(|(h, v)| **v > 0 || out.eligible.contains(h)).map(|(h, v)| format!("{h}={v}")).collect();
            on.sort();
            log::info!("experiments Discord turned on for this account: {}", if on.is_empty() { "none".into() } else { on.join(" ") });
        }
        out
    }

    /// A server's own assignments, from its `experiments` in READY or
    /// GUILD_CREATE; a server without them keeps what it had.
    pub fn read_guild(&mut self, guild: Id, v: &Value) {
        if v.is_object() {
            self.guilds.insert(guild, assignments(v).map(|(hash, variant, _)| (hash, variant)).collect());
        }
    }

    pub fn variant(&self, name: &str) -> Option<i32> {
        self.mine.get(&murmur3(name.as_bytes())).copied()
    }

    /// The variant a per-server experiment has in `guild`, for an account
    /// that may see it.
    pub fn guild_variant(&self, guild: Id, name: &str) -> Option<i32> {
        let hash = murmur3(name.as_bytes());
        self.eligible.contains(&hash).then(|| self.guilds.get(&guild)?.get(&hash).copied()).flatten()
    }

    pub fn guild_on(&self, guild: Id, name: &str) -> bool {
        self.guild_variant(guild, name).is_some_and(|v| v > 0)
    }

    /// In any variant but the control (0) one: what every experiment RustCord
    /// reads means by "on".
    pub fn on(&self, name: &str) -> bool {
        self.variant(name).is_some_and(|v| v > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn names_hash_like_discord_web() {
        // As Discord web's ApexExperimentStore keys them (read 2026-12-12).
        assert_eq!(murmur3(b"2026-03-croissant"), 1066661833);
        assert_eq!(murmur3(b"2026-11-norbs"), 3238515534);
        assert_eq!(murmur3(b"2026-09-nitro-file-upload-rollout"), 981354709);
        assert_eq!(murmur3(b"2026-10-nitro-home-badge-directory"), 3989650841);
    }

    #[test]
    fn a_servers_experiment_needs_the_account_let_in() {
        let spaces = murmur3(b"2026-09-guild-spaces");
        let ready = |flags: u64| json!({ "assignments": { "1": { "42": { "assignments": [[spaces, 0, flags, 1]] } } } });
        let guild = json!({ "evaluation_id": "x", "assignments": [[spaces, 1, 0, 1], [7, 2, 0, 1]] });
        let mut x = Experiments::from_ready(&ready(USE_AS_ELIGIBILITY), Some(Id(42)));
        assert!(!x.guild_on(Id(1), "2026-09-guild-spaces"));
        x.read_guild(Id(1), &guild);
        assert!(x.guild_on(Id(1), "2026-09-guild-spaces"));
        assert!(!x.guild_on(Id(2), "2026-09-guild-spaces"), "another server's doesn't count");
        assert!(!x.on("2026-09-guild-spaces"), "the account's own variant is the control");
        // A server sent again without them keeps them.
        x.read_guild(Id(1), &Value::Null);
        assert!(x.guild_on(Id(1), "2026-09-guild-spaces"));
        let mut out = Experiments::from_ready(&ready(0), Some(Id(42)));
        out.read_guild(Id(1), &guild);
        assert!(!out.guild_on(Id(1), "2026-09-guild-spaces"), "not let in");
    }

    #[test]
    fn reads_the_accounts_assignments() {
        let ready = json!({ "assignments": {
            "1": { "42": { "evaluation_id": "x", "assignments": [[1066661833u32, 1, 2, 3, 1, null], [3989650841u32, 0, 2, 1, 0, null]] } },
            "2": { "7": { "assignments": [[3238515534u32, 1, 0, 1, 1, null]] } },
        }});
        let x = Experiments::from_ready(&ready, Some(Id(42)));
        assert!(x.on("2026-03-croissant"));
        assert_eq!(x.variant("2026-10-nitro-home-badge-directory"), Some(0));
        assert!(!x.on("2026-10-nitro-home-badge-directory"));
        // Installation units aren't the account's.
        assert!(!x.on("2026-11-norbs"));
        assert!(!Experiments::from_ready(&Value::Null, None).on("2026-03-croissant"));
    }
}
