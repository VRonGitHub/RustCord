//! "Customize your theme": your own gradient, made at the window's right edge
//! with all of RustCord as its preview, and the themes people share in chat.
//! Applied, it is RustCord's colour theme; with Nitro and "Sync theme across
//! my devices" it is also saved to your Discord account.

use super::button::{Button, Size};
use super::{a11y, paint_avatar};
use crate::app::RustCord;
use crate::features::CustomTheme;
use crate::i18n::{tr, trf};
use crate::style::{icon, icon_font, medium, Gradient, Theme};
use discord::model::{Message, SharedTheme};
use eframe::egui::{self, color_picker, ecolor::Hsva, pos2, vec2, Align2, Color32, CursorIcon, Frame, Label, Margin, Rect, RichText, Sense, SidePanel, Stroke, TextEdit, Ui};
use serde_json::Value;

/// What `theme_color` says while your own theme is on.
pub(crate) const CHOICE: &str = "custom";
const SAVED: &str = "us:custom-themes";
const BLURPLE: &str = "#5865F2";
const MOST: usize = 5;
const WIDTH: f32 = 300.0;

/// Colours "Surprise Me!" starts from.
const SURPRISES: [&str; 14] = ["#94E0CF", "#9AF0B1", "#9A90FF", "#9A53FF", "#FDA6E4", "#FFE6C0", "#EFB4AA", "#56B69F", "#29C566", "#5348CA", "#6D24D4", "#CA48C8", "#F0AE29", "#DF4232"];

pub struct ThemeEditor {
    pub draft: CustomTheme,
    /// What Reset goes back to.
    start: CustomTheme,
    selected: usize,
    hex: String,
    /// Opened from Appearance: Back returns there.
    from_settings: bool,
}

fn hex(c: Color32) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b())
}

/// The same colour `degrees` further round the wheel.
fn turned(colour: &str, degrees: f32) -> String {
    let mut c = Hsva::from(crate::style::parse_hex(colour).unwrap_or(Color32::WHITE));
    c.h = (c.h + degrees / 360.0).rem_euclid(1.0);
    hex(c.into())
}

/// A typed colour, once it is whole ("5865f2" and "#5865F2" are the same).
fn typed(text: &str) -> Option<String> {
    let digits = text.trim().trim_start_matches('#');
    (digits.len() == 6 && digits.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", digits.to_uppercase()))
}

/// Quarter turns hold on to the slider.
fn snapped(angle: f32) -> f32 {
    [90.0, 180.0, 270.0].into_iter().find(|a| (angle - a).abs() <= 10.0).unwrap_or(angle)
}

/// A theme at random, `roll(n)` giving a number below `n`.
fn surprise(roll: &mut dyn FnMut(usize) -> usize, light: bool) -> CustomTheme {
    let base_mix = [20.0, 40.0, 60.0, 80.0][roll(4)];
    let angle = 45.0 * roll(8) as f32;
    let first = roll(SURPRISES.len());
    let lead = SURPRISES[first];
    let colors = match roll(5) {
        0 => {
            let second = (first + 1 + roll(SURPRISES.len() - 1)) % SURPRISES.len();
            vec![lead.to_owned(), SURPRISES[second].to_owned()]
        }
        1 => vec![turned(lead, -30.0), lead.to_owned(), turned(lead, 30.0)],
        2 => {
            let far = turned(lead, 180.0);
            let of = |c: &str| crate::style::parse_hex(c).unwrap_or(Color32::WHITE);
            vec![lead.to_owned(), hex(of(lead).lerp_to_gamma(of(&far), 0.5)), far]
        }
        3 => vec![lead.to_owned(), turned(lead, 150.0), turned(lead, 210.0)],
        _ => vec![lead.to_owned(), turned(lead, 120.0), turned(lead, 240.0)],
    };
    CustomTheme { colors, angle, base_mix, light }
}

impl CustomTheme {
    /// The colours as RustCord paints them.
    pub fn paints(&self) -> Vec<Color32> {
        self.colors.iter().filter_map(|c| crate::style::parse_hex(c)).collect()
    }

    pub fn base(&self) -> &'static str {
        if self.light { "light" } else { "ash" }
    }

    fn from_shared(s: &SharedTheme) -> CustomTheme {
        CustomTheme {
            colors: s.colors.iter().filter_map(|c| typed(c)).take(MOST).collect(),
            angle: s.gradient_angle.unwrap_or(0) as f32,
            base_mix: s.base_mix.map_or(74.0, |m| m.clamp(0, 100) as f32),
            light: s.base_theme == Some(2),
        }
    }

    pub(crate) fn shared(&self) -> SharedTheme {
        SharedTheme {
            colors: self.colors.iter().map(|c| c.trim_start_matches('#').to_owned()).collect(),
            gradient_angle: Some(self.angle as i32),
            base_mix: Some(self.base_mix as i32),
            base_theme: Some(if self.light { 2 } else { 1 }),
        }
    }

    /// The theme you last made on another device, as Discord keeps it.
    fn from_saved(v: &Value) -> Option<CustomTheme> {
        let s: SharedTheme = serde_json::from_value(v["custom_themes"].get(0)?.clone()).ok()?;
        Some(CustomTheme::from_shared(&s)).filter(|t| !t.colors.is_empty())
    }
}

impl RustCord {
    /// Your theme as it is now: made here, on your account, or the last one Discord kept.
    pub(super) fn own_theme(&self) -> Option<CustomTheme> {
        if let Some(own) = self.prefs.custom_theme.clone().filter(|t| !t.colors.is_empty()) {
            return Some(own);
        }
        let account = &self.client_theme;
        if !account.colors.is_empty() {
            return Some(CustomTheme { colors: account.colors.clone(), angle: account.angle, base_mix: account.base_mix.unwrap_or(74.0), light: self.theme.light });
        }
        self.api_result(SAVED).and_then(|r| r.as_ref().ok()).and_then(CustomTheme::from_saved)
    }

    /// Discord asks for your saved themes when Appearance opens.
    pub(super) fn want_saved_themes(&mut self) {
        self.api_get_once(SAVED, "/users/@me/custom-themes");
    }

    pub(super) fn open_theme_editor(&mut self, from_settings: bool) {
        let start = self.own_theme().unwrap_or_else(|| CustomTheme { colors: vec![BLURPLE.into()], light: self.theme.light, ..Default::default() });
        self.edit_theme(start, from_settings);
    }

    /// "Preview" on a theme someone shared.
    pub(super) fn preview_shared_theme(&mut self, shared: &SharedTheme) {
        let theme = CustomTheme::from_shared(shared);
        if !theme.colors.is_empty() {
            self.edit_theme(theme, false);
        }
    }

    fn edit_theme(&mut self, start: CustomTheme, from_settings: bool) {
        self.theme_editor = Some(ThemeEditor { hex: start.colors[0].clone(), draft: start.clone(), start, selected: 0, from_settings });
        self.settings_open = false;
        self.apply_theme();
    }

    fn close_theme_editor(&mut self) {
        let back = self.theme_editor.take().is_some_and(|e| e.from_settings);
        self.apply_theme();
        if back {
            self.settings_open = true;
            self.settings_tab = crate::app::SettingsTab::Appearance;
        }
    }

    fn save_custom_theme(&mut self) {
        let Some(e) = self.theme_editor.take() else { return };
        let theme = e.draft;
        self.prefs.theme_color = Some(CHOICE.into());
        self.prefs.theme_follow_device = false;
        self.prefs.custom_theme = Some(theme.clone());
        crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        self.set_base_theme(theme.base());
        // (Discord keeps custom themes for Nitro only.)
        if !self.prefs.sync_theme || !self.full_nitro() || !self.proto_ready() {
            return;
        }
        match self.account_proto.set_client_theme(if theme.light { 2 } else { 1 }, &theme.colors, theme.angle as i32, theme.base_mix as i32) {
            Ok(patch) => self.api("us:proto", reqwest::Method::PATCH, "/users/@me/settings-proto/1", Some(serde_json::json!({ "settings": patch }))),
            Err(e) => self.toast(trf("Couldn't change that setting: {e}", &[("e", &e)]), true),
        }
    }

    /// The editor, right of everything else.
    pub(crate) fn theme_editor_ui(&mut self, ctx: &egui::Context) {
        let Some(mut e) = self.theme_editor.take() else { return };
        let t = self.theme.clone();
        let before = e.draft.clone();
        let styled = self.theme_report.is_some();
        let local = !self.full_nitro();
        let (mut close, mut apply, mut share) = (false, false, false);
        SidePanel::right("theme_editor").exact_width(WIDTH).resizable(false).show_separator_line(false).frame(Frame::none().fill(t.bg_secondary)).show(ctx, |ui| {
            let full = ui.max_rect();
            let foot = Rect::from_min_max(pos2(full.left(), full.bottom() - 64.0), full.max);
            let mut body = ui.new_child(egui::UiBuilder::new().max_rect(full.with_max_y(foot.top())));
            super::scroll::vertical().id_salt("theme_editor").auto_shrink([false, false]).show(&mut body, |ui| {
                Frame::none().inner_margin(Margin::same(16.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr("Customize your theme")).font(medium(16.0)).color(t.header_primary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close |= glyph(ui, &t, icon::CLOSE, "Close").clicked();
                        });
                    });
                    ui.add_space(16.0);
                    e.body(ui, &t);
                    if styled {
                        note(ui, &t, "Your Rencord theme or QuickCSS sets RustCord's colours, so this theme shows once those are off.");
                    }
                    if local {
                        note(ui, &t, "Without Nitro, Discord doesn't keep custom themes: yours stays on this computer.");
                    }
                });
            });
            let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(foot.shrink(12.0)).layout(egui::Layout::right_to_left(egui::Align::Center)));
            apply = Button::primary("Apply").size(Size::Sm).show(&mut bar, &t).clicked();
            close |= Button::secondary("Back").size(Size::Sm).show(&mut bar, &t).clicked();
            // (Discord takes shared themes from Nitro members only.)
            share = !local && glyph(&mut bar, &t, icon::FORWARD, "Share custom theme").clicked();
        });
        let changed = e.draft != before;
        let shared = e.draft.shared();
        self.theme_editor = Some(e);
        if changed {
            self.apply_theme();
        }
        if share {
            self.start_theme_share(shared);
        }
        if apply {
            self.save_custom_theme();
        } else if close {
            self.close_theme_editor();
        }
    }

    /// A theme someone shared: its gradient, who made it, and Preview.
    pub(super) fn shared_theme_ui(&self, ui: &mut Ui, m: &Message) -> bool {
        let Some(theme) = m.shared_client_theme.as_deref().map(CustomTheme::from_shared).filter(|c| !c.colors.is_empty()) else { return false };
        let t = &self.theme;
        ui.add_space(4.0);
        let (card, _) = ui.allocate_exact_size(vec2(300.0_f32.min(ui.available_width()), 212.0), Sense::hover());
        ui.painter().rect(card, 8.0, t.bg_secondary, Stroke::new(1.0_f32, t.border_subtle));
        let picture = Rect::from_min_size(card.min + vec2(12.0, 12.0), vec2(card.width() - 24.0, 90.0));
        paint_gradient(ui, picture, &Gradient::even(&theme.paints(), theme.angle));
        let p = ui.painter().with_clip_rect(card);
        p.text(pos2(picture.left(), picture.bottom() + 16.0), Align2::LEFT_CENTER, tr("Custom Theme"), medium(14.0), t.header_primary);
        let name = crate::streamer::author(m);
        let line = trf("Created by {username}", &[("username", &name)]);
        let face = Rect::from_min_size(pos2(picture.left(), picture.bottom() + 28.0), vec2(20.0, 20.0));
        paint_avatar(ui, face, Some(m.author.avatar_or_default(64)), &name);
        p.text(pos2(face.right() + 6.0, face.center().y), Align2::LEFT_CENTER, line, egui::FontId::proportional(13.0), t.text_muted);
        let at = Rect::from_min_max(pos2(picture.left(), card.bottom() - 44.0), pos2(picture.right(), card.bottom() - 12.0));
        Button::primary("Preview").size(Size::Sm).show_at(ui, t, at, ui.id().with(("shared_theme", m.id))).clicked()
    }
}

impl ThemeEditor {
    fn select(&mut self, i: usize) {
        self.selected = i.min(self.draft.colors.len() - 1);
        self.hex = self.draft.colors[self.selected].clone();
    }

    fn body(&mut self, ui: &mut Ui, t: &Theme) {
        heading(ui, t, "Appearance");
        ui.horizontal(|ui| {
            for (label, light) in [("Dark Mode", false), ("Light Mode", true)] {
                let button = if self.draft.light == light { Button::primary(label) } else { Button::secondary(label) };
                if button.size(Size::Sm).show(ui, t).clicked() {
                    self.draft.light = light;
                }
            }
        });
        ui.add_space(20.0);

        heading(ui, t, "Colors");
        if self.draft.colors.len() > 1 {
            self.stops(ui, t);
        }
        let mut colour = crate::style::parse_hex(&self.draft.colors[self.selected]).unwrap_or(Color32::WHITE);
        ui.spacing_mut().slider_width = ui.available_width() - 4.0;
        if color_picker::color_picker_color32(ui, &mut colour, color_picker::Alpha::Opaque) {
            self.hex = hex(colour);
            self.draft.colors[self.selected] = self.hex.clone();
        }
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
            ui.painter().rect_filled(dot, 6.0, colour);
            let field = ui.add(TextEdit::singleline(&mut self.hex).char_limit(7).hint_text(BLURPLE).desired_width(100.0).margin(vec2(8.0, 6.0)));
            if let Some(c) = typed(&self.hex).filter(|_| field.changed()) {
                self.draft.colors[self.selected] = c;
            }
            if self.draft.colors.len() > 1 && glyph(ui, t, icon::DELETE, "Remove color").clicked() {
                self.draft.colors.remove(self.selected);
                self.select(self.selected.saturating_sub(1));
            }
        });
        ui.add_space(8.0);
        if self.draft.colors.len() < MOST && Button::secondary("Add Color").size(Size::Sm).show(ui, t).clicked() {
            let next = turned(&self.draft.colors[self.draft.colors.len() - 1], 15.0);
            self.draft.colors.push(next);
            self.select(MOST);
        }
        ui.add_space(20.0);

        heading(ui, t, "Controls");
        if self.draft.colors.len() > 1 {
            let mut angle = self.draft.angle;
            if super::voice_menu::slider_row_fmt(ui, t, egui::Id::new("theme_angle"), "Gradient Direction", &mut angle, 360.0, |v| format!("{v:.0}°")).0 {
                self.draft.angle = snapped(angle);
            }
        }
        super::voice_menu::slider_row(ui, t, egui::Id::new("theme_mix"), "Color Intensity", &mut self.draft.base_mix, 100.0);
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if Button::secondary("Surprise Me!").size(Size::Sm).show(ui, t).on_hover_text(tr("Get inspired with a randomized theme")).clicked() {
                self.draft = surprise(&mut |n| rand::random::<usize>() % n, self.draft.light);
                self.select(0);
            }
            if Button::secondary("Reset").size(Size::Sm).enabled(self.draft != self.start).show(ui, t).clicked() {
                self.draft = self.start.clone();
                self.select(0);
            }
        });
    }

    /// The gradient as a strip, a handle for each of its colours.
    fn stops(&mut self, ui: &mut Ui, t: &Theme) {
        let (strip, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        paint_gradient(ui, strip, &Gradient::even(&self.draft.paints(), 90.0));
        let last = self.draft.colors.len() - 1;
        for (i, c) in self.draft.paints().into_iter().enumerate() {
            let at = pos2(strip.left() + 14.0 + (strip.width() - 28.0) * i as f32 / last as f32, strip.center().y);
            let handle = ui.interact(Rect::from_center_size(at, vec2(24.0, 24.0)), ui.id().with(("theme_stop", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            a11y(&handle, egui::WidgetType::Button, &hex(c));
            ui.painter().circle(at, 9.0, c, Stroke::new(if i == self.selected { 3.0_f32 } else { 1.5 }, if i == self.selected { Color32::WHITE } else { t.border_subtle }));
            if handle.clicked() {
                self.select(i);
            }
        }
        ui.add_space(8.0);
    }
}

fn heading(ui: &mut Ui, t: &Theme, text: &str) {
    ui.label(RichText::new(tr(text)).font(medium(14.0)).color(t.text_muted));
    ui.add_space(6.0);
}

fn note(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_space(12.0);
    ui.add(Label::new(RichText::new(tr(text)).size(12.0).color(t.text_muted)).wrap());
}

fn glyph(ui: &mut Ui, t: &Theme, glyph: &str, label: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    a11y(&resp, egui::WidgetType::Button, tr(label));
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icon_font(16.0), if resp.hovered() { t.interactive_hover } else { t.interactive_normal });
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tr(label))
}

/// `g` over `area`, fine enough for every colour of it to show.
fn paint_gradient(ui: &Ui, area: Rect, g: &Gradient) {
    const N: u32 = 24;
    let mut mesh = egui::Mesh::default();
    for y in 0..=N {
        for x in 0..=N {
            let p = area.lerp_inside(vec2(x as f32 / N as f32, y as f32 / N as f32));
            mesh.colored_vertex(p, g.color_at(p, area));
        }
    }
    for y in 0..N {
        for x in 0..N {
            let i = y * (N + 1) + x;
            mesh.add_triangle(i, i + 1, i + N + 1);
            mesh.add_triangle(i + 1, i + N + 1, i + N + 2);
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_shared_theme_comes_back_the_same() {
        let theme = CustomTheme { colors: vec!["#5865F2".into(), "#00FF7F".into()], angle: 135.0, base_mix: 40.0, light: true };
        let sent = serde_json::to_value(theme.shared()).unwrap();
        assert_eq!(sent, json!({ "colors": ["5865F2", "00FF7F"], "gradient_angle": 135, "base_mix": 40, "base_theme": 2 }));
        assert_eq!(CustomTheme::from_shared(&serde_json::from_value(sent).unwrap()), theme);
    }

    #[test]
    fn a_shared_theme_with_nonsense_has_no_colours() {
        let odd: SharedTheme = serde_json::from_value(json!({ "colors": ["red", "12345", "url(x)"], "gradient_angle": null, "base_mix": 900 })).unwrap();
        let theme = CustomTheme::from_shared(&odd);
        assert!(theme.colors.is_empty() && theme.base_mix == 100.0);
        assert_eq!(CustomTheme::from_saved(&json!({ "custom_themes": [] })), None);
    }

    #[test]
    fn colours_are_typed_with_or_without_the_hash() {
        assert_eq!((typed("5865f2"), typed(" #5865F2 "), typed("#58"), typed("#58é5F2")), (Some("#5865F2".into()), Some("#5865F2".into()), None, None));
    }

    #[test]
    fn quarter_turns_hold() {
        assert_eq!((snapped(97.0), snapped(170.0), snapped(45.0), snapped(4.0)), (90.0, 180.0, 45.0, 4.0));
    }

    #[test]
    fn every_surprise_is_a_whole_theme() {
        for seed in 0..500 {
            let mut n = seed;
            let theme = surprise(&mut |below| { n = n * 31 + 7; n % below }, false);
            assert!((2..=3).contains(&theme.colors.len()) && theme.colors.iter().all(|c| typed(c).as_ref() == Some(c)), "{theme:?}");
            assert!(theme.colors[0] != theme.colors[1] && theme.angle < 360.0);
        }
        assert_eq!(turned("#FF0000", 120.0), "#00FF00");
    }
}
