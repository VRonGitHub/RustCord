//! What you see of the AI apps that use RustCord (see `crate::mcp`): the
//! question before one of them does something, the bar at the top of the
//! window while one of them does it, and the arrow that shows where.
//!
//! The question is a small window of its own, above all others. An AI app
//! that clicks and types in RustCord (the use_window tool) only reaches the
//! main window, so it can never answer one of these itself.

use super::button::Button;
use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::mcp::arrow::{self, Arrow};
use crate::mcp::{Question, Said};
use crate::style::{bold_font, icon, icon_font, medium, Theme};
use eframe::egui::text::{LayoutJob, TextWrapping};
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, Context, CursorIcon, FontId, Frame, Galley, LayerId, Layout, Margin, Mesh, Order, Painter, Pos2, Rect, RichText, Sense, Shadow, Shape, Stroke, TextFormat, Ui,
    Vec2, ViewportBuilder, ViewportClass, ViewportId,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WIDTH: f32 = 460.0;
const MARGIN: f32 = 20.0;
/// The tallest the text of a question gets before it scrolls.
const LONGEST_TEXT: f32 = 300.0;
/// How long the buttons of a question that has just come up take no click:
/// one that was meant for what was there before.
const TAKES_NO_CLICK: Duration = Duration::from_millis(700);

/// The window the questions show in, one after the other.
#[derive(Default)]
pub struct QuestionWindow {
    /// The question on screen, and since when it is.
    shown: Option<(u64, Instant)>,
    /// Where the window opened.
    pos: Option<Pos2>,
    /// As high as its text, which changes with every question.
    height: f32,
    /// This system has no windows beside the main one: the question is in it.
    pub inside: bool,
}

impl RustCord {
    /// The first question that waits, in its window.
    pub(crate) fn mcp_question_ui(&mut self, ctx: &Context) {
        let Some(mut question) = self.mcp.questions.pop_front() else {
            self.mcp.window = QuestionWindow::default();
            return;
        };
        let waiting = self.mcp.questions.len();
        let mut window = std::mem::take(&mut self.mcp.window);
        if window.shown.is_none_or(|(id, _)| id != question.id) {
            window.shown = Some((question.id, Instant::now()));
            log::info!("mcp: {} asks: {}", question.app, question.ask.title);
        }
        let t = self.theme.clone();
        let size = vec2(WIDTH, if window.height > 0.0 { window.height } else { 240.0 });
        if window.pos.is_none() {
            // Over the middle of the main window, or of the screen while that
            // one is in the tray.
            let (main, monitor) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().monitor_size));
            let middle = match main.filter(|_| !self.is_out_of_sight(ctx)) {
                Some(main) => Some(main.center()),
                None => monitor.map(|m| (m / 2.0).to_pos2()),
            };
            window.pos = crate::window_place::test_place(ctx).or(middle.map(|m| m - size / 2.0));
        }
        // (It takes the keyboard from nobody: you may be typing in a game.)
        let mut builder = ViewportBuilder::default()
            .with_title(trf("{app} asks - RustCord", &[("app", &question.app)]))
            .with_inner_size(size)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_minimize_button(false)
            .with_taskbar(false)
            .with_always_on_top()
            .with_active(false);
        #[cfg(target_os = "linux")]
        {
            builder = builder.with_icon(self.prefs.app_icon.window_icon());
        }
        if let Some(pos) = window.pos {
            builder = builder.with_position(pos);
        }
        let ready = window.shown.is_some_and(|(_, since)| since.elapsed() >= TAKES_NO_CLICK);
        if !ready {
            ctx.request_repaint_after(TAKES_NO_CLICK);
        }
        let mut said = dev_answer();
        ctx.show_viewport_immediate(ViewportId::from_hash_of("mcp_question"), builder, |ctx, class| {
            window.inside = class != ViewportClass::Immediate;
            let fill = Frame::none().fill(t.surface_high.to_opaque()).inner_margin(Margin::same(MARGIN));
            if window.inside {
                egui::Area::new(egui::Id::new("mcp_question")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO).show(ctx, |ui| {
                    fill.rounding(8.0).show(ui, |ui| {
                        ui.set_width(WIDTH - 2.0 * MARGIN);
                        said = said.or(question_ui(ui, &t, &mut question, waiting, ready));
                    });
                });
                return;
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                said = Some(Said::No);
                return;
            }
            let drawn = egui::CentralPanel::default().frame(fill).show(ctx, |ui| {
                ui.scope(|ui| said = said.or(question_ui(ui, &t, &mut question, waiting, ready))).response.rect.height()
            });
            let height = (drawn.inner + 2.0 * MARGIN).ceil();
            if (window.height - height).abs() >= 1.0 {
                window.height = height;
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        });
        match said {
            Some(said) => {
                log::info!("mcp: {} was told {}", question.app, if said == Said::No { "no" } else { "yes" });
                question.answer(said);
                ctx.request_repaint();
            }
            None => self.mcp.questions.push_front(question),
        }
        self.mcp.window = window;
    }
}

/// How high the bar is, and how long it takes to come and go.
const BAR: f32 = 26.0;
const BAR_COMES: f32 = 0.18;
/// How long the ring of a click spreads.
const CLICK: f32 = 0.45;

impl RustCord {
    /// The bar at the top while an AI app does something, and the arrow with
    /// its name that shows where. They are only painted: whether you press the
    /// Stop button is looked for where your clicks come in
    /// (`crate::mcp::hand`), where an AI app's never do.
    pub(crate) fn mcp_bar_ui(&mut self, ctx: &Context) {
        let (t, hand) = (&self.theme, &mut self.mcp.hand);
        let now = Instant::now();
        let id = egui::Id::new("mcp_bar");
        let until = hand.bar_until(now);
        let shown = super::motion::follow(ctx, id, until.is_some(), BAR_COMES);
        let (pointer, caret, arrow) = (hand.pointer, hand.caret(ctx), hand.arrow);
        let Some(bar) = &mut hand.bar else { return };
        bar.stop = None;
        match until {
            Some(until) => ctx.request_repaint_after(until - now),
            None if shown <= 0.0 => {
                (hand.bar, hand.arrow) = (None, None);
                return;
            }
            None => {}
        }
        let p = ctx.layer_painter(LayerId::new(Order::Debug, id));
        let fade = |c: Color32| c.gamma_multiply(shown);
        let color = fade(arrow::color(&bar.app).unwrap_or(t.accent));
        match (caret, arrow) {
            (Some(at), _) => caret_ui(&p, at, &bar.app, color, fade(Color32::WHITE)),
            (None, Some(arrow)) => arrow_ui(&p, &arrow, now, &bar.app, color, shown),
            (None, None) => {}
        }
        // In the middle of the title bar, over the name that is there.
        let screen = ctx.screen_rect();
        let words = trf("{app} is using RustCord", &[("app", &bar.app)]);
        let mut job = LayoutJob::single_section(words, TextFormat { font_id: medium(13.0), color: Color32::WHITE, ..Default::default() });
        job.wrap = TextWrapping { max_width: (screen.width() - 420.0).max(120.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let (words, stop) = ctx.fonts(|f| (f.layout_job(job), f.layout_no_wrap(tr("Stop").to_owned(), medium(13.0), Color32::WHITE)));
        let button = vec2(stop.size().x + 20.0, BAR - 6.0);
        let size = vec2(34.0 + words.size().x + 12.0 + button.x + 3.0, BAR);
        let y = screen.top() + super::TITLE_BAR * (shown - 0.5);
        let rect = Rect::from_center_size(pos2(screen.center().x, y), size);
        p.rect_filled(rect, BAR / 2.0, fade(t.accent));
        p.text(pos2(rect.left() + 20.0, y), Align2::CENTER_CENTER, icon::ROBOT, icon_font(15.0), fade(Color32::WHITE));
        p.galley_with_override_text_color(pos2(rect.left() + 34.0, y - words.size().y / 2.0), words, fade(Color32::WHITE));
        let button = Rect::from_min_size(pos2(rect.right() - 3.0 - button.x, y - button.y / 2.0), button);
        let hovered = pointer.is_some_and(|at| button.contains(at));
        p.rect_filled(button, button.height() / 2.0, fade(Color32::from_black_alpha(if hovered { 130 } else { 80 })));
        p.galley_with_override_text_color(button.center() - stop.size() / 2.0, stop, fade(Color32::WHITE));
        if until.is_some() {
            bar.stop = Some(button);
            if hovered {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
        }
    }
}

/// An arrow from its tip, 17 pixels high.
const ARROW: [Vec2; 4] = [vec2(0.0, 0.0), vec2(13.0, 12.9), vec2(5.7, 12.9), vec2(0.0, 18.0)];

/// The arrow of an AI app, with its name on it.
fn arrow_ui(p: &Painter, arrow: &Arrow, now: Instant, app: &str, color: Color32, shown: f32) {
    let at = arrow.at(now);
    let since = arrow.pressed.map_or(CLICK, |pressed| now.saturating_duration_since(pressed).as_secs_f32());
    if !arrow.arrived(now) || since < CLICK {
        p.ctx().request_repaint();
    }
    if since < CLICK {
        // A ring spreads from where it clicked, the fastest at first.
        let part = 1.0 - (1.0 - since / CLICK).powi(3);
        p.circle(at, 4.0 + 18.0 * part, color.gamma_multiply(0.25 * (1.0 - part)), Stroke::new(2.0_f32, color.gamma_multiply(1.0 - part)));
    }
    // (It gives a little under the press.)
    let press = (since / (2.0 * arrow::PRESS.as_secs_f32())).min(1.0);
    let size = 1.0 - 0.15 * (press * std::f32::consts::PI).sin();
    let outline = |by: Vec2| ARROW.map(|point| at + by + point * size).to_vec();
    for (by, wide, dark) in [(vec2(0.0, 2.0), 5.0_f32, 22), (vec2(0.0, 1.0), 3.5, 40)] {
        p.add(Shape::closed_line(outline(by), Stroke::new(wide, Color32::from_black_alpha(dark).gamma_multiply(shown))));
    }
    // (It isn't convex, so it is filled as two triangles. The line around it
    // smooths their edges.)
    let mut fill = Mesh::default();
    outline(Vec2::ZERO).into_iter().for_each(|point| fill.colored_vertex(point, color));
    fill.add_triangle(0, 1, 2);
    fill.add_triangle(0, 2, 3);
    p.add(fill);
    p.add(Shape::closed_line(outline(Vec2::ZERO), Stroke::new(1.5_f32, Color32::WHITE.gamma_multiply(shown))));
    let screen = p.ctx().screen_rect();
    let name = name_on(p, app, 12.0, Color32::WHITE.gamma_multiply(shown));
    let pill = name.size() + vec2(16.0, 6.0);
    let x = if at.x + 12.0 + pill.x > screen.right() - 4.0 { at.x - 4.0 - pill.x } else { at.x + 12.0 };
    let y = if at.y + 18.0 + pill.y > screen.bottom() - 4.0 { at.y - 4.0 - pill.y } else { at.y + 18.0 };
    pill_ui(p, Rect::from_min_size(pos2(x, y), pill), 7.0, name, color, shown);
}

/// Where an AI app is typing: a line in its colour, with its name above.
fn caret_ui(p: &Painter, at: Rect, app: &str, color: Color32, white: Color32) {
    p.rect_filled(Rect::from_center_size(at.center(), vec2(2.0, at.height().max(16.0))), 1.0, color);
    let name = name_on(p, app, 11.0, white);
    let size = name.size() + vec2(10.0, 3.0);
    let x = (at.center().x - 1.0).min(p.ctx().screen_rect().right() - 4.0 - size.x);
    pill_ui(p, Rect::from_min_size(pos2(x, at.top() - size.y - 1.0), size), 4.0, name, color, 1.0);
}

fn name_on(p: &Painter, app: &str, size: f32, color: Color32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(app.to_owned(), TextFormat { font_id: medium(size), color, ..Default::default() });
    job.wrap = TextWrapping { max_width: 180.0, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(job)
}

fn pill_ui(p: &Painter, rect: Rect, rounding: f32, name: Arc<Galley>, color: Color32, shown: f32) {
    let shadow = Shadow { offset: vec2(0.0, 1.0), blur: 6.0, spread: 0.0, color: Color32::from_black_alpha(70).gamma_multiply(shown) };
    p.add(shadow.as_shape(rect, rounding));
    p.rect_filled(rect, rounding, color);
    p.galley(rect.center() - name.size() / 2.0, name, Color32::WHITE);
}

/// Dev aid: `RUSTCORD_DEV_MCP_SAYS` = yes, always or no answers the questions.
fn dev_answer() -> Option<Said> {
    match crate::diagnostics::dev_var("RUSTCORD_DEV_MCP_SAYS").ok()?.as_str() {
        "yes" => Some(Said::Yes),
        "always" => Some(Said::YesFromNowOn),
        "no" => Some(Said::No),
        _ => None,
    }
}

fn question_ui(ui: &mut Ui, t: &Theme, q: &mut Question, waiting: usize, ready: bool) -> Option<Said> {
    let mut said = None;
    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::ROBOT, icon_font(16.0), t.text_muted);
        ui.label(RichText::new(&q.app).font(medium(13.0)).color(t.text_muted));
        if waiting > 0 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(trf("{n} more waiting", &[("n", &waiting)])).size(12.0).color(t.text_muted));
            });
        }
    });
    ui.add_space(10.0);
    ui.add(egui::Label::new(RichText::new(&q.ask.title).font(bold_font(18.0)).color(t.header_primary)).wrap());
    if !q.ask.text.is_empty() {
        ui.add_space(12.0);
        Frame::none().fill(t.input_bg).rounding(8.0).inner_margin(Margin::symmetric(12.0, 10.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt(("mcp_question", q.id)).max_height(LONGEST_TEXT).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&q.ask.text).font(FontId::proportional(14.0)).color(t.text_normal)).wrap().selectable(true));
            });
        });
    }
    if let Some((_, words)) = &q.ask.rest {
        ui.add_space(12.0);
        rest_box(ui, t, &mut q.rest, words);
    }
    ui.add_space(18.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let yes = if q.ask.danger { Button::critical("Allow") } else { Button::primary("Allow") };
        if yes.enabled(ready).show(ui, t).clicked() {
            said = Some(if q.rest { Said::YesFromNowOn } else { Said::Yes });
        }
        if Button::secondary("Don't Allow").enabled(ready).show(ui, t).clicked() {
            said = Some(Said::No);
        }
    });
    said
}

/// The box "Don't ask again …", whose words may need more than one line.
fn rest_box(ui: &mut Ui, t: &Theme, on: &mut bool, words: &str) {
    let text = ui.painter().layout(words.to_owned(), FontId::proportional(14.0), t.text_normal, ui.available_width() - 30.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), text.size().y.max(20.0)), Sense::click());
    super::a11y(&resp, egui::WidgetType::Checkbox, words);
    let square = Rect::from_min_size(rect.min, vec2(20.0, 20.0));
    if *on {
        ui.painter().rect_filled(square, 5.0, t.accent);
        ui.painter().text(square.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(11.0), Color32::WHITE);
    } else {
        ui.painter().rect_stroke(square, 5.0, Stroke::new(1.5_f32, if resp.hovered() { t.interactive_hover } else { t.interactive_normal }));
    }
    ui.painter().galley(rect.min + vec2(30.0, ((20.0 - text.size().y) / 2.0).max(0.0)), text, t.text_normal);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *on = !*on;
    }
}
