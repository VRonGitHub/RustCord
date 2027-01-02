//! What can be clicked in RustCord's window, as a list with names, so that an
//! AI app needn't guess it from a picture. It comes from what the window
//! tells screen readers about its controls; one without a name there goes by
//! the text that is painted in it.

use eframe::egui::accesskit::{Role, Toggled};
use eframe::egui::{self, Context, Id, LayerId, Order, Pos2, Rect, Shape};
use std::collections::{HashMap, HashSet};

/// The longest name that is given whole.
const LONGEST_NAME: usize = 90;
/// Something without a name that covers more of the window than this is the
/// ground other things lie on.
const GROUND: f32 = 0.08;
/// Nor is something without a name of its own that so many others lie in: it
/// would go by all their texts.
const AROUND: usize = 4;
/// Two places this close are the same one (points).
const SAME_PLACE: f32 = 6.0;

/// Something in the window that can be clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// "button", "text field"…
    pub kind: &'static str,
    pub name: String,
    /// What a field says, whether a box is ticked.
    pub state: String,
    pub rect: Rect,
    /// Where a click gets it, and nothing that lies over it.
    pub at: Pos2,
    /// In a menu, a dialog or something else in front of the page.
    pub front: bool,
}

impl Control {
    /// How an AI app and its user read it: `button "Send"`.
    pub fn said(&self) -> String {
        if self.name.is_empty() {
            format!("{} without a name", self.kind)
        } else {
            format!("{} \"{}\"", self.kind, self.name)
        }
    }

    /// Where a click gets it now. It may have moved or gone since the AI app
    /// saw it, and whatever lies there instead isn't clicked for it.
    pub fn again(&self, now: &[Control]) -> Result<Pos2, String> {
        let mut same = now.iter().filter(|c| c.kind == self.kind && c.name == self.name);
        if let Some(c) = same.clone().find(|c| c.rect.min.distance(self.rect.min) <= SAME_PLACE) {
            return Ok(c.at);
        }
        match (same.next(), same.next()) {
            (Some(only), None) if !self.name.is_empty() => Ok(only.at),
            (None, _) => Err(format!("{} isn't in the window any more", self.said())),
            _ => Err(format!("{} isn't where it was, and there is more than one like it", self.said())),
        }
    }
}

/// A widget as egui keeps it, in the order it was drawn.
struct Widget {
    id: Id,
    rect: Rect,
    /// A click on it does something.
    clicks: bool,
    drags: bool,
}

struct Layer {
    id: LayerId,
    widgets: Vec<Widget>,
}

/// What a screen reader is told about a widget.
struct Node {
    role: Role,
    name: String,
    value: String,
    number: Option<f64>,
    toggled: Option<Toggled>,
    disabled: bool,
}

/// What can be clicked in the window as it was drawn in this pass, what lies
/// in front first. None while egui describes nothing (see
/// `Hand::described`).
pub fn read(ctx: &Context) -> Option<Vec<Control>> {
    let nodes: HashMap<Id, Node> = ctx.viewport(|v| {
        let described = v.this_pass.accesskit_state.as_ref()?;
        let text = |t: Option<&str>| t.map(clean).unwrap_or_default();
        Some(
            described
                .node_builders
                .iter()
                .map(|(id, n)| {
                    (*id, Node { role: n.role(), name: text(n.name()), value: text(n.value()), number: n.numeric_value(), toggled: n.toggled(), disabled: n.is_disabled() })
                })
                .collect(),
        )
    })?;
    let layers = layers(ctx);
    let screen = ctx.screen_rect();
    let mut out = Vec::new();
    for layer in layers.iter().rev() {
        let front = layer.id.order != Order::Background && layer.id != crate::app::RustCord::user_panel_layer();
        // (Read only for a layer that has something without a name.)
        let mut painted = None;
        let first = out.len();
        // Whether each tells its name itself, rather than by what is painted in it.
        let mut tells = Vec::new();
        // (A menu or dialog as a whole takes clicks too, so that they don't go
        // through it.)
        let whole = layer.id.id.with("move");
        for w in layer.widgets.iter().filter(|w| w.id != whole) {
            let node = nodes.get(&w.id);
            let role = node.map_or(Role::Unknown, |n| n.role);
            let rect = w.rect.intersect(screen);
            // (Text that can be selected takes clicks as well.)
            let takes = w.clicks || (w.drags && role == Role::Slider);
            if !takes || role == Role::Label || node.is_some_and(|n| n.disabled) || rect.width() < 3.0 || rect.height() < 3.0 {
                continue;
            }
            let Some(at) = reached(&layers, w, rect) else { continue };
            let mut name = node.map(|n| n.name.clone()).unwrap_or_default();
            let told = !name.is_empty();
            if !told {
                let painted = painted.get_or_insert_with(|| painted_in(ctx, layer.id));
                name = text_in(painted, rect);
                if name.is_empty() && rect.area() > GROUND * screen.area() {
                    continue;
                }
            }
            out.push(Control { kind: kind(role), name, state: node.map(state).unwrap_or_default(), rect, at, front });
            tells.push(told);
        }
        // One without a name that only lies around one with a name is that one.
        let places: Vec<(Rect, bool)> = out[first..].iter().map(|c| (c.rect, !c.name.is_empty())).collect();
        let mut n = 0;
        out.retain(|c| {
            n += 1;
            if n <= first || tells[n - first - 1] {
                return true;
            }
            let inside = || places.iter().filter(|(r, _)| c.rect.expand(2.0).contains_rect(*r));
            // (It lies in itself too.)
            (!c.name.is_empty() || !inside().any(|(_, named)| *named)) && inside().count() <= AROUND
        });
    }
    Some(out)
}

/// The window's layers with their widgets, back to front, without those the
/// pointer goes through.
fn layers(ctx: &Context) -> Vec<Layer> {
    let mut layers: Vec<Layer> = ctx.viewport(|v| {
        v.this_pass
            .widgets
            .layers()
            .filter(|(id, _)| id.allow_interaction())
            .map(|(id, widgets)| {
                let widgets = widgets.iter().map(|w| Widget { id: w.id, rect: w.interact_rect, clicks: w.enabled && w.sense.click, drags: w.enabled && w.sense.drag }).collect();
                Layer { id: *id, widgets }
            })
            .collect()
    });
    let (order, through) = ctx.memory(|m| {
        let order: HashMap<LayerId, usize> = m.layer_ids().enumerate().map(|(i, layer)| (layer, i)).collect();
        let through: HashSet<LayerId> = layers.iter().map(|l| l.id).filter(|l| m.areas().lets_through(l)).collect();
        (order, through)
    });
    layers.retain(|l| !through.contains(&l.id));
    layers.sort_by_key(|l| (l.id.order, order.get(&l.id).copied()));
    layers
}

/// A place in `rect` where a click gets `w`, as egui finds who is clicked:
/// the last one drawn in the front layer that has anything there. None: it is
/// covered.
fn reached(layers: &[Layer], w: &Widget, rect: Rect) -> Option<Pos2> {
    let gets = |at: Pos2| {
        let layer = layers.iter().rev().find(|l| l.widgets.iter().any(|w| w.rect.contains(at)))?;
        let found = |f: fn(&Widget) -> bool| layer.widgets.iter().rev().find(|w| f(w) && w.rect.contains(at)).map(|w| w.id);
        found(|w| w.clicks).or_else(|| found(|w| w.drags))
    };
    // (The middle, then beside what may lie there: a row's own buttons.)
    const PLACES: [(f32, f32); 9] = [(0.5, 0.5), (0.25, 0.5), (0.75, 0.5), (0.08, 0.5), (0.5, 0.2), (0.5, 0.8), (0.92, 0.5), (0.03, 0.1), (0.97, 0.9)];
    PLACES.iter().map(|(x, y)| rect.lerp_inside(egui::vec2(*x, *y))).find(|at| gets(*at) == Some(w.id))
}

/// Every text painted in a layer, and where.
fn painted_in(ctx: &Context, layer: LayerId) -> Vec<(Rect, String)> {
    fn read(shape: &Shape, clip: Rect, out: &mut Vec<(Rect, String)>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| read(s, clip, out)),
            Shape::Text(t) => {
                let text = clean(t.galley.text());
                let rect = t.galley.rect.translate(t.pos.to_vec2());
                if !text.is_empty() && clip.contains(rect.center()) {
                    out.push((rect, text));
                }
            }
            _ => {}
        }
    }
    ctx.graphics(|g| {
        let mut out = Vec::new();
        for s in g.get(layer).into_iter().flat_map(|list| list.all_entries()) {
            read(&s.shape, s.clip_rect, &mut out);
        }
        out
    })
}

/// The texts whose middle is in `rect`, one after the other as they are read.
fn text_in(painted: &[(Rect, String)], rect: Rect) -> String {
    let mut inside: Vec<&(Rect, String)> = painted.iter().filter(|(r, _)| rect.contains(r.center())).collect();
    // (Lines first: texts side by side are never quite at the same height.)
    inside.sort_by_key(|(r, _)| ((r.center().y / 10.0) as i32, r.min.x as i32));
    let mut out = String::new();
    for (_, text) in inside {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(text);
        if out.chars().count() > LONGEST_NAME {
            break;
        }
    }
    super::text::short(&out, LONGEST_NAME)
}

/// A name as it can be read: in one line, without the signs of RustCord's own
/// icon font.
fn clean(text: &str) -> String {
    let readable: String = text.chars().take(4 * LONGEST_NAME).filter(|c| !matches!(c, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}' | '\u{200B}' | '\u{FEFF}')).collect();
    super::text::short(&readable, LONGEST_NAME)
}

fn kind(role: Role) -> &'static str {
    match role {
        Role::Button | Role::DefaultButton => "button",
        Role::Link => "link",
        Role::TextInput | Role::MultilineTextInput | Role::PasswordInput => "text field",
        Role::CheckBox => "checkbox",
        Role::Switch => "switch",
        Role::RadioButton => "option",
        Role::ComboBox => "dropdown",
        Role::Slider => "slider",
        Role::SpinButton => "number field",
        Role::ColorWell => "color",
        Role::Image => "picture",
        _ => "item",
    }
}

/// What a control says about itself beside its name.
fn state(node: &Node) -> String {
    let ticked = matches!(node.role, Role::CheckBox | Role::Switch | Role::RadioButton);
    match node.toggled {
        Some(Toggled::True) if ticked => return "on".into(),
        Some(Toggled::False) if ticked => return "off".into(),
        Some(Toggled::True) => return "selected".into(),
        _ => {}
    }
    if let (Role::Slider | Role::SpinButton, Some(number)) = (node.role, node.number) {
        return format!("at {}", (number * 100.0).round() / 100.0);
    }
    if node.value.is_empty() || node.value == node.name {
        return String::new();
    }
    format!("says \"{}\"", super::text::short(&node.value, 60))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use eframe::egui::{vec2, Area, CentralPanel, RawInput, Sense, WidgetInfo, WidgetType};

    fn control(kind: &'static str, name: &str, x: f32, y: f32) -> Control {
        let rect = Rect::from_min_size(egui::pos2(x, y), vec2(80.0, 20.0));
        Control { kind, name: name.into(), state: String::new(), rect, at: rect.center(), front: false }
    }

    /// The list after a few frames of `ui`.
    fn listed(mut ui: impl FnMut(&Context)) -> Vec<Control> {
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut found = None;
        for n in 0..3 {
            let raw = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 400.0))), time: Some(f64::from(n) * 0.02), ..Default::default() };
            let _ = ctx.run(raw, |ctx| {
                ui(ctx);
                found = read(ctx);
            });
        }
        found.expect("described")
    }

    #[test]
    fn controls_are_listed_by_their_names_or_what_is_painted_in_them() {
        let (mut ticked, mut text) = (true, "hello".to_owned());
        let all = listed(|ctx| {
            CentralPanel::default().show(ctx, |ui| {
                ui.label("Not to be clicked");
                let _ = ui.button("Send");
                ui.checkbox(&mut ticked, "Loud");
                ui.text_edit_singleline(&mut text);
                let (rect, resp) = ui.allocate_exact_size(vec2(200.0, 30.0), Sense::click());
                ui.painter().text(rect.left_center(), egui::Align2::LEFT_CENTER, "\u{E711} general", egui::FontId::proportional(14.0), egui::Color32::WHITE);
                drop(resp);
                let (_, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Emoji"));
                ui.add_enabled(false, egui::Button::new("Later"));
            });
        });
        let said: Vec<(String, &str)> = all.iter().map(|c| (c.said(), c.state.as_str())).collect();
        assert!(said.contains(&("button \"Send\"".into(), "")), "{said:?}");
        assert!(said.contains(&("checkbox \"Loud\"".into(), "on")), "{said:?}");
        assert!(said.iter().any(|(name, state)| name.starts_with("text field") && *state == "says \"hello\""), "{said:?}");
        assert!(said.contains(&("item \"general\"".into(), "")), "{said:?}");
        assert!(said.contains(&("button \"Emoji\"".into(), "")), "{said:?}");
        assert!(!said.iter().any(|(name, _)| name.contains("Later") || name.contains("Not to be")), "{said:?}");
    }

    #[test]
    fn what_lies_under_something_is_not_listed_and_a_row_is_clicked_beside_its_button() {
        let all = listed(|ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let row = Rect::from_min_size(ui.max_rect().min, vec2(300.0, 40.0));
                ui.interact(row, egui::Id::new("row"), Sense::click()).widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, "Row"));
                let more = Rect::from_center_size(row.center(), vec2(60.0, 30.0));
                ui.interact(more, egui::Id::new("more"), Sense::click()).widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "More"));
                let under = Rect::from_min_size(egui::pos2(320.0, 200.0), vec2(40.0, 20.0));
                ui.interact(under, egui::Id::new("under"), Sense::click()).widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Under"));
            });
            Area::new(egui::Id::new("dialog")).order(Order::Foreground).fixed_pos(egui::pos2(300.0, 150.0)).show(ctx, |ui| {
                ui.set_min_size(vec2(200.0, 200.0));
                let _ = ui.button("OK");
            });
        });
        let names: Vec<&str> = all.iter().map(|c| c.name.as_str()).collect();
        // (What is in front comes first.)
        assert_eq!(names, ["OK", "Row", "More"]);
        assert!(all[0].front && !all[1].front);
        let (row, more) = (&all[1], &all[2]);
        assert!(!more.rect.contains(row.at) && row.rect.contains(row.at));
    }

    #[test]
    fn an_icon_goes_by_its_tooltip_and_what_lies_under_a_whole_list_is_left_out() {
        let all = listed(|ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let list = Rect::from_min_size(ui.max_rect().min, vec2(200.0, 200.0));
                ui.interact(list, egui::Id::new("list"), Sense::click());
                for i in 0..5 {
                    let row = Rect::from_min_size(list.min + vec2(0.0, 30.0 * i as f32), vec2(200.0, 28.0));
                    ui.interact(row, egui::Id::new(i), Sense::click());
                    ui.painter().text(row.left_center(), egui::Align2::LEFT_CENTER, format!("row {i}"), egui::FontId::proportional(14.0), egui::Color32::WHITE);
                }
                let icon = Rect::from_min_size(egui::pos2(400.0, 300.0), vec2(30.0, 30.0));
                ui.interact(icon, egui::Id::new("icon"), Sense::click()).on_hover_text("Inbox");
            });
        });
        let said: Vec<String> = all.iter().map(Control::said).collect();
        assert_eq!(said, ["item \"row 0\"", "item \"row 1\"", "item \"row 2\"", "item \"row 3\"", "item \"row 4\"", "button \"Inbox\""]);
    }

    #[test]
    fn something_that_moved_is_found_again_unless_it_could_be_another() {
        let delete = control("button", "Delete", 10.0, 10.0);
        let moved = control("button", "Delete", 10.0, 90.0);
        let other = control("button", "Delete", 10.0, 300.0);
        assert_eq!(delete.again(&[other.clone(), control("button", "Delete", 12.0, 11.0)]), Ok(egui::pos2(52.0, 21.0)));
        assert_eq!(delete.again(&[moved.clone()]), Ok(moved.at));
        assert!(delete.again(&[moved, other]).unwrap_err().contains("more than one"));
        assert!(delete.again(&[control("button", "Keep", 10.0, 10.0)]).unwrap_err().contains("any more"));
        // One without a name is only ever where it was.
        let nameless = control("item", "", 10.0, 10.0);
        assert!(nameless.again(&[control("item", "", 10.0, 50.0)]).is_err());
    }
}
