//! Watching a video quest inside RustCord: the quest's video plays in
//! RustCord's own video player, with its sound, in a window of its own. While
//! it plays, the watched time is reported to Discord the way its own client
//! does (`POST /quests/{id}/video-progress` with `{"timestamp": seconds}`), so
//! the quest completes when you've watched enough.

use crate::video_player::VideoPlayer;
use discord::model::Id;
use eframe::egui;

pub struct QuestVideo {
    pub quest: Id,
    pub title: String,
    /// Seconds Discord wants watched.
    pub target: f64,
    pub player: VideoPlayer,
    /// The position the next report to Discord is due at.
    pub next_report: f64,
    /// Whether the end has been dealt with.
    pub ended: bool,
    pub completed: bool,
    pub size: (u32, u32),
    /// Send watch time to Discord (off only for RustCord's own testing).
    pub report: bool,
    /// Not a quest: any clip shown in this pop-up (Discord's "How Boosting
    /// Works" on the Server Boosts page). No quest wording, nothing reported.
    pub plain: bool,
}

impl QuestVideo {
    /// Play `url` from `start_at` seconds, at your media volume.
    #[allow(clippy::too_many_arguments)]
    pub fn start(ctx: &egui::Context, quest: Id, title: String, url: String, target: f64, start_at: f64, size: (u32, u32), muted: bool, volume: f32) -> Self {
        let player = VideoPlayer::start_at(ctx, url, muted, volume, start_at);
        Self { quest, title, target, player, next_report: 0.0, ended: false, completed: false, size, report: true, plain: false }
    }
}
