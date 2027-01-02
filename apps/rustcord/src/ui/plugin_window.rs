//! A plugin's window in Settings → Rencord Plugins: what it does, who made it, its switch and
//! its settings, in rows like the ones of Discord's own settings.

use super::button::{Button, Size};
use super::plugin_page::{about_port, icon_tile, Asked};
use super::plugin_search::marked;
use super::select::{field_fill, option, Select};
use super::settings::{note, range_slider, switch_in, SWITCH};
use super::soundboard::MicApps;
use super::a11y;
use crate::i18n::{tr, trf};
use crate::mcp::{setup::Setup, State};
use crate::style::{bold_font, medium, overlay, Theme};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, DragValue, FontId, Frame, Id, Label, Layout, Margin, Rect, Response, RichText, Rounding, Sense, Stroke, TextEdit, Ui, WidgetInfo,
    WidgetType,
};
use rencord::{Entry, SettingDef, SettingKind, SettingValue};
use std::ops::RangeInclusive;

/// The window's width, where RustCord's own has room for it.
const WIDTH: f32 = 520.0;
/// The narrowest a setting's text gets beside its control; where it would be narrower, the
/// control goes under it.
const TEXT_W: f32 = 200.0;
/// A drop-down beside its text, and a number.
const CHOICE_W: f32 = 200.0;
const NUMBER_W: f32 = 72.0;
/// Between a setting's text and the control beside it.
const GAP: f32 = 16.0;
/// Between two settings.
const APART: f32 = 20.0;

/// Draws the window of plugin number `i`. True when it's closed.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(ctx: &egui::Context, t: &Theme, i: usize, e: &Entry, words: &[String], mic_apps: &mut MicApps, (setup, mcp): (&Setup, &State), asked: &mut Asked) -> bool {
    let screen = ctx.screen_rect().size();
    let width = WIDTH.min(screen.x - 96.0).max(240.0);
    let closed = super::guild_menu::dialog_card(ctx, t, width, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let top = ui.cursor().top();
        head(ui, t, e);
        ui.add_space(12.0);
        ui.add(Label::new(RichText::new(tr(e.meta.description)).size(15.0).color(t.text_normal)).wrap());
        ui.add_space(16.0);
        if let Some(on) = on_row(ui, t, e) {
            asked.toggles.push((i, on));
        }
        if let Some(why) = &e.crashed {
            ui.add_space(8.0);
            ui.add(Label::new(RichText::new(tr(why)).size(14.0).color(t.danger)).wrap());
        }
        ui.add_space(20.0);
        // What's below scrolls where it would make the window too tall. (The height is asked for
        // outright: the window keeps the size of its first frame, which would cut the list short.)
        let used = ui.cursor().top() - top;
        let tall = (screen.y - 96.0 - used).min(screen.y * 0.6).max(160.0);
        let area = super::scroll::vertical().id_salt(("plugin_window", e.meta.id)).max_height(tall).min_scrolled_height(tall);
        super::scroll::in_margin(ui, 24.0, area, |ui| {
            settings(ui, t, i, e, words, mic_apps, asked);
            if e.meta.id == rencord::plugins::mcp_server::ID {
                asked.mcp = super::mcp_page::show(ui, t, e, setup, mcp);
            }
        });
    });
    // The dim goes over the settings window it was opened from.
    let layer = |id: &str| egui::LayerId::new(egui::Order::Foreground, Id::new(id));
    ctx.set_sublayer(layer("settings_window"), layer("guild_dialog_dim"));
    closed
}

/// Its icon and name, and who made it.
fn head(ui: &mut Ui, t: &Theme, e: &Entry) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (tile, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
        icon_tile(ui, t, tile, Id::new(("plugin_window_icon", e.meta.id)), e);
        ui.vertical(|ui| {
            // (Clear of the ✕ on the right.)
            ui.set_width(ui.available_width() - 32.0);
            ui.add_space(2.0);
            ui.add(Label::new(RichText::new(&e.title).font(bold_font(20.0)).color(t.header_primary)).wrap());
            ui.add_space(2.0);
            let by = trf("by {authors}", &[("authors", &e.meta.authors.join(" & "))]);
            let by = about_port(e).map_or(by.clone(), |port| format!("{by} · {port}"));
            ui.add(Label::new(RichText::new(by).size(13.0).color(t.text_muted)).wrap());
        });
    });
}

/// Whether it's on, with the switch: a click anywhere in the row flips it.
fn on_row(ui: &mut Ui, t: &Theme, e: &Entry) -> Option<bool> {
    let mut on = e.on();
    let (row, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, &e.title));
    ui.painter().rect_filled(row, 8.0, overlay(if resp.hovered() { 0.12 } else { 0.08 }));
    ui.painter().text(pos2(row.left() + 16.0, row.center().y), Align2::LEFT_CENTER, tr(if on { "Enabled" } else { "Disabled" }), medium(16.0), t.header_primary);
    resp.rect = Rect::from_center_size(pos2(row.right() - 16.0 - SWITCH.x / 2.0, row.center().y), SWITCH);
    switch_in(ui, t, resp, &mut on).changed().then_some(on)
}

/// A group's name in the window.
pub(super) fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    ui.label(RichText::new(tr(text)).font(bold_font(16.0)).color(t.header_primary));
    ui.add_space(12.0);
}

fn settings(ui: &mut Ui, t: &Theme, i: usize, e: &Entry, words: &[String], mic_apps: &mut MicApps, asked: &mut Asked) {
    let defs = e.settings.defs();
    if defs.is_empty() {
        ui.label(RichText::new(tr("This plugin has no settings.")).size(14.0).color(t.text_muted));
        return;
    }
    if e.meta.id == rencord::plugins::custom_rpc::ID {
        return custom_rpc(ui, t, i, e, words, asked);
    }
    heading(ui, t, "Settings");
    if e.meta.id == "MessageLogger" && e.enabled {
        if Button::secondary("Open message log").size(Size::Sm).show(ui, t).clicked() {
            super::message_log::open(ui.ctx());
        }
        ui.add_space(APART);
    }
    let rules = (e.meta.id == "MessageFilter").then(|| rencord::plugins::message_filter::rules(e)).flatten();
    for def in defs {
        let changed = if e.meta.id == rencord::plugins::mic_soundboard::ID && def.key == "appSource" {
            mic_app(ui, t, def, &e.settings.text(def.key), words, mic_apps)
        } else {
            setting(ui, t, i, def, e.settings.get(def.key), words)
        };
        for &(_, line, error) in rules.iter().flat_map(|r| &r.errors).filter(|(key, ..)| *key == def.key) {
            ui.add_space(4.0);
            ui.add(Label::new(RichText::new(trf("Line {line} — {error}", &[("line", &line), ("error", &tr(error))])).size(14.0).color(t.danger)).wrap());
        }
        ui.add_space(APART);
        if let Some(value) = changed {
            asked.changes.push((i, def.key, value));
        }
    }
}

/// A setting's name with what it does under it. (`words`: what's searched for, tinted in both.)
fn about(ui: &mut Ui, t: &Theme, def: &SettingDef, words: &[String], width: f32) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.add(Label::new(marked(t, tr(def.label), words, false, medium(16.0), t.header_primary, width)).wrap());
        if !def.description.is_empty() {
            ui.add_space(2.0);
            ui.add(Label::new(marked(t, tr(def.description), words, false, FontId::proportional(14.0), t.text_muted, width)).wrap());
        }
    });
}

/// A setting's text with its control, `side` px wide, at the right, or under it where that
/// leaves the text too little room.
fn beside(ui: &mut Ui, t: &Theme, def: &SettingDef, words: &[String], side: f32, control: impl FnOnce(&mut Ui)) {
    let room = ui.available_width() - side - GAP;
    if room >= TEXT_W {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            about(ui, t, def, words, room);
            ui.with_layout(Layout::right_to_left(Align::Min), control);
        });
    } else {
        about(ui, t, def, words, ui.available_width());
        ui.add_space(8.0);
        control(ui);
    }
}

/// One setting. Its new value if it was changed.
fn setting(ui: &mut Ui, t: &Theme, salt: usize, def: &SettingDef, current: SettingValue, words: &[String]) -> Option<SettingValue> {
    let mut changed = None;
    let id = Id::new(("plugin_setting", salt, def.key));
    match &def.kind {
        SettingKind::Bool { .. } => {
            let mut on = current == SettingValue::Bool(true);
            let room = ui.available_width() - SWITCH.x - GAP;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                about(ui, t, def, words, room);
                let (_, resp) = ui.allocate_exact_size(SWITCH, Sense::click());
                resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, on, tr(def.label)));
                if switch_in(ui, t, resp, &mut on).changed() {
                    changed = Some(SettingValue::Bool(on));
                }
            });
        }
        SettingKind::Select { options, .. } => {
            let current = text(current);
            let shown = options.iter().find(|(value, _)| *value == current).map_or(current.as_str(), |(_, label)| tr(label));
            beside(ui, t, def, words, CHOICE_W, |ui| {
                Select::from_id_salt(id).width(CHOICE_W.min(ui.available_width())).selected_text(shown).show_ui(ui, |ui| {
                    for (value, label) in options.iter() {
                        if option(ui, current == *value, tr(label)).clicked() {
                            changed = Some(SettingValue::Text(value.to_string()));
                        }
                    }
                });
            });
        }
        SettingKind::Number { default, min, max } => {
            let mut n = if let SettingValue::Number(n) = current { n } else { *default };
            let whole = [default, min, max].iter().all(|n| n.fract() == 0.0);
            let mut moved = false;
            beside(ui, t, def, words, NUMBER_W, |ui| {
                let field = number_field(ui, t, &mut n, *min..=*max, whole);
                a11y(&field, WidgetType::DragValue, tr(def.label));
                moved = field.changed();
            });
            ui.add_space(6.0);
            let slider = number_slider(ui, t, &mut n, *min..=*max, whole);
            a11y(&slider, WidgetType::Slider, tr(def.label));
            if moved || slider.changed() {
                changed = Some(SettingValue::Number(n));
            }
        }
        SettingKind::Text { multiline, placeholder, .. } => {
            about(ui, t, def, words, ui.available_width());
            ui.add_space(8.0);
            let mut s = text(current);
            let field = if *multiline { text_area(ui, t, &mut s, placeholder, id) } else { super::compose_tools::form_input(ui, t, &mut s, placeholder, usize::MAX, id) };
            if field.changed() {
                changed = Some(SettingValue::Text(s));
            }
        }
        SettingKind::Button => {
            // (Its label is the button's.)
            if !def.description.is_empty() {
                ui.add(Label::new(marked(t, tr(def.description), words, false, FontId::proportional(14.0), t.text_muted, ui.available_width())).wrap());
                ui.add_space(8.0);
            }
            if Button::critical(def.label).size(Size::Sm).show(ui, t).clicked() {
                changed = Some(SettingValue::Bool(true));
            }
        }
    }
    changed
}

fn text(value: SettingValue) -> String {
    match value {
        SettingValue::Text(s) => s,
        SettingValue::Number(n) => n.to_string(),
        SettingValue::Bool(b) => b.to_string(),
    }
}

/// Text of several lines, in a field like [`super::compose_tools::form_input`]'s.
fn text_area(ui: &mut Ui, t: &Theme, text: &mut String, hint: &str, id: Id) -> Response {
    let out = Frame::none().fill(t.input_bg).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::symmetric(10.0, 9.0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let edit = TextEdit::multiline(text).id(id).frame(false).desired_rows(3).desired_width(f32::INFINITY);
        ui.add(edit.hint_text(RichText::new(hint).color(t.text_muted)).font(FontId::monospace(14.0)).text_color(t.text_normal))
    });
    if out.inner.has_focus() {
        ui.painter().rect_stroke(out.response.rect, 8.0, Stroke::new(1.0_f32, t.accent));
    }
    out.inner
}

/// A number to click and type, or to drag.
fn number_field(ui: &mut Ui, t: &Theme, n: &mut f64, range: RangeInclusive<f64>, whole: bool) -> Response {
    // (The number stands where the layout puts it: in the middle.)
    ui.allocate_ui_with_layout(vec2(NUMBER_W, 32.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().interact_size = vec2(NUMBER_W, 32.0);
        ui.style_mut().drag_value_text_style = egui::TextStyle::Body;
        let looks = &mut ui.visuals_mut().widgets;
        for look in [&mut looks.inactive, &mut looks.hovered, &mut looks.active] {
            look.weak_bg_fill = field_fill(t);
            look.bg_stroke = Stroke::new(1.0_f32, overlay(0.2));
            look.fg_stroke.color = t.header_primary;
            look.rounding = Rounding::same(8.0);
            look.expansion = 0.0;
        }
        let speed = (range.end() - range.start()) / 400.0;
        // (Only what's typed in the end counts: on the way to "15" stands a "1".)
        let field = DragValue::new(n).range(range).speed(speed).max_decimals(if whole { 0 } else { 2 }).update_while_editing(false);
        ui.add(field)
    })
    .inner
}

fn number_slider(ui: &mut Ui, t: &Theme, n: &mut f64, range: RangeInclusive<f64>, whole: bool) -> Response {
    let step = if whole { 1.0 } else { 0.05 };
    let mut at = *n as f32;
    let width = ui.available_width();
    let label = |v: f32| if whole { format!("{v:.0}") } else { format!("{v:.2}") };
    let slider = range_slider(ui, t, &mut at, *range.start() as f32..=*range.end() as f32, step, width, label);
    if slider.changed() {
        // (As people write it: 3.05, not what's left of it in an `f32`.)
        *n = (f64::from(at) * 100.0).round() / 100.0;
    }
    slider
}

/// MicSoundboard's application: a list of the other applications playing sound now, plus Off,
/// with a button that looks again (the listing runs off the UI thread).
fn mic_app(ui: &mut Ui, t: &Theme, def: &SettingDef, current: &str, words: &[String], apps: &mut MicApps) -> Option<SettingValue> {
    let mut picked = None;
    about(ui, t, def, words, ui.available_width());
    ui.add_space(8.0);
    apps.poll(ui.ctx());
    apps.ensure_listed();
    let current = current.trim();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let again = Button::secondary("Refresh");
        let width = (ui.available_width() - again.measure(ui) - 8.0).max(120.0);
        Select::from_id_salt("mic_app_source").width(width).selected_text(if current.is_empty() { tr("Off") } else { current }).show_ui(ui, |ui| {
            if option(ui, current.is_empty(), tr("Off")).clicked() {
                picked = Some(SettingValue::Text(String::new()));
            }
            let mut names = apps.names.clone();
            if !current.is_empty() && !names.iter().any(|name| name == current) {
                names.push(current.to_string());
            }
            for name in names {
                if option(ui, current == name, &name).clicked() {
                    picked = Some(SettingValue::Text(name));
                }
            }
        });
        if again.show(ui, t).clicked() {
            apps.refresh();
        }
    });
    picked
}

/// CustomRPC's many settings, in groups.
fn custom_rpc(ui: &mut Ui, t: &Theme, i: usize, e: &Entry, words: &[String], asked: &mut Asked) {
    use rencord::plugins::custom_rpc as rpc;
    let groups: [(&str, &[&str]); 5] = [
        ("Presence", &[rpc::ENABLE_PRESENCE]),
        (
            "Activity",
            &[rpc::TYPE, rpc::APP_ID, rpc::APP_NAME, rpc::DETAILS, rpc::DETAILS_URL, rpc::STATE, rpc::STATE_URL, rpc::STREAM_LINK, rpc::PARTY_SIZE, rpc::PARTY_MAX_SIZE],
        ),
        ("Images", &[rpc::IMAGE_BIG, rpc::IMAGE_BIG_TOOLTIP, rpc::IMAGE_BIG_URL, rpc::IMAGE_SMALL, rpc::IMAGE_SMALL_TOOLTIP, rpc::IMAGE_SMALL_URL]),
        ("Buttons", &[rpc::BUTTON_ONE_TEXT, rpc::BUTTON_ONE_URL, rpc::BUTTON_TWO_TEXT, rpc::BUTTON_TWO_URL]),
        ("Timestamps", &[rpc::TIMESTAMP_MODE, rpc::START_TIME, rpc::END_TIME]),
    ];
    asked.rpc = super::rpc_profiles::controls(ui, t, &e.settings).map(|change| (i, change));
    ui.add_space(APART);
    for (name, keys) in groups {
        heading(ui, t, name);
        for def in keys.iter().filter_map(|key| e.settings.defs().iter().find(|d| d.key == *key)) {
            if let Some(value) = setting(ui, t, i, def, e.settings.get(def.key), words) {
                asked.changes.push((i, def.key, value));
            }
            ui.add_space(APART);
        }
    }
    note(ui, t, "You can't see your own buttons on your profile, but other people can. If a presence doesn't show, try normal letters instead of stylised fonts.");
}
