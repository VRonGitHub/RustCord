//! Server Settings → Server Profile, as Discord's page (2026-12): the name
//! and icon (saved with `PATCH /guilds/{id}`), then the banner colour,
//! traits, description and games (saved with `PATCH /guilds/{id}/profile`,
//! only what changed: a Server Tag's fields are never sent from here, so
//! they and their rate limit are left alone), with the server's card beside
//! them as it will look.

use super::*;
use crate::i18n::{tr, trf};
use crate::style::rgb;
use crate::ui::game_mentions;
use discord::model::GuildProfile;

/// Discord's limits.
pub(super) const MAX_TRAITS: usize = 5;
pub(super) const MAX_GAMES: usize = 20;
const TRAIT_MAX: usize = 24;
pub(super) const DESCRIPTION_MAX: usize = 300;
/// The card beside the form, and the narrowest form it is shown beside.
const CARD_W: f32 = 300.0;
const FORM_MIN: f32 = 380.0;
const GAP: f32 = 8.0;

/// The banner presets: the colour Discord saves (the swatch's top) and the
/// swatch's bottom (as Discord's swatches fade lighter downwards).
pub(super) const BANNERS: [(u32, u32); 10] = [
    (0xc8c3b3, 0xfefefd),
    (0xff1c90, 0xff8de5),
    (0xe81d1e, 0xff8569),
    (0xe86e1d, 0xffc370),
    (0xe8c02f, 0xfffe88),
    (0x71368a, 0xc382dc),
    (0x029ffc, 0x91f2ff),
    (0x4fe2ca, 0xaefdfc),
    (0x406601, 0x90b554),
    (0x272727, 0x6d6d6d),
];

/// A trait: a word or two about the server, with a Unicode emoji.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct TraitDraft {
    /// (Only set by Discord's older traits; kept as it was.)
    emoji_id: Option<Id>,
    pub emoji: Option<String>,
    animated: bool,
    pub label: String,
}

/// What `GET /guilds/{id}/profile` says that this page edits.
#[derive(Clone, PartialEq, Debug, Default)]
pub(super) struct ProfileDraft {
    pub description: String,
    /// The banner: `brand_color_primary` (None: never chosen).
    pub brand: Option<u32>,
    pub traits: Vec<TraitDraft>,
    pub games: Vec<Id>,
}

impl ProfileDraft {
    pub fn from_value(v: &Value) -> Self {
        let mut traits: Vec<(i64, TraitDraft)> = v["traits"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| {
                let d = TraitDraft {
                    emoji_id: vid(t, "emoji_id"),
                    emoji: t["emoji_name"].as_str().filter(|s| !s.is_empty()).map(String::from),
                    animated: vbool(t, "emoji_animated"),
                    label: vstr(t, "label").to_string(),
                };
                (t["position"].as_i64().unwrap_or(0), d)
            })
            .collect();
        traits.sort_by_key(|(p, _)| *p);
        Self {
            description: vstr(v, "description").to_string(),
            brand: v["brand_color_primary"].as_str().and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok()),
            traits: traits.into_iter().map(|(_, t)| t).take(MAX_TRAITS).collect(),
            games: v["game_application_ids"].as_array().into_iter().flatten().filter_map(Id::from_value).collect(),
        }
    }

    /// The traits as saved: those with a label.
    fn kept_traits(&self) -> Vec<&TraitDraft> {
        self.traits.iter().filter(|t| !t.label.trim().is_empty()).collect()
    }

    /// The `PATCH /guilds/{id}/profile` body: only what changed from `orig`.
    pub fn body(&self, orig: &Self) -> Map<String, Value> {
        let mut b = Map::new();
        if self.description.trim() != orig.description.trim() {
            let d = self.description.trim();
            b.insert("description".into(), if d.is_empty() { Value::Null } else { json!(d) });
        }
        if let (Some(c), true) = (self.brand, self.brand != orig.brand) {
            b.insert("brand_color_primary".into(), json!(format!("#{c:06x}")));
        }
        if self.kept_traits() != orig.kept_traits() {
            let traits: Vec<Value> = self
                .kept_traits()
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    json!({
                        "emoji_id": t.emoji_id.map(|id| id.to_string()),
                        "emoji_name": t.emoji,
                        "emoji_animated": t.animated,
                        "label": t.label.trim(),
                        "position": i,
                    })
                })
                .collect();
            b.insert("traits".into(), Value::Array(traits));
        }
        if self.games != orig.games {
            b.insert("game_application_ids".into(), json!(self.games.iter().map(|g| g.to_string()).collect::<Vec<_>>()));
        }
        b
    }

    fn toggle_game(&mut self, id: Id) {
        if let Some(i) = self.games.iter().position(|g| *g == id) {
            self.games.remove(i);
        } else if self.games.len() < MAX_GAMES {
            self.games.push(id);
        }
    }
}

/// An emoji picked for trait `i` (past the last: a new trait).
pub(super) fn set_trait_emoji(d: &mut ProfileDraft, i: usize, emoji: String) {
    if let Some(t) = d.traits.get_mut(i) {
        t.emoji = Some(emoji);
        t.emoji_id = None;
        t.animated = false;
    } else if d.traits.len() < MAX_TRAITS {
        d.traits.push(TraitDraft { emoji: Some(emoji), ..Default::default() });
    }
}

/// Where the words typed in the "Add a trait" box wait.
pub(super) fn new_trait_id(g: Id) -> egui::Id {
    egui::Id::new(("ss_new_trait", g.0))
}

/// A section's heading and the line under it, as Discord's page has them.
fn heading(ui: &mut Ui, t: &Theme, text: &str, sub: Option<&str>) {
    ui.label(bold(tr(text)).size(16.0).color(t.header_primary));
    if let Some(sub) = sub {
        ui.add_space(2.0);
        ui.label(RichText::new(tr(sub)).size(14.0).color(t.text_muted));
    }
    ui.add_space(10.0);
}

/// Two colours a few steps apart at most (a saved banner colour shows its preset).
fn near(a: u32, b: u32) -> bool {
    (0..3).all(|i| ((a >> (8 * i)) & 0xff).abs_diff((b >> (8 * i)) & 0xff) <= 12)
}

/// A swatch fading from `top` to `bottom`, with a ring when chosen.
fn banner_swatch(ui: &mut Ui, t: &Theme, size: Vec2, (top, bottom): (u32, u32), selected: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let mut mesh = egui::Mesh::default();
    for (y, c) in [(r.top(), rgb(top)), (r.bottom(), rgb(bottom))] {
        mesh.colored_vertex(pos2(r.left(), y), c);
        mesh.colored_vertex(pos2(r.right(), y), c);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
    if selected {
        ui.painter().rect_stroke(r.shrink(1.0), 2.0, Stroke::new(2.0_f32, t.header_primary));
        ui.painter().rect_stroke(r.shrink(3.0), 1.0, Stroke::new(1.0_f32, t.bg_primary));
    } else if resp.hovered() {
        ui.painter().rect_stroke(r.shrink(1.0), 2.0, Stroke::new(1.0_f32, overlay(0.5)));
    }
    resp
}

impl RustCord {
    /// Server → Server Profile.
    pub(super) fn ss_overview(&self, ui: &mut Ui, t: &Theme, st: &mut Ss, acts: &mut Vec<Act>, g: Id) {
        title(ui, t, "Server Profile");
        help(ui, t, "Customise how your server appears in invite links and, if enabled, in Server Discovery and Announcement Channel messages.");
        ui.add_space(20.0);
        let Some(gs) = self.store.guilds.get(&g) else { return };
        if st.guild.is_none() {
            self.ss_loaded(ui, t, &tag_guild(g), &format!("/guilds/{g}"), acts);
            return;
        }
        let total = ui.available_width();
        let wide = total >= FORM_MIN + 32.0 + CARD_W;
        let form_w = if wide { total - 32.0 - CARD_W } else { total };
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(form_w);
                self.ss_profile_form(ui, t, st, acts, g, form_w);
            });
            if wide {
                ui.add_space(32.0 - ui.spacing().item_spacing.x);
                ui.vertical(|ui| {
                    ui.set_width(CARD_W);
                    self.ss_profile_card(ui, t, st, g, gs);
                });
            }
        });
    }

    fn ss_profile_form(&self, ui: &mut Ui, t: &Theme, st: &mut Ss, acts: &mut Vec<Act>, g: Id, w: f32) {
        let Some(gs) = self.store.guilds.get(&g) else { return };
        let Ss { guild, icon: icon_edit, profile, game_query, .. } = st;
        let Some(edit) = guild.as_mut() else { return };
        let d = &mut edit.cur;

        heading(ui, t, "Name", None);
        input(ui, t, egui::Id::new("ss_guild_name"), &mut d.name, "", 1, 100, w);
        divider(ui, t);

        heading(ui, t, "Icon", Some("We recommend an image of at least 512x512."));
        ui.horizontal(|ui| {
            if btn(ui, t, Btn::Primary, "Change Server Icon", true).clicked() {
                acts.push(Act::PickIcon);
            }
            let has_icon = match &*icon_edit {
                IconEdit::Keep => gs.guild.icon.is_some(),
                IconEdit::New { .. } => true,
                IconEdit::Remove => false,
            };
            if has_icon && btn(ui, t, Btn::CriticalSecondary, "Remove Icon", true).clicked() {
                *icon_edit = IconEdit::Remove;
            }
        });

        // The rest is the server's profile.
        let Some(pe) = profile.as_mut() else {
            divider(ui, t);
            self.ss_loaded(ui, t, &tag_profile(g), &format!("/guilds/{g}/profile"), acts);
            return;
        };
        let p = &mut pe.cur;
        divider(ui, t);

        heading(ui, t, "Banner", None);
        let sw = ((w - 4.0 * GAP) / 5.0).floor();
        let sh = (sw * 0.56).clamp(40.0, 64.0);
        for row in BANNERS.chunks(5) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for preset in row {
                    if banner_swatch(ui, t, vec2(sw, sh), *preset, p.brand.is_some_and(|b| near(b, preset.0))).clicked() {
                        p.brand = Some(preset.0);
                    }
                }
            });
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        divider(ui, t);

        heading(ui, t, "Traits", Some("Add up to 5 traits to show off your server's interests and personality."));
        self.ss_traits(ui, t, p, acts, g, w);
        divider(ui, t);

        heading(ui, t, "Description", Some("How did your server get started? Why should people join?"));
        input(ui, t, egui::Id::new("ss_guild_description"), &mut p.description, "Tell people what your server is about", 3, DESCRIPTION_MAX, w);
        divider(ui, t);

        heading(ui, t, "Games", Some("What games does your server play?"));
        self.ss_games(ui, t, p, game_query, g, w);
    }

    /// The traits, three to a row, each with its emoji, its words and an ×;
    /// then a box for a new one while there are fewer than five.
    fn ss_traits(&self, ui: &mut Ui, t: &Theme, p: &mut ProfileDraft, acts: &mut Vec<Act>, g: Id, w: f32) {
        let cw = ((w - 2.0 * GAP) / 3.0).floor();
        let channel = self.store.guilds.get(&g).and_then(|gs| gs.channels.first().copied());
        let mut remove = None;
        let new_id = new_trait_id(g);
        let mut new_text: String = ui.data(|d| d.get_temp(new_id)).unwrap_or_default();
        let mut add = false;
        let cells = p.traits.len() + usize::from(p.traits.len() < MAX_TRAITS);
        for row in 0..cells.div_ceil(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for i in row * 3..(row * 3 + 3).min(cells) {
                    let existing = i < p.traits.len();
                    Frame::none()
                        .fill(Color32::from_black_alpha(31))
                        .rounding(8.0)
                        .stroke(Stroke::new(1.0_f32, overlay(0.2)))
                        .inner_margin(Margin::symmetric(8.0, 6.0))
                        .show(ui, |ui| {
                            ui.set_width(cw - 16.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                // The emoji: click for the picker.
                                let (er, eresp) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
                                let eresp = eresp.on_hover_text(tr("Select emoji")).on_hover_cursor(CursorIcon::PointingHand);
                                let emoji = p.traits.get(i).and_then(|tr| super::super::emoji_image(tr.emoji_id, tr.emoji.as_deref(), tr.animated));
                                match emoji {
                                    Some(u) => egui::Image::new(u).paint_at(ui, er.shrink(2.0)),
                                    None => {
                                        let c = if eresp.hovered() { t.interactive_hover } else { t.interactive_normal };
                                        ui.painter().text(er.center(), Align2::CENTER_CENTER, icon::EMOJI, icon_font(16.0), c);
                                    }
                                }
                                if eresp.clicked() {
                                    if let Some(channel) = channel {
                                        let at = er.left_bottom() + vec2(0.0, 4.0);
                                        let slot = crate::features::EmojiSlot::Trait(i);
                                        acts.push(Act::Run(Box::new(move |app: &mut RustCord| {
                                            app.open_emoji_picker(crate::features::PickerTarget::Settings { channel, slot }, at)
                                        })));
                                    }
                                }
                                let text_w = (ui.available_width() - if existing { 26.0 } else { 0.0 }).max(30.0);
                                if existing {
                                    ui.add(
                                        TextEdit::singleline(&mut p.traits[i].label)
                                            .id(egui::Id::new(("ss_trait", g.0, i)))
                                            .frame(false)
                                            .char_limit(TRAIT_MAX)
                                            .desired_width(text_w)
                                            .font(FontId::proportional(15.0))
                                            .text_color(t.text_normal),
                                    );
                                    if icon_button(ui, t, icon::X_SMALL_BOLD, true).on_hover_text(tr("Remove")).clicked() {
                                        remove = Some(i);
                                    }
                                } else {
                                    let r = ui.add(
                                        TextEdit::singleline(&mut new_text)
                                            .id(new_id.with("edit"))
                                            .frame(false)
                                            .hint_text(tr("Add a trait"))
                                            .char_limit(TRAIT_MAX)
                                            .desired_width(text_w)
                                            .font(FontId::proportional(15.0))
                                            .text_color(t.text_normal),
                                    );
                                    if r.lost_focus() && !new_text.trim().is_empty() {
                                        add = true;
                                    }
                                }
                            });
                        });
                }
            });
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        if let Some(i) = remove {
            p.traits.remove(i);
        }
        if add && p.traits.len() < MAX_TRAITS {
            p.traits.push(TraitDraft { label: new_text.trim().to_string(), ..Default::default() });
            new_text.clear();
        }
        ui.data_mut(|d| d.insert_temp(new_id, new_text));
    }

    /// The game search, the games chosen (click one to take it away), and
    /// the games the members play that aren't chosen (click one to add it).
    fn ss_games(&self, ui: &mut Ui, t: &Theme, p: &mut ProfileDraft, query: &mut String, g: Id, w: f32) {
        // The search box, Discord's results under it while there are words.
        let r = Frame::none()
            .fill(Color32::from_black_alpha(31))
            .rounding(8.0)
            .stroke(Stroke::new(1.0_f32, overlay(0.2)))
            .inner_margin(Margin::symmetric(10.0, 8.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        TextEdit::singleline(query)
                            .id(egui::Id::new(("ss_game_search", g.0)))
                            .frame(false)
                            .hint_text(tr("Search for a game…"))
                            .char_limit(100)
                            .desired_width(w - 50.0)
                            .font(FontId::proportional(15.0))
                            .text_color(t.text_normal),
                    );
                    let glyph = if query.is_empty() { icon::CHEVRON_DOWN } else { icon::X_SMALL_BOLD };
                    if icon_button(ui, t, glyph, true).clicked() {
                        if query.is_empty() {
                            edit.request_focus();
                        } else {
                            query.clear();
                        }
                    }
                    edit
                })
                .inner
            });
        if r.inner.has_focus() {
            ui.painter().rect_stroke(r.response.rect, 8.0, Stroke::new(1.0_f32, t.text_link));
        }
        let words = game_mentions::normalise(query);
        if let Some(words) = &words {
            let hits = self.compose.games.shown(words);
            let full = p.games.len() >= MAX_GAMES;
            let mut picked = None;
            egui::Area::new(egui::Id::new(("ss_game_results", g.0)))
                .order(Order::Tooltip)
                .fixed_pos(r.response.rect.left_bottom() + vec2(0.0, 4.0))
                .show(ui.ctx(), |ui| {
                    Frame::none().fill(t.bg_floating).rounding(8.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(POPOUT_SHADOW).inner_margin(6.0).show(ui, |ui| {
                        ui.set_width(w - 12.0);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if hits.is_empty() {
                            ui.add_space(6.0);
                            let asked = self.api_pending.iter().any(|tag| tag.starts_with(game_mentions::TAG));
                            let text = if asked { tr("Searching…") } else { tr("No games found") };
                            ui.label(RichText::new(text).size(14.0).color(t.text_muted));
                            ui.add_space(6.0);
                        }
                        ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                            for hit in hits.iter().take(25) {
                                let chosen = p.games.contains(&hit.id);
                                let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::click());
                                let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                                if resp.hovered() {
                                    ui.painter().rect_filled(row, 6.0, overlay(0.16));
                                }
                                let ir = Rect::from_center_size(row.left_center() + vec2(20.0, 0.0), vec2(28.0, 28.0));
                                match hit.icon_url() {
                                    Some(u) => egui::Image::new(u).rounding(6.0).paint_at(ui, ir),
                                    None => {
                                        ui.painter().rect_filled(ir, 6.0, overlay(0.16));
                                        ui.painter().text(ir.center(), Align2::CENTER_CENTER, icon::GAME_CONTROLLER, icon_font(14.0), t.interactive_normal);
                                    }
                                }
                                let name_w = row.width() - 90.0;
                                let galley = ui.painter().layout(hit.name.clone(), medium(15.0), t.text_normal, name_w);
                                ui.painter().with_clip_rect(row).galley(pos2(ir.right() + 12.0, row.center().y - galley.size().y.min(20.0) / 2.0), galley, t.text_normal);
                                if chosen {
                                    ui.painter().text(row.right_center() - vec2(14.0, 0.0), Align2::CENTER_CENTER, icon::CHECK, icon_font(14.0), t.accent);
                                }
                                if resp.clicked() && (chosen || !full) {
                                    picked = Some(hit.id);
                                }
                            }
                        });
                    });
                });
            if let Some(id) = picked {
                p.toggle_game(id);
                query.clear();
            }
        }
        ui.add_space(12.0);
        if p.games.len() >= MAX_GAMES {
            ui.label(RichText::new(trf("You can pick up to {n} games.", &[("n", &MAX_GAMES)])).size(13.0).color(t.text_muted));
            ui.add_space(8.0);
        }
        let cols = (((w + GAP) / (130.0 + GAP)).floor() as usize).clamp(2, 6);
        let tw = ((w - GAP * (cols - 1) as f32) / cols as f32).floor();
        let mut toggled = None;
        let chosen = p.games.clone();
        if self.game_grid(ui, t, &chosen, true, cols, tw, &mut toggled) {
            ui.add_space(4.0);
        }
        // "Your Members Play": what Discord saw the members play, busiest first.
        let mut played: Vec<(u64, Id)> = self
            .api_result(&tag_profile(g))
            .and_then(|r| r.as_ref().ok())
            .and_then(|v| v["game_activity"].as_object())
            .into_iter()
            .flatten()
            .filter_map(|(id, a)| Some((a["activity_score"].as_u64().unwrap_or(0), Id(id.parse().ok()?))))
            .filter(|(_, id)| !p.games.contains(id))
            .collect();
        played.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let played: Vec<Id> = played.into_iter().map(|(_, id)| id).take(cols * 2).collect();
        if !played.is_empty() {
            thin_rule(ui, t);
            ui.label(bold(tr("Your Members Play")).size(13.0).color(t.header_secondary));
            ui.add_space(8.0);
            self.game_grid(ui, t, &played, false, cols, tw, &mut toggled);
        }
        if let Some(id) = toggled {
            p.toggle_game(id);
        }
    }

    /// Game covers in rows, each with its name; a chosen one has a check.
    /// Whether it drew any.
    #[allow(clippy::too_many_arguments)]
    fn game_grid(&self, ui: &mut Ui, t: &Theme, games: &[Id], chosen: bool, cols: usize, tw: f32, toggled: &mut Option<Id>) -> bool {
        let th = (tw * 4.0 / 3.0).round();
        for row in games.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = GAP;
                for id in row {
                    let (cell, resp) = ui.allocate_exact_size(vec2(tw, th + 26.0), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    let cover = Rect::from_min_size(cell.min, vec2(tw, th));
                    let app = self.apps.get(id);
                    if app.is_none() {
                        self.apps_wanted.borrow_mut().insert(*id);
                    }
                    let learned = self.store.games.get(id);
                    ui.painter().rect_filled(cover, 6.0, overlay(0.08));
                    let art = app.and_then(|a| a.cover_url()).or_else(|| {
                        learned.and_then(|(_, icon)| icon.as_ref()).map(|h| format!("https://cdn.discordapp.com/app-icons/{id}/{h}.png?size=256"))
                    });
                    match art {
                        Some(u) => super::super::paint_cover(ui, cover, &u, egui::Rounding::same(6.0)),
                        None => {
                            ui.painter().text(cover.center(), Align2::CENTER_CENTER, icon::GAME_CONTROLLER, icon_font(28.0), t.interactive_normal);
                        }
                    }
                    if resp.hovered() {
                        ui.painter().rect_filled(cover, 6.0, Color32::from_black_alpha(60));
                    }
                    if chosen {
                        let check = Rect::from_min_size(pos2(cover.right() - 24.0, cover.top() + 6.0), vec2(18.0, 18.0));
                        ui.painter().rect_filled(check, 4.0, t.accent);
                        ui.painter().text(check.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(11.0), Color32::WHITE);
                    } else if resp.hovered() {
                        ui.painter().text(cover.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(22.0), Color32::WHITE);
                    }
                    let name = app.map(|a| a.name.as_str()).or(learned.map(|(n, _)| n.as_str())).unwrap_or_default();
                    let mut job = LayoutJob::simple_singleline(name.to_string(), medium(13.0), t.text_normal);
                    job.wrap = egui::text::TextWrapping::truncate_at_width(tw);
                    let galley = ui.painter().layout_job(job);
                    ui.painter().galley(pos2(cover.left(), cover.bottom() + 6.0), galley, t.text_normal);
                    let resp = if name.is_empty() { resp } else { resp.on_hover_text(name) };
                    if resp.clicked() {
                        *toggled = Some(*id);
                    }
                }
            });
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        !games.is_empty()
    }

    /// The card as it will look with the changes made here.
    fn ss_profile_card(&self, ui: &mut Ui, t: &Theme, st: &Ss, g: Id, gs: &crate::store::GuildState) {
        let saved = self.api_result(&tag_profile(g)).and_then(|r| r.as_ref().ok()).and_then(|v| GuildProfile::deserialize(v).ok());
        let mut p = saved.unwrap_or_else(|| GuildProfile { id: g, ..Default::default() });
        p.id = g;
        if let Some(e) = &st.guild {
            p.name = e.cur.name.clone();
        }
        if let Some(e) = &st.profile {
            let d = &e.cur;
            p.description = d.description.trim().to_string();
            p.brand_color_primary = d.brand.map(|c| format!("#{c:06x}"));
            p.traits = d
                .kept_traits()
                .into_iter()
                .map(|t| discord::model::GuildTrait { emoji_id: t.emoji_id, emoji_name: t.emoji.clone(), emoji_animated: t.animated, label: t.label.trim().to_string() })
                .collect();
            p.game_application_ids = d.games.clone();
        }
        let icon = match &st.icon {
            IconEdit::New { uri, preview, .. } => Some(egui::ImageSource::Bytes { uri: uri.clone().into(), bytes: egui::load::Bytes::Shared(preview.clone()) }),
            IconEdit::Remove => None,
            IconEdit::Keep => gs.guild.icon_url(128).map(egui::ImageSource::from),
        };
        Frame::none().fill(t.bg_floating).rounding(12.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).show(ui, |ui| {
            ui.set_width(CARD_W);
            self.guild_card(ui, t, &p, CARD_W, icon, MAX_TRAITS, |_| {});
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Value {
        json!({
            "id": "1", "tag": "SOL", "badge": 6, "badge_color_primary": "#0077ff",
            "description": "Hello", "brand_color_primary": "#c8c3b3",
            "traits": [
                { "emoji_id": null, "emoji_name": "🐧", "emoji_animated": false, "label": "linux", "position": 1 },
                { "emoji_id": null, "emoji_name": "😁", "emoji_animated": false, "label": "amicizie", "position": 0 }
            ],
            "game_application_ids": ["356942674672091136"],
        })
    }

    #[test]
    fn draft_reads_the_profile_in_trait_order() {
        let d = ProfileDraft::from_value(&profile());
        assert_eq!(d.description, "Hello");
        assert_eq!(d.brand, Some(0xc8c3b3));
        assert_eq!(d.traits.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["amicizie", "linux"]);
        assert_eq!(d.games, [Id(356942674672091136)]);
    }

    #[test]
    fn only_what_changed_is_sent_and_never_the_tag() {
        let orig = ProfileDraft::from_value(&profile());
        let mut d = orig.clone();
        assert!(d.body(&orig).is_empty());
        d.brand = Some(0xff1c90);
        d.toggle_game(Id(363445589247131668));
        let b = d.body(&orig);
        assert_eq!(b.keys().map(String::as_str).collect::<Vec<_>>(), ["brand_color_primary", "game_application_ids"]);
        assert_eq!(b["brand_color_primary"], "#ff1c90");
        assert_eq!(b["game_application_ids"], json!(["356942674672091136", "363445589247131668"]));
        assert!(!b.keys().any(|k| k.starts_with("tag") || k.starts_with("badge")));
    }

    #[test]
    fn traits_go_in_order_without_empty_ones() {
        let orig = ProfileDraft::from_value(&profile());
        let mut d = orig.clone();
        d.traits.remove(0);
        d.traits.push(TraitDraft { label: "  ".into(), ..Default::default() });
        set_trait_emoji(&mut d, 2, "🎮".into());
        d.traits[2].label = "gaming".into();
        let b = d.body(&orig);
        assert_eq!(
            b["traits"],
            json!([
                { "emoji_id": null, "emoji_name": "🐧", "emoji_animated": false, "label": "linux", "position": 0 },
                { "emoji_id": null, "emoji_name": "🎮", "emoji_animated": false, "label": "gaming", "position": 1 }
            ])
        );
        // An emptied description is cleared.
        d.description = " ".into();
        assert_eq!(d.body(&orig)["description"], Value::Null);
    }

    #[test]
    fn a_saved_colour_shows_the_nearest_preset() {
        assert!(near(0xc8c3b3, 0xc5c0af));
        assert!(!near(0xc8c3b3, 0xe8c02f));
    }

    #[test]
    fn at_most_five_traits_and_twenty_games() {
        let mut d = ProfileDraft::default();
        for i in 0..7 {
            set_trait_emoji(&mut d, i, "⭐".into());
        }
        assert_eq!(d.traits.len(), MAX_TRAITS);
        for i in 0..30 {
            d.toggle_game(Id(i + 1));
        }
        assert_eq!(d.games.len(), MAX_GAMES);
        d.toggle_game(Id(1));
        assert_eq!(d.games.len(), MAX_GAMES - 1);
    }
}
