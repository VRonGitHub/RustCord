//! Holds a list still while rows come and go further up.
//!
//! In a big server somebody joins or leaves a voice channel every second. A list that stays at
//! its scroll position is pushed up or down by a row each time, away from under the mouse. Here
//! the first row in sight stays where it is instead, and the scroll position moves along, as in
//! Discord's lists. At the very top the list stays at the top.

use eframe::egui::{scroll_area::ScrollAreaOutput, Context, Id, Rangef, Rect, Ui};

/// The rows that tell how far the list has been pushed, each with how far down it they start:
/// the last one above the part in sight (a long call may fill all of that), and the first one
/// in it, with where it belongs.
#[derive(Clone, Copy)]
struct Held<K, P> {
    above: Option<(K, f32)>,
    first: Option<(K, f32, P)>,
}

/// One pass over a list's rows: [`Self::row`] before each of them, [`Self::end`] after the last.
pub struct Steady<K, P> {
    memory: Id,
    hold: bool,
    /// Where the list starts, and the part in sight, on the screen.
    start: f32,
    sight: Rangef,
    /// The last pass's, and those for the next one.
    held: Held<K, P>,
    next: Held<K, P>,
    pushed: f32,
}

impl<K, P> Steady<K, P>
where
    K: Copy + PartialEq + Send + Sync + 'static,
    P: Copy + PartialEq + Send + Sync + 'static,
{
    /// `hold`: false while the list is on its way to a place of its own, or its rows are being
    /// put in order. (`viewport` is what `show_viewport` gives.)
    pub fn new(ui: &Ui, memory: Id, viewport: Rect, hold: bool) -> Self {
        let start = ui.max_rect().top();
        let nothing = Held {
            above: None,
            first: None,
        };
        let held = ui
            .data(|d| d.get_temp(memory))
            .filter(|_| hold && viewport.top() > 0.5);
        Self {
            memory,
            hold,
            start,
            sight: Rangef::new(start + viewport.top(), start + viewport.bottom()),
            held: held.unwrap_or(nothing),
            next: nothing,
            pushed: 0.0,
        }
    }

    /// The next row starts here (also one that is folded away to nothing: what comes out of it
    /// is below its start, so a category that opens doesn't push itself away). `place`: where
    /// the row belongs among the others. The list doesn't run after one that is put elsewhere.
    pub fn row(&mut self, ui: &mut Ui, key: K, place: impl Fn() -> P) {
        if self.next.first.is_some() && self.held.above.is_none() && self.held.first.is_none() {
            return;
        }
        let y = ui.cursor().top() - self.start + self.pushed;
        let mut was = self
            .held
            .above
            .take_if(|(row, _)| *row == key)
            .map(|(_, y)| y);
        if let Some((_, y, before)) = self.held.first.take_if(|(row, ..)| *row == key) {
            self.held.above = None;
            was = (place() == before).then_some(y);
        }
        if let Some(was) = was {
            // This pass isn't shown (see `hold`), but the mouse is looked for where its rows
            // are, so from here on they are put where they will be.
            let by = if (y - was).abs() < 0.5 { 0.0 } else { y - was };
            ui.add_space(self.pushed - by);
            self.pushed = by;
        }
        let top = ui.cursor().top();
        if top < self.sight.min {
            self.next.above = Some((key, y));
        } else if top <= self.sight.max && self.next.first.is_none() {
            self.next.first = Some((key, y, place()));
        }
    }

    /// After the last row: how far the list has been pushed, for [`hold`].
    pub fn end(self, ui: &mut Ui) -> f32 {
        ui.add_space(self.pushed);
        ui.data_mut(|d| {
            if self.hold {
                d.insert_temp(self.memory, self.next);
            } else {
                d.remove::<Held<K, P>>(self.memory);
            }
        });
        self.pushed
    }
}

/// Moves the scroll position along by what [`Steady::end`] gave, and has the frame laid out
/// again, so that it's never shown in between. Gives the position.
pub fn hold<R>(ctx: &Context, out: &ScrollAreaOutput<R>, pushed: f32) -> f32 {
    let mut state = out.state;
    if pushed != 0.0 {
        state.offset.y = (state.offset.y + pushed).max(0.0);
        state.store(ctx, out.id);
        ctx.request_discard("held the list still");
    }
    state.offset.y
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2, CentralPanel, Event, Frame, Pos2, RawInput, Sense};

    /// A channel and its lines, 30 high each: its name and the people in it, or none while it
    /// is folded away.
    struct Channel {
        name: u32,
        place: u32,
        lines: Vec<u32>,
    }

    fn channel(name: u32) -> Channel {
        Channel {
            name,
            place: name,
            lines: vec![name],
        }
    }

    /// What a frame shows: where each channel and line starts, the line under the mouse, the
    /// scroll position, and how many passes it took.
    #[derive(Default)]
    struct Shown {
        tops: Vec<(u32, f32)>,
        under_mouse: Option<u32>,
        offset: f32,
        passes: usize,
    }

    impl Shown {
        fn top(&self, name: u32) -> f32 {
            self.tops
                .iter()
                .find(|(n, _)| *n == name)
                .expect("listed")
                .1
        }
    }

    struct List {
        ctx: Context,
        frame: u32,
        channels: Vec<Channel>,
    }

    impl List {
        /// A hundred channels, the first at 50 (below the server's banner), scrolled `to`, with
        /// the mouse in the list at `mouse`.
        fn new(change: impl Fn(&mut Channel), to: f32, mouse: f32) -> Self {
            let mut channels: Vec<Channel> = (0..100).map(channel).collect();
            channels.iter_mut().for_each(change);
            let mut list = Self {
                ctx: Context::default(),
                frame: 0,
                channels,
            };
            list.frame(Some(mouse), None);
            list.frame(None, Some(to));
            list.frame(None, None);
            list
        }

        fn at(&mut self, name: u32) -> &mut Channel {
            self.channels
                .iter_mut()
                .find(|c| c.name == name)
                .expect("listed")
        }

        fn show(&mut self) -> Shown {
            self.frame(None, None)
        }

        fn frame(&mut self, mouse: Option<f32>, to: Option<f32>) -> Shown {
            self.frame += 1;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 300.0))),
                time: Some(f64::from(self.frame) / 60.0),
                events: mouse
                    .map(|y| Event::PointerMoved(pos2(50.0, y)))
                    .into_iter()
                    .collect(),
                ..Default::default()
            };
            let mut shown = Shown::default();
            let _ = self.ctx.run(input, |ctx| {
                shown = Shown {
                    passes: shown.passes + 1,
                    ..Default::default()
                };
                CentralPanel::default()
                    .frame(Frame::none())
                    .show(ctx, |ui| {
                        let mut area = crate::ui::scroll::vertical().auto_shrink([false, false]);
                        if let Some(y) = to {
                            area = area.vertical_scroll_offset(y);
                        }
                        let out = area.show_viewport(ui, |ui, viewport| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add_space(50.0);
                            let mut steady =
                                Steady::new(ui, Id::new("list"), viewport, to.is_none());
                            for c in &self.channels {
                                steady.row(ui, c.name, || c.place);
                                shown.tops.push((c.name, ui.cursor().top()));
                                for &line in &c.lines {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(180.0, 30.0), Sense::hover());
                                    shown.tops.push((line, rect.top()));
                                    if ui.interact(rect, Id::new(line), Sense::click()).hovered() {
                                        shown.under_mouse = Some(line);
                                    }
                                }
                            }
                            steady.end(ui)
                        });
                        shown.offset = hold(ui.ctx(), &out, out.inner);
                    });
            });
            shown
        }
    }

    /// Channel 9 is the first whole one in sight, and the mouse is on channel 12.
    fn scrolled() -> List {
        let mut list = List::new(|_| {}, 300.0, 125.0);
        let shown = list.show();
        assert_eq!(
            (shown.offset, shown.top(9), shown.under_mouse, shown.passes),
            (300.0, 20.0, Some(12), 1)
        );
        list
    }

    #[test]
    fn what_comes_and_goes_further_up_moves_nothing_in_sight() {
        let mut list = scrolled();
        // (The mouse is on the same channel in the very frame that shows the change.)
        let still = |list: &mut List, offset: f32, what: &str| {
            for passes in [2, 1] {
                let shown = list.show();
                assert_eq!(
                    (shown.offset, shown.top(9), shown.under_mouse, shown.passes),
                    (offset, 20.0, Some(12), passes),
                    "{what}"
                );
            }
        };
        list.at(3).lines.push(1000);
        still(&mut list, 330.0, "somebody joins");
        list.at(5).lines.extend([1001, 1002]);
        still(&mut list, 390.0, "two join");
        list.at(3).lines.pop();
        still(&mut list, 360.0, "one leaves");
        list.at(0).lines.clear();
        still(&mut list, 330.0, "a channel is folded away");
        list.channels.remove(1);
        still(&mut list, 300.0, "a channel is gone");
        list.channels.remove(7);
        still(&mut list, 270.0, "the one right above is gone");
        list.channels.remove(1);
        list.channels.insert(50, channel(500));
        still(&mut list, 240.0, "one goes as another comes further down");
    }

    #[test]
    fn what_changes_in_sight_and_below_stays_where_it_is() {
        let mut list = scrolled();
        let changes: [fn(&mut List); 4] = [
            |list| list.at(9).lines.clear(),
            |list| list.at(11).lines.extend(1000..1006),
            |list| list.at(9).lines.push(9),
            |list| list.at(40).lines.push(1010),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            change(&mut list);
            let shown = list.show();
            assert_eq!(
                (shown.offset, shown.top(9), shown.passes),
                (300.0, 20.0, 1),
                "{n}"
            );
        }
    }

    /// People at the top edge, whose channel's name is out of sight, and a call that fills all
    /// that is in sight.
    #[test]
    fn it_holds_inside_a_call() {
        let full = |people: u32| {
            move |c: &mut Channel| {
                if c.name == 8 {
                    c.lines.extend(1000..1000 + people)
                }
            }
        };
        for (people, to, mouse, person) in [(5, 350.0, 50.0, 1002), (60, 600.0, 125.0, 1013)] {
            let mut list = List::new(full(people), to, mouse);
            let before = list.show();
            assert_eq!((before.offset, before.under_mouse), (to, Some(person)));
            list.at(1).lines.push(2000);
            for passes in [2, 1] {
                let shown = list.show();
                assert_eq!(
                    (shown.offset, shown.under_mouse, shown.passes),
                    (to + 30.0, Some(person), passes)
                );
                assert_eq!(shown.top(person), before.top(person));
            }
        }
        // Somebody of that call leaves: the next channel is what stays.
        let mut list = List::new(full(5), 350.0, 125.0);
        assert_eq!(list.show().top(9), 120.0);
        list.at(8).lines.remove(1);
        let shown = list.show();
        assert_eq!(
            (shown.offset, shown.top(9), shown.under_mouse),
            (320.0, 120.0, Some(9))
        );
    }

    /// The category's name is cut off at the top, and its channels are folded away.
    #[test]
    fn a_category_that_opens_stays_where_it_is() {
        let fold = |c: &mut Channel| {
            if (9..12).contains(&c.name) {
                c.lines.clear()
            }
        };
        let mut list = List::new(fold, 300.0, 5.0);
        let shown = list.show();
        assert_eq!(
            (shown.top(8), shown.top(12), shown.under_mouse),
            (-10.0, 20.0, Some(8))
        );
        (9..12).for_each(|name| list.at(name).lines.push(name));
        let open = list.show();
        assert_eq!(
            (open.top(8), open.top(9), open.top(12), open.offset),
            (-10.0, 20.0, 110.0, 300.0)
        );
        (9..12).for_each(|name| list.at(name).lines.clear());
        let shut = list.show();
        assert_eq!(
            (shut.top(8), shut.top(12), shut.offset),
            (-10.0, 20.0, 300.0)
        );
    }

    #[test]
    fn a_channel_put_elsewhere_is_not_followed() {
        let mut list = scrolled();
        let moved = list.channels.remove(9);
        list.channels.insert(60, Channel { place: 60, ..moved });
        let shown = list.show();
        assert_eq!(
            (shown.offset, shown.top(10), shown.passes),
            (300.0, 20.0, 1)
        );
        // Nor is the one right above.
        let moved = list.channels.remove(8);
        list.channels.insert(2, Channel { place: 2, ..moved });
        let shown = list.show();
        assert_eq!(
            (shown.offset, shown.top(10), shown.passes),
            (300.0, 20.0, 1)
        );
    }

    #[test]
    fn at_the_top_new_rows_show() {
        let mut list = List::new(|_| {}, 0.0, 125.0);
        list.at(0).lines.push(1000);
        let shown = list.show();
        assert_eq!((shown.offset, shown.top(1), shown.passes), (0.0, 110.0, 1));
    }

    #[test]
    fn at_the_bottom_it_holds_too() {
        let mut list = List::new(|_| {}, 5000.0, 125.0);
        let before = list.show();
        assert_eq!((before.offset, before.top(99)), (2750.0, 270.0));
        let changes: [(fn(&mut Channel), f32); 3] = [
            (|c| c.lines.push(1000), 2780.0),
            (|c| c.lines.truncate(1), 2750.0),
            (|c| c.lines.clear(), 2720.0),
        ];
        for (change, offset) in changes {
            change(list.at(4));
            for passes in [2, 1] {
                let shown = list.show();
                assert_eq!(
                    (shown.offset, shown.top(99), shown.passes),
                    (offset, 270.0, passes)
                );
            }
        }
    }
}
