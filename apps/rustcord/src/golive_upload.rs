//! The picture of your own stream that others see before watching: a JPEG
//! posted to `/streams/<key>/preview` as Discord's desktop client does.

use crate::app::RustCord;
use base64::Engine;
use std::time::{Duration, Instant};

/// Discord's picture fits in this, its shape kept.
const BOUNDS: (u32, u32) = (512, 288);
const EVERY: Duration = Duration::from_secs(300);
/// Sooner again after a failed upload.
const RETRY: Duration = Duration::from_secs(60);
/// The capture renders previews only on request: this long for a fresh one.
const RENDER: Duration = Duration::from_millis(500);
const TAG: &str = "stream_preview_upload";

#[derive(Default)]
pub struct PreviewUpload {
    due: Option<Instant>,
    asked: Option<Instant>,
}

impl PreviewUpload {
    /// Whether to ask the capture for a picture or to take it now.
    fn step(&mut self, now: Instant) -> Step {
        if self.due.is_some_and(|due| now < due) {
            return Step::Wait;
        }
        match self.asked {
            Some(at) if now.duration_since(at) >= RENDER => Step::Take,
            Some(_) => Step::Wait,
            None => {
                self.asked = Some(now);
                Step::Ask
            }
        }
    }

    fn sent(&mut self, now: Instant) {
        (self.due, self.asked) = (Some(now + EVERY), None);
    }

    fn failed(&mut self, now: Instant) {
        self.due = Some(now + RETRY);
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Wait,
    Ask,
    Take,
}

/// The `thumbnail` Discord takes: a data address of the scaled-down JPEG.
/// `None` for a picture that is all black (a capture that hasn't started).
fn thumbnail(width: u32, height: u32, rgba: &[u8]) -> Option<String> {
    if rgba.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0]) {
        return None;
    }
    let picture = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(width, height, rgba)?;
    let scale = (BOUNDS.0 as f32 / width as f32).min(BOUNDS.1 as f32 / height as f32);
    let size = |side: u32| ((side as f32 * scale).round() as u32).max(1);
    let small = image::imageops::resize(&picture, size(width), size(height), image::imageops::FilterType::Triangle);
    let rgb = image::DynamicImage::ImageRgba8(small).into_rgb8();
    let mut jpeg = Vec::new();
    // (The browser's own default quality.)
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92).encode_image(&rgb).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

impl RustCord {
    /// Post the preview when it's due. Nothing while "Show Stream Previews" is
    /// off, or before that setting is known.
    pub fn stream_preview_upload_tick(&mut self) {
        let answer = self.api_take(TAG);
        let off = !self.proto_ready() || self.account_proto.bool(&[5, 10]).unwrap_or(false);
        let now = Instant::now();
        let Some(g) = self.go_live.as_mut() else { return };
        if let Some(Err(e)) = answer {
            log::warn!("go live: the stream preview wasn't taken: {e}");
            g.upload.failed(now);
        }
        let Some(handle) = g.handle.clone().filter(|_| g.connected && !off) else { return };
        let step = g.upload.step(now);
        if step == Step::Wait {
            return;
        }
        let frame = handle.preview();
        if step == Step::Ask {
            return;
        }
        let Some(thumbnail) = frame.and_then(|f| thumbnail(f.width, f.height, &f.rgba()?)) else { return };
        let path = format!("/streams/{}/preview", g.key);
        g.upload.sent(now);
        self.api(TAG, reqwest::Method::POST, path, Some(serde_json::json!({ "thumbnail": thumbnail })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_after_asking_then_every_five_minutes() {
        let (mut u, t) = (PreviewUpload::default(), Instant::now());
        assert_eq!(u.step(t), Step::Ask);
        assert_eq!(u.step(t + RENDER / 2), Step::Wait);
        assert_eq!(u.step(t + RENDER), Step::Take);
        u.sent(t + RENDER);
        assert_eq!(u.step(t + EVERY), Step::Wait);
        assert_eq!(u.step(t + RENDER + EVERY), Step::Ask);
        u.sent(t + RENDER + EVERY);
        u.failed(t + RENDER + EVERY);
        assert_eq!(u.step(t + RENDER + EVERY + RETRY), Step::Ask, "a failure is tried again in a minute");
    }

    #[test]
    fn the_thumbnail_is_a_jpeg_that_fits_discords_box() {
        let rgba: Vec<u8> = [200u8, 100, 50, 255].repeat(1280 * 720);
        let data = thumbnail(1280, 720, &rgba).unwrap();
        let jpeg = base64::engine::general_purpose::STANDARD.decode(data.strip_prefix("data:image/jpeg;base64,").unwrap()).unwrap();
        let picture = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((picture.width(), picture.height()), (512, 288));
        assert_eq!(thumbnail(4, 4, &[0; 64]), None, "a black picture isn't posted");
    }
}
