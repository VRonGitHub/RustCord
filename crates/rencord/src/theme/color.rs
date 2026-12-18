//! The colour syntax of current CSS beyond hex, `rgb()` and `hsl()`: named
//! colours, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`, `color-mix()` and
//! gradients. Themes written for Discord's visual refresh use these freely.

use super::{hsl_to_rgb, matching_paren, parse_color_in, rgb_to_hsl, Rgba};

/// CSS's named colours.
const NAMED: &str = "aliceblue f0f8ff antiquewhite faebd7 aqua 00ffff aquamarine 7fffd4 azure f0ffff beige f5f5dc \
bisque ffe4c4 black 000000 blanchedalmond ffebcd blue 0000ff blueviolet 8a2be2 brown a52a2a burlywood deb887 \
cadetblue 5f9ea0 chartreuse 7fff00 chocolate d2691e coral ff7f50 cornflowerblue 6495ed cornsilk fff8dc crimson dc143c \
cyan 00ffff darkblue 00008b darkcyan 008b8b darkgoldenrod b8860b darkgray a9a9a9 darkgreen 006400 darkgrey a9a9a9 \
darkkhaki bdb76b darkmagenta 8b008b darkolivegreen 556b2f darkorange ff8c00 darkorchid 9932cc darkred 8b0000 \
darksalmon e9967a darkseagreen 8fbc8f darkslateblue 483d8b darkslategray 2f4f4f darkslategrey 2f4f4f \
darkturquoise 00ced1 darkviolet 9400d3 deeppink ff1493 deepskyblue 00bfff dimgray 696969 dimgrey 696969 \
dodgerblue 1e90ff firebrick b22222 floralwhite fffaf0 forestgreen 228b22 fuchsia ff00ff gainsboro dcdcdc \
ghostwhite f8f8ff gold ffd700 goldenrod daa520 gray 808080 green 008000 greenyellow adff2f grey 808080 \
honeydew f0fff0 hotpink ff69b4 indianred cd5c5c indigo 4b0082 ivory fffff0 khaki f0e68c lavender e6e6fa \
lavenderblush fff0f5 lawngreen 7cfc00 lemonchiffon fffacd lightblue add8e6 lightcoral f08080 lightcyan e0ffff \
lightgoldenrodyellow fafad2 lightgray d3d3d3 lightgreen 90ee90 lightgrey d3d3d3 lightpink ffb6c1 lightsalmon ffa07a \
lightseagreen 20b2aa lightskyblue 87cefa lightslategray 778899 lightslategrey 778899 lightsteelblue b0c4de \
lightyellow ffffe0 lime 00ff00 limegreen 32cd32 linen faf0e6 magenta ff00ff maroon 800000 mediumaquamarine 66cdaa \
mediumblue 0000cd mediumorchid ba55d3 mediumpurple 9370db mediumseagreen 3cb371 mediumslateblue 7b68ee \
mediumspringgreen 00fa9a mediumturquoise 48d1cc mediumvioletred c71585 midnightblue 191970 mintcream f5fffa \
mistyrose ffe4e1 moccasin ffe4b5 navajowhite ffdead navy 000080 oldlace fdf5e6 olive 808000 olivedrab 6b8e23 \
orange ffa500 orangered ff4500 orchid da70d6 palegoldenrod eee8aa palegreen 98fb98 paleturquoise afeeee \
palevioletred db7093 papayawhip ffefd5 peachpuff ffdab9 peru cd853f pink ffc0cb plum dda0dd powderblue b0e0e6 \
purple 800080 rebeccapurple 663399 red ff0000 rosybrown bc8f8f royalblue 4169e1 saddlebrown 8b4513 salmon fa8072 \
sandybrown f4a460 seagreen 2e8b57 seashell fff5ee sienna a0522d silver c0c0c0 skyblue 87ceeb slateblue 6a5acd \
slategray 708090 slategrey 708090 snow fffafa springgreen 00ff7f steelblue 4682b4 tan d2b48c teal 008080 \
thistle d8bfd8 tomato ff6347 turquoise 40e0d0 violet ee82ee wheat f5deb3 white ffffff whitesmoke f5f5f5 \
yellow ffff00 yellowgreen 9acd32";

pub(super) fn named(name: &str) -> Option<Rgba> {
    let mut words = NAMED.split_whitespace();
    while let (Some(n), Some(hex)) = (words.next(), words.next()) {
        if n == name {
            return super::parse_hex(hex);
        }
    }
    None
}

/// The space `color-mix()` and relative colours work in.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Space {
    Srgb,
    Hsl,
    Lab,
    Lch,
    Oklab,
    Oklch,
}

impl Space {
    pub(super) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "srgb" => Self::Srgb,
            "hsl" | "hsla" => Self::Hsl,
            "lab" => Self::Lab,
            "lch" => Self::Lch,
            "oklab" => Self::Oklab,
            "oklch" => Self::Oklch,
            _ => return None,
        })
    }

    /// The index of the hue among the three channels.
    fn hue(self) -> Option<usize> {
        match self {
            Self::Hsl => Some(0),
            Self::Lch | Self::Oklch => Some(2),
            _ => None,
        }
    }

    /// An sRGB colour's channels in this space.
    pub(super) fn channels(self, [r, g, b, _]: Rgba) -> [f64; 3] {
        let unit = [r, g, b].map(|v| v as f64 / 255.0);
        match self {
            Self::Srgb => unit,
            Self::Hsl => {
                let (h, s, l) = rgb_to_hsl(r, g, b);
                [h, s * 100.0, l * 100.0]
            }
            Self::Oklab => oklab_from_linear(unit.map(linear)),
            Self::Oklch => polar(oklab_from_linear(unit.map(linear))),
            Self::Lab => lab_from_linear(unit.map(linear)),
            Self::Lch => polar(lab_from_linear(unit.map(linear))),
        }
    }

    /// Back to sRGB; colours outside it are clipped.
    pub(super) fn rgba(self, c: [f64; 3], alpha: f64) -> Rgba {
        let unit = match self {
            Self::Srgb => c,
            Self::Hsl => {
                let (r, g, b) = hsl_to_rgb(c[0], (c[1] / 100.0).clamp(0.0, 1.0), (c[2] / 100.0).clamp(0.0, 1.0));
                [r, g, b].map(|v| v as f64 / 255.0)
            }
            Self::Oklab => linear_from_oklab(c).map(gamma),
            Self::Oklch => linear_from_oklab(cartesian(c)).map(gamma),
            Self::Lab => linear_from_lab(c).map(gamma),
            Self::Lch => linear_from_lab(cartesian(c)).map(gamma),
        };
        let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [byte(unit[0]), byte(unit[1]), byte(unit[2]), byte(alpha)]
    }
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn gamma(v: f64) -> f64 {
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn mul(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn oklab_from_linear(rgb: [f64; 3]) -> [f64; 3] {
    let lms = mul([[0.4122214708, 0.5363325363, 0.0514459929], [0.2119034982, 0.6806995451, 0.1073969566], [0.0883024619, 0.2817188376, 0.6299787005]], rgb);
    mul([[0.2104542553, 0.7936177850, -0.0040720468], [1.9779984951, -2.4285922050, 0.4505937099], [0.0259040371, 0.7827717662, -0.8086757660]], lms.map(f64::cbrt))
}

fn linear_from_oklab(lab: [f64; 3]) -> [f64; 3] {
    let lms = mul([[1.0, 0.3963377774, 0.2158037573], [1.0, -0.1055613458, -0.0638541728], [1.0, -0.0894841775, -1.2914855480]], lab);
    mul([[4.0767416621, -3.3077115913, 0.2309699292], [-1.2684380046, 2.6097574011, -0.3413193965], [-0.0041960863, -0.7034186147, 1.7076147010]], lms.map(|v| v * v * v))
}

/// CIE Lab's white point (D50), and the matrices to and from linear sRGB
/// (adapted to it), as CSS Color 4 gives them.
const D50: [f64; 3] = [0.9642956764, 1.0, 0.8251046025];

fn lab_from_linear(rgb: [f64; 3]) -> [f64; 3] {
    let xyz = mul([[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]], rgb);
    let f = |v: f64| if v > 216.0 / 24389.0 { v.cbrt() } else { (24389.0 / 27.0 * v + 16.0) / 116.0 };
    let [x, y, z] = [f(xyz[0] / D50[0]), f(xyz[1] / D50[1]), f(xyz[2] / D50[2])];
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

fn linear_from_lab([l, a, b]: [f64; 3]) -> [f64; 3] {
    let fy = (l + 16.0) / 116.0;
    let inverse = |f: f64| if f * f * f > 216.0 / 24389.0 { f * f * f } else { (116.0 * f - 16.0) * 27.0 / 24389.0 };
    let xyz = [inverse(fy + a / 500.0) * D50[0], inverse(fy) * D50[1], inverse(fy - b / 200.0) * D50[2]];
    mul([[3.1338561, -1.6168667, -0.4906146], [-0.9787684, 1.9161415, 0.0334540], [0.0719453, -0.2289914, 1.4052427]], xyz)
}

fn polar([l, a, b]: [f64; 3]) -> [f64; 3] {
    [l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0)]
}

fn cartesian([l, c, h]: [f64; 3]) -> [f64; 3] {
    [l, c * h.to_radians().cos(), c * h.to_radians().sin()]
}

/// `hwb()`, `lab()`, `lch()`, `oklab()` and `oklch()` from their three
/// channel arguments. `none` is a missing channel: zero.
pub(super) fn function(func: &str, args: &[&str], alpha: u8) -> Option<Rgba> {
    // (A number, or a percentage of `full`.)
    let value = |a: &str, full: f64| -> Option<f64> {
        if a == "none" {
            return Some(0.0);
        }
        match a.strip_suffix('%') {
            Some(p) => Some(p.parse::<f64>().ok()? / 100.0 * full),
            None => a.trim_end_matches("deg").parse::<f64>().ok(),
        }
    };
    let alpha = alpha as f64 / 255.0;
    let (space, full) = match func {
        "lab" => (Space::Lab, [100.0, 125.0, 125.0]),
        "lch" => (Space::Lch, [100.0, 150.0, 360.0]),
        "oklab" => (Space::Oklab, [1.0, 0.4, 0.4]),
        "oklch" => (Space::Oklch, [1.0, 0.4, 360.0]),
        "hwb" => {
            let (h, w, b) = (value(args[0], 360.0)?, value(args[1], 100.0)? / 100.0, value(args[2], 100.0)? / 100.0);
            let (w, b) = (w.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
            let (r, g, bl) = hsl_to_rgb(h, 1.0, 0.5);
            let grey = w / (w + b).max(f64::EPSILON);
            let channel = |c: u8| if w + b >= 1.0 { grey } else { c as f64 / 255.0 * (1.0 - w - b) + w };
            return Some(Space::Srgb.rgba([channel(r), channel(g), channel(bl)], alpha));
        }
        _ => return None,
    };
    Some(space.rgba([value(args[0], full[0])?, value(args[1], full[1])?, value(args[2], full[2])?], alpha))
}

/// The top-level comma-separated parts of a function's arguments.
fn parts(s: &str) -> Vec<&str> {
    let (mut out, mut level, mut from) = (Vec::new(), 0i32, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            ',' if level == 0 => {
                out.push(s[from..i].trim());
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[from..].trim());
    out
}

/// A `color-mix()` operand: the colour and its percentage, written before or
/// after it.
fn operand(s: &str, depth: u8) -> Option<(Rgba, Option<f64>)> {
    let (mut level, mut words, mut from) = (0i32, Vec::new(), 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => level += 1,
            ')' => level -= 1,
            c if c.is_whitespace() && level == 0 => {
                words.push(&s[from..i]);
                from = i + c.len_utf8();
            }
            _ => {}
        }
    }
    words.push(&s[from..]);
    words.retain(|w| !w.is_empty());
    let percent = |w: &str| super::eval_calcs(w).trim().strip_suffix('%').and_then(|p| p.parse::<f64>().ok());
    let at = words.iter().position(|w| percent(w).is_some());
    let share = at.and_then(|i| percent(words.remove(i)));
    Some((parse_color_in(&words.join(" "), depth + 1)?, share))
}

/// `color-mix(in <space>, a p%, b q%)`, with premultiplied alpha.
pub(super) fn mix(args: &str, depth: u8) -> Option<Rgba> {
    let parts = parts(args);
    let [method, a, b] = parts.as_slice() else { return None };
    let mut method = method.strip_prefix("in")?.split_whitespace();
    let space = Space::named(method.next()?)?;
    let ((a, p), (b, q)) = (operand(a, depth)?, operand(b, depth)?);
    let (p, q) = match (p, q) {
        (Some(p), Some(q)) => (p, q),
        (Some(p), None) => (p, 100.0 - p),
        (None, Some(q)) => (100.0 - q, q),
        (None, None) => (50.0, 50.0),
    };
    let sum = p + q;
    if sum <= 0.0 || p < 0.0 || q < 0.0 {
        return None;
    }
    let (p, q) = (p / sum, q / sum);
    let (mut x, mut y) = (space.channels(a), space.channels(b));
    let (aa, ab) = (a[3] as f64 / 255.0, b[3] as f64 / 255.0);
    let alpha = aa * p + ab * q;
    if let Some(h) = space.hue() {
        // A grey has no hue of its own: it takes the other's. Else the
        // shorter way round.
        let grey = |c: Rgba| c[0] == c[1] && c[1] == c[2];
        if grey(a) {
            x[h] = y[h];
        } else if grey(b) {
            y[h] = x[h];
        }
        if y[h] - x[h] > 180.0 {
            x[h] += 360.0;
        } else if x[h] - y[h] > 180.0 {
            y[h] += 360.0;
        }
    }
    let channel = |i: usize| {
        if space.hue() == Some(i) {
            (x[i] * p + y[i] * q).rem_euclid(360.0)
        } else if alpha > 0.0 {
            (x[i] * aa * p + y[i] * ab * q) / alpha
        } else {
            0.0
        }
    };
    // Percentages under 100 % in all make the result that much see-through.
    Some(space.rgba([channel(0), channel(1), channel(2)], alpha * (sum / 100.0).min(1.0)))
}

/// `color(<space> r g b / alpha)`. Display-P3 colours outside sRGB are clipped.
pub(super) fn color(args: &str) -> Option<Rgba> {
    let (body, alpha) = match args.split_once('/') {
        Some((b, a)) => (b, super::parse_alpha(a.trim())?),
        None => (args, 255),
    };
    let body = super::eval_calcs(body);
    let words: Vec<&str> = body.split_whitespace().collect();
    let [space, r, g, b] = words.as_slice() else { return None };
    let value = |a: &&str| -> Option<f64> {
        match a.strip_suffix('%') {
            Some(p) => Some(p.parse::<f64>().ok()? / 100.0),
            None => super::eval_calcs(a).parse().ok(),
        }
    };
    let c = [value(r)?, value(g)?, value(b)?];
    let alpha = alpha as f64 / 255.0;
    let linear_rgb = match *space {
        "srgb" => return Some(Space::Srgb.rgba(c, alpha)),
        "srgb-linear" => c,
        "display-p3" => mul([[1.2249401, -0.2249404, 0.0], [-0.0420569, 1.0420571, 0.0], [-0.0196376, -0.0786361, 1.0982735]], c.map(linear)),
        _ => return None,
    };
    Some(Space::Srgb.rgba(linear_rgb.map(gamma), alpha))
}

/// A `background` of several layers (`linear-gradient(a, a), #110d12`): each
/// layer over the ones below it.
pub(super) fn layers(s: &str, depth: u8) -> Option<Rgba> {
    let layers = parts(s);
    if layers.len() < 2 {
        return None;
    }
    let mut result: Option<Rgba> = None;
    for layer in layers.iter().rev() {
        let end = match layer.find('(') {
            Some(open) if !layer.starts_with('#') => matching_paren(layer, open + 1)? + 1,
            _ => layer.find(char::is_whitespace).unwrap_or(layer.len()),
        };
        let top = parse_color_in(&layer[..end], depth + 1)?;
        result = Some(match result {
            None => top,
            Some(under) => {
                let a = top[3] as f64 / 255.0;
                let u = under[3] as f64 / 255.0;
                let out = a + u * (1.0 - a);
                let mix = |i: usize| if out > 0.0 { ((top[i] as f64 * a + under[i] as f64 * u * (1.0 - a)) / out).round() as u8 } else { 0 };
                [mix(0), mix(1), mix(2), (out * 255.0).round() as u8]
            }
        });
    }
    result
}

/// A gradient shown as one flat colour: the average of its stops.
pub(super) fn gradient(args: &str, depth: u8) -> Option<Rgba> {
    let colours: Vec<Rgba> = parts(args)
        .into_iter()
        .filter_map(|stop| {
            // (The colour, without the stop's position after it.)
            let end = match stop.find('(') {
                Some(open) => matching_paren(stop, open + 1)? + 1,
                None => stop.find(char::is_whitespace).unwrap_or(stop.len()),
            };
            parse_color_in(&stop[..end], depth + 1)
        })
        .collect();
    if colours.is_empty() {
        return None;
    }
    let n = colours.len() as u32;
    Some(std::array::from_fn(|i| ((colours.iter().map(|c| c[i] as u32).sum::<u32>() + n / 2) / n) as u8))
}
