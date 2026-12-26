//! The "Edit Image" step of Discord's "Select an Image" window: zoom, turn
//! and place a picture under the crop, then render what gets sent. The sizes
//! and limits are the web client's (read 2026-12-25).

use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::{imageops, AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use std::io::Cursor;

/// The widest a crop is shown, and the tallest a picture is.
const BOX_W: f32 = 432.0;
const BOX_H: f32 = 300.0;

/// Which picture is being made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Avatar,
    Banner,
}

impl Shape {
    /// The most Discord's editor renders.
    pub fn max_output(self) -> (u32, u32) {
        match self {
            Shape::Avatar => (1024, 1024),
            Shape::Banner => (2400, 848),
        }
    }
}

/// Where the picture sits under the crop. `offset` is from the crop's centre
/// to the picture's, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub shape: Shape,
    /// The picture's own size in pixels, unturned.
    natural: (f32, f32),
    /// Quarter turns clockwise.
    pub turns: u8,
    pub zoom: f32,
    pub offset: (f32, f32),
}

impl Frame {
    pub fn new(shape: Shape, width: u32, height: u32) -> Self {
        Self { shape, natural: (width.max(1) as f32, height.max(1) as f32), turns: 0, zoom: 1.0, offset: (0.0, 0.0) }
    }

    fn turned(&self) -> (f32, f32) {
        match self.turns % 2 {
            0 => self.natural,
            _ => (self.natural.1, self.natural.0),
        }
    }

    /// The picture's size on screen before zoom, and the crop's.
    fn sizes(&self) -> ((f32, f32), (f32, f32)) {
        let (w, h) = self.turned();
        match self.shape {
            Shape::Avatar => {
                let k = (BOX_W / w).min(BOX_H / h);
                let shown = (w * k, h * k);
                let side = shown.0.min(shown.1);
                (shown, (side, side))
            }
            Shape::Banner => {
                let ratio = 17.0 / 6.0;
                let crop = (BOX_W, BOX_W / ratio);
                // A wider picture fills the crop's height, a taller one its width.
                let k = if w / h >= ratio { crop.1 / h } else { crop.0 / w };
                ((w * k, h * k), crop)
            }
        }
    }

    /// The picture's size on screen.
    pub fn shown(&self) -> (f32, f32) {
        let (shown, _) = self.sizes();
        (shown.0 * self.zoom, shown.1 * self.zoom)
    }

    pub fn crop(&self) -> (f32, f32) {
        self.sizes().1
    }

    /// How far the picture can be moved each way from the middle.
    pub fn reach(&self) -> (f32, f32) {
        let (shown, crop) = (self.shown(), self.crop());
        (((shown.0 - crop.0) / 2.0).max(0.0), ((shown.1 - crop.1) / 2.0).max(0.0))
    }

    pub fn move_to(&mut self, x: f32, y: f32) {
        let (rx, ry) = self.reach();
        self.offset = (x.clamp(-rx, rx), y.clamp(-ry, ry));
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(1.0, 2.0);
        self.move_to(self.offset.0, self.offset.1);
    }

    /// A quarter turn clockwise, the placed spot turning with the picture.
    pub fn rotate(&mut self) {
        self.turns = (self.turns + 1) % 4;
        let (x, y) = self.offset;
        self.move_to(-y, x);
    }

    pub fn edited(&self) -> bool {
        self.zoom != 1.0 || self.turns != 0 || self.offset != (0.0, 0.0)
    }

    pub fn reset(&mut self) {
        (self.zoom, self.turns, self.offset) = (1.0, 0, (0.0, 0.0));
    }

    /// The crop in the turned picture's pixels (x, y, width, height) and the
    /// size it's rendered at, never enlarged.
    pub fn cut(&self) -> ((u32, u32, u32, u32), (u32, u32)) {
        let (w, h) = self.turned();
        let (shown, crop) = (self.shown(), self.crop());
        let k = w / shown.0;
        let cw = (crop.0 * k).round().clamp(1.0, w);
        let ch = (crop.1 * k).round().clamp(1.0, h);
        let x = ((w - cw) / 2.0 - self.offset.0 * k).round().clamp(0.0, w - cw);
        let y = ((h - ch) / 2.0 - self.offset.1 * k).round().clamp(0.0, h - ch);
        let max = self.shape.max_output();
        let scale = (max.0 as f32 / cw).min(max.1 as f32 / ch).min(1.0);
        let out = (((cw * scale).round() as u32).max(1), ((ch * scale).round() as u32).max(1));
        ((x as u32, y as u32, cw as u32, ch as u32), out)
    }

    /// All of the picture, the way it came.
    fn whole(&self, picture: (u32, u32)) -> bool {
        self.turns.is_multiple_of(4) && self.cut().0 == (0, 0, picture.0, picture.1)
    }

    /// The cut-out, `smaller` (1.0: as large as Discord takes it).
    fn apply(&self, picture: RgbaImage, smaller: f32) -> RgbaImage {
        let turned = match self.turns % 4 {
            1 => imageops::rotate90(&picture),
            2 => imageops::rotate180(&picture),
            3 => imageops::rotate270(&picture),
            _ => picture,
        };
        let ((x, y, w, h), out) = self.cut();
        let out = (((out.0 as f32 * smaller) as u32).max(1), ((out.1 as f32 * smaller) as u32).max(1));
        let cut = imageops::crop_imm(&turned, x, y, w, h).to_image();
        if cut.dimensions() == out {
            cut
        } else {
            imageops::resize(&cut, out.0, out.1, imageops::FilterType::Triangle)
        }
    }
}

/// Whether the file is a GIF with more than one frame.
pub fn is_moving_gif(bytes: &[u8]) -> bool {
    image::guess_format(bytes).is_ok_and(|f| f == ImageFormat::Gif) && GifDecoder::new(Cursor::new(bytes)).is_ok_and(|d| d.into_frames().take(2).filter(Result::is_ok).count() == 2)
}

/// The first frame, the right way up: a camera's photo says how it was held.
pub fn still(bytes: &[u8]) -> Result<DynamicImage, String> {
    let text = |e: image::ImageError| e.to_string();
    let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?.into_decoder().map_err(text)?;
    let held = decoder.orientation().map_err(text)?;
    let mut picture = DynamicImage::from_decoder(decoder).map_err(text)?;
    picture.apply_orientation(held);
    Ok(picture)
}

/// What `frame` makes of the file: a PNG, or for a moving GIF a GIF with
/// every frame cropped alike. Returns the bytes and their MIME type.
/// As on web, a GIF nothing is cut from stays the file it is, and one that
/// comes out over `max` bytes is made smaller until it fits.
pub fn render(bytes: &[u8], frame: Frame, max: usize) -> Result<(Vec<u8>, &'static str), String> {
    let text = |e: image::ImageError| e.to_string();
    if is_moving_gif(bytes) {
        let size = GifDecoder::new(Cursor::new(bytes)).map_err(text)?.dimensions();
        if frame.whole(size) && bytes.len() <= max {
            return Ok((bytes.to_vec(), "image/gif"));
        }
        let mut smaller = 1.0;
        let mut out = moving(bytes, frame, smaller)?;
        for _ in 0..4 {
            if out.len() <= max {
                break;
            }
            // (A GIF's size goes roughly with its pixels.)
            smaller *= (max as f32 / out.len() as f32).sqrt() * 0.95;
            out = moving(bytes, frame, smaller)?;
        }
        return Ok((out, "image/gif"));
    }
    let mut out = Vec::new();
    let cut = frame.apply(still(bytes)?.to_rgba8(), 1.0);
    cut.write_to(&mut Cursor::new(&mut out), ImageFormat::Png).map_err(text)?;
    Ok((out, "image/png"))
}

fn moving(bytes: &[u8], frame: Frame, smaller: f32) -> Result<Vec<u8>, String> {
    let text = |e: image::ImageError| e.to_string();
    let mut out = Vec::new();
    {
        let decoder = GifDecoder::new(Cursor::new(bytes)).map_err(text)?;
        let mut encoder = GifEncoder::new_with_speed(&mut out, 10);
        encoder.set_repeat(Repeat::Infinite).map_err(text)?;
        for next in decoder.into_frames() {
            let next = next.map_err(text)?;
            let delay = next.delay();
            encoder.encode_frame(image::Frame::from_parts(frame.apply(next.into_buffer(), smaller), 0, 0, delay)).map_err(text)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_crop_is_the_middle_square_until_moved() {
        let mut f = Frame::new(Shape::Avatar, 2000, 1000);
        assert_eq!(f.cut(), ((500, 0, 1000, 1000), (1000, 1000)));
        assert!(!f.edited());
        // Moving the picture right shows more of its left, and stops at the edge.
        f.move_to(10_000.0, 50.0);
        assert_eq!(f.cut().0, (0, 0, 1000, 1000));
        assert_eq!(f.offset.1, 0.0);
        f.reset();
        f.set_zoom(5.0);
        assert_eq!(f.zoom, 2.0);
        assert_eq!(f.cut(), ((750, 250, 500, 500), (500, 500)));
    }

    #[test]
    fn banner_is_17_by_6_and_no_larger_than_discords() {
        let f = Frame::new(Shape::Banner, 6800, 2400);
        assert_eq!(f.cut(), ((0, 0, 6800, 2400), (2400, 847)));
        let square = Frame::new(Shape::Banner, 680, 680);
        assert_eq!(square.cut(), ((0, 220, 680, 240), (680, 240)));
    }

    #[test]
    fn a_turn_swaps_the_sides_and_carries_the_spot_along() {
        let mut f = Frame::new(Shape::Avatar, 2000, 1000);
        f.move_to(10_000.0, 0.0);
        f.rotate();
        // What was at the picture's left is now at its top.
        assert_eq!(f.cut().0, (0, 0, 1000, 1000));
        assert!(f.edited());
    }

    #[test]
    fn a_moving_gif_stays_one() {
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            for c in [0u8, 255] {
                encoder.encode_frame(image::Frame::new(RgbaImage::from_pixel(8, 4, image::Rgba([c, 0, 0, 255])))).expect("encodes");
            }
        }
        assert!(is_moving_gif(&gif));
        let (out, mime) = render(&gif, Frame::new(Shape::Avatar, 8, 4), 10 << 20).expect("renders");
        assert_eq!(mime, "image/gif");
        let frames = GifDecoder::new(Cursor::new(&out[..])).expect("reads").into_frames().collect_frames().expect("frames");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (4, 4));
    }

    #[test]
    fn a_gif_goes_as_it_is_unless_cut_and_is_shrunk_to_fit() {
        let mut gif = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut gif);
            for n in 0..3u32 {
                let noise = RgbaImage::from_fn(96, 96, |x, y| image::Rgba([(x * 31 + y * 17 + n * 91) as u8, (x * y + n) as u8, (x ^ y) as u8, 255]));
                encoder.encode_frame(image::Frame::new(noise)).expect("encodes");
            }
        }
        let size = |out: &[u8]| GifDecoder::new(Cursor::new(out)).expect("reads").dimensions();
        let square = Frame::new(Shape::Avatar, 96, 96);
        assert_eq!(render(&gif, square, 10 << 20).expect("renders").0, gif);
        let mut turned = square;
        turned.rotate();
        let (whole, _) = render(&gif, turned, 10 << 20).expect("renders");
        assert_eq!(size(&whole), (96, 96));
        let (fits, _) = render(&gif, turned, whole.len() / 2).expect("renders");
        assert!(fits.len() <= whole.len() / 2 && size(&fits).0 < 96);
    }
}
