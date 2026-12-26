//! Rencord's petpet (Vencord's): `/petpet` turns an avatar or any picture into
//! a GIF of a hand patting it, and attaches it to the message box.
//!
//! The hand is drawn over the picture from ten small frames of VenPlugs' petpet,
//! the ones Vencord's plugin uses, downloaded when the command is used.

use crate::app::RustCord;
use discord::model::Id;
use image::codecs::gif::{GifEncoder, Repeat};
use image::{imageops, Delay, Frame, RgbaImage};
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

const FRAMES: u32 = 10;
const SIZE: u32 = 120;
const DELAY_MS: u32 = 20;
/// How long the downloads may take together.
const PATIENCE: Duration = Duration::from_secs(20);

fn hand_url(frame: u32) -> String {
    format!("https://raw.githubusercontent.com/VenPlugs/petpet/main/frames/pet{frame}.gif")
}

/// What to pat.
pub enum Subject {
    Link(String),
    File(PathBuf),
}

pub struct Options {
    pub size: u32,
    pub delay_ms: u32,
}

impl Options {
    /// (Kept to what makes a sensible GIF: it goes out as an attachment.)
    pub fn new(size: Option<u32>, delay_ms: Option<u32>) -> Self {
        Self { size: size.unwrap_or(SIZE).clamp(32, 512), delay_ms: delay_ms.unwrap_or(DELAY_MS).clamp(20, 1000) }
    }
}

/// A GIF being made, for the chat it was asked for in.
pub struct Petting {
    channel: Id,
    made: Receiver<Result<Vec<u8>, String>>,
}

/// Where the picture is in frame `i`: squashed as the hand comes down on it,
/// standing on the bottom edge. (x, y, width, height), as parts of the size.
fn squash(i: u32) -> (f32, f32, f32, f32) {
    let press = (std::f32::consts::PI * i as f32 / FRAMES as f32).sin();
    let (w, h) = (0.8 + 0.1 * press, 0.8 - 0.24 * press);
    ((1.0 - w) * 0.5 + 0.08, 1.0 - h, w, h)
}

fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    reader.limits(crate::net_images::picture_limits());
    Ok(reader.decode().map_err(|e| e.to_string())?.into_rgba8())
}

/// `picture` patted by `hands`, as a looping GIF.
fn pet(picture: &[u8], hands: &[Vec<u8>], options: &Options) -> Result<Vec<u8>, String> {
    let picture = decode(picture)?;
    let size = options.size;
    // The middle square of it, as avatars are.
    let side = picture.width().min(picture.height());
    let square = imageops::crop_imm(&picture, (picture.width() - side) / 2, (picture.height() - side) / 2, side, side).to_image();
    let mut out = Vec::new();
    {
        let mut gif = GifEncoder::new_with_speed(&mut out, 10);
        gif.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
        for (i, hand) in hands.iter().enumerate() {
            let (x, y, w, h) = squash(i as u32);
            let px = |part: f32| (part * size as f32).round();
            let mut canvas = RgbaImage::new(size, size);
            let body = imageops::resize(&square, (px(w) as u32).max(1), (px(h) as u32).max(1), imageops::FilterType::Triangle);
            imageops::overlay(&mut canvas, &body, px(x) as i64, px(y) as i64);
            // GIFs have no half-transparent pixels: those go one way or the other.
            for p in canvas.pixels_mut() {
                p[3] = if p[3] >= 128 { 255 } else { 0 };
            }
            let hand = imageops::resize(&decode(hand)?, size, size, imageops::FilterType::Triangle);
            // Its fingers follow the picture's top edge down.
            imageops::overlay(&mut canvas, &hand, 0, (px(y) - px(0.2)) as i64);
            gif.encode_frame(Frame::from_parts(canvas, 0, 0, Delay::from_numer_denom_ms(options.delay_ms, 1))).map_err(|e| e.to_string())?;
        }
    }
    Ok(out)
}

/// Downloads, reads and makes it. It blocks: never on the UI thread.
fn make(subject: Subject, options: &Options) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + PATIENCE;
    let download = |url: &str| crate::net_images::fetch_uncached(url, deadline, &|| false).map(|b| b.to_vec());
    let picture = match subject {
        Subject::File(path) => std::fs::read(&path).map_err(|e| e.to_string())?,
        Subject::Link(url) => download(&url).ok_or("the picture couldn't be downloaded")?,
    };
    let hands = (0..FRAMES).map(|i| download(&hand_url(i))).collect::<Option<Vec<_>>>().ok_or("the hand couldn't be downloaded")?;
    pet(&picture, &hands, options)
}

impl RustCord {
    /// `/petpet`: starts making the GIF for `channel`'s message box.
    pub(crate) fn start_petting(&mut self, channel: Id, subject: Subject, options: Options) -> Result<(), String> {
        if self.petting.is_some() {
            return Err(crate::i18n::tr("One at a time: the last GIF isn't ready yet.").into());
        }
        let (tx, made) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::Builder::new()
            .name("rustcord-petpet".into())
            .spawn(move || {
                let result = crate::net_images::survive_panic("petpet", || make(subject, &options));
                // (Nobody waits for it any more: the account was changed.)
                let _ = tx.send(result);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.petting = Some(Petting { channel, made });
        Ok(())
    }

    /// A finished GIF into the message box it was asked for in.
    pub(crate) fn petting_step(&mut self) {
        let Some(job) = &self.petting else { return };
        let result = match job.made.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("it stopped".to_string()),
            Ok(result) => result,
        };
        let channel = job.channel;
        self.petting = None;
        match result {
            Ok(gif) => self.add_upload_bytes(channel, "petpet.gif".into(), gif),
            Err(e) => self.toast(crate::i18n::trf("Couldn't make the petpet GIF: {e}", &[("e", &e)]), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{AnimationDecoder, ImageFormat, Rgba};

    fn png(w: u32, h: u32, pixel: impl Fn(u32, u32) -> Rgba<u8>) -> Vec<u8> {
        let mut out = Vec::new();
        RgbaImage::from_fn(w, h, pixel).write_to(&mut Cursor::new(&mut out), ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn a_picture_becomes_a_looping_gif_that_is_squashed_and_let_go() {
        let red = Rgba([200, 30, 30, 255]);
        // (Wider than tall: the middle square is red, the sides blue.)
        let picture = png(60, 40, |x, _| if (10..50).contains(&x) { red } else { Rgba([0, 0, 255, 255]) });
        let hands = vec![png(4, 4, |_, _| Rgba([0, 0, 0, 0])); FRAMES as usize];
        let gif = pet(&picture, &hands, &Options::new(Some(100), None)).unwrap();
        let frames = image::codecs::gif::GifDecoder::new(Cursor::new(&gif)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), FRAMES as usize);
        assert_eq!(frames[0].delay().numer_denom_ms(), (20, 1));
        let top = |f: &Frame| (0..100).find(|y| f.buffer().get_pixel(50, *y)[3] == 255).unwrap();
        assert_eq!(top(&frames[0]), 20);
        assert!(top(&frames[5]) > 40, "pressed down in the middle: {}", top(&frames[5]));
        assert!(top(&frames[9]) < top(&frames[5]));
        let p = frames[0].buffer().get_pixel(50, 60);
        assert!(p[0] > 180 && p[2] < 60, "the middle square: {p:?}");
        assert_eq!(frames[5].buffer().get_pixel(50, 25)[3], 0, "nothing of the last frame stays");
    }

    #[test]
    fn what_isnt_a_picture_is_said_so() {
        assert!(pet(b"hello", &[], &Options::new(None, None)).is_err());
        let o = Options::new(Some(9999), Some(1));
        assert_eq!((o.size, o.delay_ms), (512, 20));
    }

    /// Makes one for real, to look at: PETPET_IN (a picture) to PETPET_OUT.
    #[test]
    #[ignore = "needs the hand's frames in PETPET_HANDS"]
    fn one_to_look_at() {
        let var = |k: &str| PathBuf::from(std::env::var_os(k).expect(k));
        let hands: Vec<_> = (0..FRAMES).map(|i| std::fs::read(var("PETPET_HANDS").join(format!("pet{i}.gif"))).unwrap()).collect();
        let gif = pet(&std::fs::read(var("PETPET_IN")).unwrap(), &hands, &Options::new(None, None)).unwrap();
        std::fs::write(var("PETPET_OUT"), gif).unwrap();
    }
}
