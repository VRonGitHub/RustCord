//! Turns a Vencord `settings.json` into a `rencord.json`: every RustCord plugin
//! Vencord also has (same name, or a near equivalent) switched on or off as it
//! is there, with each setting whose key, type and value RustCord's plugin also
//! takes. The result goes to stdout, a report to stderr. (In RustCord itself:
//! Settings → Import.)
//!
//! ```sh
//! cargo run -p rencord --example from_vencord -- ~/.config/vesktop/settings/settings.json \
//!     ~/.config/vesktop/settings/quickCss.css > rencord.preview.json
//! ```

use serde_json::json;
use std::process::ExitCode;

fn run(args: &[String]) -> Result<String, String> {
    let file = args.first().ok_or("usage: from_vencord <vencord settings.json> [quickCss.css]")?;
    let text = |p: &String| std::fs::read_to_string(p).map_err(|e| format!("couldn't read {p}: {e}"));
    let read = rencord::vencord::read(&text(file)?).map_err(|e| format!("couldn't use {file}: {e}"))?;
    let quick_css = match args.get(1) {
        Some(p) if read.quick_css => text(p)?,
        _ => String::new(),
    };
    for p in &read.plugins {
        let note = if p.vencord == p.id { String::new() } else { format!(" (Vencord's {})", p.vencord) };
        eprintln!("{} {}{note}: {} setting(s)", if p.enabled { "on " } else { "off" }, p.id, p.settings.len());
        for key in &p.unfit {
            eprintln!("  {key} doesn't fit RustCord's plugin; left at its default");
        }
    }
    eprintln!("on in Vencord, not in RustCord ({}): {}", read.missing.len(), read.missing.join(", "));
    serde_json::to_string_pretty(&json!({ "plugins": read.config(), "theme": { "source": null, "quick_css": quick_css, "base": "" } })).map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
