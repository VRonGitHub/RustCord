//! The gradients a theme paints its panels with: a `linear-gradient()` is
//! drawn as it is, and any gradient has an average colour, for whatever
//! RustCord paints plain.

use super::rules::split_top;
use super::surfaces::over;
use super::{eval_calcs, matching_paren, parse_color, Rgba};

/// How many points along the gradient are averaged.
const SAMPLES: u32 = 100;

/// A `linear-gradient()`.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// CSS degrees: 0 = towards the top, 90 = towards the right.
    pub angle: f32,
    /// The colours in order, with their place along the gradient (0-1).
    pub stops: Vec<(Rgba, f32)>,
}

/// What a panel is painted with: a gradient's average colour and the
/// gradient, or a plain colour.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Paint {
    pub(super) color: Rgba,
    pub(super) gradient: Option<Gradient>,
}

impl From<Rgba> for Paint {
    fn from(color: Rgba) -> Self {
        Self { color, gradient: None }
    }
}

impl Paint {
    /// This paint laid over `under`.
    pub(super) fn over(&self, under: &Paint) -> Paint {
        let with = |g: &Gradient, f: &dyn Fn(Rgba) -> Rgba| Gradient { angle: g.angle, stops: g.stops.iter().map(|(c, at)| (f(*c), *at)).collect() };
        let gradient = match (&self.gradient, &under.gradient) {
            // (Two of them: the one below counts as its average colour.)
            (Some(g), _) => Some(with(g, &|c| over(under.color, c))),
            (None, Some(g)) if self.color[3] < 255 => Some(with(g, &|c| over(c, self.color))),
            _ => None,
        };
        Paint { color: over(under.color, self.color), gradient }
    }
}

/// `value` as a paint, when it is a single `linear-gradient()`,
/// `radial-gradient()` or `conic-gradient()` (the last two as their average
/// colour alone). None: something else, or a gradient with a colour RustCord
/// can't read.
pub(super) fn read(value: &str) -> Option<Paint> {
    let value = value.trim().to_ascii_lowercase();
    let open = value.find('(')?;
    let linear = match &value[..open] {
        "linear-gradient" => true,
        "radial-gradient" | "conic-gradient" => false,
        _ => return None,
    };
    // (Closed at the very end: `linear-gradient(…), url(…)` is two layers.)
    if matching_paren(&value, open + 1)? + 1 != value.len() {
        return None;
    }
    let inside = &value[open + 1..value.len() - 1];
    let stops = place(stops(inside)?);
    if stops.len() < 2 {
        return None;
    }
    // Weighted by alpha, as a browser mixes them: `transparent` is a clear
    // black, and mustn't darken its neighbours.
    let mut sum = [0.0; 4];
    for i in 0..SAMPLES {
        let c = colour_at(&stops, (f64::from(i) + 0.5) / f64::from(SAMPLES));
        for (total, channel) in sum.iter_mut().zip(c) {
            *total += channel;
        }
    }
    let plain = stops.iter().all(|(c, _)| *c == stops[0].0);
    let gradient = (linear && !plain).then(|| Gradient { angle: angle(inside), stops: stops.iter().map(|(c, at)| (straight(*c), *at as f32)).collect() });
    Some(Paint { color: straight(sum.map(|v| v / f64::from(SAMPLES))), gradient })
}

/// Where a `linear-gradient()` runs: its first part, or down.
fn angle(inside: &str) -> f32 {
    let first = split_top(inside, |c| c == ',')[0].trim();
    if let Some(sides) = first.strip_prefix("to ") {
        let to = |side: &str| sides.split_whitespace().any(|s| s == side);
        let (across, down) = (i8::from(to("right")) - i8::from(to("left")), i8::from(to("bottom")) - i8::from(to("top")));
        // (Into a corner: CSS bends the angle to the box's shape a little.)
        return f32::from(across).atan2(-f32::from(down)).to_degrees();
    }
    let first = eval_calcs(first);
    [("grad", 0.9), ("rad", 180.0 / std::f32::consts::PI), ("turn", 360.0), ("deg", 1.0)]
        .iter()
        .find_map(|(unit, degrees)| Some(first.strip_suffix(unit)?.trim().parse::<f32>().ok()? * degrees))
        .filter(|a| a.is_finite())
        .unwrap_or(180.0)
}

/// Without the alpha multiplied in, as CSS writes colours.
fn straight([r, g, b, a]: Premultiplied) -> Rgba {
    let channel = |v: f64| if a > 0.0 { (v / a).round().clamp(0.0, 255.0) as u8 } else { 0 };
    [channel(r), channel(g), channel(b), (a * 255.0).round() as u8]
}

/// Red, green and blue times alpha, and alpha from 0 to 1.
type Premultiplied = [f64; 4];

/// The gradient's colours and where the theme puts them (0–1; None: it
/// doesn't say, or in a length only the panel's size would tell).
fn stops(inside: &str) -> Option<Vec<(Premultiplied, Option<f64>)>> {
    let mut out = Vec::new();
    for (i, part) in split_top(inside, |c| c == ',').into_iter().enumerate() {
        let (mut colour, mut places) = (None, Vec::new());
        for token in split_top(part, char::is_whitespace).into_iter().map(str::trim).filter(|t| !t.is_empty()) {
            match parse_color(token) {
                Some(c) => colour = Some(c),
                None => places.push(token),
            }
        }
        let Some([r, g, b, a]) = colour else {
            // The first part can be the direction (`180deg`, `to right`,
            // `circle at top`), and a place alone only moves the midpoint
            // between its neighbours. Anything else is a colour that
            // couldn't be read.
            if i == 0 || (places.len() == 1 && position(places[0]).is_some()) {
                continue;
            }
            return None;
        };
        let a = f64::from(a) / 255.0;
        let colour = [f64::from(r) * a, f64::from(g) * a, f64::from(b) * a, a];
        // (`red 10% 20%` is red from the one to the other.)
        if places.is_empty() {
            out.push((colour, None));
        }
        out.extend(places.into_iter().map(|p| (colour, position(p))));
    }
    Some(out)
}

/// A stop's place as a share of the gradient.
fn position(token: &str) -> Option<f64> {
    let token = eval_calcs(token);
    let share = |unit: &str, whole: f64| token.strip_suffix(unit)?.trim().parse::<f64>().ok().map(|v| v / whole);
    share("%", 100.0).or_else(|| share("deg", 360.0)).or_else(|| share("turn", 1.0)).filter(|p| p.is_finite())
}

/// Every stop with a place, as CSS fills them in: the ends at 0 and 1, none
/// before the one ahead of it, and the rest spread evenly between.
fn place(stops: Vec<(Premultiplied, Option<f64>)>) -> Vec<(Premultiplied, f64)> {
    let last = stops.len().saturating_sub(1);
    let mut out: Vec<(Premultiplied, f64)> = Vec::with_capacity(stops.len());
    let mut waiting = 0;
    for (i, (colour, at)) in stops.into_iter().enumerate() {
        let at = at.or(match i {
            0 => Some(0.0),
            _ if i == last => Some(1.0),
            _ => None,
        });
        let before = out.len().checked_sub(waiting + 1).map(|i| out[i].1);
        let Some(at) = at.map(|at| before.map_or(at, |before| at.max(before))) else {
            waiting += 1;
            out.push((colour, 0.0));
            continue;
        };
        if let Some(before) = before {
            let (step, first) = ((at - before) / (waiting + 1) as f64, out.len() - waiting);
            for (n, stop) in out[first..].iter_mut().enumerate() {
                stop.1 = before + step * (n + 1) as f64;
            }
        }
        waiting = 0;
        out.push((colour, at));
    }
    out
}

/// The gradient's colour at `at`; before its first stop and after its last
/// one it is theirs. `stops` isn't empty, and in order.
fn colour_at(stops: &[(Premultiplied, f64)], at: f64) -> Premultiplied {
    let next = stops.partition_point(|(_, place)| *place <= at);
    if next == 0 || next == stops.len() {
        return stops[next.min(stops.len() - 1)].0;
    }
    let ((from, start), (to, end)) = (stops[next - 1], stops[next]);
    let share = (at - start) / (end - start);
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
}

#[cfg(test)]
mod tests {
    use super::{read, Gradient, Paint};
    use crate::theme::{translate, Rgba};

    fn average(value: &str) -> Option<Rgba> {
        read(value).map(|p| p.color)
    }

    const CYBERPUNK: &str = "linear-gradient(180deg, rgba(23,0,5,.75) 10%, rgba(0,0,0,1) 65%)";

    #[test]
    fn a_gradient_is_its_average_colour() {
        assert_eq!(average("linear-gradient(black, white)"), Some([128, 128, 128, 255]));
        assert_eq!(average("linear-gradient(to right, #102030, #102030)"), Some([0x10, 0x20, 0x30, 255]));
        assert_eq!(average("radial-gradient(circle at top, #102030, #102030 50%)"), Some([0x10, 0x20, 0x30, 255]));
        // How much of it a colour covers counts.
        assert_eq!(average("linear-gradient(90deg, black 0% 75%, white 75%)"), Some([64, 64, 64, 255]));
        assert_eq!(average("conic-gradient(from 45deg, black 0deg 270deg, white 270deg)"), Some([64, 64, 64, 255]));
        assert_eq!(average("linear-gradient(black, black calc(50% + 25%), white 0%)"), Some([64, 64, 64, 255]));
        // Stops without a place are spread evenly, and a midpoint isn't a stop.
        assert_eq!(average("linear-gradient(black, white, black)"), Some([128, 128, 128, 255]));
        assert_eq!(average("linear-gradient(black, 30%, white)"), Some([128, 128, 128, 255]));
        assert_eq!(average("LINEAR-GRADIENT(Black, White)"), Some([128, 128, 128, 255]));
    }

    #[test]
    fn a_see_through_end_keeps_the_gradients_hue() {
        assert_eq!(average("linear-gradient(#ff0000, transparent)"), Some([255, 0, 0, 128]));
        assert_eq!(average("linear-gradient(transparent, transparent)"), Some([0, 0, 0, 0]));
    }

    #[test]
    fn what_isnt_one_readable_gradient_is_none() {
        for value in [
            "",
            "#102030",
            "url(https://a.example/b.png)",
            "linear-gradient",
            "linear-gradient(",
            "linear-gradient()",
            "linear-gradient(red)",
            "linear-gradient(180deg, red)",
            "linear-gradient(red, nonsense)",
            "linear-gradient(red, var(--gone) 20%, blue)",
            "linear-gradient(red, blue), url(https://a.example/b.png)",
            "repeating-linear-gradient(red, blue 10px)",
            "my-linear-gradient(red, blue)",
        ] {
            assert_eq!(average(value), None, "{value}");
        }
    }

    #[test]
    fn a_linear_gradient_keeps_its_direction_and_stops() {
        let gradient = |value: &str| read(value).and_then(|p| p.gradient);
        assert_eq!(gradient(CYBERPUNK), Some(Gradient { angle: 180.0, stops: vec![([23, 0, 5, 191], 0.1), ([0, 0, 0, 255], 0.65)] }));
        let angle = |first: &str| gradient(&format!("linear-gradient({first} red, blue)")).map(|g| g.angle.round());
        for (first, degrees) in [("", 180.0), ("45deg,", 45.0), ("-90deg,", -90.0), (".25turn,", 90.0), ("200grad,", 180.0), ("calc(30deg + 15deg),", 45.0), ("to top,", 0.0), ("to right,", 90.0), ("to bottom,", 180.0), ("to left,", -90.0), ("to bottom right,", 135.0)] {
            assert_eq!(angle(first), Some(degrees), "{first}");
        }
        // One colour all the way is a plain one, and only linear ones are drawn.
        assert_eq!(gradient("linear-gradient(red, red)"), None);
        assert_eq!(gradient("radial-gradient(red, blue)"), None);
    }

    #[test]
    fn paints_lie_over_each_other() {
        let fade = read("linear-gradient(transparent, black)").unwrap();
        let on_white = fade.over(&Paint::from([255, 255, 255, 255]));
        assert_eq!(on_white.gradient.as_ref().unwrap().stops, [([255, 255, 255, 255], 0.0), ([0, 0, 0, 255], 1.0)]);
        assert_eq!(on_white.color, [127, 127, 127, 255]);
        let shaded = Paint::from([0, 0, 0, 128]).over(&on_white);
        assert_eq!(shaded.gradient.unwrap().stops, [([127, 127, 127, 255], 0.0), ([0, 0, 0, 255], 1.0)]);
        assert_eq!(Paint::from([1, 2, 3, 255]).over(&on_white), Paint::from([1, 2, 3, 255]));
    }

    /// Cyberpunk 2077 for BetterDiscord (#779): its backgrounds are gradients,
    /// which were listed as variables that couldn't be translated.
    #[test]
    fn a_background_variable_can_be_a_gradient() {
        let paint = read(CYBERPUNK).unwrap();
        let t = translate(&format!(":root {{ --background-primary: {CYBERPUNK}; --background-secondary: var(--background-primary); --text-normal: {CYBERPUNK} }}"));
        assert!(t.warnings.is_empty(), "{:?}", t.warnings);
        for slot in ["bg_primary", "bg_secondary"] {
            assert_eq!((t.palette.get(slot), t.gradients.get(slot)), (Some(paint.color), paint.gradient.as_ref()), "{slot}");
        }
        assert!(t.mapped.iter().any(|m| m.slot == "bg_primary" && m.variable == "--background-primary"));
        // (Text is painted plain.)
        assert_eq!((t.palette.get("text_normal"), t.gradients.len()), (Some(paint.color), 2));

        // The plain colour in the variable Discord's own chat uses wins.
        let t = translate(&format!(":root {{ --background-primary: {CYBERPUNK}; --background-base-lower: #170d16 }}"));
        assert!(t.warnings.is_empty() && t.gradients.is_empty());
        assert_eq!(t.palette.get("bg_primary"), Some([0x17, 0x0d, 0x16, 255]));

        // One that can't be read is still listed.
        let t = translate(":root { --background-primary: linear-gradient(red, nonsense) }");
        assert_eq!((t.palette.get("bg_primary"), t.warnings.len()), (None, 1));
    }

    /// The same theme's whole file paints the chat's content with it, by
    /// Discord's class names, over a plain colour for the chat's variable.
    #[test]
    fn a_rule_for_discords_classes_can_paint_a_gradient() {
        let chat = |rules: &str| translate(&format!(":root {{ --fade: {CYBERPUNK}; --background-base-lower: #ffffff }} {rules}"));
        for rules in [
            ".chat_z_gUBg .content_z_gUBg { background: var(--fade) }",
            ".theme-dark .chat_z_gUBg { background: var(--fade) }",
            ".chat_z_gUBg { background-color: red; background-image: var(--fade), linear-gradient(red, red) }",
        ] {
            let t = chat(rules);
            let g = t.gradients.get("bg_primary").unwrap_or_else(|| panic!("{rules}"));
            assert_eq!((g.angle, g.stops.len(), g.stops[1]), (180.0, 2, ([0, 0, 0, 255], 0.65)), "{rules}");
        }
        // Laid over what the chat has under it.
        let t = chat(".chat_z_gUBg { background: #ffffff } .chat_z_gUBg .content_z_gUBg { background: var(--fade) }");
        assert_eq!(t.gradients["bg_primary"].stops[0].0, [81, 64, 68, 255]);
        // A plain rule takes the variable's gradient away, a picture isn't a
        // gradient, one that only decorates a corner doesn't fill the panel,
        // and another page's content isn't the chat's.
        for rules in [
            ":root { --background-primary: var(--fade) } .chat_z_gUBg { background: #102030 }",
            ".chat_z_gUBg { background: var(--fade), url(https://a.example/b.png) }",
            ".chat_z_gUBg { background: var(--fade) 0 0 / 5px 5px no-repeat, #102030 }",
            ".chat_z_gUBg .content_8iSxT3 { background: var(--fade) }",
            ".page_z_gUBg .content_z_gUBg { background: var(--fade) }",
        ] {
            assert_eq!(chat(rules).gradients.get("bg_primary"), None, "{rules}");
        }
    }
}
