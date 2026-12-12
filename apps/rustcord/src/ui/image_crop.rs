//! Discord's "Edit Image" dialog, shown when a new avatar or banner is
//! chosen: drag the picture to move it, the slider zooms, and Apply uploads
//! what's inside the frame (a circle for avatars). Reset puts the picture
//! back as it opened; Cancel keeps the old one.

use crate::style::{icon, icon_font, Theme};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Key, Margin, Order, Rect, Sense, Stroke, Vec2};
use image::{AnimationDecoder, DynamicImage, GenericImageView};
use std::io::Cursor;

/// Discord's zoom slider goes from 1× to 2×.
pub const MAX_ZOOM: f32 = 2.0;

/// The dialog's width, and the height of the area the picture is moved in.
const WIDTH: f32 = 520.0;
const AREA_H: f32 = 320.0;
/// The zoom slider's length.
const SLIDER_W: f32 = 160.0;
/// The avatar's circle, and the banner's frame (Discord's 680 × 240 shape).
const AVATAR: f32 = 256.0;
const BANNER_W: f32 = 448.0;
const BANNER_RATIO: f32 = 680.0 / 240.0;
/// The largest picture sent: Discord shows avatars at up to 1024 px and
/// banners at up to 1360 px wide (twice 680).
const AVATAR_MAX: u32 = 1024;
const BANNER_MAX: u32 = 1360;
/// The preview's longest side: the picture itself may be far bigger than a
/// texture can be.
const PREVIEW_MAX: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Avatar,
    Banner,
}

impl Shape {
    fn frame(self) -> Vec2 {
        match self {
            Self::Avatar => vec2(AVATAR, AVATAR),
            Self::Banner => vec2(BANNER_W, (BANNER_W / BANNER_RATIO).round()),
        }
    }

    fn largest(self) -> u32 {
        match self {
            Self::Avatar => AVATAR_MAX,
            Self::Banner => BANNER_MAX,
        }
    }
}

/// What the dialog was closed with.
pub enum Outcome {
    Cancel,
    /// The whole picture, as it was chosen.
    Skip,
    /// The picture inside the frame, and its MIME type.
    Apply(Vec<u8>, &'static str),
}

pub struct ImageCrop {
    pub shape: Shape,
    /// The file as chosen, and its MIME type.
    bytes: Vec<u8>,
    mime: &'static str,
    animated: bool,
    size: Vec2,
    texture: egui::TextureHandle,
    zoom: f32,
    max_zoom: f32,
    /// The frame as last drawn (smaller in a small window).
    frame: Vec2,
    /// Where the picture's centre is from the frame's, in points.
    offset: Vec2,
    /// Quarter turns clockwise, from the rotate button.
    turns: u8,
}

/// `size` after `turns` quarter turns.
fn turned(size: Vec2, turns: u8) -> Vec2 {
    if turns % 2 == 1 { vec2(size.y, size.x) } else { size }
}

/// `image` turned `turns` quarter turns clockwise.
fn rotate(image: &DynamicImage, turns: u8) -> DynamicImage {
    match turns % 4 {
        1 => image.rotate90(),
        2 => image.rotate180(),
        3 => image.rotate270(),
        _ => image.clone(),
    }
}

/// The scale at which the picture just covers the frame.
fn cover(image: Vec2, frame: Vec2) -> f32 {
    (frame.x / image.x).max(frame.y / image.y)
}

/// `offset` kept where the picture still covers the whole frame.
fn clamp_offset(image: Vec2, frame: Vec2, scale: f32, offset: Vec2) -> Vec2 {
    let slack = ((image * scale - frame) / 2.0).max(Vec2::ZERO);
    vec2(offset.x.clamp(-slack.x, slack.x), offset.y.clamp(-slack.y, slack.y))
}

/// The part of the picture inside the frame, in its own pixels: x, y, width, height.
fn source_rect(image: Vec2, frame: Vec2, scale: f32, offset: Vec2) -> [u32; 4] {
    let (iw, ih) = (image.x as u32, image.y as u32);
    let w = ((frame.x / scale).round() as u32).clamp(1, iw.max(1));
    let h = ((frame.y / scale).round() as u32).clamp(1, ih.max(1));
    let x = (image.x / 2.0 - offset.x / scale - frame.x / scale / 2.0).round().max(0.0) as u32;
    let y = (image.y / 2.0 - offset.y / scale - frame.y / scale / 2.0).round().max(0.0) as u32;
    [x.min(iw - w), y.min(ih - h), w, h]
}

/// The size a `w` × `h` crop is sent at: never bigger than `largest` wide.
fn output_size(w: u32, h: u32, largest: u32) -> (u32, u32) {
    if w <= largest {
        return (w, h);
    }
    (largest, ((h as f64 * largest as f64 / w as f64).round() as u32).max(1))
}

impl ImageCrop {
    /// The dialog for `bytes`, or the bytes back when they aren't a picture RustCord can read.
    pub fn new(ctx: &egui::Context, bytes: Vec<u8>, mime: &'static str, shape: Shape, max_zoom: f32) -> Result<Self, Vec<u8>> {
        let Ok(image) = image::load_from_memory(&bytes) else { return Err(bytes) };
        let (w, h) = image.dimensions();
        if w == 0 || h == 0 {
            return Err(bytes);
        }
        let preview = if w.max(h) > PREVIEW_MAX { image.thumbnail(PREVIEW_MAX, PREVIEW_MAX) } else { image };
        let rgba = preview.to_rgba8();
        let pixels = egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw());
        let texture = ctx.load_texture("image-crop", pixels, egui::TextureOptions::LINEAR);
        Ok(Self { shape, bytes, mime, animated: mime == "image/gif", size: vec2(w as f32, h as f32), texture, zoom: 1.0, max_zoom: max_zoom.max(1.0), frame: shape.frame(), offset: Vec2::ZERO, turns: 0 })
    }

    /// The file as chosen and its MIME type, for Skip.
    pub fn into_file(self) -> (Vec<u8>, &'static str) {
        (self.bytes, self.mime)
    }

    /// Draws the dialog; `Some` once it's closed.
    pub fn show(&mut self, ctx: &egui::Context, t: &Theme) -> Option<Outcome> {
        let screen = ctx.screen_rect();
        let mut out = None;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            out = Some(Outcome::Cancel);
        }
        egui::Area::new(egui::Id::new("image_crop_dim")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(r, 0.0, Color32::from_black_alpha(178));
        });
        let width = WIDTH.min(screen.width() - 32.0);
        egui::Area::new(egui::Id::new("image_crop")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, Vec2::ZERO).show(ctx, |ui| {
            Frame::none().fill(t.bg_floating).rounding(12.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).inner_margin(Margin::same(0.0)).show(ui, |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                // Header: title and ✕.
                let (head, _) = ui.allocate_exact_size(vec2(width, 64.0), Sense::hover());
                ui.painter().text(pos2(head.left() + 16.0, head.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Edit Image"), FontId::new(20.0, egui::FontFamily::Name(crate::style::BOLD.into())), t.header_primary);
                let x = Rect::from_center_size(pos2(head.right() - 28.0, head.center().y), vec2(32.0, 32.0));
                let xr = ui.interact(x, ui.id().with("close"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                super::a11y(&xr, egui::WidgetType::Button, crate::i18n::tr("Close"));
                ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if xr.hovered() { t.interactive_hover } else { t.interactive_normal });
                if xr.clicked() {
                    out = Some(Outcome::Cancel);
                }

                let (row, _) = ui.allocate_exact_size(vec2(width, AREA_H), Sense::hover());
                self.crop_area(ui, t, row.shrink2(vec2(16.0, 0.0)));

                ui.add_space(16.0);
                self.zoom_slider(ui, t, width);
                ui.add_space(16.0);

                // Footer: Reset on the left; Cancel and Apply on the right.
                let (foot, _) = ui.allocate_exact_size(vec2(width, 68.0), Sense::hover());
                let mut child = ui.new_child(egui::UiBuilder::new().max_rect(foot.shrink2(vec2(16.0, 16.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
                if link_button(&mut child, t, "Reset").clicked() {
                    self.zoom = 1.0;
                    self.offset = Vec2::ZERO;
                    self.turns = 0;
                }
                child.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if super::settings::action_button(ui, t, "Apply", super::settings::ButtonKind::Primary).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                        out = Some(self.apply());
                    }
                    if super::settings::action_button(ui, t, "Cancel", super::settings::ButtonKind::Secondary).clicked() {
                        out = Some(Outcome::Cancel);
                    }
                });
            });
        });
        out
    }

    /// The picture under its frame; dragging moves it.
    fn crop_area(&mut self, ui: &mut egui::Ui, t: &Theme, area: Rect) {
        let frame_size = self.shape.frame().min(area.size() - vec2(16.0, 16.0));
        self.frame = frame_size;
        let size = turned(self.size, self.turns);
        let scale = cover(size, frame_size) * self.zoom;
        let resp = ui.interact(area, ui.id().with("crop_drag"), Sense::drag()).on_hover_cursor(CursorIcon::Grab);
        super::a11y(&resp, egui::WidgetType::Other, crate::i18n::tr("Edit Image"));
        if resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            self.offset += resp.drag_delta();
        }
        // The arrow keys move it too, while it has focus.
        if resp.has_focus() {
            let step = ui.input(|i| vec2(f32::from(i.key_down(Key::ArrowLeft)) - f32::from(i.key_down(Key::ArrowRight)), f32::from(i.key_down(Key::ArrowUp)) - f32::from(i.key_down(Key::ArrowDown))));
            self.offset += step * 4.0;
        }
        self.offset = clamp_offset(size, frame_size, scale, self.offset);

        let painter = ui.painter_at(area);
        painter.rect_filled(area, 8.0, t.bg_tertiary);
        let frame = Rect::from_center_size(area.center(), frame_size);
        let shown = Rect::from_center_size(frame.center() + self.offset, size * scale);
        // The texture stays as loaded; each corner shows the one it turned from.
        let uv = [pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)];
        let corners = [shown.left_top(), shown.right_top(), shown.right_bottom(), shown.left_bottom()];
        let mut mesh = egui::Mesh::with_texture(self.texture.id());
        for (i, corner) in corners.into_iter().enumerate() {
            mesh.vertices.push(egui::epaint::Vertex { pos: corner, uv: uv[(i + 4 - usize::from(self.turns % 4)) % 4], color: Color32::WHITE });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
        // Everything outside the frame dimmed, and the frame outlined in white.
        let dim = Color32::from_black_alpha(153);
        if self.shape == Shape::Avatar {
            let r = frame.width() / 2.0;
            painter.add(ring(frame.center(), r, area.size().length(), dim));
            painter.circle_stroke(frame.center(), r, Stroke::new(4.0_f32, Color32::WHITE));
        } else {
            painter.rect_filled(Rect::from_min_max(area.min, pos2(area.right(), frame.top())), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(pos2(area.left(), frame.bottom()), area.max), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(pos2(area.left(), frame.top()), pos2(frame.left(), frame.bottom())), 0.0, dim);
            painter.rect_filled(Rect::from_min_max(pos2(frame.right(), frame.top()), pos2(area.right(), frame.bottom())), 0.0, dim);
            painter.rect_stroke(frame, 0.0, Stroke::new(4.0_f32, Color32::WHITE));
        }
    }

    /// Discord's short zoom slider, centred between a small and a big picture.
    fn zoom_slider(&mut self, ui: &mut egui::Ui, t: &Theme, width: f32) {
        let (row, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
        let inner = Rect::from_center_size(row.center(), vec2(SLIDER_W, row.height()));
        picture_glyph(ui, pos2(inner.left() - 16.0, row.center().y), 12.0, t.interactive_normal);
        picture_glyph(ui, pos2(inner.right() + 16.0, row.center().y), 20.0, t.interactive_normal);
        let before = self.zoom;
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        child.spacing_mut().slider_width = inner.width() - 16.0;
        let resp = child.add(egui::Slider::new(&mut self.zoom, 1.0..=self.max_zoom).show_value(false));
        let zoom = self.zoom;
        resp.widget_info(|| egui::WidgetInfo::slider(true, f64::from(zoom), crate::i18n::tr("Zoom")));
        // Zooming keeps the same spot in the middle.
        if self.zoom != before {
            self.offset *= self.zoom / before;
        }
        // Discord's rotate button at the row's right end.
        let b = Rect::from_center_size(pos2(row.right() - 28.0, row.center().y), vec2(28.0, 28.0));
        let br = ui.interact(b, ui.id().with("rotate"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        super::a11y(&br, egui::WidgetType::Button, crate::i18n::tr("Rotate"));
        rotate_glyph(ui, b.center(), if br.hovered() { t.interactive_hover } else { t.interactive_normal });
        if br.clicked() {
            self.turns = (self.turns + 1) % 4;
            // The spot in the middle turns with the picture.
            self.offset = vec2(-self.offset.y, self.offset.x);
        }
    }

    /// The picture inside the frame, ready to send.
    fn apply(&self) -> Outcome {
        let frame = self.frame;
        let size = turned(self.size, self.turns);
        let scale = cover(size, frame) * self.zoom;
        let [x, y, w, h] = source_rect(size, frame, scale, self.offset);
        let turns = self.turns;
        let (ow, oh) = output_size(w, h, self.shape.largest());
        let cut = |image: &DynamicImage| {
            let part = rotate(image, turns).crop_imm(x, y, w, h);
            if (ow, oh) == (w, h) { part } else { part.resize_exact(ow, oh, image::imageops::FilterType::Lanczos3) }
        };
        if self.animated {
            if let Some(gif) = crop_gif(&self.bytes, |frame| cut(&DynamicImage::ImageRgba8(frame)).to_rgba8()) {
                return Outcome::Apply(gif, "image/gif");
            }
        }
        let Ok(image) = image::load_from_memory(&self.bytes) else { return Outcome::Skip };
        let mut png = Vec::new();
        match cut(&image).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png) {
            Ok(()) => Outcome::Apply(png, "image/png"),
            Err(_) => Outcome::Skip,
        }
    }
}

/// Every frame of a GIF cut the same way, timings kept.
fn crop_gif(bytes: &[u8], cut: impl Fn(image::RgbaImage) -> image::RgbaImage) -> Option<Vec<u8>> {
    let frames = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?.into_frames().collect_frames().ok()?;
    let mut out = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut out);
        encoder.set_repeat(image::codecs::gif::Repeat::Infinite).ok()?;
        let frames = frames.into_iter().map(|f| {
            let delay = f.delay();
            image::Frame::from_parts(cut(f.into_buffer()), 0, 0, delay)
        });
        encoder.encode_frames(frames).ok()?;
    }
    Some(out)
}

/// The dim around the avatar's circle: a ring from `r` out past the area's
/// corners, built as a strip so its inner edge stays round at any size.
fn ring(centre: egui::Pos2, r: f32, outer: f32, colour: Color32) -> egui::Shape {
    const STEPS: u32 = 128;
    let mut mesh = egui::Mesh::default();
    for i in 0..=STEPS {
        let a = std::f32::consts::TAU * i as f32 / STEPS as f32;
        let d = vec2(a.cos(), a.sin());
        mesh.colored_vertex(centre + d * r, colour);
        mesh.colored_vertex(centre + d * outer, colour);
    }
    for k in (0..STEPS * 2).step_by(2) {
        mesh.add_triangle(k, k + 1, k + 2);
        mesh.add_triangle(k + 1, k + 3, k + 2);
    }
    egui::Shape::mesh(mesh)
}

/// Discord's plain text button (Reset): its label in the link colour,
/// underlined on hover.
fn link_button(ui: &mut egui::Ui, t: &Theme, label: &str) -> egui::Response {
    let g = ui.painter().layout_no_wrap(crate::i18n::tr(label).to_string(), crate::style::medium(14.0), t.text_link);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 8.0, 36.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let at = pos2(r.left() + 4.0, r.center().y - g.size().y / 2.0);
    if resp.hovered() {
        ui.painter().hline(at.x..=at.x + g.size().x, at.y + g.size().y, Stroke::new(1.0_f32, t.text_link));
    }
    ui.painter().galley(at, g, t.text_link);
    resp
}

/// A small picture (a frame with a hill and a sun), `size` px wide.
fn picture_glyph(ui: &egui::Ui, centre: egui::Pos2, size: f32, colour: Color32) {
    let r = Rect::from_center_size(centre, vec2(size, size * 0.8));
    let p = ui.painter();
    p.rect_stroke(r, size * 0.12, Stroke::new((size / 10.0).max(1.0), colour));
    p.circle_filled(r.left_top() + vec2(size * 0.32, size * 0.28), size * 0.09, colour);
    p.add(egui::Shape::convex_polygon(vec![r.left_bottom() + vec2(size * 0.12, -size * 0.12), pos2(r.center().x, r.center().y), r.right_bottom() - vec2(size * 0.12, size * 0.12)], colour, Stroke::NONE));
}

/// Discord's rotate icon: a square with an arrow curling over its corner.
fn rotate_glyph(ui: &egui::Ui, centre: egui::Pos2, colour: Color32) {
    let p = ui.painter();
    let stroke = Stroke::new(1.5_f32, colour);
    p.rect_filled(Rect::from_min_size(centre + vec2(-3.0, -1.0), vec2(10.0, 10.0)), 2.0, colour);
    // A quarter arc from the left, up and over to the right, then its head.
    let (c, r) = (centre + vec2(2.0, -1.0), 7.0_f32);
    let arc: Vec<_> = (0..=8).map(|i| {
        let a = std::f32::consts::PI * (1.0 + 0.5 * i as f32 / 8.0);
        c + vec2(a.cos(), a.sin()) * r
    }).collect();
    let end = *arc.last().unwrap_or(&c);
    p.add(egui::Shape::line(arc, stroke));
    p.line_segment([end, end + vec2(-3.0, -2.5)], stroke);
    p.line_segment([end, end + vec2(-3.0, 2.5)], stroke);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_picture_is_cut_from_its_turned_pixels() {
        assert_eq!(turned(vec2(400.0, 200.0), 1), vec2(200.0, 400.0));
        assert_eq!(turned(vec2(400.0, 200.0), 2), vec2(400.0, 200.0));
        let image = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(4, 2, |x, _| image::Rgba([x as u8, 0, 0, 255])));
        let turned_once = rotate(&image, 1);
        assert_eq!(turned_once.dimensions(), (2, 4));
        // Clockwise: the left column becomes the top row.
        assert_eq!(turned_once.get_pixel(0, 0)[0], 0);
        assert_eq!(turned_once.get_pixel(0, 3)[0], 3);
    }

    #[test]
    fn the_picture_always_covers_the_frame() {
        let (image, frame) = (vec2(400.0, 200.0), vec2(100.0, 100.0));
        let scale = cover(image, frame);
        assert_eq!(scale, 0.5, "the short side fills the frame");
        // 200 × 100 shown: 50 points to spare either side, none up or down.
        assert_eq!(clamp_offset(image, frame, scale, vec2(500.0, 30.0)), vec2(50.0, 0.0));
        assert_eq!(clamp_offset(image, frame, scale * 2.0, vec2(-500.0, -500.0)), vec2(-150.0, -50.0));
    }

    #[test]
    fn the_crop_is_what_the_frame_shows() {
        let (image, frame) = (vec2(400.0, 200.0), vec2(100.0, 100.0));
        let scale = cover(image, frame);
        assert_eq!(source_rect(image, frame, scale, Vec2::ZERO), [100, 0, 200, 200], "the middle");
        assert_eq!(source_rect(image, frame, scale, vec2(50.0, 0.0)), [0, 0, 200, 200], "moved right: the left end");
        assert_eq!(source_rect(image, frame, scale * 2.0, Vec2::ZERO), [150, 50, 100, 100], "zoomed in twice");
    }

    #[test]
    fn big_crops_are_sent_smaller() {
        assert_eq!(output_size(300, 300, 1024), (300, 300));
        assert_eq!(output_size(2048, 2048, 1024), (1024, 1024));
        assert_eq!(output_size(2720, 960, 1360), (1360, 480));
    }

    #[test]
    fn a_gif_keeps_its_frames_when_cut() {
        let frame = |c: u8| image::Frame::from_parts(image::RgbaImage::from_pixel(8, 8, image::Rgba([c, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(100, 1));
        let mut gif = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
            encoder.encode_frames([frame(255), frame(0)]).unwrap();
        }
        let cut = crop_gif(&gif, |f| image::imageops::crop_imm(&f, 2, 2, 4, 4).to_image()).unwrap();
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(cut)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (4, 4));
    }
}
