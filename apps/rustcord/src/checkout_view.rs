//! Discord's own payment pages (`discord.com/billing/…`), signed in to your
//! account and shown in a window of RustCord's: picking a plan, entering a
//! card and paying happen on Discord's page, as they do for its own app.
//! RustCord adds nothing to that page, and learns nothing from it but the
//! addresses it goes to.

use crate::login_view::{build_hidden, https_host, page_context, short};
use discord::model::Id;
use eframe::egui;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{NewWindowResponse, PageLoadEvent, WebContext, WebView, WebViewBuilder};

/// What there is to pay for or to manage.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    /// Nitro, for you or as a gift; `plan` is the one picked at first.
    Nitro { plan: String, gift: bool },
    SwitchPlan { plan: Option<String> },
    Boosts { guild: Id },
    PaymentMethod,
    Manage,
    PastDue,
    Promotion { code: String },
}

impl Page {
    /// The window's title, in English (Discord's own names).
    pub fn title(&self) -> &'static str {
        match self {
            Page::Nitro { gift: false, .. } => "Get Nitro",
            Page::Nitro { gift: true, .. } => "Gift Nitro",
            Page::SwitchPlan { .. } => "Switch Plans",
            Page::Boosts { .. } => "Purchase Server Boosts",
            Page::PaymentMethod => "Add Payment Method",
            Page::Manage | Page::PastDue => "Manage Subscription",
            Page::Promotion { .. } => "Redeem Promotion",
        }
    }

    /// Its address on discord.com.
    fn path(&self) -> String {
        let mut url = url::Url::parse(SITE).expect("a fixed address");
        let (parts, query): (&[&str], Vec<(&str, String)>) = match self {
            Page::Nitro { plan, gift } => (&["billing", "premium", "subscribe"], vec![("plan_id", plan.clone()), ("gift", gift.to_string())]),
            Page::SwitchPlan { plan } => (&["billing", "premium", "switch-plan"], plan.iter().map(|p| ("plan_id", p.clone())).collect()),
            Page::Boosts { guild } => (&["billing", "guild-subscriptions", "purchase"], vec![("guild_id", guild.to_string())]),
            Page::PaymentMethod => (&["billing", "payment-sources", "create"], vec![]),
            Page::Manage => (&["billing", "premium", "manage"], vec![]),
            Page::PastDue => (&["billing", "premium", "past-due"], vec![]),
            Page::Promotion { code } => (&["billing", "promotions", code], vec![]),
        };
        if let Ok(mut path) = url.path_segments_mut() {
            path.clear().extend(parts);
        }
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url[url::Position::BeforePath..].to_owned()
    }

    /// Dev aid (`RUSTCORD_DEV_VIEW=checkout`): the page as somebody signed out
    /// gets it, for a look at the window without an account.
    pub fn signed_out(&self) -> String {
        format!("https://discord.com{}", self.path())
    }

    /// The address that signs the page in with a hand-over (`token`, made for
    /// `key`) and then goes to it. Both work once: they're never logged.
    pub fn signed_in(&self, key: &str, token: &str) -> String {
        let mut url = url::Url::parse(SITE).expect("a fixed address");
        url.set_path("/billing/login/handoff");
        url.query_pairs_mut().append_pair("handoff_key", key).append_pair("redirect_to", &self.path()).append_pair("handoff_token", token);
        url.into()
    }
}

const SITE: &str = "https://discord.com/";

pub enum Event {
    /// Paid, or cancelled there.
    Done,
    /// A link out of the checkout, for the browser.
    Open(String),
}

/// What it means when the page wants to go to an address.
#[derive(Debug, PartialEq)]
enum Way {
    /// A step of the checkout.
    On,
    /// Back to the app: the page is through.
    Done,
    Out,
}

/// The companies Discord's checkout hands you to for a moment.
fn pays(host: &str) -> bool {
    const PAY: [&str; 6] = ["stripe.com", "paypal.com", "braintreegateway.com", "adyen.com", "cash.app", "hcaptcha.com"];
    PAY.iter().any(|h| host == *h || host.strip_suffix(h).is_some_and(|sub| sub.ends_with('.')))
}

fn way(address: &str) -> Way {
    if address == "about:blank" {
        return Way::On;
    }
    let Ok(url) = url::Url::parse(address) else { return Way::Out };
    if url.scheme() == "discord" {
        return Way::Done;
    }
    let path = url.path();
    match https_host(address).as_deref() {
        Some("discord.com") if path.starts_with("/billing/") || path == "/redeem" => Way::On,
        Some("discord.com") if path == "/" || path == "/app" || path.starts_with("/channels/") => Way::Done,
        Some(host) if pays(host) => Way::On,
        _ => Way::Out,
    }
}

pub struct CheckoutView {
    view: WebView,
    _context: Box<WebContext>,
    events: Receiver<Event>,
    /// Whose page it is right now.
    host: Arc<Mutex<String>>,
    loaded: Arc<AtomicBool>,
    visible: std::cell::Cell<bool>,
}

fn bounds(rect: egui::Rect, ppp: f32) -> wry::Rect {
    wry::Rect {
        position: PhysicalPosition::new((rect.left() * ppp).round() as i32, (rect.top() * ppp).round() as i32).into(),
        size: PhysicalSize::new((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32).into(),
    }
}

impl CheckoutView {
    /// `address`: [`Page::signed_in`]. Nothing the page keeps outlives it.
    pub fn open(parent: &impl HasWindowHandle, ctx: &egui::Context, address: &str, rect: egui::Rect, ppp: f32, background: egui::Color32) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        crate::linux::web_pages_available()?;
        let (send, events) = sync_channel(8);
        let tell = {
            let ctx = ctx.clone();
            move |to: &SyncSender<Event>, event: Event| {
                let _ = to.try_send(event);
                ctx.request_repaint();
            }
        };
        let (host, loaded) = (Arc::new(Mutex::new("discord.com".to_owned())), Arc::new(AtomicBool::new(false)));
        let (page_host, page_loaded, page_ctx) = (host.clone(), loaded.clone(), ctx.clone());
        let (nav, nav_tell) = (send.clone(), tell.clone());
        let (new, new_tell) = (send.clone(), tell.clone());
        let mut context = page_context();
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(address)
            .with_user_agent(discord::fingerprint::user_agent())
            .with_incognito(true)
            .with_devtools(false)
            .with_background_color((background.r(), background.g(), background.b(), 255))
            .with_navigation_handler(move |url| match way(&url) {
                Way::On => true,
                Way::Done => {
                    nav_tell(&nav, Event::Done);
                    false
                }
                // On Linux wry asks about the frames in the page too, without
                // saying so (a bank's own page is one): `hold_page` judges the
                // page itself there.
                Way::Out if cfg!(target_os = "linux") => url.starts_with("https://") || url == "about:srcdoc" || url.starts_with("blob:"),
                Way::Out => {
                    leave(&url, |url| nav_tell(&nav, Event::Open(url)));
                    false
                }
            })
            .with_new_window_req_handler(move |url, features| {
                if https_host(&url).is_some_and(|h| pays(&h)) || way(&url) == Way::On {
                    return popup(&url, features);
                }
                leave(&url, |url| new_tell(&new, Event::Open(url)));
                NewWindowResponse::Deny
            })
            .with_download_started_handler(|_, _| false)
            .with_on_page_load_handler(move |event, url| {
                match event {
                    PageLoadEvent::Started => {
                        if let (Ok(mut host), Some(new)) = (page_host.lock(), https_host(&url)) {
                            *host = new;
                        }
                    }
                    PageLoadEvent::Finished => page_loaded.store(true, Ordering::Relaxed),
                }
                page_ctx.request_repaint();
            })
            .with_bounds(bounds(rect, ppp));
        let view = build_hidden(builder, parent).map_err(|e| e.to_string())?;
        #[cfg(target_os = "linux")]
        hold_page(&view, move |url| leave(url, |url| tell(&send, Event::Open(url))));
        #[cfg(not(target_os = "linux"))]
        drop((send, tell));
        Ok(Self { view, _context: context, events, host, loaded, visible: true.into() })
    }

    pub fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    pub fn host(&self) -> String {
        self.host.lock().map(|h| h.clone()).unwrap_or_default()
    }

    /// Whether the first page has come.
    pub fn loaded(&self) -> bool {
        self.loaded.load(Ordering::Relaxed)
    }

    pub fn set_bounds(&self, rect: egui::Rect, ppp: f32) {
        let _ = self.view.set_bounds(bounds(rect, ppp));
    }

    pub fn set_visible(&self, visible: bool) {
        if self.visible.replace(visible) != visible {
            let _ = self.view.set_visible(visible);
        }
    }
}

/// A link out of the checkout: the browser's, if it's a web address.
fn leave(url: &str, open: impl FnOnce(String)) {
    if crate::embed_view::is_web(url) {
        log::info!("checkout: opening {} in the browser", short(url));
        open(url.to_owned());
    } else {
        log::warn!("checkout: blocked {}", short(url));
    }
}

/// Stops the page itself (not a frame in it) from leaving the checkout.
#[cfg(target_os = "linux")]
fn hold_page(view: &WebView, left: impl Fn(&str) + 'static) {
    use webkit2gtk::{LoadEvent, WebViewExt};
    use wry::WebViewExtUnix;
    view.webview().connect_load_changed(move |page, event| {
        let there = page.uri().unwrap_or_default();
        if matches!(event, LoadEvent::Started | LoadEvent::Redirected) && way(&there) == Way::Out {
            page.stop_loading();
            left(&there);
        }
    });
}

/// PayPal and the like ask in a window of their own, which has to be able to
/// answer the page that opened it. Its title says whose page it is.
#[cfg(target_os = "linux")]
fn popup(url: &str, features: wry::NewWindowFeatures) -> NewWindowResponse {
    use gtk::prelude::*;
    use webkit2gtk::WebViewExt;
    use wry::{WebViewBuilderExtUnix, WebViewExtUnix};
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_default_size(560, 760);
    window.set_title(&https_host(url).unwrap_or_default());
    let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
    window.add(&inside);
    let built = WebViewBuilder::new()
        .with_related_view(features.opener.webview)
        .with_devtools(false)
        .with_navigation_handler(|url| url.starts_with("https://") || url.starts_with("about:") || url.starts_with("blob:"))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_download_started_handler(|_, _| false)
        .build_gtk(&inside);
    let view = match built {
        Ok(view) => view,
        Err(e) => {
            log::warn!("checkout: couldn't open the window for {}: {e}", short(url));
            window.close();
            return NewWindowResponse::Deny;
        }
    };
    let page = view.webview();
    let title = window.downgrade();
    page.connect_uri_notify(move |page| {
        if let (Some(window), Some(host)) = (title.upgrade(), page.uri().and_then(|u| https_host(&u))) {
            window.set_title(&host);
        }
    });
    // (A page that closes itself is destroyed by wry; its window goes with it.)
    let empty = window.downgrade();
    page.connect_destroy(move |_| {
        if let Some(window) = empty.upgrade() {
            window.close();
        }
    });
    // (The page lives as long as its window.)
    let view = std::cell::RefCell::new(Some(view));
    window.connect_destroy(move |_| drop(view.borrow_mut().take()));
    window.show_all();
    log::info!("checkout: opened a window for {}", short(url));
    NewWindowResponse::Create { webview: page }
}

/// (WebView2 and WebKit open it themselves.)
#[cfg(not(target_os = "linux"))]
fn popup(url: &str, _: wry::NewWindowFeatures) -> NewWindowResponse {
    log::info!("checkout: opened a window for {}", short(url));
    NewWindowResponse::Allow
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_have_discords_addresses() {
        let path = |p: Page| p.path();
        assert_eq!(path(Page::Nitro { plan: "511651880837840896".into(), gift: false }), "/billing/premium/subscribe?plan_id=511651880837840896&gift=false");
        assert_eq!(path(Page::Nitro { plan: "1".into(), gift: true }), "/billing/premium/subscribe?plan_id=1&gift=true");
        assert_eq!(path(Page::SwitchPlan { plan: None }), "/billing/premium/switch-plan");
        assert_eq!(path(Page::SwitchPlan { plan: Some("2".into()) }), "/billing/premium/switch-plan?plan_id=2");
        assert_eq!(path(Page::Boosts { guild: Id(5) }), "/billing/guild-subscriptions/purchase?guild_id=5");
        assert_eq!(path(Page::PaymentMethod), "/billing/payment-sources/create");
        // A code is one part of the address, whatever is in it.
        assert_eq!(path(Page::Promotion { code: "a/../b?c#d".into() }), "/billing/promotions/a%2F..%2Fb%3Fc%23d");
    }

    #[test]
    fn a_page_is_signed_in_first() {
        let address = Page::Boosts { guild: Id(5) }.signed_in("a-key", "to+ken&x=1");
        let url = url::Url::parse(&address).unwrap();
        assert_eq!((url.host_str(), url.path()), (Some("discord.com"), "/billing/login/handoff"));
        let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let want = [("handoff_key", "a-key"), ("redirect_to", "/billing/guild-subscriptions/purchase?guild_id=5"), ("handoff_token", "to+ken&x=1")];
        assert_eq!(query, want.map(|(k, v)| (k.to_owned(), v.to_owned())));
        assert_eq!(way(&address), Way::On);
        // The log only ever sees this much of it.
        assert_eq!(short(&address), "https://discord.com/billing/login/handoff");
    }

    #[test]
    fn the_window_stays_on_the_checkout() {
        for on in ["https://discord.com/billing/premium/subscribe?plan_id=1", "https://discord.com/redeem", "https://hooks.stripe.com/3d_secure/x", "https://www.paypal.com/checkoutnow", "about:blank"] {
            assert_eq!(way(on), Way::On, "{on}");
        }
        for out in [
            "https://discord.com/terms",
            "https://support.discord.com/hc/en-us",
            "http://discord.com/billing/premium/subscribe",
            "https://discord.com.example.net/billing/premium/subscribe",
            "https://discord.com@example.net/billing/premium/subscribe",
            "https://notpaypal.com/",
            "https://paypal.com.example.net/",
            "javascript:alert(1)",
            "file:///etc/passwd",
        ] {
            assert_eq!(way(out), Way::Out, "{out}");
        }
    }

    #[test]
    fn going_back_to_the_app_ends_it() {
        for done in ["https://discord.com/app?result_type=premium", "https://discord.com/app?result_type=cancel", "https://discord.com/channels/@me", "https://discord.com/", "discord://"] {
            assert_eq!(way(done), Way::Done, "{done}");
        }
    }

    /// By hand (`--ignored`): needs a screen and discord.com.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "opens windows"]
    fn a_pop_up_answers_the_page_that_opened_it() {
        use gtk::prelude::*;
        use std::time::{Duration, Instant};
        use webkit2gtk::{SettingsExt, WebViewExt};
        use wry::{WebViewBuilderExtUnix, WebViewExtUnix};
        gtk::init().unwrap();
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        let inside = gtk::Box::new(gtk::Orientation::Vertical, 0);
        window.add(&inside);
        let view = WebViewBuilder::new().with_new_window_req_handler(|url, features| popup(&url, features)).build_gtk(&inside).unwrap();
        window.show_all();
        let page = view.webview();
        WebViewExt::settings(&page).unwrap().set_javascript_can_open_windows_automatically(true);
        page.load_html(
            "<script>const w = open('https://discord.com/robots.txt'); const seen = [];
             setInterval(() => { const at = w ? (w.closed ? 'closed' : w.location.pathname) : 'blocked'; if (seen.at(-1) != at) seen.push(at);
             document.title = seen.join(' '); if (at == '/robots.txt') w.close(); }, 50);</script>",
            Some("https://discord.com/billing/test"),
        );
        let windows = || gtk::Window::list_toplevels().iter().filter(|w| w.is_visible()).count();
        let (start, mut most) = (Instant::now(), 0);
        while start.elapsed() < Duration::from_secs(30) && !(windows() == 1 && page.title().is_some_and(|t| t.ends_with("closed"))) {
            while gtk::events_pending() {
                gtk::main_iteration_do(false);
            }
            most = most.max(windows());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(page.title().as_deref(), Some("blank /robots.txt closed"));
        assert_eq!((most, windows()), (2, 1));
    }

    #[test]
    fn only_web_links_reach_the_browser() {
        let opened = |url: &str| {
            let mut got = None;
            leave(url, |url| got = Some(url));
            got
        };
        assert_eq!(opened("https://discord.com/terms").as_deref(), Some("https://discord.com/terms"));
        assert_eq!(opened("file:///etc/passwd"), None);
        assert_eq!(opened("javascript:alert(1)"), None);
    }
}
