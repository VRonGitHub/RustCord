//! Long fenced blocks have a short chat preview. The window lays out the
//! whole block at once, so multi-line comments keep their highlighting.

use crate::app::RustCord;
use crate::i18n::tr;
use crate::style::{Syntax, Theme};
use eframe::egui::{self, pos2, vec2, Align2, FontId, Id, Rect, Sense, Ui};
use std::sync::{Arc, Weak};

pub(super) fn preview(code: &str) -> &str {
    let lines = code.match_indices('\n').nth(11).map_or(code.len(), |(i, _)| i);
    let chars = code.char_indices().nth(1200).map_or(code.len(), |(i, _)| i);
    &code[..lines.min(chars)]
}

pub(super) struct Code {
    source: String,
    lang: String,
    wrap: bool,
    size: u8,
    layout: Option<Layout>,
}

struct Layout {
    atlas: Weak<egui::mutex::Mutex<egui::epaint::TextureAtlas>>,
    key: (Syntax, f32, u8, String),
    galley: Arc<egui::Galley>,
    // Each logical line's first row, including empty lines.
    tops: Vec<f32>,
}

impl Code {
    pub(super) fn new(lang: String, source: String) -> Self {
        Self { source, lang, size: 14, wrap: true, layout: None }
    }

    fn body(&mut self, ui: &mut Ui, t: &Theme) {
        let gutter = self.size as f32 * 3.8;
        let width = if self.wrap { (ui.available_width() - gutter - 12.0).max(40.0) } else { f32::INFINITY };
        let atlas = ui.fonts(|f| f.texture_atlas());
        let key = (t.syntax, width, self.size, self.lang.clone());
        if self.layout.as_ref().is_none_or(|l| l.key != key || !std::ptr::eq(l.atlas.as_ptr(), Arc::as_ptr(&atlas))) {
            let mut job = super::chat::code_job(t, &self.lang, &self.source, self.size as f32 + 5.0, self.wrap.then_some(width));
            for s in &mut job.sections {
                s.format.font_id.size = self.size as f32;
            }
            let galley = ui.fonts(|f| f.layout_job(job));
            let mut first = true;
            let mut tops = Vec::new();
            for row in &galley.rows {
                if first { tops.push(row.rect.top()); }
                first = row.ends_with_newline;
            }
            self.layout = Some(Layout { atlas: Arc::downgrade(&atlas), key, galley, tops });
        }
        let Some(layout) = &self.layout else { return };
        let scroll = if self.wrap { super::scroll::vertical() } else { super::scroll::both() };
        scroll.auto_shrink([false, false]).show(ui, |ui| {
            let origin = ui.cursor().min;
            let line_h = self.size as f32 + 5.0;
            let start = layout.tops.partition_point(|&y| origin.y + y + line_h < ui.clip_rect().top());
            for (n, &y) in layout.tops.iter().enumerate().skip(start) {
                let rect = Rect::from_min_size(origin + vec2(0.0, y), vec2(gutter - 8.0, line_h));
                if rect.top() > ui.clip_rect().bottom() { break; }
                let r = ui.interact(rect, ui.id().with(n), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                let color = if r.hovered() { t.header_primary } else { t.text_muted };
                ui.painter().text(rect.right_center(), Align2::RIGHT_CENTER, (n+1).to_string(), FontId::monospace(self.size as f32), color);
                if r.on_hover_text(tr("Copy line")).clicked() {
                    if let Some(line) = self.source.lines().nth(n) { ui.ctx().copy_text(line.to_owned()); }
                }
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(gutter);
                super::text_preview::selectable_text(ui, Id::new("expanded_code_text"), layout.galley.clone(), &layout.galley.job.text, t);
            });
        });
    }
}

impl RustCord {
    pub(super) fn code_window(&mut self, ctx: &egui::Context) {
        let Some(code) = self.text_previews.code.as_mut() else { return };
        let t = &self.theme;
        let mut open = !ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let size = ctx.screen_rect().size() * 0.8;
        egui::Window::new(tr("Code")).id(Id::new("expanded_code")).open(&mut open)
            .default_size(size.min(vec2(950.0, 720.0))).min_size(vec2(260.0, 160.0))
            .collapsible(false).show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    egui::ComboBox::from_id_salt("code_language")
                        .selected_text(if code.lang.is_empty() { tr("Plain Text") } else { &code.lang })
                        .show_ui(ui, |ui| {
                            for lang in ["", "ansi", "bash", "c", "cpp", "csharp", "css", "diff", "go", "html", "java", "javascript", "json", "kotlin", "lua", "php", "powershell", "python", "rust", "sql", "swift", "toml", "typescript", "xml", "yaml"] {
                                ui.selectable_value(&mut code.lang, lang.to_owned(), if lang.is_empty() { tr("Plain Text") } else { lang });
                            }
                        });
                    ui.checkbox(&mut code.wrap, tr("Wrap Text"));
                    ui.add(egui::DragValue::new(&mut code.size).range(10..=28).suffix(" px")).on_hover_text(tr("Font size"));
                    if ui.button(tr("Copy All")).clicked() { ctx.copy_text(code.source.clone()); }
                });
                ui.weak(tr("Click a line number to copy that line."));
                ui.separator();
                code.body(ui, t);
            });
        if !open {
            ctx.data_mut(|d| d.remove::<egui::text_selection::TextCursorState>(Id::new("expanded_code_text")));
            self.text_previews.code = None;
        }
    }
}

#[test]
fn preview_ends_on_a_line_or_character_boundary() {
    assert_eq!(preview("a\nb"), "a\nb");
    assert_eq!(preview(&"a\n".repeat(14)).lines().count(), 12);
    assert_eq!(preview(&"😀".repeat(1300)).chars().count(), 1200);
}
