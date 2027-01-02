//! The McpServer plugin's own part of its window in Settings → Plugins:
//! connecting an AI app, which ones you let in, and what they did.

use super::button::{Button, Size};
use super::plugin_window::heading;
use crate::app::RustCord;
use crate::dates::{format, Format};
use crate::i18n::{tr, trf};
use crate::mcp::setup::{self, AiApp, Has, Setup};
use crate::mcp::State;
use crate::style::{bold_font, medium, overlay, Theme};
use eframe::egui::text::LayoutJob;
use eframe::egui::{Align, Context, FontId, Frame, Label, Layout, Margin, RichText, TextFormat, Ui};
use rencord::plugins::mcp_server as plugin;

/// What was clicked there.
pub(super) enum Act {
    /// Puts RustCord into an AI app's list, or takes it out.
    Connect(AiApp, bool),
    /// The setup for any other AI app goes to the clipboard.
    Copy,
    /// An AI app has to ask again before it may use RustCord.
    Forget(String),
}

pub(super) fn show(ui: &mut Ui, t: &Theme, e: &rencord::Entry, setup: &Setup, mcp: &State) -> Option<Act> {
    let mut act = None;
    heading(ui, t, "Connect an AI App");
    if !e.on() {
        ui.add(Label::new(RichText::new(tr("Turn this plugin on as well, or the AI app can't reach RustCord.")).size(13.0).color(t.text_muted)).wrap());
        ui.add_space(8.0);
    }
    for (i, app) in AiApp::ALL.into_iter().enumerate() {
        let has = setup.has.map(|has| has[i]);
        let (state, good) = match (setup.changing.filter(|(a, _)| *a == app), has) {
            (Some((_, true)), _) => (tr("Connecting…"), false),
            (Some((_, false)), _) | (None, None) => ("…", false),
            (None, Some(Has::NoApp)) => (tr("Not on this computer"), false),
            (None, Some(Has::No)) => (tr("Not connected"), false),
            (None, Some(Has::Yes)) => (tr("Connected"), true),
            (None, Some(Has::Another)) => (tr("Connected to another RustCord"), false),
        };
        let button = match has {
            None | Some(Has::NoApp) => None,
            Some(Has::Yes) => Some((Button::secondary("Disconnect"), false)),
            Some(Has::No | Has::Another) => Some((Button::primary("Connect"), true)),
        };
        let on = button.as_ref().is_some_and(|(_, on)| *on);
        let name = if app == AiApp::Claude { tr("Claude (desktop app)") } else { app.name() };
        if row(ui, t, name, state, good, button.map(|(b, _)| b.enabled(setup.changing.is_none()))) {
            act = Some(Act::Connect(app, on));
        }
    }
    if row(ui, t, tr("Other AI apps"), tr("Copy the setup and paste it where the app takes MCP servers."), false, Some(Button::secondary("Copy"))) {
        act = Some(Act::Copy);
    }
    if let Some(app) = setup.fresh {
        ui.add_space(4.0);
        let next = trf("Restart {app}. Then ask it something like: \"What did I miss in RustCord?\"", &[("app", &app.name())]);
        ui.add(Label::new(RichText::new(next).size(13.0).color(t.text_normal)).wrap());
    }

    let let_in = plugin::apps(&e.settings);
    if !let_in.is_empty() {
        ui.add_space(14.0);
        heading(ui, t, "AI Apps You Let In");
        for app in let_in {
            let here = mcp.apps.iter().any(|a| a.name == app);
            if row(ui, t, &app, if here { tr("Connected now") } else { tr("Not open right now") }, here, Some(Button::secondary("Remove"))) {
                act = Some(Act::Forget(app));
            }
        }
    }

    if !mcp.done.is_empty() {
        ui.add_space(14.0);
        heading(ui, t, "What They Did");
        for done in &mcp.done {
            let small = |color| TextFormat { font_id: FontId::proportional(13.0), color, ..Default::default() };
            let mut line = LayoutJob::default();
            line.append(&format!("{}  ", format(&done.at, Format::Time)), 0.0, small(t.text_muted));
            line.append(&format!("{}: ", done.app), 0.0, TextFormat { font_id: medium(13.0), color: t.header_primary, ..Default::default() });
            line.append(tr(done.what), 0.0, small(t.text_normal));
            if !done.worked {
                line.append(&format!(" ({})", tr("not done")), 0.0, small(t.danger));
            } else if !done.about.is_empty() {
                line.append(&format!(" · {}", done.about), 0.0, small(t.text_muted));
            }
            ui.add(Label::new(line).truncate());
            ui.add_space(2.0);
        }
    }
    act
}

/// A name, its state below it, and a button: whether that was clicked.
fn row(ui: &mut Ui, t: &Theme, name: &str, state: &str, good: bool, button: Option<Button>) -> bool {
    let clicked = Frame::none().fill(overlay(0.06)).rounding(8.0).inner_margin(Margin::symmetric(12.0, 8.0)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let button = button.map(|b| b.size(Size::Sm));
            let room = button.as_ref().map_or(0.0, |b| b.measure(ui) + 16.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - room);
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(Label::new(RichText::new(name).font(bold_font(14.0)).color(t.header_primary)).truncate());
                ui.add(Label::new(RichText::new(state).size(12.5).color(if good { t.toast.status_positive } else { t.text_muted })).wrap());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| button.is_some_and(|b| b.show(ui, t).clicked())).inner
        })
        .inner
    });
    ui.add_space(6.0);
    clicked.inner
}

impl RustCord {
    /// While the plugin's window is open: what it shows is looked for, and
    /// anything that went wrong is said.
    pub(super) fn mcp_page_poll(&mut self, ctx: &Context, open: bool) {
        let setup = &mut self.plugin_search.mcp;
        if !open && setup.changing.is_none() {
            // (Looked at anew the next time: they may be installed by then.)
            if setup.has.is_some() {
                *setup = Setup::default();
            }
            return;
        }
        if let Some((app, why)) = setup.poll(ctx) {
            self.toast(trf("{app} couldn't be set up: {why}", &[("app", &app.name()), ("why", &why)]), true);
        }
    }

    pub(super) fn mcp_page_act(&mut self, ctx: &Context, act: Act) {
        // (These buttons are for you, not for an AI app that uses the window.)
        if self.mcp.hand.at_work() {
            return;
        }
        match act {
            Act::Connect(app, on) => self.plugin_search.mcp.change(ctx, app, on),
            Act::Copy => match setup::copied() {
                Some(text) => {
                    ctx.copy_text(text);
                    self.toast_success(tr("Copied."));
                }
                None => self.toast(tr("Something went wrong"), true),
            },
            Act::Forget(app) => self.mcp_let_in(&app, false),
        }
    }
}
