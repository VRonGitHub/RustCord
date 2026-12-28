//! The still picture the others see of your stream before they join it
//! (Settings → Voice & Video → Show Stream Previews). Discord's client sends
//! one as the stream starts and a new one every five minutes.

use discord::http::Http;
use eframe::egui::{vec2, Vec2};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

/// The box Discord's client fits it into, and its JPEG quality.
const BOX: Vec2 = vec2(512.0, 288.0);
const QUALITY: u8 = 92;
/// A new one after this long; after one that didn't work out, sooner.
const EVERY: Duration = Duration::from_secs(300);
const AGAIN: Duration = Duration::from_secs(60);
/// How often a picture is looked for, and how many black ones it takes: a
/// game's window is black until the game draws.
const LOOK: Duration = Duration::from_millis(250);
const LOOKS: usize = 60;

/// Sends them for the stream `key` until it ends, while `wanted`.
pub async fn send(http: Http, key: String, stream: Weak<voice::StreamHandle>, wanted: Arc<AtomicBool>) {
    // (As Discord's client: a stream stopped at once shows nothing.)
    tokio::time::sleep(Duration::from_millis(500)).await;
    while stream.strong_count() > 0 {
        let mut wait = AGAIN;
        if wanted.load(Ordering::Relaxed) {
            if let Some(still) = look(&stream, &wanted).await {
                match http.stream_still(&key, &still).await {
                    Ok(()) => wait = EVERY,
                    Err(e) => log::warn!("go live: the preview picture wasn't taken: {e:#}"),
                }
            }
        }
        tokio::time::sleep(wait).await;
    }
}

/// The stream's picture as it is now, once there is one with something on it.
/// None when it ends or `wanted` is switched off before that.
async fn look(stream: &Weak<voice::StreamHandle>, wanted: &AtomicBool) -> Option<String> {
    // Asking for a picture has the next one made; what is there may be old.
    stream.upgrade()?.preview();
    for _ in 0..LOOKS {
        tokio::time::sleep(LOOK).await;
        let frame = stream.upgrade()?.preview();
        if let Some(frame) = frame.filter(|f| f.layout == voice::PixelLayout::Rgba) {
            let size = [frame.width, frame.height];
            let made = tokio::task::spawn_blocking(move || data_url(size, &frame.bytes)).await.ok()?;
            if made.is_some() {
                return made.filter(|_| wanted.load(Ordering::Relaxed) && stream.strong_count() > 0);
            }
        }
        if !wanted.load(Ordering::Relaxed) {
            return None;
        }
    }
    None
}

/// `rgba` as a small JPEG in a `data:` address. `None` when it's all black.
fn data_url(size: [u32; 2], rgba: &[u8]) -> Option<String> {
    use base64::Engine;
    if rgba.chunks_exact(4).all(|px| px[..3] == [0, 0, 0]) {
        return None;
    }
    let [w, h] = still_size(size);
    let picture = image::RgbaImage::from_raw(size[0], size[1], rgba.to_vec())?;
    let small = image::imageops::resize(&picture, w, h, image::imageops::FilterType::Triangle);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, QUALITY).encode_image(&image::DynamicImage::ImageRgba8(small).into_rgb8()).ok()?;
    Some(format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg)))
}

/// `size` made to fit [`BOX`], its sides kept in proportion.
fn still_size(size: [u32; 2]) -> [u32; 2] {
    let (w, h) = (size[0].max(1) as f32, size[1].max(1) as f32);
    let scale = (BOX.x / w).min(BOX.y / h);
    [((w * scale) as u32).max(1), ((h * scale) as u32).max(1)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stills_fit_discords_box() {
        assert_eq!(still_size([1280, 720]), [512, 288]);
        assert_eq!(still_size([1080, 1920]), [162, 288], "a phone's screen");
        assert_eq!(still_size([1280, 360]), [512, 144]);
        assert_eq!(still_size([256, 144]), [512, 288], "a small one is made larger, as Discord's");
        assert_eq!(still_size([100_000, 1]), [512, 1]);
    }

    #[test]
    fn a_still_is_a_small_jpeg_and_never_a_black_one() {
        let (w, h) = (640u32, 360u32);
        let mut rgba: Vec<u8> = [0, 0, 0, 255].repeat((w * h) as usize);
        assert_eq!(data_url([w, h], &rgba), None);
        for px in rgba.chunks_exact_mut(4).skip(100) {
            px[..3].copy_from_slice(&[40, 90, 200]);
        }
        let url = data_url([w, h], &rgba).unwrap();
        let encoded = url.strip_prefix("data:image/jpeg;base64,").unwrap();
        let jpeg = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, encoded).unwrap();
        let back = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).unwrap().into_rgb8();
        assert_eq!(back.dimensions(), (512, 288));
        let px = back.get_pixel(256, 200).0;
        assert!(px.iter().zip([40u8, 90, 200]).all(|(a, b)| a.abs_diff(b) < 6), "{px:?}");
    }
}
