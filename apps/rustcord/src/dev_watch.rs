//! Developer aid: finds what jumps, shakes or flashes by itself.
//!
//! The dev-input line `watch FILE` starts noting where every text, picture and
//! box of the window is, in every frame that is shown, while a script clicks
//! through it. `watch` ends it: FILE then says, step by step, what moved after
//! the frame that answered the step, what came and went with it, and which
//! frames took long. Only things that are there once in their layer are
//! followed, so a list that gets a row isn't taken for movement.

use eframe::egui::{self, epaint::TextureId, LayerId, Rect, Shape, Vec2};
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex, Once};
use std::time::Instant;

/// Less than this (in points) isn't seen.
const SEEN: f32 = 0.6;
/// Moves this many frames apart belong to one movement.
const TOGETHER: usize = 4;
/// Gone and back (or there and gone) within this many frames is a flash.
const FLASH: usize = 9;
/// Laying out a frame may take this many milliseconds (a debug build needs
/// several times what a release build does).
const LONG: f32 = if cfg!(debug_assertions) { 50.0 } else { 8.0 };

static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

type Key = (LayerId, String);

#[derive(Clone, Copy, PartialEq)]
enum Change {
    Moved(Vec2),
    Came,
    Went,
}

struct Frame {
    at: Instant,
    /// What the script did before it.
    steps: Vec<String>,
    /// Why this frame was laid out more than once.
    again: Vec<String>,
    /// How long laying it out took, all passes together.
    took: f32,
    notes: Vec<String>,
}

struct Watch {
    file: String,
    began: Option<Instant>,
    notes: Vec<String>,
    frames: Vec<Frame>,
    steps: Vec<String>,
    again: Vec<String>,
    there: HashMap<Key, Rect>,
    changes: HashMap<Key, Vec<(usize, Change)>>,
    sizes: HashMap<String, f32>,
}

/// `watch FILE` starts, `watch` ends and writes.
pub fn command(ctx: &egui::Context, file: &str) {
    static HOOKED: Once = Once::new();
    HOOKED.call_once(|| {
        ctx.on_begin_pass("dev_watch", Arc::new(begin));
        ctx.on_end_pass("dev_watch", Arc::new(frame));
    });
    let Ok(mut watch) = WATCH.lock() else { return };
    if let Some(done) = watch.take() {
        let _ = std::fs::write(&done.file, done.found());
    }
    if !file.is_empty() {
        *watch = Some(Watch { file: file.to_owned(), began: None, notes: Vec::new(), frames: Vec::new(), steps: Vec::new(), again: Vec::new(), there: HashMap::new(), changes: HashMap::new(), sizes: HashMap::new() });
    }
}

/// The script's next line.
pub fn step(line: &str) {
    if let Some(w) = WATCH.lock().ok().as_mut().and_then(|w| w.as_mut()) {
        w.steps.push(line.to_owned());
    }
}

/// A message's row was laid out: whether it has another height than before.
pub fn row(content: &str, was: Option<f32>, is: f32) {
    let Some(was) = was.filter(|was| (was - is).abs() > 0.1) else { return };
    if let Some(w) = WATCH.lock().ok().as_mut().and_then(|w| w.as_mut()) {
        w.notes.push(format!("the message \"{}\" is {is} high, not {was}", content.chars().take(40).collect::<String>()));
    }
}

/// A part of the window is this large: whether it was another size last time.
pub fn size(what: impl Into<String>, is: f32) {
    if let Some(w) = WATCH.lock().ok().as_mut().and_then(|w| w.as_mut()) {
        let what = what.into();
        match w.sizes.insert(what.clone(), is) {
            Some(was) if (was - is).abs() > 0.1 => w.notes.push(format!("{what}: {is}, not {was}")),
            _ => {}
        }
    }
}

fn begin(ctx: &egui::Context) {
    if ctx.viewport_id() == egui::ViewportId::ROOT {
        if let Some(w) = WATCH.lock().ok().as_mut().and_then(|w| w.as_mut()) {
            w.began.get_or_insert_with(Instant::now);
        }
    }
}

fn frame(ctx: &egui::Context) {
    if ctx.viewport_id() != egui::ViewportId::ROOT {
        return;
    }
    let Ok(mut watch) = WATCH.lock() else { return };
    let Some(w) = watch.as_mut() else { return };
    if ctx.will_discard() {
        w.again.extend(ctx.output(|o| o.request_discard_reasons.iter().map(|r| format!("{} ({}:{})", r.reason, r.file, r.line)).collect::<Vec<_>>()));
        return;
    }
    let n = w.frames.len();
    let took = w.began.take().map_or(0.0, |at| at.elapsed().as_secs_f32() * 1000.0);
    w.frames.push(Frame { at: Instant::now(), steps: std::mem::take(&mut w.steps), again: std::mem::take(&mut w.again), took, notes: std::mem::take(&mut w.notes) });
    let now = drawn(ctx);
    for (key, at) in &now {
        let change = match w.there.get(key) {
            Some(was) if (at.min - was.min).abs().max_elem() < 0.01 => continue,
            Some(was) => Change::Moved(at.min - was.min),
            None => Change::Came,
        };
        w.changes.entry(key.clone()).or_default().push((n, change));
    }
    for key in w.there.keys().filter(|k| !now.contains_key(*k)) {
        w.changes.entry(key.clone()).or_default().push((n, Change::Went));
    }
    w.there = now;
}

/// Everything that can be seen and is there once in its layer.
fn drawn(ctx: &egui::Context) -> HashMap<Key, Rect> {
    let layers: Vec<(LayerId, egui::emath::TSTransform)> = ctx.memory(|m| m.layer_ids().map(|l| (l, m.layer_transforms.get(&l).copied().unwrap_or_default())).collect());
    let mut all: HashMap<Key, Option<Rect>> = HashMap::new();
    ctx.graphics(|g| {
        for (layer, moved) in layers {
            for drawn in g.get(layer).iter().flat_map(|list| list.all_entries()) {
                each(&drawn.shape, &mut |name, rect| {
                    if drawn.clip_rect.intersect(rect).is_positive() {
                        all.entry((layer, name)).and_modify(|r| *r = None).or_insert(Some(moved.mul_rect(rect)));
                    }
                });
            }
        }
    });
    all.into_iter().filter_map(|(key, rect)| Some((key, rect?))).collect()
}

fn each(shape: &Shape, found: &mut dyn FnMut(String, Rect)) {
    match shape {
        Shape::Vec(list) => list.iter().for_each(|s| each(s, found)),
        Shape::Text(t) if t.opacity_factor > 0.02 && !t.galley.is_empty() => {
            found(format!("\"{}\"", t.galley.text().chars().take(50).collect::<String>()), t.galley.rect.translate(t.pos.to_vec2()));
        }
        Shape::Rect(r) if r.fill_texture_id != TextureId::default() => found(format!("picture {:?}", r.fill_texture_id), r.rect),
        Shape::Rect(r) if (r.fill.a() > 8 || r.stroke.width > 0.0) && r.rect.width() > 2.0 && r.rect.height() > 2.0 => {
            found(format!("box {:.0}x{:.0} {:?}", r.rect.width(), r.rect.height(), r.fill), r.rect);
        }
        Shape::Mesh(m) if m.texture_id != TextureId::default() && !m.vertices.is_empty() => found(format!("picture {:?}", m.texture_id), m.calc_bounds()),
        _ => {}
    }
}

impl Watch {
    fn found(&self) -> String {
        // (The first frame after a step that changes anything answers it.)
        let mut answered = vec![false; self.frames.len()];
        let mut step_of = vec![0usize; self.frames.len()];
        let mut per_frame = vec![0usize; self.frames.len()];
        for (n, _) in self.changes.values().flatten() {
            per_frame[*n] += 1;
        }
        let (mut step, mut waiting) = (0, true);
        for (n, f) in self.frames.iter().enumerate() {
            if !f.steps.is_empty() {
                (step, waiting) = (n, true);
            }
            step_of[n] = step;
            if waiting && per_frame[n] > 0 {
                answered[n] = true;
                waiting = false;
            }
        }
        // While a list scrolls, what comes into view or is there once for a
        // frame moves only once: frames in which most of a layer's things go
        // on moving.
        let mut going: HashMap<(usize, LayerId), (usize, usize)> = HashMap::new();
        for ((layer, _), changes) in &self.changes {
            for (i, (n, change)) in changes.iter().enumerate() {
                let moves_by = |i: Option<usize>| i.and_then(|i| changes.get(i)).is_some_and(|(m, c)| matches!(c, Change::Moved(_)) && m.abs_diff(*n) == 1);
                if matches!(change, Change::Moved(_)) {
                    let (all, on) = going.entry((*n, *layer)).or_default();
                    *all += 1;
                    *on += usize::from(moves_by(i.checked_sub(1)) || moves_by(Some(i + 1)));
                }
            }
        }
        let scrolls = |n: usize, layer: LayerId| going.get(&(n, layer)).is_some_and(|(all, on)| *on >= 4 && on * 2 >= *all);
        // By frame: what is wrong there, with how far it went and its names.
        let mut wrong: std::collections::BTreeMap<(usize, &str, String), Vec<String>> = Default::default();
        let (mut came, mut went): (Vec<Vec<&str>>, Vec<Vec<&str>>) = (vec![Vec::new(); self.frames.len()], vec![Vec::new(); self.frames.len()]);
        for ((layer, name), changes) in &self.changes {
            // (A box is known by its size and colour: one that fades or grows
            // is another one each time. And clocks go on.)
            let flashes = !name.starts_with("box") && !name.trim_matches('"').chars().all(|c| c.is_ascii_digit() || ": APM".contains(c));
            for (n, change) in changes {
                match change {
                    Change::Came => came[*n].push(name),
                    Change::Went => went[*n].push(name),
                    Change::Moved(_) => {}
                }
            }
            let mut add = |n: usize, what: &'static str, far: String| wrong.entry((n, what, far)).or_default().push(format!("{name} in {}", layer.short_debug_format()));
            for (i, (n, change)) in changes.iter().enumerate() {
                let next = changes.get(i + 1).filter(|(m, _)| step_of[*m] == step_of[*n]);
                let scrolling = scrolls(*n, *layer);
                match (change, next) {
                    (Change::Went, Some((m, Change::Came))) if flashes && !scrolling && m - n <= FLASH => add(*n, "gone for a moment", format!("{} frames", m - n)),
                    (Change::Came, Some((m, Change::Went))) if flashes && !scrolling && m - n <= FLASH => add(*n, "there for a moment", format!("{} frames", m - n)),
                    (Change::Moved(by), _) if by.abs().max_elem() >= SEEN => {
                        let near = |other: Option<&(usize, Change)>| {
                            other.and_then(|(m, c)| match c {
                                Change::Moved(d) if m.abs_diff(*n) <= TOGETHER && d.abs().max_elem() >= 0.05 => Some(*d),
                                _ => None,
                            })
                        };
                        let (before, after) = (i.checked_sub(1).and_then(|b| near(changes.get(b))), near(changes.get(i + 1)));
                        let back = |d: Option<Vec2>| d.is_some_and(|d| d.x * by.x < -0.01 || d.y * by.y < -0.01);
                        let far = format!("{:+.1} {:+.1}", by.x, by.y);
                        if back(before) || back(after) {
                            add(*n, "back and forth", far);
                        } else if before.is_none() && after.is_none() && !answered[*n] && !scrolling {
                            add(*n, "jumped", far);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = format!("{} frames, {} things followed\n", self.frames.len(), self.changes.len());
        let mut last = usize::MAX;
        for ((n, what, far), names) in &wrong {
            let (step, f) = (step_of[*n], &self.frames[*n]);
            if step != last {
                last = step;
                let _ = writeln!(out, "\n== {} (frame {step})", self.frames[step].steps.join(" · "));
            }
            let _ = writeln!(out, "  frame +{} ({:.0} ms) {what} {far}: {} things{}", n - step, f.at.duration_since(self.frames[step].at).as_secs_f32() * 1000.0, names.len(), if f.again.is_empty() { String::new() } else { format!(" [laid out again: {}]", f.again.join(", ")) });
            for name in names.iter().take(6) {
                let _ = writeln!(out, "      {name}");
            }
            for note in f.notes.iter().take(6) {
                let _ = writeln!(out, "      ({note})");
            }
            if !what.ends_with("moment") {
                for (word, names) in [("came", &came[*n]), ("went", &went[*n])] {
                    if !names.is_empty() {
                        let _ = writeln!(out, "      ({word} with it: {}{})", names.iter().take(5).copied().collect::<Vec<_>>().join(", "), if names.len() > 5 { format!(" and {} more", names.len() - 5) } else { String::new() });
                    }
                }
            }
        }
        if wrong.is_empty() {
            out.push_str("nothing moved by itself\n");
        }
        let mut long: Vec<(usize, &Frame)> = self.frames.iter().enumerate().filter(|(_, f)| f.took > LONG).collect();
        long.sort_by(|a, b| b.1.took.total_cmp(&a.1.took));
        let _ = writeln!(out, "\n{} frames took over {LONG} ms to lay out", long.len());
        for (n, f) in long.iter().take(12) {
            let step = step_of[*n];
            let _ = writeln!(out, "  {:.1} ms: frame +{} of {}{}", f.took, n - step, self.frames[step].steps.join(" · "), if f.again.is_empty() { String::new() } else { format!(" [laid out again: {}]", f.again.join(", ")) });
        }
        out
    }
}
