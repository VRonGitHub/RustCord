//! Vencord / BetterDiscord theme translator.
//!
//! Discord themes are CSS, and most of what they change is a set of CSS custom
//! properties (`--background-primary`, `--text-normal`, …). RustCord has no
//! CSS engine, but it can read those variables, resolve `var()`, `calc()`,
//! `hsl()` and friends, and map the results onto its native palette. The
//! font a theme names is read too (`font-family`, `--font-primary`) and
//! looked up among the PC's fonts by the app, and so is the wallpaper
//! (`--background-image`, or a picture on the page's root), which the app
//! lays behind see-through panels. What a theme paints on Discord's own
//! elements through their class names is read too (see `surfaces`).
//! The layout sizes with a native RustCord equivalent (bars, panel gap, server
//! rail, window controls, DMs icon) are read too; other layout rules still warn.

use std::collections::{BTreeMap, HashMap, HashSet};

mod color;
mod surfaces;

pub type Rgba = [u8; 4];

/// (slot, human label, CSS variables in priority order). Discord's own
/// variables come first; after them, what ClearVision (`--main-color`,
/// `--normal-text`, …) and NotAnotherAnimeTheme (`--main-theme-color`) name
/// their colours, as most of their look is set through Discord's class
/// names; `--text-brand`, Discord's brand-coloured text, is the accent's last
/// resort (Translucence's accent is only there). The message and card slots
/// have no variable of Discord's: only a theme's rules for Discord's classes
/// set them.
pub const SLOTS: &[(&str, &str, &[&str])] = &[
    ("bg_primary", "Chat background", &["--background-primary", "--background-base-lower", "--bg-base-primary"]),
    ("bg_secondary", "Channel list", &["--background-secondary", "--background-base-lowest", "--bg-base-secondary"]),
    ("bg_secondary_alt", "User panel", &["--background-secondary-alt", "--bg-base-tertiary"]),
    ("bg_tertiary", "Server list", &["--background-tertiary", "--background-base-lowest", "--bg-base-tertiary"]),
    ("bg_floating", "Menus & popups", &["--background-floating", "--background-surface-high", "--bg-surface-overlay"]),
    ("bg_hover", "Hovered item", &["--background-modifier-hover", "--bg-mod-faint"]),
    ("bg_selected", "Selected item", &["--background-modifier-selected", "--bg-mod-strong"]),
    ("bg_message_hover", "Hovered message", &["--background-message-hover"]),
    ("bg_mentioned", "Mentioned message", &["--background-mentioned"]),
    ("bg_message", "Message", &[]),
    ("bg_card", "Embeds", &[]),
    ("input_bg", "Message box", &["--channeltextarea-background", "--input-background", "--bg-base-secondary"]),
    ("text_normal", "Text", &["--text-normal", "--text-default", "--normal-text"]),
    ("text_muted", "Muted text", &["--text-muted", "--muted-text"]),
    ("header_primary", "Headings", &["--header-primary", "--text-strong"]),
    ("header_secondary", "Subheadings", &["--header-secondary", "--text-subtle"]),
    ("interactive_normal", "Channel names", &["--interactive-normal", "--interactive-icon-default"]),
    ("interactive_hover", "Hovered channel", &["--interactive-hover", "--interactive-icon-hover"]),
    ("interactive_active", "Selected channel", &["--interactive-active", "--interactive-icon-active"]),
    ("interactive_muted", "Muted channel", &["--interactive-muted"]),
    ("text_link", "Links", &["--text-link", "--main-color"]),
    ("accent", "Accent", &["--brand-experiment", "--brand-500", "--bg-brand", "--brand-experiment-500", "--main-color", "--main-theme-color", "--text-brand"]),
    ("danger", "Danger", &["--status-danger", "--text-danger", "--red-400", "--danger-color"]),
];

#[derive(Clone, Debug, Default)]
pub struct Palette(pub BTreeMap<&'static str, Rgba>);

impl Palette {
    pub fn get(&self, slot: &str) -> Option<Rgba> {
        self.0.get(slot).copied()
    }
}

#[derive(Clone, Debug)]
pub struct Mapped {
    pub slot: &'static str,
    pub label: &'static str,
    pub variable: String,
    pub color: Rgba,
}

#[derive(Clone, Debug, Default)]
pub struct Translation {
    pub palette: Palette,
    pub mapped: Vec<Mapped>,
    pub variables_found: usize,
    pub warnings: Vec<String>,
    /// Sizes that only Discord's page rules use: not applied, and no failure.
    pub unused_sizes: Vec<String>,
    pub fonts: Fonts,
    /// Sizes the theme asks for that RustCord maps onto its own layout.
    pub layout: Layout,
    /// The picture the theme lays behind everything (an https:// link).
    pub wallpaper: Option<String>,
    /// The theme puts its wallpaper on the page's root and lays its own
    /// see-through surfaces over it (Translucence, NotAnotherAnimeTheme):
    /// the server list's, channel list's and chat's slots are what each
    /// shows over the wallpaper, alpha kept, and the user panel's, message
    /// box's, messages', menus' and embeds' lie on one of those. False: the
    /// surfaces' alpha means nothing (RustCord makes them see-through itself).
    pub see_through: bool,
    /// What the theme's `backdrop-filter` does to the wallpaper behind its
    /// panels.
    pub backdrop: Backdrop,
}

/// A size a theme gives for an icon or background: a percentage of its tile
/// (`Factor`, 0.9 = 90%) or CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IconSize {
    Factor(f32),
    Px(f32),
}

/// The panels of RustCord a theme's rules can shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Guilds,
    Sidebar,
    Chat,
    UserPanel,
    Composer,
    /// Buttons and inputs drawn by the toolkit (`border-radius` only).
    Button,
    /// Menus, pop-ups and tooltips (`border-radius` only).
    Menu,
}

impl Region {
    pub const ALL: [Region; 7] = [Region::Guilds, Region::Sidebar, Region::Chat, Region::UserPanel, Region::Composer, Region::Button, Region::Menu];

    /// Whether only the corner radius of the region is translated.
    pub fn radius_only(self) -> bool {
        matches!(self, Region::Button | Region::Menu)
    }

    pub fn label(self) -> &'static str {
        match self {
            Region::Guilds => "Server list",
            Region::Sidebar => "Channel list",
            Region::Chat => "Chat",
            Region::UserPanel => "User panel",
            Region::Composer => "Message box",
            Region::Button => "Buttons",
            Region::Menu => "Menus and pop-ups",
        }
    }
}

/// What a theme's rules for one region set: the corner radius (CSS
/// `border-radius`, top-left value) and the margin around it as `[top, right,
/// bottom, left]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Box4 {
    pub radius: Option<f32>,
    pub margin: Option<[f32; 4]>,
    /// CSS `padding`, `[top, right, bottom, left]`: room kept inside the card.
    pub padding: Option<[f32; 4]>,
}

/// One layout measurement translated from a theme, shown in the Settings
/// theme report.
#[derive(Clone, Debug, PartialEq)]
pub struct LayoutToken {
    pub label: &'static str,
    pub variable: &'static str,
    pub value: String,
}

/// Native measurements a CSS theme can change. Defaults are RustCord's own
/// layout (Discord's visual refresh), so a theme that sets none changes
/// nothing.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// `--custom-app-top-bar-height` / `--top-bar-height`.
    pub title_bar_height: f32,
    /// `--custom-channel-textarea-text-area-height` / `--chatbar-height`.
    pub composer_height: f32,
    /// `--gap`: space between panels and inset of the floating user panel.
    pub panel_gap: f32,
    /// `--custom-guild-list-width`.
    pub guild_bar_width: f32,
    /// `--custom-channel-header-height`: the chat's header bar.
    pub header_height: f32,
    /// `--custom-member-list-width` / `--members-width`: the member list.
    pub members_width: f32,
    /// `--custom-guild-list-padding` (top and bottom of the server rail).
    pub guild_list_padding: f32,
    /// `--window-control-size`: the caption glyph's box.
    pub window_control_size: f32,
    /// Width of each title-bar window button.
    pub window_button_width: f32,
    /// `--window-controls-padding`: inset from the window's right edge.
    pub window_controls_padding: f32,
    /// `--dms-icon-svg-size`: logo size inside the Home tile.
    pub dms_icon_size: IconSize,
    /// What the theme's own rules for each [`Region`] set.
    pub boxes: [Box4; 7],
    /// Translated measurements, in display order.
    pub applied: Vec<LayoutToken>,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            title_bar_height: 32.0,
            composer_height: 56.0,
            panel_gap: 0.0,
            guild_bar_width: 72.0,
            header_height: 48.0,
            members_width: 264.0,
            guild_list_padding: 0.0,
            window_control_size: 10.0,
            window_button_width: 46.0,
            window_controls_padding: 0.0,
            dms_icon_size: IconSize::Factor(0.6),
            boxes: [Box4::default(); 7],
            applied: Vec::new(),
        }
    }
}

impl Layout {
    /// Inset of the floating user panel from the window's bottom and left/right
    /// edges: RustCord's usual 8 px inside the cards, which a theme's `--gap`
    /// moves in from the window.
    pub fn panel_inset(&self) -> f32 {
        self.panel_gap + 8.0
    }

    /// The corner radius of a region's card: the theme's, else `fallback`.
    pub fn radius(&self, r: Region, fallback: f32) -> f32 {
        self.boxes[r as usize].radius.unwrap_or(fallback)
    }

    /// The margin around a region as `[top, right, bottom, left]`: the
    /// theme's own rule, else what `--gap` gives it (the server list and the
    /// panels beside it each leave a gap right and below).
    pub fn margin(&self, r: Region) -> [f32; 4] {
        let g = self.panel_gap;
        self.boxes[r as usize].margin.unwrap_or(match r {
            Region::Guilds => [0.0, g, g, g],
            _ => [0.0, g, g, 0.0],
        })
    }

    /// The padding inside a region's card as `[top, right, bottom, left]`.
    pub fn padding(&self, r: Region) -> [f32; 4] {
        self.boxes[r as usize].padding.unwrap_or([0.0; 4])
    }

    /// The Home tile logo's size in points for a tile `tile` points wide.
    pub fn dms_icon_size(&self, tile: f32) -> f32 {
        match self.dms_icon_size {
            IconSize::Factor(f) => tile * f,
            IconSize::Px(px) => px,
        }
        .clamp(8.0, tile)
    }

    /// Read the supported layout variables from `vars` and return the
    /// measurements plus the variable names that were consumed (so they are
    /// not also reported as untranslatable layout).
    fn from_vars(vars: &HashMap<String, String>) -> (Self, Vec<&'static str>) {
        let mut layout = Layout::default();
        let mut consumed: Vec<&'static str> = Vec::new();
        let present = |name: &str| vars.contains_key(name);
        let resolved = |name: &str| vars.get(name).map(|raw| resolve(raw, vars, 0).trim().to_string());
        let mark = |consumed: &mut Vec<&'static str>, name: &'static str| {
            if !consumed.contains(&name) {
                consumed.push(name);
            }
        };

        // Title bar height: derived variable first, then its source.
        let title_vars = ["--custom-app-top-bar-height", "--top-bar-height"];
        let mut title = None;
        for name in title_vars {
            if title.is_none() && present(name) {
                if let Some(v) = resolved(name).as_deref().and_then(parse_px) {
                    title = Some((name, v.clamp(24.0, 48.0)));
                }
            }
        }
        if let Some((var, v)) = title {
            for name in title_vars {
                if present(name) {
                    mark(&mut consumed, name);
                }
            }
            layout.title_bar_height = v;
            layout.applied.push(LayoutToken { label: "Title bar height", variable: var, value: fmt_px(v) });
        }

        // Composer row height: derived variable first, then its source.
        let composer_vars = ["--custom-channel-textarea-text-area-height", "--chatbar-height"];
        let mut composer = None;
        for name in composer_vars {
            if composer.is_none() && present(name) {
                if let Some(v) = resolved(name).as_deref().and_then(parse_px) {
                    composer = Some((name, v.clamp(40.0, 96.0)));
                }
            }
        }
        if let Some((var, v)) = composer {
            for name in composer_vars {
                if present(name) {
                    mark(&mut consumed, name);
                }
            }
            layout.composer_height = v;
            layout.applied.push(LayoutToken { label: "Composer height", variable: var, value: fmt_px(v) });
        }

        if present("--gap") {
            if let Some(v) = resolved("--gap").as_deref().and_then(parse_px) {
                let v = v.clamp(0.0, 24.0);
                layout.panel_gap = v;
                mark(&mut consumed, "--gap");
                layout.applied.push(LayoutToken { label: "Space between panels", variable: "--gap", value: fmt_px(v) });
            }
        }

        if present("--custom-guild-list-width") {
            mark(&mut consumed, "--custom-guild-list-width");
            let parsed = resolved("--custom-guild-list-width").as_deref().and_then(parse_px);
            let (v, value) = match parsed {
                Some(v) => {
                    let v = v.clamp(56.0, 96.0);
                    (v, fmt_px(v))
                }
                // midnight/system24 refer to Discord's --guildbar-avatar-size,
                // which themes don't ship, so their calc() is incomplete here.
                None => (72.0, "72 px (fallback)".to_string()),
            };
            layout.guild_bar_width = v;
            layout.applied.push(LayoutToken { label: "Server rail width", variable: "--custom-guild-list-width", value });
        }

        // Discord's header: its own variable first. Built from a Discord size the
        // theme doesn't ship (midnight's `calc(var(--guildbar-avatar-size) + …)`),
        // it is Discord's own 48 px.
        {
            let name = "--custom-channel-header-height";
            if present(name) {
                mark(&mut consumed, name);
                if let Some(v) = resolved(name).as_deref().and_then(parse_px) {
                    layout.header_height = v.clamp(36.0, 72.0);
                    layout.applied.push(LayoutToken { label: "Chat header height", variable: name, value: fmt_px(layout.header_height) });
                } else if undefined_var(vars.get(name).map_or("", String::as_str), vars, 0, &mut MAX_SUBSTITUTIONS.clone()) {
                    layout.applied.push(LayoutToken { label: "Chat header height", variable: name, value: "48 px (Discord's own)".to_string() });
                }
            }
        }

        for name in ["--custom-member-list-width", "--members-width"] {
            if layout.members_width == 264.0 && present(name) {
                if let Some(v) = resolved(name).as_deref().and_then(parse_px) {
                    layout.members_width = v.clamp(200.0, 400.0);
                    layout.applied.push(LayoutToken { label: "Member list width", variable: name, value: fmt_px(layout.members_width) });
                    for n in ["--custom-member-list-width", "--members-width"] {
                        if present(n) {
                            mark(&mut consumed, n);
                        }
                    }
                }
            }
        }

        if present("--custom-guild-list-padding") {
            if let Some(v) = resolved("--custom-guild-list-padding").as_deref().and_then(parse_px) {
                let v = v.clamp(0.0, 32.0);
                layout.guild_list_padding = v;
                mark(&mut consumed, "--custom-guild-list-padding");
                layout.applied.push(LayoutToken { label: "Server rail padding", variable: "--custom-guild-list-padding", value: fmt_px(v) });
            }
        }

        if present("--window-control-size") {
            if let Some(v) = resolved("--window-control-size").as_deref().and_then(parse_px) {
                let size = v.clamp(8.0, 18.0);
                layout.window_control_size = size;
                layout.window_button_width = (size * 2.0).clamp(24.0, 46.0);
                mark(&mut consumed, "--window-control-size");
                layout.applied.push(LayoutToken { label: "Window control size", variable: "--window-control-size", value: fmt_px(size) });
            }
        }

        if present("--window-controls-padding") {
            if let Some(v) = resolved("--window-controls-padding").as_deref().and_then(parse_px) {
                let v = v.clamp(0.0, 16.0);
                layout.window_controls_padding = v;
                mark(&mut consumed, "--window-controls-padding");
                layout.applied.push(LayoutToken { label: "Window controls padding", variable: "--window-controls-padding", value: fmt_px(v) });
            }
        }

        if present("--dms-icon-svg-size") {
            if let Some(v) = resolved("--dms-icon-svg-size").as_deref().and_then(parse_icon_size) {
                layout.dms_icon_size = v;
                mark(&mut consumed, "--dms-icon-svg-size");
                layout.applied.push(LayoutToken { label: "Direct Messages icon size", variable: "--dms-icon-svg-size", value: fmt_icon_size(v) });
            }
        }

        (layout, consumed)
    }
}

fn parse_px(value: &str) -> Option<f32> {
    let mut s = value.trim().to_ascii_lowercase();
    if s.is_empty() || s.len() > 256 {
        return None;
    }
    if s.contains("calc(") {
        s = eval_calcs(&s);
    }
    let s = s.trim();
    let number = if let Some(px) = s.strip_suffix("px") {
        px.trim()
    } else if s.ends_with('%') || s.ends_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    } else {
        s
    };
    let v: f64 = number.parse().ok()?;
    if !v.is_finite() {
        return None;
    }
    Some(v as f32)
}

fn parse_icon_size(value: &str) -> Option<IconSize> {
    let mut s = value.trim().to_ascii_lowercase();
    if s.contains("calc(") {
        s = eval_calcs(&s);
    }
    let s = s.trim();
    if let Some(pct) = s.strip_suffix('%') {
        let v: f64 = pct.trim().parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        Some(IconSize::Factor(((v / 100.0) as f32).clamp(0.35, 1.0)))
    } else {
        Some(IconSize::Px(parse_px(s)?.clamp(8.0, 48.0)))
    }
}

fn fmt_px(v: f32) -> String {
    if (v - v.round()).abs() < 0.05 {
        format!("{} px", v.round() as i32)
    } else {
        format!("{v:.2} px")
    }
}

fn fmt_icon_size(v: IconSize) -> String {
    match v {
        IconSize::Factor(f) => format!("{}%", (f * 100.0).round() as i32),
        IconSize::Px(px) => fmt_px(px),
    }
}

/// A `backdrop-filter`'s share RustCord can copy: the wallpaper behind the
/// panels never moves, so the filter is applied to the picture once, when
/// it loads, instead of every frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    /// `blur()`: the Gaussian's standard deviation, in CSS pixels.
    pub blur: f32,
    /// `saturate()` and `brightness()`, 1 = unchanged.
    pub saturate: f32,
    pub brightness: f32,
}

impl Default for Backdrop {
    fn default() -> Self {
        Self { blur: 0.0, saturate: 1.0, brightness: 1.0 }
    }
}

impl Backdrop {
    /// Leaves the picture as it is.
    pub fn is_plain(&self) -> bool {
        *self == Self::default()
    }
}

/// What a BetterDiscord theme's opening comment says about it (`@name`,
/// `@author`, `@description`, `@version`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub name: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
}

/// How far into a file its header is looked for, and how long one of its
/// values may be.
const META_BYTES: usize = 8192;
const META_VALUE_CHARS: usize = 300;

/// The theme's header, from the comment the file opens with. Empty for a file
/// without one (QuickCSS, most Vencord themes).
pub fn meta(css: &str) -> Meta {
    let mut m = Meta::default();
    let head = css.trim_start_matches('\u{feff}').trim_start();
    let Some(body) = head.strip_prefix("/*") else { return m };
    let mut cut = body.find("*/").unwrap_or(body.len()).min(META_BYTES);
    while !body.is_char_boundary(cut) {
        cut -= 1;
    }
    for line in body[..cut].lines() {
        let Some(rest) = line.trim().trim_start_matches('*').trim().strip_prefix('@') else { continue };
        let (key, value) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let value: String = value.trim().chars().take(META_VALUE_CHARS).collect();
        if value.is_empty() {
            continue;
        }
        let slot = match key {
            "name" => &mut m.name,
            "author" => &mut m.author,
            "description" => &mut m.description,
            "version" => &mut m.version,
            _ => continue,
        };
        slot.get_or_insert(value);
    }
    m
}

/// The theme's wallpaper: `--background-image: url(https://…)`, as
/// ClearVision and the "glass" themes name it. Only https:// pictures.
fn wallpaper(vars: &HashMap<String, String>) -> Option<String> {
    https_url(&resolve(vars.get("--background-image")?, vars, 0))
}

/// The https:// link of the first `url()` in a CSS value.
fn https_url(value: &str) -> Option<String> {
    let start = value.find("url(")? + 4;
    let end = matching_paren(&value, start)?;
    let url = value[start..end].trim().trim_matches(['"', '\'']).trim();
    (url.starts_with("https://") && url.len() <= 2048 && !url.contains(char::is_whitespace)).then(|| url.to_string())
}

/// URLs from `@import` rules, for the client to fetch and prepend.
pub fn extract_imports(css: &str) -> Vec<String> {
    let css = strip_comments(css);
    let mut out = Vec::new();
    for part in css.split("@import").skip(1) {
        let part = part.trim_start();
        let rest = part.strip_prefix("url(").unwrap_or(part).trim_start();
        let quote = rest.chars().next();
        let url: String = match quote {
            Some(q @ ('"' | '\'')) => rest[1..].chars().take_while(|c| *c != q).collect(),
            _ => rest.chars().take_while(|c| !matches!(c, ')' | ';' | ' ')).collect(),
        };
        // https only: a plain-http theme could be swapped by anyone on the network.
        if url.starts_with("https://") {
            out.push(url);
        }
    }
    out
}

/// [`translate_for`] RustCord's default base theme, Dark.
pub fn translate(css: &str) -> Translation {
    translate_for(css, "dark")
}

/// The theme's colours over `base`, RustCord's base theme ("dark", "ash",
/// "onyx" or "light"): where a theme gives each of Discord's themes colours
/// of their own, the base's are used.
pub fn translate_for(css: &str, base: &str) -> Translation {
    let css = strip_comments(css);
    let class = base_class(base);
    let mut vars = collect_vars(&css, class);
    let variables_found = vars.len();
    // Discord's own `:root` sets it (Accessibility → Saturation), and themes
    // scale their colours' saturation by it without a fallback.
    vars.entry("--saturation-factor".into()).or_insert_with(|| "1".into());
    let (layout, consumed) = Layout::from_vars(&vars);
    let mut t = Translation { variables_found, fonts: collect_fonts(&css, &vars), wallpaper: wallpaper(&vars), layout, ..Default::default() };

    for (slot, label, candidates) in SLOTS {
        for var in *candidates {
            let Some(raw) = vars.get(*var) else { continue };
            let resolved = resolve(raw, &vars, 0);
            match parse_color(&resolved) {
                Some(color) => {
                    t.palette.0.insert(slot, color);
                    t.mapped.push(Mapped { slot, label, variable: var.to_string(), color });
                    break;
                }
                None if keeps_discords(raw, &resolved, &vars) => {}
                None => t.warnings.push(format!("{var}: couldn't read \"{}\" as a color", raw.trim())),
            }
        }
    }
    surfaces::translate(&css, class, &vars, &mut t);
    t.unused_sizes = unused_sizes(&vars, &consumed);
    t
}

/// Whether `value` uses a variable nothing defines (and gives no fallback):
/// one of Discord's own that isn't in the theme, so the colour it would make
/// is Discord's, which the base theme already has.
fn undefined_var(value: &str, vars: &HashMap<String, String>, depth: u8, budget: &mut u32) -> bool {
    // (`Var(` is one too, and ASCII lower-casing keeps every index.)
    let lower = value.to_ascii_lowercase();
    lower.match_indices("var(").any(|(at, _)| {
        if depth > 12 || *budget == 0 {
            return false;
        }
        *budget -= 1;
        let Some(end) = matching_paren(value, at + 4) else { return false };
        let inner = &value[at + 4..end];
        let (name, fallback) = inner.split_once(',').map_or((inner, None), |(n, f)| (n, Some(f)));
        match vars.get(name.trim()) {
            Some(v) => undefined_var(v, vars, depth + 1, budget),
            // `var(--a, var(--b))` is as undefined as its fallback.
            None => fallback.map_or(true, |f| undefined_var(f, vars, depth + 1, budget)),
        }
    })
}

/// Whether an unreadable colour is no failure: the page would show Discord's
/// own there, which the base theme already has.
fn keeps_discords(raw: &str, resolved: &str, vars: &HashMap<String, String>) -> bool {
    no_colour(resolved) || not_css(resolved) || not_css(raw) || undefined_var(raw, vars, 0, &mut MAX_SUBSTITUTIONS.clone())
}

/// Values that name no colour: a browser drops the declaration and shows
/// Discord's own.
fn no_colour(resolved: &str) -> bool {
    let value = resolved.trim().to_ascii_lowercase();
    // Channel numbers meant for `rgb()`, used on their own.
    let bare = value.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()).collect::<Vec<_>>();
    matches!(value.as_str(), "" | "none" | "inherit" | "initial" | "unset" | "revert" | "revert-layer" | "currentcolor")
        || value.contains("currentcolor")
        || (!bare.is_empty() && bare.iter().all(|w| w.parse::<f64>().is_ok()))
        || value.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).any(|w| w == "default")
        // A picture (the slot is a `background` shorthand), or a relative colour
        // whose origin is no colour: invalid in a browser too.
        || value.contains("url(")
        || (value.contains("(from ") && parse_color(&value).is_none())
}

/// Text no browser reads as a colour either (a typo, another tool's
/// placeholder, a system colour), so the declaration is dropped and Discord's
/// own colour shows: `transperent`, `@bg1`, `$surface`, `--name` without
/// `var()`, `#` or `##fff`, `rgba(#abc)`, `hsl(hueAmount ...)`, `calc(` with a
/// comma, unbalanced brackets, `var--x`, `Highlight`.
fn not_css(value: &str) -> bool {
    const FUNCS: [&str; 4] = ["rgb(", "rgba(", "hsl(", "hsla("];
    const WORDS: [&str; 22] = ["none", "from", "calc", "deg", "turn", "rad", "grad", "var", "min", "max", "clamp", "e", "pi", "infinity", "nan", "in", "srgb", "hsl", "rgb", "hwb", "lab", "lch"];
    let v = value.trim();
    let first = v.chars().next();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if matches!(first, Some('@' | '$')) || v.starts_with("--") || v.contains("var--") || v.to_ascii_lowercase().contains("key(") {
        return true;
    }
    if v.starts_with('#') && !(v.len() >= 4 && v[1..].chars().take_while(|c| c.is_ascii_hexdigit()).count() == v.len() - 1 && matches!(v.len() - 1, 3 | 4 | 6 | 8)) && !v.contains(char::is_whitespace) {
        return true;
    }
    if !v.is_empty() && v.chars().all(word) && v.chars().any(|c| c.is_ascii_alphabetic()) && !v.starts_with(char::is_numeric) && parse_color(v).is_none() {
        // One word that is no colour (a typo, a system colour...).
        return true;
    }
    if v.matches('(').count() != v.matches(')').count() {
        return true;
    }
    if let Some(i) = v.find("calc(") {
        let mut depth = 0;
        for c in v[i + 4..].chars() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                ',' if depth == 1 => return true,
                _ => {}
            }
        }
    }
    for f in FUNCS {
        let mut rest = v;
        while let Some(i) = rest.find(f) {
            let inner = rest[i + f.len()..].trim_start();
            if inner.starts_with('#') || FUNCS.iter().any(|g| inner.starts_with(g)) || inner.starts_with("color(") {
                return true;
            }
            // Placeholders such as `hueAmount` where a number belongs.
            let end = matching_paren(rest, i + f.len()).unwrap_or(rest.len());
            let args = &rest[i + f.len()..end.min(rest.len())];
            if args.split(|c: char| !(c.is_ascii_alphabetic())).any(|w| w.len() > 1 && !w.is_empty() && !WORDS.contains(&w)) {
                return true;
            }
            rest = &rest[i + f.len()..];
        }
    }
    false
}

/// A theme's own settings for sizes (`--app-margin: 24px`,
/// `--message-radius: 18px`) that RustCord has no native equivalent for: they
/// feed the theme's rules for Discord's page. Variables consumed by [`Layout`]
/// are left out.
fn unused_sizes(vars: &HashMap<String, String>, consumed: &[&'static str]) -> Vec<String> {
    const WORDS: [&str; 5] = ["margin", "radius", "padding", "spacing", "gap"];
    const ENDS: [&str; 3] = ["-width", "-height", "-size"];
    let consumed: HashSet<&str> = consumed.iter().copied().collect();
    let mut found: Vec<String> = vars
        .iter()
        .filter(|(name, _)| !consumed.contains(name.as_str()))
        .filter(|(name, _)| WORDS.iter().any(|w| name.contains(w)) || ENDS.iter().any(|e| name.ends_with(e)))
        .map(|(name, value)| (name, resolve(value, vars, 0)))
        .filter(|(_, value)| !no_colour(value) && parse_color(value).is_none())
        // (A size built from a Discord variable the theme doesn't define is
        // Discord's own size: nothing to apply, nothing to list.)
        .filter(|(name, _)| !undefined_var(&vars[name.as_str()], vars, 0, &mut MAX_SUBSTITUTIONS.clone()))
        .map(|(name, value)| format!("{name}: {}", value.trim()))
        .collect();
    found.sort();
    found
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn is_root_like(selector: &str) -> bool {
    let s = selector.to_ascii_lowercase();
    let dark_or_global = [":root", "html", "body", ".theme-dark", ".theme-darker", ".theme-midnight", ".visual-refresh"]
        .iter()
        .any(|k| s.contains(k));
    let light_only = s.contains(".theme-light") && !s.contains(".theme-dark");
    dark_or_global && !light_only
}

/// Calls `f(selector, declarations)` for every innermost rule block, in
/// order (the rules inside `@media` and the like included).
fn each_rule<'a>(css: &'a str, mut f: impl FnMut(&'a str, &'a str)) {
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut selector_start = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => {
                // Find matching '}' for an innermost block (no nested '{').
                let body_start = i + 1;
                let mut j = body_start;
                while j < bytes.len() && bytes[j] != b'}' && bytes[j] != b'{' {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'}' {
                    f(&css[selector_start..i], &css[body_start..j]);
                    i = j + 1;
                    selector_start = i;
                    continue;
                }
                // A block containing nested blocks (@media etc): descend.
                selector_start = i + 1;
            }
            b'}' => selector_start = i + 1,
            _ => {}
        }
        i += 1;
    }
}

/// A rule's declarations: (property, value without `!important`).
fn declarations(body: &str) -> impl Iterator<Item = (&str, &str)> {
    declarations_flagged(body).map(|(name, value, _)| (name, value))
}

/// [`declarations`], each with whether it is `!important`.
fn declarations_flagged(body: &str) -> impl Iterator<Item = (&str, &str, bool)> {
    body.split(';').filter_map(|decl| decl.split_once(':')).map(|(name, value)| {
        let (value, important) = split_important(value.trim());
        (name.trim(), value, important)
    })
}

/// `value` without its `!important` (`! important` and a lone `!` count: a
/// browser reads the first, and a theme's placeholder leaves the second).
fn split_important(value: &str) -> (&str, bool) {
    let value = value.trim_end();
    let lower = value.to_ascii_lowercase();
    if let Some(at) = lower.strip_suffix("important").and_then(|r| r.trim_end().strip_suffix('!')).map(str::len) {
        return (value[..at].trim_end(), true);
    }
    match value.strip_suffix('!') {
        Some(v) => (v.trim_end(), false),
        None => (value, false),
    }
}

/// The class Discord's web client gives the page for a RustCord base theme
/// (see `style::PRESETS`: Discord's Dark is `.theme-darker`).
fn base_class(base: &str) -> &'static str {
    match base {
        "ash" => "theme-dark",
        "onyx" => "theme-midnight",
        "light" => "theme-light",
        _ => "theme-darker",
    }
}

/// Whether a rule is for the page under the base theme whose class is
/// `class`: one of its selector's alternatives ends on that class (the
/// last one counts: `.theme-dark .theme-light` is a light island in a dark
/// page), or names no theme class and is the page's root.
fn for_base(selector: &str, class: &str) -> bool {
    let s = selector.to_ascii_lowercase().replace(":is(", ",").replace(":where(", ",").replace(')', ",");
    s.split(',').any(|alt| match alt.rfind(".theme-") {
        Some(i) => {
            let name = &alt[i + 1..];
            let end = name.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(name.len());
            &name[..end] == class
        }
        None => [":root", "html", "body", ".visual-refresh"].iter().any(|k| alt.contains(k)),
    })
}

/// Custom properties declared in root-like rule blocks. Later wins. Every
/// dark rule counts (a theme made for one dark theme colours them all), and
/// then the rules for the base theme, whose class is `class`, are laid over
/// them in their order, so QuickCSS's `:root` still comes last.
fn collect_vars(css: &str, class: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    let mut take = |body: &str| {
        for (name, value) in declarations(body).filter(|(name, _)| name.starts_with("--")) {
            vars.insert(name.to_string(), value.to_string());
        }
    };
    each_rule(css, |selector, body| {
        if is_root_like(selector) {
            take(body);
        }
    });
    each_rule(css, |selector, body| {
        if for_base(selector, class) {
            take(body);
        }
    });
    vars
}

/// The fonts a theme asks for, as `font-family` lists in CSS order, before
/// anything is looked up. Empty: RustCord's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fonts {
    /// The text font.
    pub text: Vec<String>,
    /// Code blocks and `inline code` (`--font-code`).
    pub code: Vec<String>,
}

/// The theme's fonts. `* { font-family }` sets every element's font and
/// wins; then `--font-primary` (`--font-display` without it), the one
/// Discord's own rules use; a `font-family` on `html`, `body` or `:root` comes
/// last, as Discord's rules set most elements' font over it.
fn collect_fonts(css: &str, vars: &HashMap<String, String>) -> Fonts {
    let (mut every, mut root) = (None, None);
    each_rule(css, |selector, body| {
        let every_element = selector.split(',').map(str::trim).any(|s| s == "*" || s.ends_with(" *"));
        if !every_element && !is_root_like(selector) {
            return;
        }
        for (_, value) in declarations(body).filter(|(name, _)| name.eq_ignore_ascii_case("font-family")) {
            *(if every_element { &mut every } else { &mut root }) = Some(value.to_string());
        }
    });
    let var = |names: &[&str]| names.iter().find_map(|n| vars.get(*n)).cloned();
    let list = |value: Option<String>| value.map(|v| families(&resolve(&v, vars, 0))).unwrap_or_default();
    Fonts { text: list(every.or_else(|| var(&["--font-primary", "--font-display"])).or(root)), code: list(var(&["--font-code"])) }
}

/// `"Fira Sans", Arial, sans-serif` → its families, unquoted. At most 16,
/// each at most 64 bytes long (a font's name, not a paragraph).
fn families(list: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |name: &str| {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() && name.len() <= 64 && out.len() < 16 {
            out.push(name);
        }
    };
    let (mut current, mut quote) = (String::new(), None);
    for c in list.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => quote = Some(c),
            (None, ',') => {
                push(&current);
                current.clear();
            }
            (None, c) => current.push(c),
        }
    }
    push(&current);
    out
}

/// Index of the ')' matching the '(' just before `start`.
fn matching_paren(s: &str, start: usize) -> Option<usize> {
    let mut depth = 1;
    for (i, c) in s[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(start + i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A resolved value longer than this is cut off: a theme whose variables
/// expand into each other many times over can't eat the memory.
const MAX_RESOLVED: usize = 4096;

/// Most `var()`s one value may substitute, counting those inside the
/// variables it uses: variables that fan out into each other (ten uses of the
/// next, twelve deep) would otherwise take hours while staying short.
const MAX_SUBSTITUTIONS: u32 = 2000;

/// Substitute `var(--x, fallback)` recursively. A variable that (through
/// others) refers to itself, nesting deeper than 12, or a value that needs
/// more than [`MAX_SUBSTITUTIONS`] resolves to nothing, as in a browser: a
/// theme can't make this loop or grow without end.
fn resolve(value: &str, vars: &HashMap<String, String>, depth: u8) -> String {
    let mut budget = MAX_SUBSTITUTIONS;
    resolve_in(value, vars, depth, &mut Vec::new(), &mut budget)
}

fn resolve_in<'a>(value: &str, vars: &'a HashMap<String, String>, depth: u8, stack: &mut Vec<&'a str>, budget: &mut u32) -> String {
    if depth > 12 {
        return String::new();
    }
    let mut out = value.to_string();
    // (CSS function names don't care about case: `Var(--x)`.)
    while let Some(pos) = out.to_ascii_lowercase().find("var(") {
        if out.len() > MAX_RESOLVED || *budget == 0 {
            return String::new();
        }
        *budget -= 1;
        let inner_start = pos + 4;
        let Some(end) = matching_paren(&out, inner_start) else { break };
        let inner = &out[inner_start..end];
        // Split at the first top-level comma.
        let mut level = 0;
        let mut split = None;
        for (i, c) in inner.char_indices() {
            match c {
                '(' => level += 1,
                ')' => level -= 1,
                ',' if level == 0 => {
                    split = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let (name, fallback) = match split {
            Some(i) => (inner[..i].trim(), Some(inner[i + 1..].trim())),
            None => (inner.trim(), None),
        };
        let replacement = match vars.get_key_value(name) {
            Some(_) if stack.iter().any(|s| *s == name) => String::new(),
            Some((key, v)) => {
                stack.push(key.as_str());
                let r = resolve_in(v, vars, depth + 1, stack, budget);
                stack.pop();
                r
            }
            None => fallback.map(|f| resolve_in(f, vars, depth + 1, stack, budget)).unwrap_or_default(),
        };
        // The tokens stay apart, as in a browser: `var(--a)100%` is two.
        let glued = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '%' || c == '.' || c == '#');
        let before = if glued(out[..pos].chars().next_back()) { " " } else { "" };
        let after = if glued(out[end + 1..].chars().next()) { " " } else { "" };
        out.replace_range(pos..=end, &format!("{before}{replacement}{after}"));
    }
    out
}

/// Evaluate every `calc(...)` in `s` to a plain number (keeping `%`/`deg`).
fn eval_calcs(s: &str) -> String {
    let mut out = s.to_string();
    // `clamp(min, value, max)`, `min()` and `max()` of plain numbers.
    for func in ["clamp(", "min(", "max("] {
        while let Some(pos) = out.find(func) {
            let Some(end) = matching_paren(&out, pos + func.len()) else { break };
            let args: Vec<(f64, &str)> = out[pos + func.len()..end].split(',').filter_map(|a| Calc::new(a.trim()).eval()).collect();
            let want = if func == "clamp(" { 3 } else { 2 };
            let picked = (args.len() == want).then(|| match func {
                "clamp(" => (args[1].0.max(args[0].0).min(args[2].0), args[1].1),
                "min(" => args.iter().fold((f64::INFINITY, args[0].1), |a, b| if b.0 < a.0 { *b } else { a }),
                _ => args.iter().fold((f64::NEG_INFINITY, args[0].1), |a, b| if b.0 > a.0 { *b } else { a }),
            });
            let replacement = match picked {
                Some((v, unit)) => format!("{v}{unit}"),
                None => break,
            };
            out.replace_range(pos..=end, &replacement);
        }
    }
    while let Some(pos) = out.find("calc(") {
        let Some(end) = matching_paren(&out, pos + 5) else { break };
        let inner = out[pos + 5..end].to_string();
        let replacement = match Calc::new(&inner).eval() {
            Some((v, unit)) => format!("{v}{unit}"),
            None => inner,
        };
        // The tokens stay apart, as in a browser: `var(--a)100%` is two.
        let glued = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '%' || c == '.' || c == '#');
        let before = if glued(out[..pos].chars().next_back()) { " " } else { "" };
        let after = if glued(out[end + 1..].chars().next()) { " " } else { "" };
        out.replace_range(pos..=end, &format!("{before}{replacement}{after}"));
    }
    out
}

struct Calc<'a> {
    s: &'a [u8],
    i: usize,
    /// How many parentheses deep the parser is (it recurses per level).
    depth: u8,
}

impl<'a> Calc<'a> {
    fn new(s: &'a str) -> Self {
        Self { s: s.as_bytes(), i: 0, depth: 0 }
    }

    fn eval(mut self) -> Option<(f64, &'static str)> {
        let v = self.expr()?;
        self.ws();
        (self.i == self.s.len()).then_some(v)
    }

    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn expr(&mut self) -> Option<(f64, &'static str)> {
        let (mut v, mut unit) = self.term()?;
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.i) else { return Some((v, unit)) };
            if op != b'+' && op != b'-' {
                return Some((v, unit));
            }
            self.i += 1;
            let (r, u) = self.term()?;
            v = if op == b'+' { v + r } else { v - r };
            if unit.is_empty() {
                unit = u;
            }
        }
    }

    fn term(&mut self) -> Option<(f64, &'static str)> {
        let (mut v, mut unit) = self.factor()?;
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.i) else { return Some((v, unit)) };
            if op != b'*' && op != b'/' {
                return Some((v, unit));
            }
            self.i += 1;
            let (r, u) = self.factor()?;
            v = if op == b'*' { v * r } else if r != 0.0 { v / r } else { return None };
            if unit.is_empty() {
                unit = u;
            }
        }
    }

    fn factor(&mut self) -> Option<(f64, &'static str)> {
        self.ws();
        // `calc()` inside `calc()` is only parentheses.
        if self.s[self.i..].starts_with(b"calc(") {
            self.i += 4;
        }
        if self.s.get(self.i) == Some(&b'(') {
            // No real theme nests this far; a hostile one mustn't run the
            // stack out.
            if self.depth >= 32 {
                return None;
            }
            self.i += 1;
            self.depth += 1;
            let v = self.expr()?;
            self.depth -= 1;
            self.ws();
            if self.s.get(self.i) != Some(&b')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let start = self.i;
        if matches!(self.s.get(self.i), Some(b'-' | b'+')) {
            self.i += 1;
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            self.i += 1;
        }
        let num: f64 = std::str::from_utf8(&self.s[start..self.i]).ok()?.parse().ok()?;
        let unit_start = self.i;
        while self.i < self.s.len() && (self.s[self.i].is_ascii_alphabetic() || self.s[self.i] == b'%') {
            self.i += 1;
        }
        let unit = match &self.s[unit_start..self.i] {
            b"%" => "%",
            b"deg" => "deg",
            _ => "",
        };
        Some((num, unit))
    }
}

/// Parse a CSS color. Supports hex, rgb[a](), hsl[a]() (both comma and space
/// syntax, with `/ alpha`, and relative colours: `hsl(from #2780e6 h s l / .5)`)
/// and a few keywords.
pub fn parse_color(input: &str) -> Option<Rgba> {
    parse_color_in(input, 0)
}

/// [`parse_color`], `depth` relative colours deep.
fn parse_color_in(input: &str, depth: u8) -> Option<Rgba> {
    // Longer than any colour is written: not worth the parsing.
    if input.len() > 1024 || depth > 4 {
        return None;
    }
    let lower = input.trim().to_ascii_lowercase();
    if let Some(layered) = color::layers(&lower, depth) {
        return Some(layered);
    }
    // These take whole colours as arguments, which `calc()` has no part in.
    if let Some((func, rest)) = lower.split_once('(') {
        let args = rest.strip_suffix(')');
        if func == "color" {
            return color::color(args?);
        }
        if func == "color-mix" {
            return color::mix(args?, depth);
        }
        if func.ends_with("-gradient") {
            return color::gradient(args?, depth);
        }
    }
    if let Some(relative) = relative_color(&lower, depth) {
        return relative;
    }
    let s = eval_calcs(&lower);
    let s = s.trim();

    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex);
    }
    if s == "transparent" {
        return Some([0, 0, 0, 0]);
    }
    let Some(open) = s.find('(') else { return color::named(s) };

    let func = &s[..open];
    let close = s.rfind(')')?;
    let args: Vec<&str> = s[open + 1..close]
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|a| !a.is_empty())
        .collect();
    if args.len() < 3 {
        return None;
    }
    let alpha = match args.get(3) {
        Some(a) => parse_alpha(a)?,
        None => 255,
    };

    match func {
        "rgb" | "rgba" => {
            let ch = |a: &str| -> Option<u8> {
                Some(if let Some(p) = a.strip_suffix('%') {
                    (p.parse::<f64>().ok()? * 2.55).round().clamp(0.0, 255.0) as u8
                } else {
                    a.parse::<f64>().ok()?.round().clamp(0.0, 255.0) as u8
                })
            };
            Some([ch(args[0])?, ch(args[1])?, ch(args[2])?, alpha])
        }
        "hsl" | "hsla" => {
            let h = args[0]
                .trim_end_matches("deg")
                .parse::<f64>()
                .ok()?;
            let pct = |a: &str| a.trim_end_matches('%').parse::<f64>().ok().map(|v| (v / 100.0).clamp(0.0, 1.0));
            let (r, g, b) = hsl_to_rgb(h, pct(args[1])?, pct(args[2])?);
            Some([r, g, b, alpha])
        }
        _ => color::function(func, &args, alpha),
    }
}

/// CSS's relative colour syntax, which ClearVision writes every colour in:
/// `hsl(from <colour> h calc(1 * s) l / alpha)`, where the letters stand
/// for the channels of the colour after `from`. `None`: not that syntax
/// (`Some(None)`: that syntax, but not a colour RustCord can read).
fn relative_color(s: &str, depth: u8) -> Option<Option<Rgba>> {
    let open = s.find('(')?;
    let func = s[..open].trim();
    if !matches!(func, "hsl" | "hsla" | "rgb" | "rgba" | "lab" | "lch" | "oklab" | "oklch") {
        return None;
    }
    let close = matching_paren(s, open + 1)?;
    let rest = s[open + 1..close].trim_start().strip_prefix("from")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    // The colour it starts from: a function to its ')', or one word.
    let origin_end = match rest.find(|c: char| c.is_whitespace() || c == '(') {
        Some(i) if rest[i..].starts_with('(') => matching_paren(rest, i + 1).map_or(rest.len(), |end| end + 1),
        Some(i) => i,
        None => rest.len(),
    };
    Some(parse_color_in(&rest[..origin_end], depth + 1).and_then(|[r, g, b, a]| {
        let alpha = a as f64 / 255.0;
        let channels: [(&str, f64); 4] = if func.starts_with("hsl") {
            let (h, sat, l) = rgb_to_hsl(r, g, b);
            [("h", h), ("s", sat * 100.0), ("l", l * 100.0), ("alpha", alpha)]
        } else if func.starts_with("rgb") {
            [("r", r as f64), ("g", g as f64), ("b", b as f64), ("alpha", alpha)]
        } else {
            let [x, y, z] = color::Space::named(func)?.channels([r, g, b, a]);
            let names = if func.ends_with("lab") { ["l", "a", "b"] } else { ["l", "c", "h"] };
            [(names[0], x), (names[1], y), (names[2], z), ("alpha", alpha)]
        };
        let mut filled = fill_channels(&rest[origin_end..], &channels);
        // (Without its own alpha, the colour keeps the one it started from.)
        if !filled.contains('/') {
            filled.push_str(&format!(" / {alpha}"));
        }
        parse_color_in(&format!("{func}({filled})"), depth + 1)
    }))
}

/// `channels`' letters in `s` replaced by their values (whole words only:
/// the `deg` of `30deg` and `calc` stay).
fn fill_channels(s: &str, channels: &[(&str, f64)]) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let after_number = out.ends_with(|p: char| p.is_ascii_alphanumeric() || p == '.' || p == '%');
        if c.is_ascii_alphabetic() && !after_number {
            let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(rest.len());
            let word = &rest[..end];
            match channels.iter().find(|(name, _)| *name == word) {
                Some((_, v)) => out.push_str(&format!("{}", (v * 100000.0).round() / 100000.0)),
                None => out.push_str(word),
            }
            rest = &rest[end..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

/// (hue in degrees, saturation 0–1, lightness 0–1).
fn rgb_to_hsl(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let (r, g, b) = (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h * 60.0, s, l)
}

fn parse_alpha(a: &str) -> Option<u8> {
    let v = match a.strip_suffix('%') {
        Some(p) => p.parse::<f64>().ok()? / 100.0,
        None => a.parse::<f64>().ok()?,
    };
    Some((v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let digit = |i: usize| u8::from_str_radix(&hex[i..i + 1], 16).ok().map(|d| d * 17);
    let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        3 => Some([digit(0)?, digit(1)?, digit(2)?, 255]),
        4 => Some([digit(0)?, digit(1)?, digit(2)?, digit(3)?]),
        6 => Some([pair(0)?, pair(2)?, pair(4)?, 255]),
        8 => Some([pair(0)?, pair(2)?, pair(4)?, pair(6)?]),
        _ => None,
    }
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    if s == 0.0 {
        let v = (l * 255.0).round() as u8;
        return (v, v, v);
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let hue = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let c = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    (c(hue(h + 1.0 / 3.0)), c(hue(h)), c(hue(h - 1.0 / 3.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255, 255]));
        assert_eq!(parse_color("#11223380"), Some([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(parse_color("rgba(10, 20, 30, 0.5)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("rgb(10 20 30 / 50%)"), Some([10, 20, 30, 128]));
        assert_eq!(parse_color("hsl(0, 100%, 50%)"), Some([255, 0, 0, 255]));
        assert_eq!(parse_color("hsl(220 calc(1*7.7%) 22.9% / 1)"), Some([54, 57, 63, 255]));
    }

    #[test]
    fn hostile_values_are_given_up_on() {
        // Variables that fan out while staying empty: 10^12 substitutions
        // without the budget.
        let mut vars: HashMap<String, String> =
            (0..12).map(|i| (format!("--e{i}"), format!("var(--e{}) ", i + 1).repeat(10).trim().to_string())).collect();
        vars.insert("--e12".into(), String::new());
        let started = std::time::Instant::now();
        assert_eq!(resolve("var(--e0)", &vars, 0).trim(), "");
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // Parentheses nested past what the stack would hold.
        let deep = format!("calc({}1{})", "(".repeat(200), ")".repeat(200));
        assert_eq!(parse_color(&deep), None);
        assert_eq!(Calc::new(&format!("{}1{}", "(".repeat(100), ")".repeat(100))).eval(), None);
        assert_eq!(parse_color(&format!("calc({}1{})", "(".repeat(100_000), ")".repeat(100_000))), None);
    }

    #[test]
    fn self_referring_and_exploding_variables_resolve_quickly() {
        let vars: HashMap<String, String> = [
            ("--loop", "var(--loop)"),
            ("--a", "var(--b)"),
            ("--b", "var(--a) red"),
            ("--x0", "var(--x1) var(--x1) var(--x1) var(--x1)"),
            ("--x1", "var(--x2) var(--x2) var(--x2) var(--x2)"),
            ("--x2", "var(--x3) var(--x3) var(--x3) var(--x3)"),
            ("--x3", "var(--x4) var(--x4) var(--x4) var(--x4)"),
            ("--x4", "var(--x5) var(--x5) var(--x5) var(--x5)"),
            ("--x5", "var(--x6) var(--x6) var(--x6) var(--x6)"),
            ("--x6", "#123456"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let started = std::time::Instant::now();
        assert_eq!(resolve("var(--loop)", &vars, 0), "");
        assert_eq!(resolve("var(--a)", &vars, 0).trim(), "red");
        assert!(resolve("var(--x0)", &vars, 0).len() <= MAX_RESOLVED + 64);
        assert_eq!(resolve("var(--missing, blue)", &vars, 0), "blue");
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // The one-liner from the audit no longer hangs.
        let t = translate(":root{--background-primary: var(--background-primary)}");
        assert!(t.variables_found >= 1);
        assert!(extract_imports("@import url('http://evil.example/x.css');").is_empty());
    }

    #[test]
    fn translates_vencord_style_theme() {
        let css = r#"
            @import url("https://example.com/base.css");
            /* comment { --background-primary: red; } */
            :root { --saturation-factor: 1; --primary-630-hsl: 220 calc(var(--saturation-factor, 1)*7.7%) 22.9%; }
            .theme-dark {
                --background-primary: hsl(var(--primary-630-hsl) / 1) !important;
                --text-normal: #e0e0e0;
                --brand-experiment: var(--my-accent, #ff00ff);
            }
            .theme-light { --background-secondary: #ffffff; }
            @media (min-width: 10px) { :root { --background-tertiary: rgb(1,2,3); } }
        "#;
        assert_eq!(extract_imports(css), vec!["https://example.com/base.css"]);
        let t = translate(css);
        assert_eq!(t.palette.get("bg_primary"), Some([54, 57, 63, 255]));
        assert_eq!(t.palette.get("text_normal"), Some([0xe0, 0xe0, 0xe0, 255]));
        assert_eq!(t.palette.get("accent"), Some([255, 0, 255, 255]));
        assert_eq!(t.palette.get("bg_tertiary"), Some([1, 2, 3, 255]));
        assert_eq!(t.palette.get("bg_secondary"), None, "light-only rules are ignored");
        assert_eq!(t.fonts, Fonts::default(), "no font named");
    }

    #[test]
    fn relative_colours() {
        // ClearVision's way: the origin's channels through calc().
        assert_eq!(parse_color("hsl(from #2780e6 h calc(1 * s) l/alpha)"), parse_color("#2780e6"));
        assert_eq!(parse_color("hsl(from #2780e6 h s l / .5)").map(|c| c[3]), Some(128));
        assert_eq!(parse_color("rgb(from rgba(0, 0, 0, 0.4) r g b)"), Some([0, 0, 0, 102]));
        assert_eq!(parse_color("rgb(from #102030 calc(r + 1) g b / 1)"), Some([0x11, 0x20, 0x30, 255]));
        assert_eq!(parse_color("hsl(from hsl(from #fff h s l) h s calc(l - 50))"), Some([128, 128, 128, 255]));
        // The `deg` of a number isn't a channel.
        assert_eq!(parse_color("hsl(from #000 120deg 100 50)"), Some([0, 255, 0, 255]));
        assert_eq!(parse_color("hsl(from nonsense h s l)"), None);
        // Letters that grow into long numbers stop at the length limit.
        assert_eq!(parse_color(&format!("hsl(from #2780e6 {})", "s ".repeat(400))), None);
        let nested = format!("{}#fff{}", "hsl(from ".repeat(50), " h s l)".repeat(50));
        assert_eq!(parse_color(&nested), None);
    }

    #[test]
    fn translates_clearvision() {
        // Its settings file and the shape of its main.css.
        let css = r#"
            :root {
              --main-color: #8728e6;
              --danger-color: #982929;
              --background-image: url(https://example.com/wall.jpg);
            }
            :root { --hsl-main-color: hsl(from var(--main-color) h calc(var(--saturation-factor, 1) * s) l/alpha); }
            :is(.theme-dark,.theme-light .theme-dark) { --normal-text: #d8d8db; --muted-text: #aeaeb4; }
            :is(.theme-light,.theme-dark):is(.theme-light,.theme-dark) {
              --text-default: hsl(from var(--normal-text) h calc(var(--saturation-factor, 1) * s) l/alpha);
              --text-link: var(--hsl-main-color);
            }
        "#;
        let t = translate(css);
        assert_eq!(t.palette.get("accent"), Some([0x87, 0x28, 0xe6, 255]));
        assert_eq!(t.palette.get("text_link"), Some([0x87, 0x28, 0xe6, 255]));
        assert_eq!(t.palette.get("danger"), Some([0x98, 0x29, 0x29, 255]));
        assert_eq!(t.palette.get("text_normal"), Some([0xd8, 0xd8, 0xdb, 255]));
        assert_eq!(t.palette.get("text_muted"), Some([0xae, 0xae, 0xb4, 255]));
        assert_eq!(t.wallpaper.as_deref(), Some("https://example.com/wall.jpg"));
    }

    #[test]
    fn the_base_themes_own_colours_win() {
        // ClearVision's shape: one rule per Discord theme, Onyx's last.
        let css = r#"
            :is(.theme-light,.theme-dark .theme-light) { --normal-text: #111111; }
            :is(.theme-dark,.theme-light .theme-dark) { --normal-text: #aaaaaa; }
            :is(.theme-darker,.theme-light .theme-darker) { --normal-text: #bbbbbb; }
            :is(.theme-midnight,.theme-light .theme-midnight) { --normal-text: #cccccc; }
        "#;
        let text = |base: &str| translate_for(css, base).palette.get("text_normal");
        assert_eq!(text("dark"), Some([0xbb, 0xbb, 0xbb, 255]));
        assert_eq!(text("ash"), Some([0xaa, 0xaa, 0xaa, 255]));
        assert_eq!(text("onyx"), Some([0xcc, 0xcc, 0xcc, 255]));
        // A theme for one dark theme still colours the others, and QuickCSS's
        // :root after it wins.
        let only_ash = ".theme-dark { --text-normal: #aaaaaa; --accent-x: 1 }";
        assert_eq!(translate_for(only_ash, "onyx").palette.get("text_normal"), Some([0xaa, 0xaa, 0xaa, 255]));
        let quick = format!("{only_ash}\n:root {{ --text-normal: #123456; }}");
        assert_eq!(translate_for(&quick, "ash").palette.get("text_normal"), Some([0x12, 0x34, 0x56, 255]));
    }

    #[test]
    fn wallpapers_are_https_pictures_only() {
        let wall = |css: &str| translate(css).wallpaper;
        assert_eq!(wall(r#":root { --background-image: url("https://a.example/b c.png"); }"#), None);
        assert_eq!(wall(":root { --background-image: url('http://a.example/b.png'); }"), None);
        assert_eq!(wall(":root { --background-image: none; }"), None);
        assert_eq!(wall(":root { --bg: url(https://a.example/b.png); --background-image: var(--bg); }").as_deref(), Some("https://a.example/b.png"));
        assert_eq!(wall(":root { --background-image: linear-gradient(red, blue), url( 'https://a.example/c.webp' ); }").as_deref(), Some("https://a.example/c.webp"));
    }

    /// The shape of Translucence 2.0.0's source.css (CapnKitten): its
    /// settings, and its rules for Discord's classes, with some that must
    /// not count (a chat inside one page, another module's message, a
    /// focused message box).
    const TRANSLUCENCE_SOURCE: &str = r#"
        :root {
          --app-bg: url(https://example.com/default.png);
          --app-blur: 6px;
          --app-margin: 24px;
          --main-rgb: 0,0,0;
          --main-content-opacity: 0.27;
          --sidebar-opacity: 0.34;
          --main-content-color: rgba(var(--main-rgb), var(--main-content-opacity));
          --sidebar-color: rgba(var(--main-rgb), var(--sidebar-opacity));
          --accent-hue: 260;
          --accent-saturation: 83%;
          --accent-lightness: 72%;
          --accent-hsl: var(--accent-hue),calc(var(--accent-saturation) * var(--saturation-factor)),var(--accent-lightness);
          --accent-opacity: 0.8;
          --message-color: hsl(0,0%,0%,0.19);
          --textarea-color: 255,255,255;
          --textarea-alpha: 0.125;
          --card-color: hsl(0,0%,100%,0.14);
          --popout-color: hsl(0,0%,0%,0.46);
          --liquid-glass-saturation: 150%;
          --text-normal: var(--interactive-normal);
        }
        @supports (color: color-mix(in lch, red, blue)) {
          .theme-dark { --interactive-normal: hsl(0,0%,79%); --background-primary: transparent; --text-link: hsl(var(--accent-hsl)); }
        }
        body, .app_QbT-Jy, .bg_Fd0FEH { background-color: transparent; }
        .appMount_gEkNtR { background: var(--app-bg) !important; background-repeat: no-repeat !important; background-size: cover !important; }
        .container_oDjP9R { background: var(--app-bg); }
        .content_pog62O { border-radius: var(--app-radius); background-color: transparent; backdrop-filter: blur(var(--app-blur)) saturate(var(--liquid-glass-saturation)) brightness(1.1); }
        .sidebar_pog62O { background-color: var(--sidebar-color); border-start-start-radius: var(--popout-radius); }
        .sidebar_pog62O:after { display: none; }
        .sidebarList_pog62O { backdrop-filter: none; }
        .panels_pog62O { background-color: transparent; }
        .chat_z_gUBg, .noChannel_RvzdCg { background-color: var(--main-content-color) !important; }
        .chatContent_z_gUBg { background-color: transparent; }
        .membersWrap_86es0b { background-color: transparent; }
        .channelTextArea_2x8-Qn, .wrapper_ST_Y69 { background: rgba(var(--textarea-color), var(--textarea-alpha)); }
        .channelTextArea_2x8-Qn:focus-within { background-color: rgb(var(--textarea-color), var(--textarea-alpha-focus)); }
        .container_owUmX8 .channelTextArea_2x8-Qn { background-color: transparent; }
        .menu_M3qk4j { border-radius: var(--popout-radius); background-color: transparent; }
        .menu_M3qk4j::before { background-color: var(--popout-color); }
        .menu_M3qk4j#image-context { background-color: var(--popout-color); }
        .message_LE5yVN { background-color: transparent !important; }
        .wrapper_2i8Bfm { background-color: var(--message-color) !important; border-radius: var(--message-radius); }
        .wrapper_2i8Bfm.cozy_2i8Bfm, .wrapper_2i8Bfm.compact_2i8Bfm { padding-block: var(--message-padding-top); }
        .mouse-mode.full-motion .wrapper_2i8Bfm:hover { background-color: var(--message-color-hover) !important; }
        .fileWrapper_-9z-XO, .embedFull_XyW1ZT { background-color: var(--card-color); }
        .wrapper_5dqHTG { background-color: transparent; }
        .unreadMentionsIndicatorTop_5dqHTG { padding: 0; }
        .container_xTP3zy .chat_z_gUBg { background-color: transparent !important; }
        .lookFilled_hfM7yP { --button-background: hsl(var(--accent-hsl),var(--accent-opacity)); background-color: var(--button-background) !important; }
    "#;

    /// The theme file the user loaded: Translucence's settings over it.
    const TRANSLUCENCE_FILE: &str = r#"
        @import url(https://capnkitten.github.io/BetterDiscord/Themes/Translucence/css/source.css);
        :root {
            --app-bg: url(https://i.ibb.co/WNrbr1Yz/Alpine-Amnesia.png);
            --app-blur: 6px;
            --app-radius: 8px;
            --accent-hue: 260;
            --accent-saturation: 83%;
            --accent-lightness: 72%;
            --sidebar-color: hsl(0,0%,0%,0.34);
            --main-content-color: hsl(0,0%,0%,0.27);
            --message-color: hsl(0,0%,0%,0.19);
            --message-color-hover: hsl(0,0%,0%,0.28);
            --message-radius: 18px;
            --textarea-color: 255,255,255;
            --textarea-alpha: 0.125;
            --card-color: hsl(0,0%,100%,0.14);
            --popout-color: hsl(0,0%,0%,0.46);
        }
        @supports (color: color-mix(in lch, red, blue)) {
            .theme-dark {
                --text-muted: hsl(0,0%,72%);
                --text-strong: hsl(0,0%,100%);
                --interactive-normal: hsl(0,0%,79%);
                --background-modifier-hover: hsl(0,0%,100%,0.075);
                --background-primary: transparent;
                --text-brand: hsl(var(--accent-hsl));
                --text-link: hsl(var(--accent-hsl));
            }
        }
    "#;

    #[test]
    fn translates_translucence() {
        // As the app joins them: the import first, then the file.
        let t = translate(&format!("{TRANSLUCENCE_SOURCE}\n{TRANSLUCENCE_FILE}"));
        assert_eq!(t.wallpaper.as_deref(), Some("https://i.ibb.co/WNrbr1Yz/Alpine-Amnesia.png"));
        assert!(t.see_through);
        // See-through over the wallpaper, which the server list shows bare.
        assert_eq!(t.palette.get("bg_secondary"), Some([0, 0, 0, 87]));
        assert_eq!(t.palette.get("bg_primary"), Some([0, 0, 0, 69]), "the chat's class rule, not --background-primary");
        assert_eq!(t.palette.get("bg_tertiary"), Some([0, 0, 0, 0]));
        assert_eq!(t.palette.get("bg_secondary_alt"), Some([0, 0, 0, 0]));
        assert_eq!(t.palette.get("input_bg"), Some([255, 255, 255, 32]));
        assert_eq!(t.palette.get("bg_floating"), Some([0, 0, 0, 117]), "the menu's ::before");
        assert_eq!(t.palette.get("bg_message"), Some([0, 0, 0, 48]));
        assert_eq!(t.palette.get("bg_message_hover"), Some([0, 0, 0, 71]));
        assert_eq!(t.palette.get("bg_card"), Some([255, 255, 255, 36]));
        // hsl(260, 83% × --saturation-factor (Discord's 1), 72%).
        assert_eq!(t.palette.get("accent"), Some([164, 124, 243, 255]));
        assert_eq!(t.palette.get("text_link"), Some([164, 124, 243, 255]));
        assert_eq!(t.palette.get("text_normal"), Some([201, 201, 201, 255]));
        assert_eq!(t.palette.get("text_muted"), Some([184, 184, 184, 255]));
        assert_eq!(t.backdrop, Backdrop { blur: 6.0, saturate: 1.5, brightness: 1.1 });
        let sidebar = t.mapped.iter().find(|m| m.slot == "bg_secondary").map(|m| m.variable.as_str());
        assert_eq!(sidebar, Some(".sidebar_pog62O"));
        // Its sizes are listed as layout; nothing is left unreadable.
        assert!(t.unused_sizes.iter().any(|w| w == "--app-margin: 24px"), "{:?}", t.warnings);
        assert!(!t.warnings.iter().any(|w| w.contains("as a color")), "{:?}", t.warnings);
    }

    #[test]
    fn translates_not_another_anime_theme() {
        // NotAnotherAnimeTheme 3.2 (puckzxz): its settings, and the shape of
        // the naat.v3.css it imports.
        let css = r#"
            .appMount_gEkNtR{background:0 0;background-image:var(--theme-background-image);background-size:cover}
            .app_QbT-Jy,.app_YRXZu0{background:0 0}
            .bg_Fd0FEH{background:var(--theme-transparency)}
            .wrapper_5dqHTG{background:0 0;width:var(--server-listing-width)}
            .panels_pog62O{background:var(--message-box-transparency);backdrop-filter:blur(5px)}
            .container_H5ozaj{background:0 0}
            .chat_z_gUBg{background:0 0}
            .members_86es0b{background:0 0}
            .channelTextArea_z_gUBg{background:var(--message-box-transparency)}
            .item__o8_Xq{border:2px solid var(--main-theme-color);background:0 0}
            .sidebar_pog62O:after{background:0 0}
            .layer_Fd0FEH{background:0 0}
            :root {
              --theme-background-image: url(https://i.imgur.com/j1Z6HVc.jpg);
              --main-theme-color: rgb(67, 181, 129);
              --theme-transparency: rgba(0, 0, 0, 0.8);
              --server-listing-width: 126px;
              --message-box-transparency: rgba(0, 0, 0, 0.6);
            }
        "#;
        let t = translate(css);
        assert_eq!(t.wallpaper.as_deref(), Some("https://i.imgur.com/j1Z6HVc.jpg"));
        assert!(t.see_through);
        // .bg_ darkens the whole app; the rest is clear over it, the user
        // panel and the message box darker still.
        for slot in ["bg_tertiary", "bg_secondary", "bg_primary"] {
            assert_eq!(t.palette.get(slot), Some([0, 0, 0, 204]), "{slot}");
        }
        assert_eq!(t.palette.get("bg_secondary_alt"), Some([0, 0, 0, 153]));
        assert_eq!(t.palette.get("input_bg"), Some([0, 0, 0, 153]));
        assert_eq!(t.palette.get("accent"), Some([67, 181, 129, 255]));
        assert!(t.backdrop.is_plain(), "only the user panel is blurred");
        assert!(t.unused_sizes.iter().any(|w| w.starts_with("--server-listing-width:")));
    }

    #[test]
    fn class_rules_without_a_wallpaper() {
        // Colours on Discord's classes count without a wallpaper too, over
        // the variables, and nothing is see-through.
        let t = translate(":root { --background-secondary: #111111; } .sidebar_abc123 { background: #222222 } .theme-light .chat_abc123 { background: #ffffff }");
        assert!(!t.see_through && t.wallpaper.is_none());
        assert_eq!(t.palette.get("bg_secondary"), Some([0x22, 0x22, 0x22, 255]));
        assert_eq!(t.palette.get("bg_primary"), None);
        // An http:// picture isn't one.
        assert!(translate(".appMount_abc123 { background: url(http://a.example/b.png) }").wallpaper.is_none());
    }

    #[test]
    fn reads_a_theme_header() {
        let css = "\u{feff}/**\n * @name ClearVision V7 for BetterDiscord\n * @author ClearVision Team\n * @version 7.0.1\n * @description Highly customizable theme.\n * @name Second\n */\n:root{}";
        let m = meta(css);
        assert_eq!(m.name.as_deref(), Some("ClearVision V7 for BetterDiscord"));
        assert_eq!(m.author.as_deref(), Some("ClearVision Team"));
        assert_eq!(m.version.as_deref(), Some("7.0.1"));
        assert_eq!(m.description.as_deref(), Some("Highly customizable theme."));
        assert_eq!(meta(":root { --a: 1 } /** @name Late */"), Meta::default());
        assert_eq!(meta("/* no tags */"), Meta::default());
        // An unclosed comment stops at the byte limit, mid-character or not.
        let long = format!("/**\n * @name {}", "é".repeat(10_000));
        assert_eq!(meta(&long).name.map(|n| n.chars().count()), Some(META_VALUE_CHARS));
    }

    #[test]
    fn translates_layout_sizes() {
        // system24 over midnight: the variables that used to end up as layout
        // warnings, including a derived size whose source variable is missing.
        let css = r#"
            :root {
              --gap: 12px;
              --top-bar-height: var(--gap);
              --custom-app-top-bar-height: var(--top-bar-height);
              --chatbar-height: 56px !important;
              --custom-channel-textarea-text-area-height: var(--chatbar-height);
              --custom-guild-list-padding: 12px;
              --custom-guild-list-width: calc(var(--guildbar-avatar-size) + var(--custom-guild-list-padding) * 2 + 2px * 2);
              --window-control-size: 14px;
              --window-controls-padding: calc(var(--gap) - (var(--window-control-size) / 2) + 1px);
              --dms-icon-svg-size: 90%;
              --dms-background-image-size: cover;
              --app-margin: 24px;
            }
        "#;
        let t = translate(css);
        let l = &t.layout;
        assert_eq!(l.title_bar_height, 24.0, "12 px is clamped to a usable title bar");
        assert_eq!(l.composer_height, 56.0);
        assert_eq!(l.panel_gap, 12.0);
        assert_eq!(l.guild_bar_width, 72.0, "incomplete calc() falls back to the default rail");
        assert_eq!(l.header_height, 48.0);
        // midnight's header is built from a Discord size the theme doesn't ship.
        let m = translate(":root { --custom-channel-header-height: calc(var(--guildbar-avatar-size) + 12px) }");
        assert_eq!(m.layout.header_height, 48.0);
        assert!(m.unused_sizes.is_empty() && m.warnings.is_empty(), "{:?}", m.unused_sizes);
        let own = translate(":root { --custom-channel-header-height: 56px; --members-width: 300px }");
        assert_eq!((own.layout.header_height, own.layout.members_width), (56.0, 300.0));
        assert!(own.unused_sizes.is_empty() && own.warnings.is_empty());
        assert_eq!(l.guild_list_padding, 12.0);
        assert_eq!(l.window_control_size, 14.0);
        assert_eq!(l.window_button_width, 28.0);
        assert_eq!(l.window_controls_padding, 6.0);
        assert_eq!(l.dms_icon_size, IconSize::Factor(0.9));
        // Nothing in RustCord draws a background on the Home tile: still warned.
        assert!(t.unused_sizes.iter().any(|w| w.starts_with("--dms-background-image-size:")), "{:?}", t.unused_sizes);
        // The user panel stays 8 px inside the cards, level with the message box.
        assert_eq!(l.panel_inset(), 20.0);
        assert_eq!(Layout::default().panel_inset(), 8.0);
        assert_eq!(l.applied.len(), 8, "{:?}", l.applied);
        assert!(l.applied.iter().any(|a| a.variable == "--custom-app-top-bar-height" && a.value == "24 px"));
        assert!(l.applied.iter().any(|a| a.variable == "--custom-guild-list-width" && a.value == "72 px (fallback)"));
        // Supported variables are no longer warned about; an unsupported one is.
        assert!(!t.warnings.iter().any(|w| w.contains("--gap:") || w.contains("--dms-icon-svg-size:")), "{:?}", t.warnings);
        assert!(t.unused_sizes.iter().any(|w| w.starts_with("--app-margin:")), "{:?}", t.unused_sizes);
        assert_eq!(translate(":root { --app-margin: 24px }").layout, Layout::default());
    }

    #[test]
    fn what_a_browser_drops_is_no_warning() {
        let t = translate(
            ":root { --accentcolor_v: var(--accentcolor_s, var(--accentcolor)); --brand-500: rgb(var(--accentcolor_v)); --background-primary: transparent ! important; --background-secondary: transperent; --background-tertiary: @bg3; --background-floating: $overlay; --text-link: ##ffffea; --background-secondary-alt: #09090f !; --background-modifier-hover: rgba(var(--alt), .2); --alt: 1, 2, 3 !important; --interactive-active: Highlight; --bg-brand: hsl(hueAmount saturationAmount 50%); --background-modifier-selected: rgba(#b3020211); --background-mentioned: 0 0; }",
        );
        assert!(t.warnings.is_empty(), "{:?}", t.warnings);
        assert_eq!(t.palette.0.get("bg_primary"), Some(&[0, 0, 0, 0]));
        assert_eq!(t.palette.0.get("bg_secondary_alt"), Some(&[9, 9, 15, 255]));
        assert_eq!(t.palette.0.get("bg_hover"), Some(&[1, 2, 3, 51]));
        // ... but a colour a browser would read still warns.
        assert!(!translate(":root { --background-primary: color(nope 1 2 3) }").warnings.is_empty());
    }

    #[test]
    fn rules_for_the_panels_shape_their_cards() {
        use super::Region::*;
        let t = translate(
            r#":root { --r: 16px; --gap: 12px }
            .sidebar_pog62O { margin: 0 var(--gap) var(--gap) var(--gap); border-radius: var(--r) }
            .chat_f75fb0 { border-radius: 8px 0 0 8px / 4px; margin-left: 5px }
            .channelTextArea_f75fb0 { border-radius: 99px; padding: 4px 8px }
            .guilds_pog62O:hover { border-radius: 3px }"#,
        );
        let l = &t.layout;
        assert_eq!(l.radius(Sidebar, 0.0), 16.0);
        assert_eq!(l.margin(Sidebar), [0.0, 12.0, 12.0, 12.0]);
        assert_eq!(l.radius(Chat, 0.0), 8.0, "top-left corner");
        assert_eq!(l.margin(Chat), [0.0, 12.0, 12.0, 5.0], "one side over what --gap gives");
        assert_eq!(l.radius(Composer, 8.0), 32.0, "clamped");
        assert_eq!(l.padding(Composer), [4.0, 8.0, 4.0, 8.0]);
        assert_eq!(l.padding(Chat), [0.0; 4]);
        assert_eq!(l.radius(Guilds, 0.0), 0.0, "a :hover rule is not the card");
        let t = translate(".button_dd4f85 { border-radius: 14px; margin: 3px } .menu_pog62O { border-radius: 2px }");
        assert_eq!(t.layout.radius(Button, 0.0), 14.0);
        assert_eq!(t.layout.radius(Menu, 8.0), 2.0);
        assert_eq!(t.layout.margin(Button), [0.0; 4], "only the radius counts");
        assert_eq!(Layout::default().margin(Guilds), [0.0, 0.0, 0.0, 0.0]);
        assert!(l.applied.iter().any(|a| a.label == "Channel list" && a.variable == "margin" && a.value == "0 px / 12 px / 12 px / 12 px"), "{:?}", l.applied);
    }

    #[test]
    fn layout_sizes_are_clamped() {
        let l = translate(
            r#":root {
                --custom-app-top-bar-height: 8px;
                --chatbar-height: 300px;
                --gap: 100px;
                --custom-guild-list-width: 20px;
                --custom-guild-list-padding: 80px;
                --window-control-size: 3px;
                --window-controls-padding: 50px;
                --dms-icon-svg-size: 600%;
            }"#,
        )
        .layout;
        assert_eq!(l.title_bar_height, 24.0);
        assert_eq!(l.composer_height, 96.0);
        assert_eq!(l.panel_gap, 24.0);
        assert_eq!(l.guild_bar_width, 56.0);
        assert_eq!(l.guild_list_padding, 32.0);
        assert_eq!(l.window_control_size, 8.0);
        assert_eq!(l.window_button_width, 24.0);
        assert_eq!(l.window_controls_padding, 16.0);
        assert_eq!(l.dms_icon_size, IconSize::Factor(1.0));

        let px = translate(":root { --dms-icon-svg-size: 33px }").layout;
        assert_eq!(px.dms_icon_size, IconSize::Px(33.0));
        assert_eq!(translate(":root { --dms-icon-svg-size: 10% }").layout.dms_icon_size, IconSize::Factor(0.35));
    }

    #[test]
    fn modern_css_colours() {
        let is = |css: &str, want: [u8; 4]| {
            let got = parse_color(css).unwrap_or_else(|| panic!("{css}"));
            assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1), "{css}: {got:?}, not {want:?}");
        };
        is("red", [255, 0, 0, 255]);
        is("linear-gradient(rgba(255, 255, 255, 0.06), rgba(255, 255, 255, 0.06)), #110d12", [31, 27, 32, 255]);
        is("rgb(24 24 37 / clamp(0, 1 - 2.54 * 0.2, 1))", [24, 24, 37, 125]);
        is("rgb(1 2 3 / min(2, 0.5))", [1, 2, 3, 128]);
        // Flashbang writes whites brighter than white, in display-p3.
        is("color(display-p3 1.35 1.35 1.35)", [255, 255, 255, 255]);
        is("color(srgb 1 0 0 / 50%)", [255, 0, 0, 128]);
        is("color(display-p3 calc(1 * 1.35) calc(1 * 1.35) calc(1 * 1.35))", [255, 255, 255, 255]);
        is("color(display-p3 1 0 0)", [255, 0, 0, 255]);
        assert_eq!(resolve("Var(--a)50% 50%/cover", &HashMap::from([("--a".to_string(), "url(x)".to_string())]), 0), "url(x) 50% 50%/cover");
        is("rebeccapurple", [102, 51, 153, 255]);
        is("oklch(0.628 0.2577 29.23)", [255, 0, 0, 255]);
        is("oklch(62.8% 0.2577 29.23 / 50%)", [255, 0, 0, 128]);
        is("oklab(0.628 0.2249 0.1258)", [255, 0, 0, 255]);
        is("lab(54.29% 80.8 69.89)", [255, 0, 0, 255]);
        is("lch(54.29% 106.84 40.85)", [255, 0, 0, 255]);
        is("hwb(0 0% 0%)", [255, 0, 0, 255]);
        is("color-mix(in srgb, red, blue)", [128, 0, 128, 255]);
        is("color-mix(in srgb, white 25%, black)", [64, 64, 64, 255]);
        is("color-mix(in srgb, red, transparent 97%)", [255, 0, 0, 8]);
        is("color-mix(in oklab, #ff0000 100%, #000 0%)", [255, 0, 0, 255]);
        is("color-mix( in oklch,  red 40%, red )", [255, 0, 0, 255]);
        is("color-mix(in lch, white, white 25%)", [255, 255, 255, 255]);
        is("oklch(from red l c h)", [255, 0, 0, 255]);
        // Discord Dark+ nests them.
        is("hsla(320, calc(calc(1 * 1) * 50%), calc(1 * 2.5%), calc(0.8 * 100%))", [10, 3, 8, 204]);
        is("linear-gradient(180deg, rgba(0,0,0,.5) 10%, rgba(255,255,255,1) 65%)", [128, 128, 128, 192]);
        assert_eq!(parse_color("color-mix(in srgb, , red)"), None);
    }

    #[test]
    fn values_a_browser_ignores_are_not_warnings() {
        // FVUI sets `none`, Synthesis `inherit`, Spotify mixes a Discord token
        // no theme file defines: the browser shows Discord's colour, so does RustCord.
        let t = translate(
            r#":root {
                --background-primary: none;
                --text-muted: inherit;
                --text-normal: color-mix(in oklab, var(--neutral-9) 100%, var(--x, #000) var(--y, 0%));
                --background-secondary: var(--primary-630);
            }"#,
        );
        assert_eq!(t.warnings, Vec::<String>::new());
        assert!(t.mapped.is_empty(), "{:?}", t.mapped);
        // Synthesis paints bare channel numbers, Shine mixes `default`: no
        // browser reads either.
        assert!(translate(":root { --c: 20 6 36; --text-normal: var(--c) }").warnings.is_empty());
        assert!(translate(":root { --text-normal: color-mix(in oklab, default, white 85%) }").warnings.is_empty());
        assert!(translate(":root { --background-floating: linear-gradient(red, blue), url(https://a.example/b.png) 50% 50%/cover }").warnings.is_empty());
        assert!(translate(":root { --o: 100%; --background-primary: hsl(from var(--o) h s l) }").warnings.is_empty());
        // A value that is really wrong still warns.
        assert_eq!(translate(":root { --text-normal: 12px }").warnings.len(), 1);
        // Sizes for Discord's page are listed apart, not as failures.
        let t = translate(":root { --app-margin: 24px }");
        assert!(t.warnings.is_empty());
        assert_eq!(t.unused_sizes, vec!["--app-margin: 24px".to_string()]);
    }

    #[test]
    fn reads_the_font_a_theme_names() {        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // The QuickCSS of issue #45.
        let t = translate(r#"* { font-family: "FreeSerif", Helvetica, Arial, sans-serif; }"#);
        assert_eq!(t.fonts.text, list(&["FreeSerif", "Helvetica", "Arial", "sans-serif"]));
        // Discord's own variables, through var() and with !important.
        let t = translate(":root { --my-font: 'Fira Sans'; --font-primary: var(--my-font), sans-serif !important; --font-code: Consolas; }");
        assert_eq!((t.fonts.text, t.fonts.code), (list(&["Fira Sans", "sans-serif"]), list(&["Consolas"])));
        // `*` wins over --font-primary, which wins over body; later wins.
        let t = translate("body { font-family: A; } :root { --font-primary: B; } * { font-family: C; } * { font-family: D; }");
        assert_eq!(t.fonts.text, list(&["D"]));
        let t = translate("body { font-family: A; } .theme-light { --font-primary: B; }");
        assert_eq!(t.fonts.text, list(&["A"]));
        // Rules for other elements don't set RustCord's font.
        assert!(translate(".message { font-family: A; } h1 { font-family: B }").fonts.text.is_empty());
        // Names stay names: whitespace folded, the absurd dropped.
        assert_eq!(families(&format!("  Comic   Sans MS ,, {} ", "x".repeat(65))), list(&["Comic Sans MS"]));
        assert_eq!(families(&"a,".repeat(40)).len(), 16);
    }
}
