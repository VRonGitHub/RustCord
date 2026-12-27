//! The same statistics card for a stream on stage and in the grid.
//! The stream heartbeat measures a round trip, not end-to-end video latency.

use super::*;
use crate::i18n::{tr, trf};

impl RustCord {
    pub(crate) fn stream_overlay(&self, ui: &Ui, rect: Rect, streamer: Option<Id>) {
        if !self.voice_ui.prefs.stream_statistics || rect.width() < 145.0 || rect.height() < 85.0 {
            return;
        }
        let (stats, ping) = match streamer {
            Some(id) => {
                let Some(w) = self.watching.iter().find(|w| w.streamer == id) else { return };
                let Some(handle) = &w.handle else { return };
                (handle.stats(), w.setup.ping)
            }
            None => {
                let Some(g) = &self.go_live else { return };
                let Some(handle) = &g.handle else { return };
                (handle.stats(), g.setup.ping)
            }
        };
        let round_trip = ping.map_or_else(|| tr("Measuring…").to_owned(), |ms| trf("{ms} ms", &[("ms", &ms)]));
        let mut rows = vec![
            format!("{}  {} × {}", stats.codec, stats.width, stats.height),
            trf("{fps} FPS   {rate} kbps", &[("fps", &stats.fps.round()), ("rate", &stats.bitrate_kbps)]),
            trf("Dropped {count}", &[("count", &stats.dropped)]),
            trf("Round trip {time}", &[("time", &round_trip)]),
        ];
        if streamer.is_some() {
            rows.insert(3, trf("Late {count}", &[("count", &stats.late)]));
        }
        let p = ui.painter_at(rect);
        let font = FontId::monospace(11.0);
        let lines: Vec<_> = rows.into_iter().map(|row| p.layout_no_wrap(row, font.clone(), Color32::WHITE)).collect();
        let width = lines.iter().map(|g| g.size().x).fold(0.0, f32::max) + 16.0;
        let card = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(width, 10.0 + 14.0 * lines.len() as f32));
        p.rect_filled(card, 6.0, Color32::from_black_alpha(195));
        for (i, line) in lines.into_iter().enumerate() {
            p.galley(card.min + vec2(8.0, 5.0 + 14.0 * i as f32), line, Color32::WHITE);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}
