//! Server Settings → Server Web Page: what a server shows in Discovery and on
//! its page at discord.com/servers, and whether that page is published.

use super::community_pages::save_bar;
use super::safety_pages::{dialog, first_frame, heading, release_escape, run, tag_guild_patch};
use super::{btn, combo, divider, help, icon_button, input, link, prepare_image, title, Act, Btn, Theme, IMAGE_EXTS};
use crate::app::RustCord;
use crate::features::{EmojiSlot, PickedEmoji, PickerTarget};
use crate::i18n::{tr, trf};
use crate::style::{bold, icon, icon_font};
use discord::model::Id;
use eframe::egui::{self, vec2, Align2, Checkbox, RichText, Rounding, Sense, Ui};
use reqwest::Method;
use serde_json::{json, Value};

const CATEGORIES: &str = "ss:web-page:categories";
const MAX_SUBCATEGORIES: usize = 5;
const REASONS: usize = 4;
const MAX_LINKS: usize = 9;
const ABOUT: std::ops::RangeInclusive<usize> = 300..=2400;
const REASON: std::ops::RangeInclusive<usize> = 10..=128;
const HINTS: [&str; REASONS] = [
    "ex: We hold weekly study group sessions",
    "ex: Tips for keeping your house plants healthy",
    "ex: Feedback on your art",
    "ex: Find other players for your group",
];

#[derive(Clone, PartialEq, Debug, Default)]
struct Reason {
    text: String,
    emoji: Option<String>,
}

#[derive(Clone, PartialEq, Debug, Default)]
struct Draft {
    /// The server's own description, saved with the server.
    description: String,
    category: u64,
    reasons: Vec<Reason>,
    links: Vec<String>,
    about: String,
}

impl Draft {
    fn parse(v: &Value, description: &str) -> Option<Draft> {
        let mut reasons: Vec<Reason> = v["reasons_to_join"]
            .as_array()?
            .iter()
            .map(|r| Reason { text: r["reason"].as_str().unwrap_or_default().into(), emoji: r["emoji_name"].as_str().map(String::from) })
            .collect();
        reasons.resize(reasons.len().max(REASONS), Reason::default());
        Some(Draft {
            description: description.into(),
            category: v["primary_category_id"].as_u64().unwrap_or(0),
            reasons,
            links: v["social_links"].as_array()?.iter().filter_map(Value::as_str).map(String::from).collect(),
            about: v["about"].as_str().unwrap_or_default().into(),
        })
    }

    /// Discord takes the whole page back; what isn't edited here goes back as it came.
    fn body(&self, loaded: &Value, publish: Option<bool>) -> Value {
        let mut body = json!({
            "primary_category_id": self.category,
            "keywords": loaded["keywords"],
            "emoji_discoverability_enabled": loaded["emoji_discoverability_enabled"],
            "partner_actioned_timestamp": loaded["partner_actioned_timestamp"],
            "partner_application_timestamp": loaded["partner_application_timestamp"],
            "reasons_to_join": loaded["reasons_to_join"],
            "social_links": self.links.iter().filter(|l| !l.is_empty()).collect::<Vec<_>>(),
            "about": self.about,
        });
        if Draft::parse(loaded, "").is_none_or(|was| was.reasons != self.reasons) {
            body["reasons_to_join"] = self.reasons.iter().map(|r| json!({ "reason": r.text, "emoji_name": r.emoji })).collect();
        }
        if about_untouched(loaded, &self.about) {
            body["about"] = Value::Null;
        }
        // (A page Discord publishes by itself takes no say in it.)
        if let Some(on) = publish.or(loaded["is_published"].as_bool()).filter(|_| loaded["automatic_pages"] != true) {
            body["is_published"] = json!(on);
        }
        body
    }

    /// What a page needs, and whether it's there.
    fn requirements(&self, cover: bool) -> [(&'static str, bool); 4] {
        let done = |r: &Reason| REASON.contains(&r.text.chars().count()) && r.emoji.is_some();
        let empty = |r: &Reason| r.text.is_empty() && r.emoji.is_none();
        [
            ("Upload a cover image", cover),
            ("Short description", !self.description.is_empty()),
            ("About your server", ABOUT.contains(&self.about.chars().count())),
            ("Reasons to join", self.reasons.iter().all(|r| done(r) || empty(r)) && self.reasons.iter().filter(|r| done(r)).count() >= 2),
        ]
    }
}

fn about_untouched(loaded: &Value, about: &str) -> bool {
    loaded["about"].is_null() && about.is_empty()
}

/// A link is a whole address; typed without its start, it gets one.
fn whole_link(l: &str) -> String {
    let l = l.trim();
    match l.is_empty() || l.starts_with("https://") || l.starts_with("http://") {
        true => l.into(),
        false => format!("https://{l}"),
    }
}

#[derive(Clone, Default)]
struct PageUi {
    draft: Option<(Draft, Draft)>,
    /// The reason an emoji is being picked for.
    picking: Option<usize>,
    sending: bool,
    /// "Disable landing page" waits for a yes (servers with a vanity link).
    asking: bool,
    error: Option<String>,
}

fn state_id(g: Id) -> egui::Id {
    egui::Id::new(("ss_web_page", g.0))
}
pub(super) fn tag(g: Id) -> String {
    format!("ss:web-page:{g}")
}
fn tag_save(g: Id) -> String {
    format!("ss:web-page:save:{g}")
}
fn tag_slug(g: Id) -> String {
    format!("ss:web-page:slug:{g}")
}
fn tag_subcategory(g: Id) -> String {
    format!("ss:web-page:subcategory:{g}")
}
fn path(g: Id) -> String {
    format!("/guilds/{g}/discovery-metadata")
}

/// The drafts go with the account.
pub(super) fn forget(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove_by_type::<PageUi>());
}

impl RustCord {
    pub(super) fn web_page_published(&self, g: Id) -> bool {
        self.api_result(&tag(g)).and_then(|r| r.as_ref().ok()).is_some_and(|v| v["is_published"] == true)
    }

    pub(super) fn ss_web_page(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id) {
        let key = state_id(g);
        let mut st = ui.data(|d| d.get_temp::<PageUi>(key)).unwrap_or_default();
        let clean = st.draft.as_ref().is_none_or(|(a, b)| a == b) && !st.sending;
        // Read again at each visit: a save sends the whole page back.
        if first_frame(ui, "web_page", g) && clean && !self.api_busy(&tag(g)) {
            ui.data_mut(|d| d.insert_temp(key, PageUi::default()));
            acts.push(run(move |app| {
                app.api_get_once(CATEGORIES, format!("/discovery/categories?locale={}&primary_only=false", crate::i18n::locale()));
                app.api_take(&tag_slug(g));
                app.api(&tag_slug(g), Method::GET, format!("/index/servers/{g}"), None);
                app.api_take(&tag(g));
                app.api(&tag(g), Method::GET, path(g), None);
            }));
            ui.ctx().request_repaint();
            return;
        }
        title(ui, t, "Server Web Page");
        let Some(loaded) = self.ss_loaded(ui, t, &tag(g), &path(g), acts) else { return };
        let Some(gs) = self.store.guilds.get(&g) else { return };
        if st.draft.is_none() {
            let Some(d) = Draft::parse(loaded, gs.guild.description.as_deref().unwrap_or_default()) else {
                ui.label(RichText::new(tr("Couldn't load this: Discord's answer is missing parts of the page.")).color(t.danger));
                if btn(ui, t, Btn::Secondary, "Try Again", true).clicked() {
                    acts.push(Act::Refetch(tag(g), path(g)));
                }
                return;
            };
            st.draft = Some((d.clone(), d));
        }
        self.web_page_answers(acts, g);
        self.web_page_body(ui, t, acts, g, loaded, &mut st);
        ui.data_mut(|d| d.insert_temp(key, st));
    }

    fn web_page_answers(&self, acts: &mut Vec<Act>, g: Id) {
        self.poll_guild_patch(acts, g);
        self.on_answer(acts, tag_save(g), move |app, r| {
            let ctx = app.ctx.clone();
            let mut st = ctx.data(|d| d.get_temp::<PageUi>(state_id(g))).unwrap_or_default();
            st.sending = false;
            match r {
                Ok(v) => {
                    let description = st.draft.take().map(|(_, d)| d.description).unwrap_or_default();
                    st.draft = Draft::parse(&v, &description).map(|d| (d.clone(), d));
                    // (The page's address is made when it's published.)
                    if v["is_published"] == true && !matches!(app.api_result(&tag_slug(g)), Some(Ok(_))) {
                        app.api_take(&tag_slug(g));
                        app.api(&tag_slug(g), Method::GET, format!("/index/servers/{g}"), None);
                    }
                    app.api_results.insert(tag(g), Ok(v));
                }
                Err(e) => st.error = Some(e),
            }
            ctx.data_mut(|d| d.insert_temp(state_id(g), st));
        });
        self.on_answer(acts, tag_subcategory(g), move |app, r| match r {
            Ok(_) => app.api_refresh(&tag(g), path(g)),
            Err(e) => app.toast(e, true),
        });
    }

    fn web_page_body(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, loaded: &Value, st: &mut PageUi) {
        let Some((saved, mut d)) = st.draft.clone() else { return };
        let Some(gs) = self.store.guilds.get(&g) else { return };
        let published = loaded["is_published"] == true;
        let automatic = loaded["automatic_pages"] == true;
        let w = ui.available_width();
        let discoverable = crate::ui::guild_pages::has_feature(&gs.guild, "DISCOVERABLE");
        help(ui, t, match (automatic, discoverable) {
            (false, _) => "Help people find and join your community more easily with a landing page on discord.com. Your page won’t go live until it’s published.",
            (true, true) => "Because your server is Discoverable, it has a page on discord.com that people can find through web search. Edit it here. To take the page down, make the server not Discoverable in Access.",
            (true, false) => "When your server is Discoverable, it gets a page on discord.com that people can find through web search. You can edit the page here now.",
        });
        let slug = self.api_result(&tag_slug(g)).and_then(|r| r.as_ref().ok()).and_then(|v| v["seo"]["canonical_url"].as_str());
        if let Some(url) = slug.filter(|u| published && u.starts_with("https://discord.com/servers/")) {
            ui.add_space(16.0);
            heading(ui, t, "Published Page Url");
            ui.horizontal(|ui| {
                ui.label(RichText::new(url).size(14.0).color(t.text_normal));
                if link(ui, "Copy", t.text_link).clicked() {
                    ui.output_mut(|o| o.copied_text = url.to_owned());
                }
                if link(ui, "View Page", t.text_link).clicked() {
                    crate::ui::leaving::open_link(ui.ctx(), url);
                }
            });
        }

        divider(ui, t);
        self.web_page_categories(ui, t, acts, g, loaded, &mut d);

        divider(ui, t);
        heading(ui, t, "Discovery listing cover image");
        help(ui, t, "This image will be displayed on both your Discovery Listing and Server Web Page. The recommended minimum size is 1920x1080 and recommended aspect ratio is 16:9.");
        ui.add_space(10.0);
        let (cover, _) = ui.allocate_exact_size(vec2(240.0, 135.0), Sense::hover());
        ui.painter().rect_filled(cover, 8.0, t.bg_secondary);
        match &gs.guild.discovery_splash {
            Some(h) => egui::Image::new(format!("https://cdn.discordapp.com/discovery-splashes/{g}/{h}.jpg?size=512")).rounding(Rounding::same(8.0)).paint_at(ui, cover),
            None => drop(ui.painter().text(cover.center(), Align2::CENTER_CENTER, icon::IMAGE_PLUS, icon_font(28.0), t.text_muted)),
        }
        ui.add_space(8.0);
        if btn(ui, t, Btn::Secondary, "Upload Background", !self.guild_saving(g)).clicked() {
            acts.push(run(move |app| app.upload_discovery_splash(g)));
        }

        divider(ui, t);
        heading(ui, t, "Server Description");
        help(ui, t, "Let people know what your server is about in one to two lines.");
        ui.add_space(8.0);
        let example = "This server is all about hanging with friends, sharing pet pics, and Gregorian chanting.";
        input(ui, t, egui::Id::new(("web_page_description", g.0)), &mut d.description, example, 3, 300, w);
        d.description.retain(|c| c != '\n');

        divider(ui, t);
        heading(ui, t, "Reasons to join your server");
        help(ui, t, "What are the fun activities that happen in your community? These will display on your server’s web page.");
        ui.add_space(8.0);
        self.web_page_reasons(ui, t, acts, g, &mut d, st);

        divider(ui, t);
        heading(ui, t, "About your community");
        help(ui, t, "Describe your community in more depth. What does a prospective member need to know, and why should they join?");
        ui.add_space(8.0);
        input(ui, t, egui::Id::new(("web_page_about", g.0)), &mut d.about, example, 10, *ABOUT.end(), w);
        let count = d.about.chars().count();
        let short = count > 0 && !ABOUT.contains(&count);
        ui.label(RichText::new(format!("{count} / {}", ABOUT.end())).size(12.0).color(if short { t.danger } else { t.text_muted }));

        divider(ui, t);
        heading(ui, t, "Social Links");
        help(ui, t, "Display up to 9 of your official social media accounts on your page by linking them here.");
        ui.add_space(8.0);
        let mut gone = None;
        for (i, l) in d.links.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let field = input(ui, t, egui::Id::new(("web_page_link", g.0, i)), l, "ex: https://twitter.com/discord", 1, 150, w - 40.0);
                if field.lost_focus() {
                    *l = whole_link(l);
                }
                if icon_button(ui, t, icon::DELETE, true).on_hover_text(tr("Remove")).clicked() {
                    gone = Some(i);
                }
            });
            ui.add_space(6.0);
        }
        if let Some(i) = gone {
            d.links.remove(i);
        }
        if btn(ui, t, Btn::Secondary, "Add another", d.links.len() < MAX_LINKS).clicked() {
            d.links.push(String::new());
        }

        let mut publish = None;
        if published && !automatic {
            divider(ui, t);
            heading(ui, t, "Disable landing page");
            help(ui, t, "Removes your landing page from the web. Publishing your page again will re-enable it.");
            ui.add_space(8.0);
            if btn(ui, t, Btn::Critical, "Disable landing page", !st.sending).clicked() {
                match gs.guild.vanity_url_code {
                    Some(_) => st.asking = true,
                    None => publish = Some(false),
                }
            }
        }
        let needs = d.requirements(gs.guild.discovery_splash.is_some());
        if if automatic { needs.iter().any(|n| !n.1) } else { !published } {
            divider(ui, t);
            heading(ui, t, if automatic { "Ways to improve your page" } else { "Requirements" });
            for (label, done) in needs {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if done { icon::CHECK } else { icon::CLOSE }).font(icon_font(16.0)).color(if done { t.text_normal } else { t.danger }));
                    ui.label(RichText::new(tr(label)).size(14.0).color(t.text_normal));
                });
            }
            if !automatic {
                ui.add_space(8.0);
                if btn(ui, t, Btn::Primary, "Publish Landing Page", needs.iter().all(|n| n.1) && !st.sending).clicked() {
                    publish = Some(true);
                }
            }
        }
        if st.asking {
            let mut sure = false;
            let mut back = false;
            let cancel = dialog(
                ui,
                t,
                "web_page_disable",
                440.0,
                |ui| {
                    ui.label(bold(tr("Disable landing page")).size(20.0).color(t.header_primary));
                    ui.add_space(14.0);
                    help(ui, t, "Disabling your Server Web Page will not remove your vanity URL. You can manage your vanity URL from the Server Settings > Invites page.");
                },
                |ui| {
                    sure = btn(ui, t, Btn::Critical, "Disable", true).clicked();
                    ui.add_space(8.0);
                    back = link(ui, "Cancel", t.text_normal).clicked();
                },
            );
            if cancel || sure || back {
                release_escape(ui, "web_page_disable");
                st.asking = false;
            }
            publish = publish.or(sure.then_some(false));
        }
        if let Some(e) = &st.error {
            ui.add_space(12.0);
            ui.label(RichText::new(trf("Failed to save changes: {e}", &[("e", e)])).color(t.danger));
        }

        let mut save = false;
        let mut reset = false;
        if saved != d {
            ui.add_space(80.0);
            (save, reset) = save_bar(ui, t, st.sending);
        }
        if reset {
            d = saved.clone();
            st.error = None;
        } else if (save || publish.is_some()) && !st.sending {
            d.links = d.links.iter().map(|l| whole_link(l)).filter(|l| !l.is_empty()).collect();
            let body = d.body(loaded, publish);
            let described = (saved.description != d.description).then(|| json!({ "description": d.description }));
            (st.sending, st.error) = (true, None);
            acts.push(run(move |app| {
                if let Some(body) = described {
                    app.api(&tag_guild_patch(g), Method::PATCH, format!("/guilds/{g}"), Some(body));
                }
                app.api(&tag_save(g), Method::PATCH, path(g), Some(body));
            }));
        }
        st.draft = Some((saved, d));
    }

    /// The category waits for the save; subcategories are saved as they're picked.
    fn web_page_categories(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, loaded: &Value, d: &mut Draft) {
        heading(ui, t, "Category");
        help(ui, t, "Categories help Discord users discover communities that interest them. If you’ve already set one that you’re happy with, there’s no need to change it.");
        ui.add_space(8.0);
        let all = match self.api_result(CATEGORIES) {
            Some(Ok(v)) => v.as_array().map(Vec::as_slice).unwrap_or_default(),
            Some(Err(e)) => {
                ui.label(RichText::new(e).size(14.0).color(t.danger));
                return;
            }
            None => {
                ui.spinner();
                return;
            }
        };
        let named = |c: &Value| c["name"].as_str().or(c["name"]["default"].as_str()).unwrap_or_default().to_owned();
        let known: Vec<(u64, String, bool)> = all.iter().filter_map(|c| Some((c["id"].as_u64()?, named(c), c["is_primary"] == true))).collect();
        let current = known.iter().find(|c| c.0 == d.category && d.category != 0).map_or_else(|| tr("Select").to_owned(), |c| c.1.clone());
        combo(ui, "web_page_category", 320.0, current.into(), |ui| {
            for (id, name, _) in known.iter().filter(|c| c.2) {
                ui.selectable_value(&mut d.category, *id, name);
            }
        });
        ui.add_space(16.0);
        heading(ui, t, "Subcategories");
        let chosen: Vec<u64> = loaded["category_ids"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect();
        let names: Vec<&str> = known.iter().filter(|c| chosen.contains(&c.0)).map(|c| c.1.as_str()).collect();
        let shown = if names.is_empty() { tr("Select").to_owned() } else { names.join(", ") };
        let busy = self.api_busy(&tag_subcategory(g)) || self.api_busy(&tag(g));
        combo(ui, "web_page_subcategories", 320.0, shown.into(), |ui| {
            for (id, name, _) in &known {
                let mut on = chosen.contains(id);
                let free = !busy && (on || chosen.len() < MAX_SUBCATEGORIES);
                if ui.add_enabled(free, Checkbox::new(&mut on, name)).changed() {
                    let (method, path) = (if on { Method::PUT } else { Method::DELETE }, format!("/guilds/{g}/discovery-categories/{id}"));
                    acts.push(run(move |app| app.api(&tag_subcategory(g), method, path, None)));
                }
            }
        });
    }

    fn web_page_reasons(&self, ui: &mut Ui, t: &Theme, acts: &mut Vec<Act>, g: Id, d: &mut Draft, st: &mut PageUi) {
        let left = ui.data(|d| d.get_temp::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
        if let Some((EmojiSlot::WebPage, picked)) = left {
            ui.data_mut(|d| d.remove::<(EmojiSlot, PickedEmoji)>(EmojiSlot::pick_id()));
            if let (PickedEmoji::Unicode(e), Some(r)) = (picked, st.picking.take().and_then(|i| d.reasons.get_mut(i))) {
                r.emoji = Some(e);
            }
        }
        let w = ui.available_width();
        let channel = self.store.guilds.get(&g).and_then(|s| s.channels.first().copied());
        for (i, r) in d.reasons.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let face = r.emoji.as_deref().and_then(|e| crate::ui::emoji_image(None, Some(e), false));
                let (at, pick) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                crate::ui::a11y(&pick, egui::WidgetType::Button, tr("Choose emoji"));
                ui.painter().rect_filled(at, 6.0, if pick.hovered() { t.bg_hover } else { t.bg_secondary });
                match face {
                    Some(url) => egui::Image::new(url).paint_at(ui, at.shrink(5.0)),
                    None => drop(ui.painter().text(at.center(), Align2::CENTER_CENTER, icon::EMOJI, icon_font(18.0), t.interactive_normal)),
                }
                if let Some(channel) = channel.filter(|_| pick.clicked()) {
                    st.picking = Some(i);
                    let corner = at.right_top();
                    acts.push(run(move |app| app.open_emoji_picker(PickerTarget::Settings { channel, slot: EmojiSlot::WebPage }, corner)));
                }
                input(ui, t, egui::Id::new(("web_page_reason", g.0, i)), &mut r.text, HINTS[i.min(REASONS - 1)], 1, *REASON.end(), w - 80.0);
                if *r != Reason::default() && icon_button(ui, t, icon::CLOSE, true).on_hover_text(tr("Clear")).clicked() {
                    *r = Reason::default();
                }
            });
            let count = r.text.chars().count();
            if count > 0 && !REASON.contains(&count) {
                let text = trf("Must be between {min} and {max} characters.", &[("min", REASON.start()), ("max", REASON.end())]);
                ui.label(RichText::new(text).size(12.0).color(t.danger));
            }
            ui.add_space(6.0);
        }
    }

    fn upload_discovery_splash(&mut self, g: Id) {
        let Some(path) = rfd::FileDialog::new().set_title(tr("Choose an image")).add_filter(tr("Images"), &IMAGE_EXTS).pick_file() else { return };
        match prepare_image(&path, 1920, 10 << 20) {
            Ok(img) => {
                let md5 = discord::http::md5_header(&[(Some("GUILD_DISCOVERY_SPLASH"), &img.source)]);
                self.api_with(&tag_guild_patch(g), Method::PATCH, format!("/guilds/{g}"), Some(json!({ "discovery_splash": img.data_uri })), md5);
            }
            Err(e) => self.toast(e, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded() -> Value {
        json!({
            "primary_category_id": 5, "category_ids": [44], "keywords": ["rust"], "emoji_discoverability_enabled": true,
            "partner_actioned_timestamp": null, "partner_application_timestamp": null, "is_published": false,
            "reasons_to_join": [], "social_links": ["https://github.com/rust-lang"], "about": null,
        })
    }

    #[test]
    fn a_save_sends_back_what_was_not_edited() {
        let v = loaded();
        let mut d = Draft::parse(&v, "Crabs").unwrap();
        let same = d.body(&v, None);
        for key in ["keywords", "emoji_discoverability_enabled", "reasons_to_join", "social_links", "about", "is_published"] {
            assert_eq!(same[key], v[key], "{key}");
        }
        assert!(same.get("category_ids").is_none());
        d.reasons[0] = Reason { text: "Weekly crab races".into(), emoji: Some("🦀".into()) };
        d.links.push(String::new());
        let body = d.body(&v, Some(true));
        assert_eq!(body["reasons_to_join"][0], json!({ "reason": "Weekly crab races", "emoji_name": "🦀" }));
        assert_eq!((body["reasons_to_join"].as_array().unwrap().len(), &body["social_links"], &body["is_published"]), (4, &v["social_links"], &json!(true)));
    }

    #[test]
    fn an_automatic_page_is_not_published_by_hand() {
        let mut v = loaded();
        v["automatic_pages"] = json!(true);
        assert!(Draft::parse(&v, "").unwrap().body(&v, None).get("is_published").is_none());
    }

    #[test]
    fn half_an_answer_is_not_an_empty_page() {
        assert_eq!(Draft::parse(&json!({ "primary_category_id": 5 }), ""), None);
    }

    #[test]
    fn a_page_needs_two_whole_reasons() {
        let mut d = Draft { description: "a".into(), about: "é".repeat(300), reasons: vec![Reason::default(); 4], ..Default::default() };
        let reason = Reason { text: "Weekly races".into(), emoji: Some("🦀".into()) };
        d.reasons[0] = reason.clone();
        assert_eq!(d.requirements(true).map(|r| r.1), [true, true, true, false]);
        d.reasons[1] = reason;
        assert!(d.requirements(true).iter().all(|r| r.1));
        d.reasons[2].text = "short".into();
        assert!(!d.requirements(true)[3].1);
    }

    #[test]
    fn a_link_gets_its_start() {
        assert_eq!((whole_link("x.com/rust"), whole_link("http://a.b"), whole_link("  ")), ("https://x.com/rust".into(), "http://a.b".into(), String::new()));
    }
}
