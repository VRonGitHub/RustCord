//! Rencord's StaffTag: who gets a mark beside their name, which one and in which colour.

use crate::app::RustCord;
use crate::store::Store;
use crate::style::icon;
use discord::model::{channel_kind, Id, User};
use eframe::egui::Color32;
use rencord::plugins::staff_tag::{Staff, ID};

/// What stands beside the name of someone who runs a place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StaffMark {
    pub icon: &'static str,
    pub label: &'static str,
    pub color: Color32,
}

impl StaffMark {
    pub(super) fn owner() -> Self {
        Self { icon: icon::CROWN, label: crate::i18n::tr(Staff::ServerOwner.label()), color: super::group_dm::CROWN }
    }
}

impl RustCord {
    /// `user`'s mark in `guild` (or the group or thread `channel`). `roles` are theirs,
    /// looked up when empty.
    pub(super) fn staff_tag(&self, guild: Option<Id>, channel: Option<Id>, user: &User, roles: &[Id]) -> Option<StaffMark> {
        if self.rencord.enabled(rencord::plugins::force_owner_crown::ID).is_some() {
            let owner = guild.and_then(|gid| self.store.guilds.get(&gid)).and_then(|g| g.guild.owner_id);
            if rencord::plugins::force_owner_crown::is_owner(owner, user.id) {
                return Some(StaffMark::owner());
            }
        }
        self.rencord.enabled(ID)?;
        let (staff, color) = staff_of(&self.store, guild, channel, user, roles)?;
        Some(StaffMark {
            icon: match staff {
                _ if staff.is_owner() => icon::CROWN,
                Staff::ThreadOwner => icon::THREAD,
                _ => icon::SHIELD,
            },
            label: crate::i18n::tr(staff.label()),
            color,
        })
    }
}

/// Who `user` is there, and their mark's colour: their role's, else one per kind.
fn staff_of(store: &Store, guild: Option<Id>, channel: Option<Id>, user: &User, roles: &[Id]) -> Option<(Staff, Color32)> {
    let owned = channel.and_then(|id| store.channels.get(&id)).filter(|c| c.guild_id == guild && c.owner_id == Some(user.id));
    if owned.is_some_and(|c| c.kind == channel_kind::GROUP_DM) {
        return Some((Staff::GroupOwner, super::group_dm::CROWN));
    }
    let gid = guild?;
    let g = &store.guilds.get(&gid)?.guild;
    let known = if !roles.is_empty() {
        Some(roles)
    } else if store.me_id() == Some(user.id) {
        store.my_roles.get(&gid).map(Vec::as_slice)
    } else {
        store.members.get(&(gid, user.id)).map(|m| m.roles.as_slice())
    };
    let roles = known.unwrap_or_default();
    let staff = if g.owner_id == Some(user.id) {
        Staff::ServerOwner
    } else if user.bot {
        // A bot is given permissions to do its job: it runs nothing.
        return None;
    } else if owned.is_some_and(|c| channel_kind::is_thread(c.kind)) {
        Staff::ThreadOwner
    } else {
        // (The role everyone has goes by the server's own ID.)
        let bits = g.roles.iter().filter(|r| r.id == gid || roles.contains(&r.id)).fold(0, |bits, r| bits | r.permission_bits());
        Staff::of_permissions(bits)?
    };
    let color = store.role_color(guild, roles).map(crate::style::rgb).unwrap_or(match staff {
        Staff::ServerOwner | Staff::GroupOwner => super::group_dm::CROWN,
        Staff::ThreadOwner => Color32::from_rgb(90, 180, 255),
        Staff::Administrator => Color32::from_rgb(250, 110, 115),
        Staff::Moderator => Color32::from_rgb(70, 206, 160),
    });
    Some((staff, color))
}

#[cfg(test)]
mod tests {
    use super::*;
    use discord::model::permissions;
    use serde_json::json;

    /// A server of 2's with an administrator role (7) and a moderator role (8).
    fn store() -> Store {
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" },
            "guilds": [{
                "id": "500",
                "properties": { "name": "S", "owner_id": "2" },
                "roles": [
                    { "id": "500", "name": "@everyone", "permissions": permissions::VIEW_CHANNEL.to_string() },
                    { "id": "7", "name": "Admin", "permissions": permissions::ADMINISTRATOR.to_string() },
                    { "id": "8", "name": "Mods", "permissions": permissions::MANAGE_THREADS.to_string() },
                ],
                "channels": [],
            }],
        }));
        store
    }

    #[test]
    fn a_bot_gets_no_mark_for_its_permissions() {
        let store = store();
        let who = |id: u64, bot: bool, roles: &[Id]| {
            let user = User { id: Id(id), bot, ..Default::default() };
            staff_of(&store, Some(Id(500)), None, &user, roles).map(|(staff, _)| staff)
        };
        assert_eq!(who(3, true, &[Id(7)]), None, "a bot with Administrator");
        assert_eq!(who(3, true, &[Id(8)]), None);
        assert_eq!(who(4, false, &[Id(7)]), Some(Staff::Administrator));
        assert_eq!(who(4, false, &[Id(8)]), Some(Staff::Moderator));
        assert_eq!(who(4, false, &[]), None);
        assert_eq!(who(2, false, &[]), Some(Staff::ServerOwner));
        assert_eq!(who(2, true, &[Id(7)]), Some(Staff::ServerOwner), "a bot can own a server it made");
    }
}
