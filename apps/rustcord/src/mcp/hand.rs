//! An AI app's hand on RustCord's window (the tools see_window and
//! use_window). What it clicks and types goes in where your own mouse and
//! keyboard come in, a little every frame, and the window does the rest.
//!
//! You come first. It waits until you have paused, and while it works a bar
//! at the top of the window says so. Its Stop button and Escape end it. Both
//! are looked for in your own input only, before the AI app's is added, so it
//! can neither press that button nor keep you from it. Whatever it clicks, it
//! can't change what AI apps may do (see [`Rules`]).
//!
//! The bar is there for the other tools too while they do something, and its
//! button stops them as well. What they do is shown where you can see it
//! ([`Show`]): the arrow goes to the channel that is opened, and a message is
//! typed before it is sent.

use super::arrow::{self, Arrow, Place, Typing};
use super::controls::{self, Control};
use discord::model::Id;
use eframe::egui::{self, Context, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, Vec2, ViewportCommand, ViewportId};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// It begins once you did nothing in the window for this long...
const YOU_PAUSED: Duration = Duration::from_millis(1500);
/// ...and gives up when that takes longer than this.
const WAITS_FOR_YOU: Duration = Duration::from_secs(20);
/// The bar stays this long after the last thing done.
const BAR_STAYS: Duration = Duration::from_secs(4);
/// The pointer stays where it was left: what shows only under it (a
/// message's buttons) is still there for the next steps.
const POINTER_STAYS: Duration = Duration::from_secs(20);
/// A change to the plugin within this after a step was no change of yours.
const STILL_ITS: Duration = Duration::from_secs(1);
/// The pieces a drag is made of, one a frame.
const DRAG: usize = 10;
/// A typed message stays in the box this long if nothing becomes of it.
const TYPED_STAYS: Duration = Duration::from_secs(2);

pub const STOPPED: &str = "Your user stopped you with the button in RustCord's window. What you were doing may not be finished. Don't go on or try again unless they ask you to.";
const YOU_ARE_BUSY: &str = "Your user is using RustCord's window themselves right now. Try again when they have paused, or ask them.";

/// Something to do in the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Move(Spot),
    Click { at: Spot, button: PointerButton, times: usize, keys: Modifiers },
    Drag { from: Spot, to: Spot },
    /// So many notches of the wheel, up if positive. No place: where the
    /// pointer is.
    Scroll { at: Option<Spot>, up: i64 },
    /// A new line in it is Shift + Enter, which never sends.
    Type(String),
    Press(Key, Modifiers),
    Wait(Duration),
}

/// Where: a place in the window, or something the AI app saw in the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    At(Pos2),
    On(Control),
}

/// What goes in with one frame.
#[derive(Clone, Debug, PartialEq)]
enum Bit {
    /// The arrow you see goes there. What is done there comes after it.
    Glide(Pos2),
    Move(Pos2),
    Button(Pos2, PointerButton, bool, Modifiers),
    Wheel(f32),
    Text(String),
    Key(Key, Modifiers),
    Wait(Duration),
}

impl Step {
    fn spots(&self) -> Vec<&Spot> {
        match self {
            Step::Move(at) | Step::Click { at, .. } | Step::Scroll { at: Some(at), .. } => vec![at],
            Step::Drag { from, to } => vec![from, to],
            _ => Vec::new(),
        }
    }

    /// It names something, which has to be looked for in the window first.
    fn looks(&self) -> bool {
        self.spots().iter().any(|s| matches!(s, Spot::On(_)))
    }

    /// The step frame by frame, with what is in the window `now`. Each ends
    /// with a pause for what it opens, and so that two clicks are never taken
    /// for a double click.
    fn bits(&self, now: &[Control], pointer: Pos2) -> Result<Vec<Bit>, String> {
        let place = |spot: &Spot| match spot {
            Spot::At(at) => Ok(*at),
            Spot::On(control) => control.again(now),
        };
        let wait = |ms| Bit::Wait(Duration::from_millis(ms));
        Ok(match self {
            Step::Move(to) => {
                let to = place(to)?;
                vec![Bit::Glide(to), Bit::Move(to), wait(250)]
            }
            Step::Click { at, button, times, keys } => {
                let at = place(at)?;
                // (The pointer arrives a frame before the press: a jump and a
                // press in one are taken for a drag.)
                let mut bits = vec![Bit::Glide(at), Bit::Move(at)];
                // (A double click takes longer: with one more click within 0.6
                // seconds it is a triple one.)
                let double = *times > 1;
                if double {
                    bits.push(wait(300));
                }
                for _ in 0..*times {
                    bits.extend([true, false].map(|down| Bit::Button(at, *button, down, *keys)));
                }
                bits.push(wait(if double { 650 } else { 350 }));
                bits
            }
            Step::Drag { from, to } => {
                let (from, to) = (place(from)?, place(to)?);
                let mut bits = vec![Bit::Glide(from), Bit::Move(from), Bit::Button(from, PointerButton::Primary, true, Modifiers::NONE)];
                bits.extend((1..=DRAG).map(|i| Bit::Move(from.lerp(to, i as f32 / DRAG as f32))));
                bits.extend([Bit::Button(to, PointerButton::Primary, false, Modifiers::NONE), wait(350)]);
                bits
            }
            Step::Scroll { at, up } => {
                let at = at.as_ref().map_or(Ok(pointer), place)?;
                let mut bits = vec![Bit::Glide(at), Bit::Move(at)];
                bits.extend((0..up.unsigned_abs()).map(|_| Bit::Wheel(up.signum() as f32)));
                bits.push(wait(400));
                bits
            }
            Step::Type(text) => {
                let mut bits = Vec::new();
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        bits.push(Bit::Key(Key::Enter, Modifiers::SHIFT));
                    }
                    if !line.is_empty() {
                        bits.push(Bit::Text(line.to_owned()));
                    }
                }
                bits.push(wait(150));
                bits
            }
            Step::Press(key, keys) => vec![Bit::Key(*key, *keys), wait(250)],
            Step::Wait(time) => vec![Bit::Wait(*time)],
        })
    }
}

/// The steps of one call.
struct Work {
    steps: VecDeque<Step>,
    /// What is left of the step that has begun.
    bits: VecDeque<Bit>,
    /// The text that is being typed, and how much of it is in.
    typing: Option<(Typing, usize)>,
    /// How many steps have begun.
    begun: usize,
    pause: Option<Instant>,
    since: Instant,
    /// You had paused, and it is going on.
    going: bool,
    /// The next step names something: what is in the window is asked for, and
    /// then it is here.
    looking: bool,
    there: Option<Vec<Control>>,
    /// You pressed Stop: what has begun is brought to its end (a button
    /// doesn't stay pressed), and nothing more.
    stopped: bool,
    answer: oneshot::Sender<Result<(), String>>,
}

/// What the window looked like.
pub struct Seen {
    pub controls: Vec<Control>,
    /// The window's size, as the places in it are counted, and how many of
    /// its pixels make one of those.
    pub size: Vec2,
    pub per_point: f32,
    pub picture: Option<Arc<egui::ColorImage>>,
}

struct Look {
    conn: u64,
    picture: bool,
    /// The picture is asked for: it comes with the input of a later frame.
    asked: bool,
    controls: Option<Vec<Control>>,
    answer: oneshot::Sender<Result<Seen, String>>,
}

/// The bar that says who is using RustCord.
pub struct Bar {
    conn: u64,
    pub app: String,
    until: Instant,
    /// Where its Stop button was drawn.
    pub stop: Option<Rect>,
}

/// What a tool is about to do, shown where it happens before it happens.
struct Show {
    conn: u64,
    place: Place,
    /// The message it writes there.
    text: Option<String>,
    stage: Stage,
    /// Told when you have seen it.
    seen: Option<oneshot::Sender<()>>,
}

enum Stage {
    /// Waits for the frame that draws the place: the one it began in may have
    /// drawn it already.
    Looks { again: bool },
    /// The arrow is on its way, until then.
    Goes(Instant),
    /// It holds the button down, until then.
    Presses(Instant),
    Types(Typing),
    /// All is typed, and stays until it is sent.
    Typed(String, Instant),
}

/// The McpServer plugin's own switch and settings as they were before an AI
/// app used the window: on or off, what AI apps may do, whether you see it,
/// and which ones you let in.
#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    pub on: bool,
    pub mode: String,
    pub shows: bool,
    pub apps: Vec<String>,
}

#[derive(Default)]
pub struct Hand {
    work: Option<Work>,
    looks: Vec<Look>,
    pub bar: Option<Bar>,
    /// When you last clicked or typed in the window.
    yours: Option<Instant>,
    /// Where your own pointer is.
    pub pointer: Option<Pos2>,
    /// You pressed Stop, and the button isn't up again yet.
    letting_go: bool,
    /// Where the AI's pointer is for the window, and until when.
    points: Option<(Pos2, Instant)>,
    /// You see what AI apps do, and it moves (not while the window is out of
    /// sight, or you want less movement).
    pub shows: bool,
    pub moves: bool,
    /// The arrow you see.
    pub arrow: Option<Arrow>,
    show: Option<Show>,
    /// Where the next letter of a message goes that is typed for you to see,
    /// in this frame.
    pub caret: Option<Rect>,
    /// The AI apps whose tools do something right now: a line for each tool.
    busy: Vec<(u64, String)>,
    /// The last thing that was put in.
    acted: Option<Instant>,
    /// egui describes the window for this; whether it did so before.
    described: Option<bool>,
    /// Those you stopped, by their connection, until you let them again.
    stopped: HashSet<u64>,
    /// You have just stopped this one.
    pub stops: Option<u64>,
    /// The plugin's rules as they were when the AI began.
    rules: Option<Rules>,
}

impl Hand {
    /// A look at the window, answered in a few frames.
    pub fn look(&mut self, conn: u64, app: &str, picture: bool) -> oneshot::Receiver<Result<Seen, String>> {
        let (answer, seen) = oneshot::channel();
        self.looks.push(Look { conn, picture, asked: false, controls: None, answer });
        self.show_bar(conn, app, Instant::now());
        seen
    }

    /// Steps for it to do. The answer comes when they are done.
    pub fn begin(&mut self, conn: u64, app: &str, steps: Vec<Step>) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        if self.work.is_some() {
            return Err("RustCord's window is being used for an earlier call right now. Wait for that one.".into());
        }
        let (answer, done) = oneshot::channel();
        let now = Instant::now();
        // (What was being shown gives way: this is the same arrow.)
        self.end_show();
        self.work = Some(Work { steps: steps.into(), bits: VecDeque::new(), typing: None, begun: 0, pause: None, since: now, going: false, looking: false, there: None, stopped: false, answer });
        self.show_bar(conn, app, now);
        Ok(done)
    }

    /// You stopped this AI app, and haven't let it use the window again.
    pub fn was_stopped(&self, conn: u64) -> bool {
        self.stopped.contains(&conn)
    }

    pub fn let_again(&mut self, conn: u64) {
        self.stopped.remove(&conn);
    }

    fn show_bar(&mut self, conn: u64, app: &str, now: Instant) {
        let until = now + BAR_STAYS;
        match &mut self.bar {
            Some(bar) if bar.conn == conn => bar.until = until,
            bar => *bar = Some(Bar { conn, app: app.to_owned(), until, stop: None }),
        }
    }

    /// Until when the bar is there, as far as is known `now`.
    pub fn bar_until(&mut self, now: Instant) -> Option<Instant> {
        // (Of several AI apps at work, the one that began last is named.)
        if let Some((conn, app)) = self.busy.last().cloned() {
            self.show_bar(conn, &app, now);
        }
        self.bar.as_ref().map(|bar| bar.until).filter(|until| now < *until)
    }

    /// A tool of this AI app begins to do something, and [`Self::ends`].
    pub fn begins(&mut self, conn: u64, app: &str) {
        self.busy.push((conn, app.to_owned()));
        self.show_bar(conn, app, Instant::now());
    }

    pub fn ends(&mut self, conn: u64) {
        if let Some(i) = self.busy.iter().rposition(|(c, _)| *c == conn) {
            self.busy.remove(i);
        }
    }

    /// Shows you what a tool is about to do at `place`: the arrow goes there
    /// and presses, and `text` is typed. The answer comes when you have seen
    /// it. None: there is nothing to show, or something else is being shown.
    pub fn show(&mut self, conn: u64, place: Place, text: Option<String>) -> Option<oneshot::Receiver<()>> {
        if !self.moves || self.work.is_some() || self.show.is_some() {
            return None;
        }
        // (The message box is yours while you do something in the window.)
        if matches!(place, Place::Box(_)) && self.yours.is_some_and(|at| at.elapsed() < YOU_PAUSED) {
            return None;
        }
        let (tx, seen) = oneshot::channel();
        arrow::look_for(Some(place));
        self.show = Some(Show { conn, place, text, stage: Stage::Looks { again: true }, seen: Some(tx) });
        Some(seen)
    }

    /// What an AI app has typed of its message in this chat so far. `yours`:
    /// you have begun to write there, so it is no place to show that.
    pub fn writes(&mut self, channel: Id, yours: bool) -> Option<String> {
        let show = self.show.as_ref().filter(|s| s.place == Place::Box(channel))?;
        if yours {
            self.end_show();
            return None;
        }
        match &show.stage {
            Stage::Types(typing) => Some(typing.text[..typing.typed(Instant::now())].to_owned()),
            Stage::Typed(text, _) => Some(text.clone()),
            _ => None,
        }
    }

    /// Where an AI app is typing in this frame, if it is.
    pub fn caret(&mut self, ctx: &Context) -> Option<Rect> {
        let types = self.shows && self.work.as_ref().is_some_and(|w| w.typing.is_some());
        // (The text field it types in says where its caret is, for keyboards
        // that need to know.)
        self.caret.take().or_else(|| types.then(|| ctx.output(|o| o.ime.map(|ime| ime.cursor_rect))).flatten())
    }

    /// Nothing more is shown: it was seen, or there is no time for it.
    pub fn end_show(&mut self) {
        if let Some(seen) = self.show.take().and_then(|show| show.seen) {
            arrow::look_for(None);
            let _ = seen.send(());
        }
    }

    /// What is being shown goes on, a frame at a time.
    fn show_on(&mut self, ctx: &Context, now: Instant) {
        let Some(show) = &mut self.show else { return };
        ctx.request_repaint();
        // (The tool is gone: it was stopped, or didn't wait any longer.)
        if show.seen.as_ref().is_some_and(oneshot::Sender::is_closed) {
            return self.end_show();
        }
        match &show.stage {
            Stage::Looks { again } => match arrow::found() {
                Some(rect) => {
                    arrow::look_for(None);
                    show.stage = Stage::Goes(now + go(&mut self.arrow, ctx, show.place.aim(rect), now, true));
                }
                None if *again => show.stage = Stage::Looks { again: false },
                // (Not in sight: then there is nothing to see.)
                None => self.end_show(),
            },
            Stage::Goes(until) if now >= *until => {
                if let Some(arrow) = &mut self.arrow {
                    arrow.pressed = Some(now);
                }
                show.stage = Stage::Presses(now + arrow::PRESS);
            }
            Stage::Presses(until) if now >= *until => match show.text.take() {
                Some(text) => show.stage = Stage::Types(Typing::new(text, now)),
                None => self.end_show(),
            },
            Stage::Types(typing) if typing.done(now) => {
                show.stage = Stage::Typed(typing.text.clone(), now + TYPED_STAYS);
                if let Some(seen) = show.seen.take() {
                    let _ = seen.send(());
                }
            }
            Stage::Typed(_, until) if now >= *until => self.show = None,
            _ => {}
        }
    }

    /// The plugin is switched off.
    pub fn over(&mut self, ctx: &Context) {
        self.end_show();
        if self.described.take() == Some(false) {
            ctx.disable_accesskit();
        }
    }

    /// What happens in the window now is the AI's doing, not yours.
    pub fn at_work(&self) -> bool {
        let acted = |at: Instant| at.elapsed() < STILL_ITS && self.yours.is_none_or(|yours| yours < at);
        self.work.as_ref().is_some_and(|w| w.going) || self.acted.is_some_and(acted)
    }

    /// The plugin's rules are `now`. Gives back what they were if the AI
    /// changed them, for them to be put back. Called every frame, before the
    /// window does what the frame's input asks for.
    pub fn changed(&mut self, now: &Rules) -> Option<Rules> {
        if !self.at_work() {
            self.rules = None;
            return None;
        }
        let before = self.rules.get_or_insert_with(|| now.clone());
        (before != now).then(|| before.clone())
    }

    /// Before a frame: what the AI does next goes in, and what you do doesn't
    /// while it is at work. `held`: something in the window is for you alone.
    pub fn input(&mut self, ctx: &Context, raw: &mut RawInput, held: Option<&str>) {
        if raw.viewport_id != ViewportId::ROOT {
            return;
        }
        let now = Instant::now();
        self.take_picture(ctx, raw);
        if self.yours(raw, now) {
            self.stop();
        }
        // (What only shows in a window you're in shows for its picture too.)
        if self.work.as_ref().is_some_and(|w| w.going) || self.acted.is_some_and(|at| now - at < STILL_ITS) {
            raw.focused = true;
        }
        let Some(work) = &mut self.work else {
            if let Some((_, until)) = self.points {
                if now < until {
                    ctx.request_repaint_after(until - now);
                } else {
                    self.points = None;
                    raw.events.push(self.pointer.map_or(Event::PointerGone, Event::PointerMoved));
                }
            }
            return;
        };
        if work.answer.is_closed() {
            // (The AI app is gone, or took it back.)
            work.stopped = true;
        }
        if work.stopped {
            work.steps.clear();
            work.bits.retain(|b| !matches!(b, Bit::Wait(_) | Bit::Glide(_) | Bit::Text(_)));
            (work.pause, work.typing) = (None, None);
        } else if let Some(why) = held {
            return self.end(Err(why.to_owned()), now);
        }
        if !work.going && !work.stopped {
            let busy = ctx.input(|i| i.pointer.any_down()) || self.yours.is_some_and(|at| now - at < YOU_PAUSED);
            if busy && now - work.since < WAITS_FOR_YOU {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            if busy {
                return self.end(Err(YOU_ARE_BUSY.into()), now);
            }
            work.going = true;
        }
        // Yours stays out, but for the keys you let go of.
        raw.events.retain(|e| matches!(e, Event::Key { pressed: false, .. } | Event::WindowFocused(_) | Event::Screenshot { .. } | Event::AccessKitActionRequest(_)));
        raw.modifiers = Modifiers::NONE;
        raw.focused = true;
        if let Some(bar) = &mut self.bar {
            bar.until = now + BAR_STAYS;
        }
        loop {
            if let Some(until) = work.pause {
                if now < until {
                    ctx.request_repaint_after(until - now);
                    return;
                }
                work.pause = None;
            }
            if let Some((typing, typed)) = &mut work.typing {
                let (so_far, done) = (typing.typed(now), typing.done(now));
                if so_far > *typed {
                    self.acted = Some(now);
                    put(Bit::Text(typing.text[*typed..so_far].to_owned()), raw);
                    *typed = so_far;
                }
                if done {
                    work.typing = None;
                }
                ctx.request_repaint();
                return;
            }
            match work.bits.pop_front() {
                Some(Bit::Wait(time)) => {
                    work.pause = Some(now + time);
                    continue;
                }
                Some(Bit::Glide(to)) => {
                    if self.shows {
                        work.pause = Some(now + go(&mut self.arrow, ctx, to, now, self.moves));
                    }
                    continue;
                }
                Some(Bit::Text(text)) if self.moves => {
                    work.typing = Some((Typing::new(text, now), 0));
                    continue;
                }
                Some(bit) => {
                    self.acted = Some(now);
                    if let Bit::Move(at) | Bit::Button(at, ..) = bit {
                        self.points = Some((at, now + POINTER_STAYS));
                        if self.shows {
                            go(&mut self.arrow, ctx, at, now, false);
                        }
                        if let (Some(arrow), Bit::Button(_, _, true, _)) = (&mut self.arrow, &bit) {
                            arrow.pressed = Some(now);
                        }
                    }
                    put(bit, raw);
                    ctx.request_repaint();
                    return;
                }
                None => {}
            }
            let Some(step) = work.steps.front() else {
                let result = if work.stopped { Err(STOPPED.to_owned()) } else { Ok(()) };
                return self.end(result, now);
            };
            if step.looks() && work.there.is_none() {
                work.looking = true;
                ctx.request_repaint();
                return;
            }
            let pointer = self.points.map_or_else(|| ctx.screen_rect().center(), |(at, _)| at);
            match step.bits(&work.there.take().unwrap_or_default(), pointer) {
                Ok(bits) => {
                    work.bits = bits.into();
                    work.steps.pop_front();
                    work.begun += 1;
                }
                Err(why) => {
                    let before = match work.begun {
                        0 => "Nothing was done".to_owned(),
                        1 => "Step 1 was done".to_owned(),
                        n => format!("Steps 1 to {n} were done"),
                    };
                    let why = format!("{before}. Step {} wasn't: {why}. Look at the window again.", work.begun + 1);
                    return self.end(Err(why), now);
                }
            }
        }
    }

    fn end(&mut self, result: Result<(), String>, now: Instant) {
        if let Some(work) = self.work.take() {
            let _ = work.answer.send(result);
        }
        if let Some((_, until)) = &mut self.points {
            *until = now + POINTER_STAYS;
        }
    }

    /// Whoever the bar names isn't to do anything more.
    fn stop(&mut self) {
        let Some(bar) = &mut self.bar else { return };
        log::info!("mcp: you stopped {}", bar.app);
        bar.until = Instant::now();
        let conn = bar.conn;
        self.stopped.insert(conn);
        self.stops = Some(conn);
        self.busy.retain(|(c, _)| *c != conn);
        if let Some(work) = &mut self.work {
            work.stopped = true;
        }
        if self.show.as_ref().is_some_and(|show| show.conn == conn) {
            self.end_show();
        }
        let (theirs, others) = std::mem::take(&mut self.looks).into_iter().partition(|l| l.conn == conn);
        self.looks = others;
        for look in theirs {
            let _ = look.answer.send(Err(STOPPED.into()));
        }
    }

    /// Notes what you do in the window. True: you stop the AI.
    fn yours(&mut self, raw: &mut RawInput, now: Instant) -> bool {
        let button = self.bar.as_ref().and_then(|bar| bar.stop);
        let at_work = self.work.is_some();
        let mut stop = false;
        raw.events.retain(|e| match e {
            Event::PointerButton { pos, pressed: true, .. } if button.is_some_and(|b| b.contains(*pos)) => {
                (stop, self.letting_go) = (true, true);
                false
            }
            Event::PointerButton { pressed: false, .. } if self.letting_go => {
                self.letting_go = false;
                false
            }
            Event::Key { key: Key::Escape, pressed: true, .. } if at_work => {
                stop = true;
                false
            }
            Event::PointerMoved(at) => {
                self.pointer = Some(*at);
                if !at_work {
                    self.points = None;
                }
                true
            }
            Event::PointerGone => {
                self.pointer = None;
                true
            }
            Event::PointerButton { pressed: true, .. } | Event::Key { pressed: true, .. } | Event::MouseWheel { .. } | Event::Text(_) | Event::Paste(_) => {
                self.yours = Some(now);
                true
            }
            _ => true,
        });
        stop
    }

    /// The picture a look asked for is here: that look is done.
    fn take_picture(&mut self, ctx: &Context, raw: &RawInput) {
        if !self.looks.iter().any(|l| l.asked) {
            return;
        }
        let Some(image) = raw.events.iter().find_map(|e| if let Event::Screenshot { image, .. } = e { Some(image) } else { None }) else { return };
        let (size, per_point) = (ctx.screen_rect().size(), ctx.pixels_per_point());
        let (done, waiting) = std::mem::take(&mut self.looks).into_iter().partition(|l| l.asked);
        self.looks = waiting;
        for look in done {
            let _ = look.answer.send(Ok(Seen { controls: look.controls.unwrap_or_default(), size, per_point, picture: Some(image.clone()) }));
        }
    }

    /// After a frame: what can be clicked in it, for who waits for that.
    pub fn drawn(&mut self, ctx: &Context) {
        // (Laid out again before it is shown: then it counts.)
        if !ctx.will_discard() {
            self.show_on(ctx, Instant::now());
        }
        self.looks.retain(|l| !l.answer.is_closed());
        let looking = self.work.as_ref().is_some_and(|w| w.looking);
        if self.looks.is_empty() && !looking {
            // (A screen reader that was there before keeps its description.)
            if self.work.is_none() && self.described.take() == Some(false) {
                ctx.disable_accesskit();
            }
            return;
        }
        ctx.request_repaint();
        // (Laid out again before it is shown: then it counts.)
        if ctx.will_discard() {
            return;
        }
        let Some(controls) = controls::read(ctx) else {
            self.described.get_or_insert(false);
            ctx.enable_accesskit();
            return;
        };
        self.described.get_or_insert(true);
        if let Some(work) = self.work.as_mut().filter(|w| w.looking) {
            work.looking = false;
            work.there = Some(controls.clone());
        }
        let (size, per_point) = (ctx.screen_rect().size(), ctx.pixels_per_point());
        for look in std::mem::take(&mut self.looks) {
            if !look.picture {
                let _ = look.answer.send(Ok(Seen { controls: controls.clone(), size, per_point, picture: None }));
                continue;
            }
            // The picture is taken of the next frame, and comes with the
            // input of the one after: the list is made anew until then.
            if !look.asked {
                ctx.send_viewport_cmd(ViewportCommand::Screenshot);
            }
            self.looks.push(Look { asked: true, controls: Some(controls.clone()), ..look });
        }
    }
}

/// Sends the arrow to `to`, and says how long it takes. It comes out of the
/// bar at the top where there was none yet.
fn go(arrow: &mut Option<Arrow>, ctx: &Context, to: Pos2, now: Instant, glides: bool) -> Duration {
    let bar = ctx.screen_rect().center_top() + egui::vec2(0.0, crate::ui::TITLE_BAR / 2.0);
    arrow.get_or_insert_with(|| Arrow::new(bar, now)).go(to, now, glides)
}

/// What egui is told for `bit`.
fn put(bit: Bit, raw: &mut RawInput) {
    match bit {
        Bit::Move(at) => raw.events.push(Event::PointerMoved(at)),
        Bit::Button(pos, button, pressed, modifiers) => {
            raw.modifiers = modifiers;
            raw.events.push(Event::PointerButton { pos, button, pressed, modifiers });
        }
        Bit::Wheel(up) => raw.events.push(Event::MouseWheel { unit: MouseWheelUnit::Line, delta: egui::vec2(0.0, up), modifiers: Modifiers::NONE }),
        Bit::Text(text) => raw.events.push(Event::Text(text)),
        Bit::Key(key, modifiers) => {
            raw.modifiers = modifiers;
            raw.events.extend([true, false].map(|pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }));
        }
        Bit::Wait(_) | Bit::Glide(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2, CentralPanel, TextEdit};

    const STOP: Rect = Rect { min: pos2(400.0, 300.0), max: pos2(460.0, 330.0) };

    /// A window with a button and a text field, and a hand on it.
    struct Window {
        ctx: Context,
        hand: Hand,
        began: Instant,
        /// The button is there.
        button: bool,
        clicks: usize,
        doubles: usize,
        text: String,
        held: Option<&'static str>,
        /// It was asked for a picture.
        pictured: bool,
        /// When the last frame came, and the longest wait for one.
        last: Instant,
        longest: Duration,
    }

    impl Window {
        fn new() -> Self {
            let now = Instant::now();
            let mut window = Self { ctx: Context::default(), hand: Hand::default(), began: now, button: true, clicks: 0, doubles: 0, text: String::new(), held: None, pictured: false, last: now, longest: Duration::ZERO };
            window.frame(Vec::new());
            window
        }

        /// The computer kept up. One that is busy with other things (GitHub's
        /// Macs) shows too few frames to judge what moves by them.
        fn smooth(&self) -> bool {
            self.longest < Duration::from_millis(30)
        }

        fn frame(&mut self, yours: Vec<Event>) {
            let now = Instant::now();
            self.longest = self.longest.max(now - std::mem::replace(&mut self.last, now));
            let mut raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), time: Some(self.began.elapsed().as_secs_f64()), events: yours, ..Default::default() };
            self.hand.input(&self.ctx, &mut raw, self.held);
            let out = self.ctx.clone().run(raw, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    if self.button {
                        let button = ui.button("Send");
                        self.clicks += usize::from(button.clicked());
                        self.doubles += usize::from(button.double_clicked());
                    }
                    let field = ui.add(TextEdit::multiline(&mut self.text));
                    arrow::drawn(ui, Place::Box(Id(7)), field.rect);
                });
                self.hand.drawn(ctx);
                // (Where RustCord draws the bar.)
                if let Some(bar) = &mut self.hand.bar {
                    bar.stop = Some(STOP);
                }
            });
            self.pictured |= out.viewport_output[&ViewportId::ROOT].commands.contains(&ViewportCommand::Screenshot);
        }

        /// Frames until there is an answer.
        fn until<T>(&mut self, mut answer: oneshot::Receiver<Result<T, String>>) -> Result<T, String> {
            let end = Instant::now() + Duration::from_secs(20);
            loop {
                if let Ok(answer) = answer.try_recv() {
                    return answer;
                }
                assert!(Instant::now() < end, "it never ended");
                std::thread::sleep(Duration::from_millis(4));
                self.frame(Vec::new());
            }
        }

        fn frames(&mut self, time: Duration) {
            let end = Instant::now() + time;
            while Instant::now() < end {
                std::thread::sleep(Duration::from_millis(4));
                self.frame(Vec::new());
            }
        }

        fn on(&mut self, kind: &str) -> Spot {
            let seen = self.hand.look(1, "Claude", false);
            let seen = self.until(seen).expect("seen");
            Spot::On(seen.controls.into_iter().find(|c| c.kind == kind).expect("listed"))
        }

        /// Until what is shown was seen.
        fn until_seen(&mut self, mut seen: oneshot::Receiver<()>) {
            let end = Instant::now() + Duration::from_secs(20);
            while seen.try_recv().is_err() {
                assert!(Instant::now() < end, "it never ended");
                std::thread::sleep(Duration::from_millis(4));
                self.frame(Vec::new());
            }
        }

        fn does(&mut self, steps: Vec<Step>) -> Result<(), String> {
            let done = self.hand.begin(1, "Claude", steps).expect("begun");
            self.until(done)
        }

        /// You press Stop or a key in the middle of a long step.
        fn does_until(&mut self, steps: Vec<Step>, yours: Vec<Event>) -> Result<(), String> {
            let done = self.hand.begin(1, "Claude", steps).expect("begun");
            self.frames(Duration::from_millis(60));
            self.frame(yours);
            self.until(done)
        }
    }

    fn click(at: Spot, times: usize) -> Step {
        Step::Click { at, button: PointerButton::Primary, times, keys: Modifiers::NONE }
    }

    fn press(pos: Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]
    }

    #[test]
    fn what_it_clicks_and_types_goes_in() {
        let mut w = Window::new();
        let (send, field) = (w.on("button"), w.on("text field"));
        // (A button's own place can't be told from a moved one here.)
        assert_eq!(w.does(vec![click(send.clone(), 1), click(field, 1), Step::Type("a\nb".into()), Step::Press(Key::Backspace, Modifiers::NONE)]), Ok(()));
        assert_eq!((w.clicks, w.doubles, w.text.as_str()), (1, 0, "a\n"));
        // Two clicks in two steps are two clicks, a double click is one.
        assert_eq!(w.does(vec![click(send.clone(), 1), click(send.clone(), 1)]), Ok(()));
        assert_eq!((w.clicks, w.doubles), (3, 0));
        assert_eq!(w.does(vec![click(send, 2)]), Ok(()));
        assert!(w.clicks == 5 && (w.doubles == 1 || !w.smooth()), "{} {}", w.clicks, w.doubles);
        // Nothing describes the window any more once nobody looks.
        w.frame(Vec::new());
        w.frame(Vec::new());
        assert!(w.ctx.viewport(|v| v.this_pass.accesskit_state.is_none()));
    }

    #[test]
    fn only_you_can_stop_it() {
        let mut w = Window::new();
        let stop = Spot::At(STOP.center());
        // Its own click on the button and its own Escape do nothing there.
        assert_eq!(w.does(vec![click(stop, 1), Step::Press(Key::Escape, Modifiers::NONE)]), Ok(()));
        assert!(!w.hand.was_stopped(1));
        let long = || vec![Step::Wait(Duration::from_secs(5)), Step::Type("more".into())];
        for yours in [press(STOP.center()), key(Key::Escape)] {
            let began = Instant::now();
            assert_eq!(w.does_until(long(), yours), Err(STOPPED.into()));
            assert!(began.elapsed() < Duration::from_secs(2) && w.hand.was_stopped(1));
            assert!(!w.hand.was_stopped(2));
            w.hand.let_again(1);
            assert!(!w.hand.was_stopped(1));
        }
        assert_eq!(w.text, "");
        // Looking ends with it too.
        let seen = w.hand.look(1, "Claude", true);
        w.frame(Vec::new());
        w.frame(press(STOP.center()));
        assert!(matches!(w.until(seen), Err(why) if why == STOPPED));
    }

    #[test]
    fn a_button_it_holds_is_let_go_when_you_stop_it() {
        let mut w = Window::new();
        let drag = Step::Drag { from: Spot::At(pos2(50.0, 200.0)), to: Spot::At(pos2(300.0, 200.0)) };
        let done = w.hand.begin(1, "Claude", vec![drag, Step::Type("more".into())]).unwrap();
        w.frame(Vec::new());
        w.frame(Vec::new());
        w.frame(Vec::new());
        assert!(w.ctx.input(|i| i.pointer.any_down()));
        w.frame(key(Key::Escape));
        assert_eq!(w.until(done), Err(STOPPED.into()));
        w.frame(Vec::new());
        assert!(!w.ctx.input(|i| i.pointer.any_down()));
        assert_eq!(w.text, "");
    }

    #[test]
    fn your_own_input_stays_out_while_it_works() {
        let mut w = Window::new();
        let Spot::On(send) = w.on("button") else { unreachable!() };
        assert_eq!(w.does_until(vec![Step::Wait(Duration::from_millis(300))], press(send.at)), Ok(()));
        assert_eq!(w.clicks, 0);
        w.frame(press(send.at));
        w.frame(Vec::new());
        assert_eq!(w.clicks, 1);
    }

    #[test]
    fn it_waits_until_you_have_paused() {
        let mut w = Window::new();
        let began = Instant::now();
        w.frame(key(Key::A));
        // What you change meanwhile is your doing.
        let (now, other) = (Rules { on: true, mode: "ask".into(), shows: true, apps: Vec::new() }, Rules { on: false, mode: "ask".into(), shows: true, apps: Vec::new() });
        let done = w.hand.begin(1, "Claude", vec![Step::Wait(Duration::ZERO)]).unwrap();
        w.frame(Vec::new());
        assert_eq!((w.hand.changed(&now), w.hand.changed(&other)), (None, None));
        assert!(w.hand.begin(2, "Codex", Vec::new()).is_err());
        assert_eq!(w.until(done), Ok(()));
        assert!(began.elapsed() >= YOU_PAUSED);
    }

    #[test]
    fn something_that_went_is_not_clicked_and_what_is_for_you_alone_neither() {
        let mut w = Window::new();
        let send = w.on("button");
        w.button = false;
        let why = w.does(vec![Step::Wait(Duration::ZERO), click(send, 1)]).unwrap_err();
        assert!(why.starts_with("Step 1 was done. Step 2 wasn't: button \"Send\" isn't in the window any more."), "{why}");
        w.held = Some("A captcha is there.");
        assert_eq!(w.does(vec![Step::Type("x".into())]), Err("A captcha is there.".into()));
        assert_eq!(w.text, "");
    }

    #[test]
    fn you_see_it_go_there_and_type() {
        let mut w = Window::new();
        let (send, field) = (w.on("button"), w.on("text field"));
        (w.hand.shows, w.hand.moves) = (true, true);
        let text = "Good morning, everybody!";
        let began = Instant::now();
        let mut done = w.hand.begin(1, "Claude", vec![click(send, 1), click(field, 1), Step::Type(text.into())]).unwrap();
        let (mut ways, mut texts) = (Vec::new(), Vec::new());
        while done.try_recv().is_err() {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::sleep(Duration::from_millis(4));
            w.frame(Vec::new());
            ways.extend(w.hand.arrow.map(|a| a.at(Instant::now())));
            // Nothing is pressed before the arrow is there.
            assert!(w.clicks == 0 || w.hand.arrow.is_some_and(|a| a.pressed.is_some()));
            if texts.last() != Some(&w.text) {
                texts.push(w.text.clone());
            }
        }
        assert_eq!((w.clicks, w.text.as_str()), (1, text));
        // It came down from the bar in many small steps, and the text letter
        // by letter.
        assert!(!w.smooth() || ways.len() > 10 && ways.windows(2).all(|p| p[0].distance(p[1]) < 120.0), "{ways:?}");
        assert!((!w.smooth() || texts.len() > 8) && texts.iter().all(|t| text.starts_with(t.as_str())), "{texts:?}");
    }

    #[test]
    fn a_message_is_typed_where_you_see_its_chat() {
        let mut w = Window::new();
        // Nothing moves: nothing is shown, and nobody waits for it.
        assert!(w.hand.show(1, Place::Box(Id(7)), Some("hello".into())).is_none());
        (w.hand.shows, w.hand.moves) = (true, true);
        let seen = w.hand.show(1, Place::Box(Id(7)), Some("hello there".into())).expect("shown");
        // One at a time.
        assert!(w.hand.show(2, Place::Box(Id(7)), None).is_none());
        let mut seen = Some(seen);
        let mut wrote = Vec::new();
        while seen.as_mut().is_some_and(|s| s.try_recv().is_err()) {
            std::thread::sleep(Duration::from_millis(4));
            w.frame(Vec::new());
            wrote.extend(w.hand.writes(Id(7), false));
            assert_eq!(w.hand.writes(Id(8), true), None);
        }
        wrote.dedup();
        assert!((!w.smooth() || wrote.len() > 4) && wrote.iter().all(|t| "hello there".starts_with(t.as_str())), "{wrote:?}");
        // It stays there until it is sent, and it was never in your own text.
        w.frame(Vec::new());
        assert_eq!((w.hand.writes(Id(7), false).as_deref(), w.text.as_str()), (Some("hello there"), ""));
        w.hand.end_show();
        assert_eq!(w.hand.writes(Id(7), false), None);
        // What isn't in sight isn't waited for either.
        let (arrow, began) = (w.hand.arrow.map(|a| a.at(Instant::now())), Instant::now());
        let elsewhere = w.hand.show(1, Place::Channel(Id(9)), None).expect("looked for");
        w.until_seen(elsewhere);
        assert!(!w.smooth() || began.elapsed() < Duration::from_millis(200));
        assert_eq!(w.hand.arrow.map(|a| a.at(Instant::now())), arrow);
        // While you write yourself, the box is yours.
        w.frame(key(Key::A));
        assert!(w.hand.show(1, Place::Box(Id(7)), Some("hello".into())).is_none());
    }

    #[test]
    fn stop_ends_whatever_the_app_was_doing() {
        let mut w = Window::new();
        (w.hand.shows, w.hand.moves) = (true, true);
        w.hand.begins(1, "Claude");
        w.hand.begins(2, "Codex");
        w.hand.begins(1, "Claude");
        w.frame(Vec::new());
        // The one that began last is named, for as long as it takes.
        assert!(w.hand.bar_until(Instant::now() + Duration::from_secs(60)).is_some());
        let seen = w.hand.show(1, Place::Box(Id(7)), Some("hello there".into())).unwrap();
        w.frame(Vec::new());
        w.frame(press(STOP.center()));
        assert_eq!((w.hand.stops.take(), w.hand.was_stopped(1), w.hand.was_stopped(2)), (Some(1), true, false));
        w.until_seen(seen);
        assert_eq!(w.hand.writes(Id(7), false), None);
        // The other one is still at work, and says so.
        assert!(w.hand.bar_until(Instant::now()).is_some());
        assert_eq!(w.hand.bar.as_ref().map(|b| b.app.as_str()), Some("Codex"));
        w.hand.ends(1);
        w.hand.ends(2);
        assert!(w.hand.bar_until(Instant::now() + BAR_STAYS * 2).is_none());
    }

    #[test]
    fn what_it_changes_about_the_plugin_is_noticed() {
        let mut w = Window::new();
        let yours = Rules { on: true, mode: "ask".into(), shows: true, apps: vec!["Claude".into()] };
        let its = Rules { mode: "all".into(), ..yours.clone() };
        let done = w.hand.begin(1, "Claude", vec![Step::Type("x".into())]).unwrap();
        w.frame(Vec::new());
        assert_eq!(w.hand.changed(&yours), None);
        assert_eq!(w.hand.changed(&its), Some(yours.clone()));
        w.until(done).unwrap();
        // Just after it too, unless you did something since.
        assert_eq!(w.hand.changed(&its), Some(yours.clone()));
        w.frame(key(Key::A));
        assert_eq!(w.hand.changed(&its), None);
    }

    #[test]
    fn a_picture_comes_with_what_is_in_it() {
        let mut w = Window::new();
        let seen = w.hand.look(1, "Claude", true);
        for _ in 0..4 {
            w.frame(Vec::new());
        }
        assert!(w.pictured);
        let image = Arc::new(egui::ColorImage::new([6, 4], egui::Color32::RED));
        w.frame(vec![Event::Screenshot { viewport_id: ViewportId::ROOT, image }]);
        let seen = w.until(seen).unwrap();
        assert_eq!((seen.size, seen.picture.unwrap().size), (vec2(600.0, 400.0), [6, 4]));
        assert!(seen.controls.iter().any(|c| c.name == "Send"));
        // The bar says so.
        assert_eq!(w.hand.bar.as_ref().map(|b| b.app.as_str()), Some("Claude"));
    }
}
