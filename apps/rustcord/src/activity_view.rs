//! An Activity's page: an app's own web page (`<app>.discordsays.com`) in an
//! embedded web view, over the place the call or the chat leaves for it.
//!
//! The page is a frame, as in Discord: pages made for Discord only talk to a
//! parent at `https://discord.com`, so the parent is an empty document with
//! that address, holding nothing else. The view keeps nothing (incognito),
//! never sees the account's token or cookies, and only passes text between the
//! frame and [`crate::activity_rpc`], which decides what is answered.

use discord::model::Id;
use eframe::egui;
use std::sync::mpsc::{sync_channel, Receiver};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::raw_window_handle::HasWindowHandle;
use wry::{WebContext, WebView, WebViewBuilder};

/// The parent document's address.
const PARENT: &str = "https://discord.com/robots.txt";

/// Discord's proxy for an app's pages, and where its frame comes from.
pub fn origin(app: Id) -> String {
    format!("https://{app}.discordsays.com")
}

pub struct ActivityView {
    view: WebView,
    _context: Box<WebContext>,
    said: Receiver<String>,
    visible: bool,
    placed: Option<Placed>,
}

/// Its bounds, the parts something else is drawn over, and the zoom.
type Placed = ([i32; 4], Vec<[i32; 4]>, f32);

/// May the web view go there? The frame's pages have to pass on Linux, where
/// wry asks about frames too; the parent itself stays where it is. (Which address
/// the frame itself may have is up to the parent's policy, in `script`.)
fn may_open(url: &str, frames: bool) -> bool {
    url == PARENT || matches!(url, "about:blank" | "about:srcdoc") || frames && crate::login_view::https_host(url).is_some()
}

/// The parent's script: the frame, kept on the app's own address, and what is said passed on both ways. Only
/// the frame's own messages count, and `secret` (which the frame never sees)
/// marks them, since a frame can reach the program's side directly too.
fn script(app: Id, src: &str, hello: &str, secret: &str) -> String {
    let text = |s: &str| serde_json::to_string(s).unwrap_or_default().replace('<', "\\u003c");
    format!(
        r#"(function () {{
  if (window.top !== window || location.hostname !== "discord.com") return;
  var post = window.ipc.postMessage.bind(window.ipc), stringify = JSON.stringify;
  var origin = {origin}, secret = {secret};
  var start = function () {{
    document.documentElement.innerHTML = "<head></head><body style='margin:0;background:#000;overflow:hidden'></body>";
    var policy = document.createElement("meta");
    policy.httpEquiv = "Content-Security-Policy";
    policy.content = "frame-src " + origin;
    document.head.appendChild(policy);
    var f = document.createElement("iframe");
    f.style.cssText = "display:block;border:0;width:100vw;height:100vh";
    f.setAttribute("sandbox", "allow-pointer-lock allow-scripts allow-same-origin allow-forms");
    f.allow = "autoplay; encrypted-media";
    f.referrerPolicy = "origin";
    window.addEventListener("message", function (e) {{
      if (e.source !== f.contentWindow || e.origin !== origin) return;
      var said; try {{ said = stringify(e.data); }} catch (_) {{ return; }}
      if (said && said.length <= {longest}) post(secret + said);
    }});
    window.__rustcordActivity = function (m) {{ f.contentWindow.postMessage(m, origin); }};
    f.onload = function () {{ window.__rustcordActivity({hello}); post(secret + "loaded"); }};
    f.src = {src};
    document.body.appendChild(f);
  }};
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start); else start();
}})();"#,
        origin = text(&origin(app)),
        secret = text(secret),
        src = text(src),
        longest = crate::activity_rpc::LONGEST,
    )
}

fn physical(r: egui::Rect, ppp: f32) -> [i32; 4] {
    [(r.left() * ppp).round() as i32, (r.top() * ppp).round() as i32, (r.width() * ppp).round() as i32, (r.height() * ppp).round() as i32]
}

/// `over` as holes in the view's own pixels: only where they are over it.
fn holes(rect: egui::Rect, over: &[egui::Rect], ppp: f32) -> Vec<[i32; 4]> {
    let at = physical(rect, ppp);
    let inside = over.iter().map(|o| o.intersect(rect)).filter(|o| o.width() >= 1.0 && o.height() >= 1.0);
    inside.map(|o| physical(o, ppp)).map(|[x, y, w, h]| [x - at[0], y - at[1], w, h]).collect()
}

impl ActivityView {
    /// `src` is the frame's address, `hello` what it is told once it's there.
    pub fn open(parent: &impl HasWindowHandle, app: Id, src: &str, hello: &serde_json::Value) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        crate::linux::web_pages_available()?;
        let (send, said) = sync_channel(256);
        let secret: String = (0..32).map(|_| format!("{:02x}", rand::random::<u8>())).collect::<String>() + ":";
        let prefix = secret.clone();
        let mut context = crate::login_view::page_context();
        let builder = WebViewBuilder::new_with_web_context(&mut context);
        // (Linux is given the parent's document itself, at the same address.)
        #[cfg(not(target_os = "linux"))]
        let builder = builder.with_url(PARENT);
        let builder = builder
            .with_incognito(true)
            .with_devtools(false)
            .with_autoplay(true)
            .with_visible(false)
            .with_focused(false)
            .with_background_color((0, 0, 0, 255))
            .with_initialization_script(script(app, src, &hello.to_string(), &secret))
            .with_navigation_handler(|url| may_open(&url, cfg!(target_os = "linux")))
            .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
            .with_download_started_handler(|_, _| false)
            .with_ipc_handler(move |request| {
                if let Some(text) = request.body().strip_prefix(&prefix) {
                    // (A page being closed may still say goodbye.)
                    if let Err(std::sync::mpsc::TrySendError::Full(_)) = send.try_send(text.to_owned()) {
                        log::warn!("activity: the page says more than can be answered; a message was dropped");
                    }
                }
            })
            .with_bounds(wry::Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(640, 360).into() });
        let view = builder.build_as_child(parent).map_err(|e| crate::i18n::trf("Couldn't open the Activity: {e}", &[("e", &e)]))?;
        #[cfg(target_os = "linux")]
        {
            use webkit2gtk::WebViewExt;
            use wry::WebViewExtUnix;
            let _ = view.set_visible(false);
            crate::embed_view::hold_page(&view, |url| may_open(url, false));
            view.webview().load_html("<!doctype html><html><head></head><body></body></html>", Some(PARENT));
        }
        Ok(Self { view, _context: context, said, visible: false, placed: None })
    }

    /// What the page said since last time ("loaded" once its document is there).
    pub fn said(&self) -> Vec<String> {
        self.said.try_iter().collect()
    }

    pub fn tell(&self, message: &serde_json::Value) {
        if let Err(e) = self.view.evaluate_script(&format!("window.__rustcordActivity({message})")) {
            log::warn!("activity: couldn't answer the page: {e}");
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            self.visible = false;
            let _ = self.view.set_visible(false);
        }
    }

    /// Over `rect`, cut out where `over` (menus, tooltips, dialogs) is drawn.
    pub fn place(&mut self, rect: egui::Rect, over: &[egui::Rect], ppp: f32, zoom: f32) {
        if rect.width() < 2.0 || rect.height() < 2.0 || over.iter().any(|o| o.contains_rect(rect)) {
            return self.hide();
        }
        let now = (physical(rect, ppp), holes(rect, over, ppp), zoom);
        if !self.visible {
            self.visible = true;
            let _ = self.view.set_visible(true);
            self.placed = None;
        }
        if self.placed.as_ref() == Some(&now) {
            return;
        }
        let (at, cut, zoom) = &now;
        if self.placed.as_ref().is_none_or(|p| p.0 != *at) {
            let size = PhysicalSize::new(at[2].max(1) as u32, at[3].max(1) as u32);
            let _ = self.view.set_bounds(wry::Rect { position: PhysicalPosition::new(at[0], at[1]).into(), size: size.into() });
        }
        if self.placed.as_ref().is_none_or(|p| p.2 != *zoom) {
            let _ = self.view.zoom(f64::from(*zoom));
        }
        if self.placed.as_ref().is_none_or(|p| p.1 != *cut || p.0[2..] != at[2..]) {
            self.cut_out([at[2], at[3]], cut);
        }
        self.placed = Some(now);
    }

    #[cfg(target_os = "linux")]
    fn cut_out(&self, size: [i32; 2], holes: &[[i32; 4]]) {
        use gtk::cairo::{RectangleInt, Region};
        use gtk::prelude::WidgetExt;
        use wry::WebViewExtUnix;
        let Some(window) = self.view.webview().toplevel().and_then(|w| w.window()) else { return };
        let k = window.scale_factor().max(1);
        let shape = Region::create_rectangle(&RectangleInt::new(0, 0, size[0] / k, size[1] / k));
        for [x, y, w, h] in holes {
            if let Err(e) = shape.subtract_rectangle(&RectangleInt::new(x / k, y / k, w / k, h / k)) {
                log::warn!("activity: couldn't make room for a menu ({e})");
            }
        }
        window.shape_combine_region(Some(&shape), 0, 0);
    }

    #[cfg(windows)]
    fn cut_out(&self, size: [i32; 2], holes: &[[i32; 4]]) {
        use windows_sys::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, RGN_DIFF};
        use wry::WebViewExtWindows;
        // SAFETY: the window is `self.view`'s own; Windows takes over the
        // whole region, and each hole's is deleted here.
        unsafe {
            let shape = CreateRectRgn(0, 0, size[0], size[1]);
            for [x, y, w, h] in holes {
                let hole = CreateRectRgn(*x, *y, x + w, y + h);
                CombineRgn(shape, shape, hole, RGN_DIFF);
                DeleteObject(hole);
            }
            SetWindowRgn(self.view.hwnd().0 as _, shape, 1);
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn cut_out(&self, _size: [i32; 2], _holes: &[[i32; 4]]) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2, Rect};

    #[test]
    fn the_page_stays_a_frame_of_an_empty_discord_page() {
        assert!(may_open(PARENT, false) && may_open("about:blank", false));
        for url in ["https://discord.com/channels/@me", "https://7.discordsays.com/", "http://discord.com/robots.txt", "file:///etc/passwd", "javascript:alert(1)"] {
            assert!(!may_open(url, false), "{url}");
        }
        // (A frame's own pages, on Linux: secure ones only.)
        assert!(may_open("https://7.discordsays.com/?a=1", true) && !may_open("http://7.discordsays.com/", true) && !may_open("file:///etc/passwd", true));
    }

    #[test]
    fn an_address_cant_leave_the_script_s_text() {
        let s = script(Id(7), r#"https://7.discordsays.com/?a="</script>"#, "[3,{}]", "secret:");
        assert!(s.contains(r#"f.src = "https://7.discordsays.com/?a=\"\u003c/script>";"#), "{s}");
        assert!(s.contains(r#"origin = "https://7.discordsays.com""#) && s.contains("__rustcordActivity([3,{}])"));
        // The frame stays on the app's own address, and the rule is there before the frame is.
        let rule = s.find(r#"policy.content = "frame-src " + origin;"#).expect("no policy");
        assert!(rule < s.find("appendChild(f)").unwrap(), "{s}");
    }

    #[test]
    fn a_menu_over_it_makes_a_hole_in_its_own_pixels() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(400.0, 300.0));
        let menu = Rect::from_min_size(pos2(80.0, 60.0), vec2(120.0, 40.0));
        let elsewhere = Rect::from_min_size(pos2(600.0, 60.0), vec2(10.0, 10.0));
        assert_eq!(holes(rect, &[menu, elsewhere], 2.0), [[0, 20, 200, 80]]);
    }
}
