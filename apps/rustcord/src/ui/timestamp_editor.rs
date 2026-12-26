//! `<t:…>` in the message box shows as the time it stands for (Discord's
//! timestamp editor, web modules 15990 and 437974). Clicking it opens "Edit
//! timestamp": its date, its time and how it's written; the "@time" list
//! opens the same dialog as "Insert timestamp".

use super::button::Button;
use super::compose_tools::{input_look, modal, section_label, GLYPH_CALENDAR};
use crate::app::RustCord;
use crate::dates::Format;
use crate::i18n::trf;
use crate::style::{icon_font, Theme};
use chrono::{Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Ui};

/// The styles in the order Discord's dialog lists them.
const STYLES: [char; 9] = ['F', 'f', 'D', 'S', 's', 'd', 'T', 't', 'R'];
/// A chip's padding on each side, and the gap outside it.
const PAD: f32 = 2.0;
const GAP: f32 = 1.0;

/// A timestamp in a text: its first character, how many it takes, what it says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stamp {
    pub start: usize,
    pub len: usize,
    unix: i64,
    style: Option<char>,
}

impl Stamp {
    fn label(&self) -> std::rc::Rc<str> {
        super::format_unix(self.unix, self.style.unwrap_or('f'))
    }

    /// The room its chip takes in a line of `size` px text.
    pub fn width(&self, ui: &Ui, size: f32) -> f32 {
        let label = self.label().to_string();
        ui.painter().layout_no_wrap(label, FontId::proportional(size), Color32::WHITE).size().x + 2.0 * (PAD + GAP)
    }
}

/// `<t:unix>` or `<t:unix:style>` at the start of `chars`: its length and parts.
fn token(chars: &[char]) -> Option<(usize, i64, Option<char>)> {
    if !chars.starts_with(&['<', 't', ':']) {
        return None;
    }
    let close = chars.iter().take(24).position(|c| *c == '>')?;
    let inner: String = chars[3..close].iter().collect();
    let (unix, style) = match inner.split_once(':') {
        Some((unix, style)) => (unix, Some(style.chars().next().filter(|c| style.len() == 1 && STYLES.contains(c))?)),
        None => (inner.as_str(), None),
    };
    let digits = unix.strip_prefix('-').unwrap_or(unix);
    if digits.is_empty() || digits.len() > 17 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let unix = unix.parse().ok()?;
    crate::dates::local(unix)?;
    Some((close + 1, unix, style))
}

/// The timestamps in message-box text, in order; none in code.
pub(super) fn stamps(text: &str) -> Vec<Stamp> {
    if !text.contains("<t:") || super::LEGACY_INPUT.load(std::sync::atomic::Ordering::Relaxed) {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut out, mut code, mut i) = (Vec::new(), false, 0);
    while i < chars.len() {
        code ^= chars[i] == '`';
        match token(&chars[i..]).filter(|_| !code) {
            Some((len, unix, style)) => {
                out.push(Stamp { start: i, len, unix, style });
                i += len;
            }
            None => i += 1,
        }
    }
    out
}

/// Draws the chips over the gaps the box's layout left for them; the one
/// clicked, if any.
pub(super) fn show(ui: &Ui, t: &Theme, out: &egui::text_edit::TextEditOutput, text: &str, size: f32) -> Option<Stamp> {
    let stamps = stamps(text);
    if stamps.is_empty() {
        return None;
    }
    let painter = ui.painter().with_clip_rect(out.text_clip_rect.intersect(ui.clip_rect()));
    let pointer = ui.input(|i| i.pointer.interact_pos()).filter(|_| out.response.hovered());
    let mut clicked = None;
    let mut row_start = 0;
    for row in &out.galley.rows {
        let row_end = row_start + row.glyphs.len();
        for s in stamps.iter().filter(|s| row_start <= s.start && s.start < row_end) {
            let galley = painter.layout_no_wrap(s.label().to_string(), FontId::proportional(size), t.header_primary);
            let right = out.galley_pos.x + row.glyphs[s.start - row_start].pos.x - GAP;
            let mid = out.galley_pos.y + row.rect.center().y;
            let chip = Rect::from_min_max(pos2(right - galley.size().x - 2.0 * PAD, mid - galley.size().y / 2.0), pos2(right, mid + galley.size().y / 2.0));
            let over = pointer.is_some_and(|p| chip.contains(p));
            painter.rect_filled(chip, 3.0, crate::style::rgba(151, 151, 159, if over { 71 } else { 41 }));
            painter.galley(pos2(chip.left() + PAD, chip.top()), galley, t.header_primary);
            if over {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                if out.response.clicked() {
                    clicked = Some(s.clone());
                }
            }
        }
        row_start = row_end + usize::from(row.ends_with_newline);
    }
    clicked
}

/// The open dialog.
pub struct StampDraft {
    channel: Id,
    /// The message whose edit box it's in; None for the message box.
    edit: Option<Id>,
    /// What it replaces: the timestamp, or the "@time …" typed so far.
    start: usize,
    was: String,
    inserting: bool,
    date: NaiveDate,
    time: NaiveTime,
    /// The time as typed, while it can't be read as one or has the cursor.
    typed: String,
    style: Option<char>,
    opened: bool,
}

/// The moment a date and a time of day are here (a time the clocks skip is an
/// hour later, as moment.js has it).
fn unix(date: NaiveDate, time: NaiveTime) -> Option<i64> {
    let at: NaiveDateTime = date.and_time(time);
    let here = |at: &NaiveDateTime| Local.from_local_datetime(at).earliest().map(|d| d.timestamp());
    here(&at).or_else(|| here(&(at + Duration::hours(1))))
}

fn code(unix: i64, style: Option<char>) -> String {
    style.map_or_else(|| format!("<t:{unix}>"), |s| format!("<t:{unix}:{s}>"))
}

fn clock_text(time: NaiveTime, style: Option<char>) -> String {
    let format = if matches!(style, Some('S' | 'T')) { Format::TimeSeconds } else { Format::Time };
    crate::dates::format(&NaiveDate::default().and_time(time), format)
}

/// `text` with `new` in place of the `was` at `start` (or wherever it is by
/// now), and the caret after it. None when it's gone. A space follows what
/// was put in anew.
fn replaced(text: &str, start: usize, was: &str, new: &str, inserting: bool) -> Option<(String, usize)> {
    let at = text.char_indices().nth(start).map(|(i, _)| i).filter(|&i| text[i..].starts_with(was)).or_else(|| text.find(was))?;
    let (before, after) = (&text[..at], &text[at + was.len()..]);
    let space = if inserting && !after.starts_with(char::is_whitespace) { " " } else { "" };
    let caret = before.chars().count() + new.chars().count() + usize::from(inserting);
    Some((format!("{before}{new}{space}{after}"), caret))
}

impl StampDraft {
    fn new(channel: Id, edit: Option<Id>, start: usize, was: String, inserting: bool, at: i64, style: Option<char>) -> Option<Self> {
        let at = crate::dates::local(at)?.naive_local();
        let time = NaiveTime::from_hms_opt(at.hour(), at.minute(), at.second())?;
        Some(Self { channel, edit, start, was, inserting, date: at.date(), time, typed: clock_text(time, style), style, opened: false })
    }

    /// The dialog for a chip that was clicked in `text`.
    pub(super) fn edit(channel: Id, edit: Option<Id>, text: &str, s: &Stamp) -> Option<Self> {
        Self::new(channel, edit, s.start, text.chars().skip(s.start).take(s.len).collect(), false, s.unix, s.style)
    }

    /// The dialog in place of `was`, the "@time" words typed at `start`.
    pub(super) fn insert(channel: Id, edit: Option<Id>, start: usize, was: String, at: i64) -> Option<Self> {
        Self::new(channel, edit, start, was, true, at, None)
    }

    /// The moment picked, once the time typed can be read.
    fn unix(&self) -> Option<i64> {
        let time = if self.typed == clock_text(self.time, self.style) { self.time } else { crate::time_query::time_of_day(&self.typed)? };
        unix(self.date, time)
    }
}

/// "Eastern European Time (UTC+02:00) · …", with the zone by its own name.
fn zone_line(at: i64) -> String {
    let offset = crate::dates::local(at).map(|d| d.format("%:z").to_string()).unwrap_or_default();
    let zone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".into());
    trf("{zone} (UTC{offset}) · Everyone sees this in their own local time", &[("zone", &zone), ("offset", &offset)])
}

impl RustCord {
    pub(super) fn timestamp_dialog_ui(&mut self, ctx: &egui::Context) {
        let Some(mut d) = self.compose.stamp_edit.take() else { return };
        let t = self.theme.clone();
        let (mut save, mut cancel) = (false, false);
        let title = if d.inserting { "Insert timestamp" } else { "Edit timestamp" };
        let open = modal(ctx, &t, "timestamp_dialog", title, 420.0, true, true, |ui| {
            let half = (ui.available_width() - 12.0) / 2.0;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.vertical(|ui| {
                    ui.set_width(half);
                    section_label(ui, &t, "Date");
                    ui.scope(|ui| {
                        input_look(ui, &t);
                        let picker = egui_extras::DatePickerButton::new(&mut d.date).id_salt("timestamp_date").calendar_week(false).show_icon(false).format("%-d %b %Y");
                        let r = ui.add_sized(vec2(half, 40.0), picker);
                        ui.painter().text(pos2(r.rect.right() - 16.0, r.rect.center().y), Align2::CENTER_CENTER, GLYPH_CALENDAR, icon_font(15.0), t.interactive_normal);
                    });
                });
                ui.vertical(|ui| {
                    ui.set_width(half);
                    section_label(ui, &t, "Time");
                    time_field(ui, &t, &mut d, half);
                });
            });
            ui.add_space(8.0);
            ui.add(egui::Label::new(RichText::new(zone_line(d.unix().unwrap_or_default())).size(12.0).color(t.text_muted)).wrap());
            ui.add_space(20.0);
            section_label(ui, &t, "Format");
            let at = d.unix().or_else(|| unix(d.date, d.time)).unwrap_or_default();
            let shown = d.style.unwrap_or('f');
            let mut picked = shown;
            ui.scope(|ui| {
                input_look(ui, &t);
                let width = ui.available_width() - 24.0;
                super::select::Select::from_id_salt("timestamp_format").width(width).selected_text(RichText::new(&*super::format_unix(at, shown)).size(15.0)).height(340.0).show_ui(ui, |ui| {
                    for s in STYLES {
                        super::select::option_value(ui, &mut picked, s, super::format_unix(at, s).to_string());
                    }
                });
            });
            if picked != shown {
                let time = d.unix().map(|_| crate::time_query::time_of_day(&d.typed).unwrap_or(d.time)).unwrap_or(d.time);
                (d.time, d.style) = (time, Some(picked));
                d.typed = clock_text(time, d.style);
            }
            ui.add_space(20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                cancel = Button::secondary("Cancel").width(half).show(ui, &t).clicked();
                save = Button::primary("Save").width(half).enabled(d.unix().is_some()).show(ui, &t).clicked();
            });
        });
        d.opened = true;
        if let (true, Some(at)) = (save, d.unix()) {
            self.put_timestamp(ctx, &d, &code(at, d.style));
        } else if open && !cancel {
            self.compose.stamp_edit = Some(d);
        } else {
            self.focus_box(d.edit);
        }
    }

    /// The cursor back in the text box the dialog was opened from.
    fn focus_box(&mut self, edit: Option<Id>) {
        match self.editing.as_mut().filter(|e| Some(e.msg) == edit) {
            Some(e) => e.focus = true,
            None => self.compose.focus_composer = true,
        }
    }

    fn put_timestamp(&mut self, ctx: &egui::Context, d: &StampDraft, new: &str) {
        let (text, id) = match d.edit {
            Some(msg) => match self.editing.as_mut().filter(|e| e.msg == msg) {
                Some(e) => (&mut e.text, super::mentions::edit_id(msg)),
                None => return,
            },
            None => (self.drafts.entry(d.channel).or_default(), super::translate_send::composer_id(d.channel)),
        };
        if let Some((with, caret)) = replaced(text, d.start, &d.was, new, d.inserting) {
            *text = with;
            let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(caret))));
            st.store(ctx, id);
        }
        self.focus_box(d.edit);
        ctx.request_repaint();
    }
}

/// The time: typed, or one of the half hours in the list under it.
fn time_field(ui: &mut Ui, t: &Theme, d: &mut StampDraft, width: f32) {
    let good = d.unix().is_some();
    let border = if good { t.border_subtle } else { t.danger };
    let frame = egui::Frame::none().fill(t.input_bg).rounding(8.0).stroke(egui::Stroke::new(1.0_f32, border)).inner_margin(egui::Margin::symmetric(12.0, 0.0));
    let r = frame
        .show(ui, |ui| ui.add_sized(vec2(width - 24.0, 40.0), egui::TextEdit::singleline(&mut d.typed).id_salt("timestamp_time").frame(false).font(FontId::proportional(15.0)).vertical_align(egui::Align::Center)))
        .inner;
    if !d.opened {
        r.request_focus();
    }
    let popup = ui.make_persistent_id("timestamp_times");
    if r.clicked() {
        ui.memory_mut(|m| m.open_popup(popup));
    }
    if r.changed() {
        ui.memory_mut(|m| m.close_popup());
    }
    if r.lost_focus() {
        if let Some(time) = crate::time_query::time_of_day(&d.typed) {
            d.time = time;
            d.typed = clock_text(time, d.style);
        }
    }
    let mut chosen = None;
    egui::popup::popup_below_widget(ui, popup, &r, egui::PopupCloseBehavior::CloseOnClick, |ui| {
        crate::ui::scroll::vertical().max_height(220.0).show(ui, |ui| {
            ui.set_width(width - 24.0);
            for half_hour in 0..48 {
                let Some(time) = NaiveTime::from_hms_opt(half_hour / 2, half_hour % 2 * 30, 0) else { continue };
                if super::select::option(ui, time == d.time, clock_text(time, d.style)).clicked() {
                    chosen = Some(time);
                }
            }
        });
    });
    if let Some(time) = chosen {
        d.time = time;
        d.typed = clock_text(time, d.style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timestamps_are_found_as_discord_reads_them() {
        let found = |text: &str| stamps(text).iter().map(|s| (s.start, s.len, s.unix, s.style)).collect::<Vec<_>>();
        assert_eq!(found("at <t:1700000000:R> or <t:-5>"), [(3, 16, 1_700_000_000, Some('R')), (23, 6, -5, None)]);
        // (Characters, not bytes: the box counts those.)
        assert_eq!(found("é <t:1:f>")[0].0, 2);
        for not in ["<t:1:x>", "<t:1:ff>", "<t:>", "<t:12a>", "<t:1", "`<t:1:R>`", "<t:123456789012345678>", "<t:99999999999999999>"] {
            assert_eq!(found(not), [], "{not}");
        }
    }

    #[test]
    fn the_new_timestamp_takes_the_old_ones_place() {
        assert_eq!(replaced("see <t:1:R> then", 4, "<t:1:R>", "<t:2>", false), Some(("see <t:2> then".into(), 9)));
        // The text before it changed meanwhile (an emoji's shortcode was drawn in).
        assert_eq!(replaced("oh see <t:1:R>", 4, "<t:1:R>", "<t:2>", false), Some(("oh see <t:2>".into(), 12)));
        assert_eq!(replaced("nothing", 4, "<t:1:R>", "<t:2>", false), None);
        // Put in for "@time …": a space follows, but never two.
        assert_eq!(replaced("é @time 5pm", 2, "@time 5pm", "<t:2>", true), Some(("é <t:2> ".into(), 8)));
        assert_eq!(replaced("@time 5pm ok", 0, "@time 5pm", "<t:2>", true), Some(("<t:2> ok".into(), 6)));
    }

    #[test]
    fn the_dialog_opens_on_the_timestamp_and_saves_it_unchanged() {
        let text = "at <t:1700000001:R>";
        let mut d = StampDraft::edit(Id(1), None, text, &stamps(text)[0]).unwrap();
        // (The seconds aren't shown, but they're still there.)
        assert_eq!((d.was.as_str(), d.unix().map(|u| code(u, d.style))), ("<t:1700000001:R>", Some("<t:1700000001:R>".into())));
        d.typed = "25 o'clock".into();
        assert_eq!(d.unix(), None);
        d.typed = "17:45".into();
        assert_eq!(d.unix(), unix(d.date, NaiveTime::from_hms_opt(17, 45, 0).unwrap()));
        assert_eq!(code(5, None), "<t:5>");
    }

    /// A picture's room is a gap before invisible characters; it has to stay
    /// when that word is the first of a new line, or it's drawn off the box.
    #[test]
    fn a_picture_that_starts_a_new_line_keeps_its_room() {
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let t = crate::style::Theme::default();
                for (text, gap, room) in [("some words here \u{1f600}", 20.0, 10.0), ("some words here <t:1700000000:F>", 100.0, 60.0)] {
                    let font = FontId::proportional(16.0);
                    let width = ui.painter().layout_no_wrap("some words here".into(), font.clone(), Color32::WHITE).size().x;
                    let job = super::super::chat::composer_layout(ui, &t, text, &[], font, Color32::WHITE, width + room);
                    let galley = ui.fonts(|f| f.layout_job(job));
                    let start = text.find(['\u{1f600}', '<']).unwrap();
                    let row = galley.rows.iter().scan(0, |at, r| { let from = *at; *at += r.glyphs.len(); Some((from, r)) }).find(|(from, r)| *from <= start && start < from + r.glyphs.len()).unwrap();
                    assert_eq!(row.0, start, "{text} wraps");
                    assert!(row.1.glyphs[start - row.0].pos.x >= gap - 1.0, "{text}: {}", row.1.glyphs[start - row.0].pos.x);
                }
            });
        });
    }
}
