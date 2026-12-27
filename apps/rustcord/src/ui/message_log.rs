//! Search the active account's MessageLogger archive without fetching history.

use crate::app::RustCord;
use crate::i18n::tr;
use eframe::egui::{self, Context, Order, TextEdit};
use rencord::plugins::MessageLogger;

#[derive(Clone, Default)]
struct Search {
    query: String,
    deleted: Option<bool>,
}

fn id() -> egui::Id { egui::Id::new("message_log") }

pub(super) fn open(ctx: &Context) {
    ctx.data_mut(|d| d.insert_temp(id(), Search::default()));
    ctx.move_to_top(egui::LayerId::new(Order::Tooltip, id()));
}

impl RustCord {
    pub(super) fn message_log(&mut self, ctx: &Context) {
        let Some(mut search) = ctx.data(|d| d.get_temp::<Search>(id())) else { return };
        let Some(me) = self.store.me_id() else { return };
        let Some(entry) = self.rencord.enabled("MessageLogger") else { return };
        let plugin: &dyn std::any::Any = &*entry.plugin;
        let Some(log) = plugin.downcast_ref::<MessageLogger>() else { return };
        let mut show = true;
        let mut jump = None;
        egui::Window::new(tr("Message log")).id(id()).order(Order::Tooltip).open(&mut show)
            .default_size([560.0, 420.0]).collapsible(false).show(ctx, |ui| {
                ui.add(TextEdit::singleline(&mut search.query).char_limit(200).desired_width(f32::INFINITY).hint_text(tr("Search messages, authors, channels or dates")));
                ui.horizontal_wrapped(|ui| {
                    for (value, label) in [(None, "All"), (Some(true), "Deleted"), (Some(false), "Edited")] {
                        ui.selectable_value(&mut search.deleted, value, tr(label));
                    }
                });
                let q = search.query.trim().to_lowercase();
                let mut count = 0;
                crate::ui::scroll::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    for r in log.records(me, &entry.settings) {
                        if search.deleted.is_some_and(|d| d != r.deleted) { continue; }
                        let channel = self.store.channels.get(&r.channel).filter(|c| !self.store.is_hidden(c));
                        let name = channel.map_or_else(|| r.channel.to_string(), |c| self.store.label(c).to_string());
                        let kind = tr(if r.deleted { "Deleted" } else { "Edited" });
                        let title = format!("{kind} · {} · {name} · {}", r.author, super::format_unix(r.time as i64, 'f'));
                        if !q.is_empty() && !title.to_lowercase().contains(&q) && !r.text.to_lowercase().contains(&q) { continue; }
                        count += 1;
                        ui.separator();
                        let row = ui.add_enabled(channel.is_some(), egui::Button::new(format!("{title}\n{}", r.text)).wrap().frame(false));
                        if row.clicked() { jump = Some(r.channel); }
                    }
                    if count == 0 { ui.label(tr("No matching log entries.")); }
                });
            });
        ctx.data_mut(|d| {
            if show && jump.is_none() { d.insert_temp(id(), search); } else { d.remove::<Search>(id()); }
        });
        if let Some(channel) = jump {
            self.plugin_search.window = None;
            self.close_settings(ctx);
            self.current_guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
            self.select_channel(Some(channel));
        }
    }
}
