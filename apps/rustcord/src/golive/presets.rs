//! Saved Go Live choices. Discord's two built-in modes choose a quality
//! themselves, so save the actual numbers too. A later boost must not silently
//! change a saved 720p stream into a 1440p one.

use super::*;
use crate::i18n::{tr, trf};

const MAX: usize = 12;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preset {
    name: String,
    mode: u8,
    height: u32,
    fps: u32,
}

impl Preset {
    fn allowed(&self, premium: u8, tier: Option<u8>) -> bool {
        matches!(self.height, 0 | 720 | 1080 | 1440)
            && (matches!(self.fps, 15 | 30 | 60) || (self.height == 0 && self.fps == 5 && self.mode == PRESET_SCREENSHARE))
            && matches!(self.mode, PRESET_CUSTOM | PRESET_GAMING | PRESET_SCREENSHARE)
            && stream_quality_allowed(premium, tier, self.height, self.fps)
    }

    fn selection(&self, premium: u8, tier: Option<u8>) -> Option<(u8, voice::StreamQuality)> {
        if !self.allowed(premium, tier) {
            return None;
        }
        let q = voice::StreamQuality { max_height: self.height, fps: self.fps };
        if preset_quality(self.mode, premium, tier, q) == q {
            Some((self.mode, q))
        } else if self.fps != 5 {
            Some((PRESET_CUSTOM, q))
        } else {
            None
        }
    }
}

pub(super) fn menu(ui: &mut Ui, t: &Theme, items: &mut Vec<Preset>, name: &mut String,
    mode: &mut u8, custom: &mut voice::StreamQuality, premium: u8, tier: Option<u8>) -> bool {
    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
    let mut remove = None;
    let q = preset_quality(*mode, premium, tier, *custom);
    crate::ui::scroll::vertical().max_height(250.0).show(ui, |ui| {
        for (index, item) in items.iter().take(MAX).enumerate() {
            ui.horizontal(|ui| {
                let picked = item.selection(premium, tier);
                let needs = picked.is_none().then(|| stream_quality_needs(item.height));
                let detail = trf("{mode} / {size} / {fps} FPS", &[("mode", &tr(preset_name(item.mode))), ("size", &resolution_label(item.height)), ("fps", &item.fps)]);
                ui.vertical(|ui| {
                    ui.set_width(222.0);
                    let row = menu_radio(ui, t, &item.name, Some(&detail), picked == Some((*mode, q)), false, needs);
                    if row.clicked() {
                        if let Some((value, quality)) = picked {
                            *mode = value;
                            if value == PRESET_CUSTOM {
                                *custom = quality;
                            }
                        }
                    }
                });
                if crate::ui::button::icon_button(ui, t, crate::style::icon::CLOSE, Size::Sm, "Delete preset").clicked() {
                    remove = Some(index);
                }
            });
        }
    });
    if let Some(i) = remove {
        items.remove(i);
        return true;
    }
    ui.add(egui::TextEdit::singleline(name).char_limit(32).hint_text(tr("Preset name")).desired_width(250.0));
    let old = items.iter().position(|item| item.name == name.trim());
    let button = if old.is_some() { "Replace preset" } else { "Save preset" };
    let can_save = !name.trim().is_empty() && (items.len() < MAX || old.is_some());
    if Button::secondary(button).size(Size::Sm).enabled(can_save).show(ui, t).clicked() {
        let item = Preset { name: name.trim().to_owned(), mode: *mode, height: q.max_height, fps: q.fps };
        if let Some(index) = old {
            items[index] = item;
        } else {
            items.push(item);
        }
        name.clear();
        return true;
    }
    false
}

#[test]
fn presets_obey_current_limits_and_keep_the_saved_size() {
    let mut item = Preset { name: "Game".into(), mode: PRESET_GAMING, height: 1440, fps: 60 };
    assert!(item.selection(0, None).is_none());
    assert_eq!(item.selection(0, Some(2)).unwrap().0, PRESET_GAMING);
    item.height = 720;
    item.fps = 30;
    assert_eq!(item.selection(2, None).unwrap().0, PRESET_CUSTOM);
    item.fps = 999;
    assert!(item.selection(2, None).is_none());
}
