//! `rustcord --mcp`: what Claude, Codex and other AI apps start. It has no
//! window and no login. It answers what an AI app asks about the tools, and
//! hands every call of one to the RustCord that is open, which does the work
//! and asks you first. While RustCord is closed or the plugin is off, it says
//! so, and the next call works once that has changed.

use super::protocol::{self, Session, Step, ToolCall};
use super::{pipe, tools};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use tokio::sync::mpsc;

const CLOSED: &str = "RustCord isn't open, or its McpServer plugin is off. Ask your user to open RustCord and to switch McpServer on under Settings → Rencord Plugins, then try again.";
const GONE: &str = "RustCord closed before this was finished, so it may or may not have been done. Look before you do it again.";

/// Runs until the AI app closes its end.
pub fn run() -> ! {
    mark_this_process();
    let (said_tx, said) = mpsc::unbounded_channel::<String>();
    // (A thread of its own: a read of the input can't be taken back, and the
    // program has to end at once when the input does.)
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            match input.read_until(b'\n', &mut line) {
                Ok(n) if n > 0 => drop(said_tx.send(String::from_utf8_lossy(&line).into_owned())),
                _ => std::process::exit(0),
            }
        }
    });
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
    match rt {
        Ok(rt) => rt.block_on(serve(said, &mut |answer| {
            // (`to_string` puts a message on one line, whatever is in it.)
            let mut out = std::io::stdout().lock();
            if writeln!(out, "{answer}").and_then(|()| out.flush()).is_err() {
                std::process::exit(0);
            }
        })),
        Err(e) => eprintln!("rustcord --mcp: {e}"),
    }
    std::process::exit(0)
}

/// The way to RustCord's window, while there is one.
struct Link {
    lines: mpsc::Receiver<String>,
    out: mpsc::Sender<String>,
}

/// Answers the lines an AI app says until no more come.
async fn serve(mut said: mpsc::UnboundedReceiver<String>, say: &mut dyn FnMut(&Value)) {
    let mut session = Session::default();
    let mut link: Option<Link> = None;
    let mut waiting: HashMap<u64, ToolCall> = HashMap::new();
    let mut next = 0u64;
    loop {
        // (Resolves only while there is a link.)
        let news = async {
            match &mut link {
                Some(link) => link.lines.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            line = said.recv() => {
                let Some(line) = line else { return };
                for step in session.read(&line, &tools::listed, &|name| tools::find(name).is_some()) {
                    match step {
                        Step::Say(answer) => say(&answer),
                        Step::Call(call) => {
                            next += 1;
                            let mut quit = false;
                            let handed = hand_over(&mut link, next, &call, &mut quit).await;
                            // (The RustCord there is now wasn't asked what the last one was.)
                            if quit {
                                unanswered(&mut waiting, say);
                            }
                            match handed {
                                true => drop(waiting.insert(next, call)),
                                false => say(&protocol::answer(&call, protocol::text(CLOSED, true))),
                            }
                        }
                        Step::Cancel(id) => {
                            let of = waiting.iter().find(|(_, call)| call.id == id).map(|(n, _)| *n);
                            if let (Some(n), Some(link)) = (of, &link) {
                                waiting.remove(&n);
                                let _ = link.out.send(json!({ "cancel": n }).to_string()).await;
                            }
                        }
                    }
                }
            }
            line = news => match line.map(|line| serde_json::from_str::<Value>(&line)) {
                Some(Ok(v)) => take(&v, &mut waiting, say),
                // RustCord quit, or its plugin was switched off.
                _ => {
                    link = None;
                    unanswered(&mut waiting, say);
                }
            },
        }
    }
}

/// Whoever waits for a RustCord that is gone hears so.
fn unanswered(waiting: &mut HashMap<u64, ToolCall>, say: &mut dyn FnMut(&Value)) {
    for (_, call) in waiting.drain() {
        say(&protocol::answer(&call, protocol::text(GONE, true)));
    }
}

/// Gives a call to RustCord. False: there is none to give it to. `quit`: the one it was linked to is gone.
async fn hand_over(link: &mut Option<Link>, n: u64, call: &ToolCall, quit: &mut bool) -> bool {
    let line = json!({
        "call": n,
        "tool": call.tool,
        "arguments": call.arguments,
        "app": { "name": call.client.name, "title": call.client.title, "version": call.client.version },
        "version": env!("CARGO_PKG_VERSION"),
    })
    .to_string();
    // (Twice: RustCord may have been restarted since the last call.)
    for _ in 0..2 {
        if link.is_none() {
            match pipe::connect().await {
                Ok(stream) => {
                    let (lines, out) = pipe::lines(stream);
                    *link = Some(Link { lines, out });
                }
                Err(e) => {
                    eprintln!("rustcord --mcp: no RustCord to talk to ({e})");
                    return false;
                }
            }
        }
        if let Some(l) = link {
            if !l.out.is_closed() && l.out.send(line.clone()).await.is_ok() {
                return true;
            }
        }
        *quit |= link.take().is_some();
    }
    false
}

/// Something RustCord says about a call.
fn take(v: &Value, waiting: &mut HashMap<u64, ToolCall>, say: &mut dyn FnMut(&Value)) {
    let Some(n) = v["call"].as_u64() else { return };
    if let Some(news) = v.get("news") {
        let told = waiting.get(&n).and_then(|call| protocol::progress(call, news["done"].as_u64().unwrap_or_default(), news["total"].as_u64(), news["text"].as_str().unwrap_or_default()));
        if let Some(told) = told {
            say(&told);
        }
    } else if let (Some(call), Some(result)) = (waiting.remove(&n), v.get("result")) {
        say(&protocol::answer(&call, result.clone()));
    }
}

/// Says what this process is, for the RustCords and installers that close
/// the RustCords they find running: an AI app's session shouldn't lose its
/// tools because RustCord is started again or updated.
fn mark_this_process() {
    // Windows: a mutex named after the process (never closed: it goes with
    // the process). apps/setup looks for the same name.
    #[cfg(windows)]
    {
        let name = mark(std::process::id());
        // SAFETY: a NUL-terminated name, and no attributes.
        unsafe { windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    }
    // Linux: the process name RustCord looks for is "rustcord".
    #[cfg(target_os = "linux")]
    // SAFETY: a NUL-terminated name of at most 16 bytes.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"rustcord-mcp".as_ptr());
    }
}

#[cfg(windows)]
fn mark(pid: u32) -> Vec<u16> {
    format!(r"Local\RustCordMcpBridge-{pid}").encode_utf16().chain([0]).collect()
}

/// Whether the process `pid` is such a bridge, not a RustCord with a window.
#[cfg(windows)]
pub fn is_bridge(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
    let name = mark(pid);
    // SAFETY: a NUL-terminated name, and a handle that is closed again.
    unsafe {
        let found = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr());
        if found.is_null() {
            return false;
        }
        CloseHandle(found);
        true
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A whole conversation through the real pipe, with a RustCord that is
    /// closed first, then there, then closed again.
    #[test]
    fn calls_go_to_rustcord_and_its_answers_come_back() {
        let _one = super::super::one_at_a_time();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let (ask, said) = mpsc::unbounded_channel();
            let (heard_tx, mut heard) = mpsc::unbounded_channel::<Value>();
            let tool = tools::ALL[0].0.name;
            let call = |id: u64| json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "_meta": { "progressToken": id } } }).to_string();
            ask.send(json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "clientInfo": { "name": "tests" } } }).to_string()).unwrap();
            ask.send(call(1)).unwrap();
            let app = async {
                let mut next = async || heard.recv().await.unwrap();
                assert_eq!(next().await["id"], 0);
                let closed = next().await;
                assert_eq!((&closed["id"], &closed["result"]["isError"]), (&json!(1), &json!(true)));
                assert!(closed["result"]["content"][0]["text"].as_str().unwrap().contains("isn't open"));

                let mut listener = pipe::Listener::bind().unwrap();
                ask.send(call(2)).unwrap();
                let (mut lines, out) = pipe::lines(listener.accept().await.unwrap());
                let got: Value = serde_json::from_str(&lines.recv().await.unwrap()).unwrap();
                assert_eq!((&got["tool"], &got["app"]["name"]), (&json!(tool), &json!("tests")));
                let n = got["call"].clone();
                out.send(json!({ "call": n, "news": { "done": 1, "total": 2, "text": "half" } }).to_string()).await.unwrap();
                out.send(json!({ "call": n, "result": protocol::text("Hello.", false) }).to_string()).await.unwrap();
                assert_eq!(next().await["params"]["message"], "half");
                let answer = next().await;
                assert_eq!((&answer["id"], &answer["result"]["content"][0]["text"]), (&json!(2), &json!("Hello.")));

                // Taken back: RustCord hears of it, and the AI app no more.
                ask.send(call(3)).unwrap();
                ask.send(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 3 } }).to_string()).unwrap();
                let third: Value = serde_json::from_str(&lines.recv().await.unwrap()).unwrap();
                let cancel: Value = serde_json::from_str(&lines.recv().await.unwrap()).unwrap();
                assert_eq!(cancel["cancel"], third["call"]);

                // RustCord goes away in the middle of one.
                ask.send(call(4)).unwrap();
                lines.recv().await.unwrap();
                drop((lines, out, listener));
                let gone = next().await;
                assert_eq!(gone["id"], 4);
                assert!(gone["result"]["content"][0]["text"].as_str().unwrap().contains("may or may not"));
                drop(ask);
            };
            let mut say = |v: &Value| drop(heard_tx.send(v.clone()));
            tokio::join!(serve(said, &mut say), app);
        });
    }

    #[test]
    fn a_bridge_can_be_told_from_a_window() {
        assert!(!is_bridge(std::process::id()));
        mark_this_process();
        assert!(is_bridge(std::process::id()));
    }
}
