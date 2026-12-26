//! Logging in with the account your browser is signed in to, as Discord's
//! desktop app and Phoenix do it. RustCord opens discord.com/handoff in the
//! browser with a key it made up; the page asks Discord for a token that works
//! only with that key and hands it to RustCord on this computer; RustCord
//! swaps the two for a login of its own. The browser's login never leaves it.
//!
//! What listens here listens on this computer only, only while you're logging
//! in, and only to Discord's page. A token somebody else sends is no use to
//! them: it isn't bound to this key, so Discord refuses it.

use discord::http::PageLogin;
use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Where Discord's web pages look for its desktop app.
const PORTS: std::ops::RangeInclusive<u16> = 6463..=6472;
const SITE: &str = "https://discord.com";
/// The biggest request taken (the page's are under 2 KB).
const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 16 * 1024;
/// Browsers open connections ahead of need: one that says nothing is let go.
const SILENT: Duration = Duration::from_secs(10);
/// Connections answered at once.
const MAX_OPEN: usize = 32;

/// How long the browser may take when you asked for this, and when RustCord
/// tries by itself (the first time it asks for a login).
pub const PATIENCE: Duration = Duration::from_secs(180);
pub const PATIENCE_AUTO: Duration = Duration::from_secs(30);

/// How it goes, for the login screen.
pub enum Step {
    /// RustCord listens: open this in the browser.
    Open(String),
    Ended(Result<PageLogin, Ended>),
}

/// Why no login came of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended {
    Cancelled,
    /// Nobody is signed in to Discord in that browser.
    SignedOut,
    TooLong,
    Failed(String),
}

/// A try that is under way.
pub struct Attempt {
    /// Tells it apart from an earlier one, whose answer may still come.
    pub id: u64,
    pub stop: CancellationToken,
    /// RustCord tried on its own: nobody waits for it, so a failure is no news.
    pub by_itself: bool,
    /// The page it opened in the browser.
    pub page: Option<String>,
}

/// A fresh key, in the form Discord's own have (a random UUID).
pub(crate) fn new_key() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

fn page(port: u16, key: &str) -> String {
    format!("{SITE}/handoff?rpc={port}&key={key}")
}

/// The whole way from an open port to a login. `step` gets the page to open.
pub async fn run(patience: Duration, stop: CancellationToken, step: impl Fn(Step)) {
    let key = new_key();
    let handed = tokio::select! {
        _ = stop.cancelled() => Err(Ended::Cancelled),
        r = async {
            let (listener, port) = listen().await?;
            log::info!("login: waiting for the browser on port {port}");
            step(Step::Open(page(port, &key)));
            tokio::time::timeout(patience, answer(listener, port)).await.map_err(|_| Ended::TooLong)?.ok_or(Ended::SignedOut)
        } => r,
    };
    // (Not given up half-way: a login Discord has made by then is ended by
    // the app, not left open on the account.)
    let ended = match handed {
        Ok(token) => discord::http::exchange_handoff(&key, &token).await.map_err(|e| Ended::Failed(e.to_string())),
        Err(why) => Err(why),
    };
    match &ended {
        Ok(_) => log::info!("login: the browser handed its account over"),
        Err(why) => log::info!("login: no account from the browser ({why:?})"),
    }
    step(Step::Ended(ended));
}

async fn listen() -> Result<(TcpListener, u16), Ended> {
    let mut why = None;
    for port in PORTS {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
            Ok(l) => return Ok((l, port)),
            Err(e) => why = Some(e),
        }
    }
    Err(Ended::Failed(why.map(|e| e.to_string()).unwrap_or_default()))
}

/// Answer the browser until its page hands something over: a token, or
/// nothing because nobody is signed in there.
async fn answer(listener: TcpListener, port: u16) -> Option<String> {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let mut open = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(handed) = rx.recv() => return handed,
            conn = listener.accept() => {
                while open.try_join_next().is_some() {}
                match conn {
                    Ok((stream, _)) if open.len() < MAX_OPEN => {
                        let tx = tx.clone();
                        open.spawn(async move {
                            // (Handed on once the page has its answer: this task ends with the wait.)
                            if let Ok(Ok(Some(handed))) = tokio::time::timeout(SILENT, serve(stream, port)).await {
                                let _ = tx.send(handed).await;
                            }
                        });
                    }
                    Ok(_) => {}
                    Err(e) => {
                        log::warn!("login: the browser couldn't connect: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
            }
        }
    }
}

/// One request, answered; the hand-off in it, if that's what it was.
async fn serve<S: AsyncRead + AsyncWrite + Unpin>(mut stream: S, port: u16) -> std::io::Result<Option<Option<String>>> {
    let mut got = Vec::new();
    let mut chunk = [0u8; 2048];
    let end = loop {
        if let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 || got.len() + n > MAX_HEAD {
            return Ok(None);
        }
        got.extend_from_slice(&chunk[..n]);
    };
    let mut body = got.split_off(end + 4);
    let text = String::from_utf8(got).unwrap_or_default();
    let reply = match Head::read(&text) {
        None => Reply::plain("400 Bad Request"),
        Some(head) => {
            let length = head.only("content-length").map_or(Some(0), |l| l.parse::<usize>().ok());
            match length {
                Some(length) if length <= MAX_BODY => {
                    while body.len() < length {
                        let n = stream.read(&mut chunk).await?;
                        if n == 0 {
                            return Ok(None);
                        }
                        body.extend_from_slice(&chunk[..n]);
                    }
                    body.truncate(length);
                    reply(&head, &body, port)
                }
                _ => Reply::plain("413 Content Too Large"),
            }
        }
    };
    stream.write_all(&reply.bytes()).await?;
    stream.shutdown().await?;
    Ok(reply.handed)
}

struct Head<'a> {
    method: &'a str,
    path: &'a str,
    query: &'a str,
    fields: Vec<(&'a str, &'a str)>,
}

impl<'a> Head<'a> {
    fn read(text: &'a str) -> Option<Self> {
        let mut lines = text.split("\r\n");
        let first: Vec<&str> = lines.next()?.split(' ').collect();
        let [method, target, version] = first[..] else { return None };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let fields = lines.take_while(|l| !l.is_empty()).map(|l| l.split_once(':').map(|(n, v)| (n, v.trim()))).collect::<Option<Vec<_>>>()?;
        version.starts_with("HTTP/1.").then_some(Self { method, path, query, fields })
    }

    fn all(&self, name: &str) -> impl Iterator<Item = &'a str> + '_ {
        let name = name.to_ascii_lowercase();
        self.fields.iter().filter(move |(n, _)| n.eq_ignore_ascii_case(&name)).map(|(_, v)| *v)
    }

    /// The field's value when it is there exactly once.
    fn only(&self, name: &str) -> Option<&'a str> {
        let mut all = self.all(name);
        all.next().filter(|_| all.next().is_none())
    }
}

struct Reply {
    status: &'static str,
    fields: Vec<(&'static str, String)>,
    body: String,
    /// What the page handed over: a token, or that nobody is signed in.
    handed: Option<Option<String>>,
}

impl Reply {
    fn plain(status: &'static str) -> Self {
        Self { status, fields: Vec::new(), body: String::new(), handed: None }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n", self.status, self.body.len());
        for (name, value) in &self.fields {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(&self.body);
        out.into_bytes()
    }
}

/// What a request gets. Chrome's page posts its answer (and asks first
/// whether it may); Firefox's goes to the address itself and back.
fn reply(head: &Head, body: &[u8], port: u16) -> Reply {
    // (A page elsewhere whose name was pointed at this computer says its own.)
    let here = head.only("host").is_some_and(|h| h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}"));
    let discord = head.only("origin") == Some(SITE);
    if !here {
        return Reply::plain("403 Forbidden");
    }
    if head.path != "/rpc" {
        return Reply::plain("404 Not Found");
    }
    let allowed = || vec![("Access-Control-Allow-Origin", SITE.to_string()), ("Vary", "Origin".to_string())];
    match head.method {
        "OPTIONS" if discord => {
            let mut fields = allowed();
            fields.push(("Access-Control-Allow-Methods", "POST".into()));
            let asked = head.only("access-control-request-headers").unwrap_or_default();
            if !asked.is_empty() && asked.bytes().all(|b| b.is_ascii_alphanumeric() || b"-, ".contains(&b)) {
                fields.push(("Access-Control-Allow-Headers", asked.to_string()));
            }
            if head.only("access-control-request-private-network") == Some("true") {
                fields.push(("Access-Control-Allow-Private-Network", "true".into()));
            }
            Reply { fields, ..Reply::plain("204 No Content") }
        }
        "POST" if discord => {
            let Ok(asked) = serde_json::from_slice::<Value>(body) else { return Reply { fields: allowed(), ..Reply::plain("400 Bad Request") } };
            let handed = handed(&asked);
            let (evt, data) = match handed {
                Some(_) => (Value::Null, Value::Null),
                None => (json!("ERROR"), json!({ "code": 4002, "message": "RustCord only takes a login here." })),
            };
            let mut fields = allowed();
            fields.push(("Content-Type", "application/json".into()));
            let body = json!({ "cmd": asked["cmd"], "data": data, "evt": evt, "nonce": asked["nonce"] }).to_string();
            Reply { status: "200 OK", fields, body, handed }
        }
        "GET" if head.all("origin").next().is_none() && head.only("sec-fetch-dest").is_none_or(|d| d == "document") => {
            let part = |name: &str| url::form_urlencoded::parse(head.query.as_bytes()).find(|(n, _)| n == name).map(|(_, v)| v.into_owned());
            let handed = part("payload").and_then(|p| serde_json::from_str(&p).ok()).and_then(|p| handed(&p));
            let back = part("callback").and_then(|c| url::Url::parse(&c).ok()).filter(|c| c.origin().ascii_serialization() == SITE && c.path() == "/handoff" && c.username().is_empty() && c.password().is_none());
            match (handed, back) {
                (Some(handed), Some(back)) => Reply { fields: vec![("Location", back.into())], handed: Some(handed), ..Reply::plain("302 Found") },
                _ => Reply::plain("400 Bad Request"),
            }
        }
        _ => Reply::plain("403 Forbidden"),
    }
}

/// The hand-off in a command from the page, if it is one.
fn handed(command: &Value) -> Option<Option<String>> {
    if command["cmd"] != "BROWSER_HANDOFF" {
        return None;
    }
    match &command["args"]["handoffToken"] {
        Value::Null => Some(None),
        Value::String(t) if (1..=2048).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic()) => Some(Some(t.clone())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(text: &str) -> Reply {
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        reply(&Head::read(head).unwrap(), body.as_bytes(), 6463)
    }

    fn field<'a>(r: &'a Reply, name: &str) -> Option<&'a str> {
        r.fields.iter().find(|(n, _)| *n == name).map(|(_, v)| v.as_str())
    }

    const CHROME: &str = "POST /rpc?v=1 HTTP/1.1\r\nHost: 127.0.0.1:6463\r\nOrigin: https://discord.com\r\nContent-Type: application/json\r\n\r\n";

    #[test]
    fn a_key_is_a_random_uuid() {
        let (a, b) = (new_key(), new_key());
        assert_ne!(a, b);
        assert_eq!((a.len(), a.as_bytes()[14], a.matches('-').count()), (36, b'4', 4));
        assert!(matches!(a.as_bytes()[19], b'8' | b'9' | b'a' | b'b'), "{a}");
    }

    #[test]
    fn chrome_asks_first_and_then_posts_the_token() {
        let may = ask("OPTIONS /rpc?v=1 HTTP/1.1\r\nHost: 127.0.0.1:6463\r\nOrigin: https://discord.com\r\nAccess-Control-Request-Headers: content-type\r\nAccess-Control-Request-Private-Network: true\r\n\r\n");
        assert_eq!((may.status, field(&may, "Access-Control-Allow-Origin"), field(&may, "Access-Control-Allow-Headers")), ("204 No Content", Some(SITE), Some("content-type")));
        assert_eq!((field(&may, "Access-Control-Allow-Private-Network"), &may.handed), (Some("true"), &None));

        let r = ask(&format!("{CHROME}{}", r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":"tok","fingerprint":"1.a"},"nonce":"n1"}"#));
        assert_eq!((r.status, &r.handed), ("200 OK", &Some(Some("tok".into()))));
        assert_eq!(serde_json::from_str::<Value>(&r.body).unwrap(), json!({ "cmd": "BROWSER_HANDOFF", "data": null, "evt": null, "nonce": "n1" }));
    }

    #[test]
    fn nobody_signed_in_is_an_answer_too() {
        let r = ask(&format!("{CHROME}{}", r#"{"cmd":"BROWSER_HANDOFF","args":{"fingerprint":"1.a"},"nonce":"n"}"#));
        assert_eq!(r.handed, Some(None));
    }

    #[test]
    fn firefox_goes_there_and_back() {
        let to = |payload: &str, callback: &str| {
            let q: String = url::form_urlencoded::Serializer::new(String::new()).append_pair("v", "1").append_pair("payload", payload).append_pair("callback", callback).finish();
            ask(&format!("GET /rpc?{q} HTTP/1.1\r\nHost: 127.0.0.1:6463\r\nSec-Fetch-Dest: document\r\n\r\n"))
        };
        let payload = r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":"tok"},"nonce":"n"}"#;
        let r = to(payload, "https://discord.com/handoff?done=true");
        assert_eq!((r.status, field(&r, "Location"), &r.handed), ("302 Found", Some("https://discord.com/handoff?done=true"), &Some(Some("tok".into()))));
        // Never sent anywhere but back to Discord's page.
        for elsewhere in ["https://evil.example/handoff", "https://discord.com.evil.example/handoff", "https://discord.com@evil.example/handoff", "http://discord.com/handoff", "https://discord.com:444/handoff", "https://discord.com/login", "javascript:alert(1)", ""] {
            let r = to(payload, elsewhere);
            assert_eq!((r.status, field(&r, "Location"), &r.handed), ("400 Bad Request", None, &None), "{elsewhere}");
        }
        assert_eq!(to("{", "https://discord.com/handoff").handed, None);
    }

    #[test]
    fn only_discords_page_is_listened_to() {
        let body = r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":"tok"},"nonce":"n"}"#;
        for (method, fields) in [
            ("POST", "Host: 127.0.0.1:6463\r\nOrigin: https://evil.example"),
            ("POST", "Host: 127.0.0.1:6463\r\nOrigin: https://discord.com.evil.example"),
            ("POST", "Host: 127.0.0.1:6463\r\nOrigin: https://discord.com\r\nOrigin: https://evil.example"),
            ("POST", "Host: 127.0.0.1:6463\r\nOrigin: null"),
            ("POST", "Host: 127.0.0.1:6463"),
            ("POST", "Host: evil.example:6463\r\nOrigin: https://discord.com"),
            ("POST", "Origin: https://discord.com"),
            ("OPTIONS", "Host: 127.0.0.1:6463\r\nOrigin: https://evil.example"),
            ("GET", "Host: 127.0.0.1:6463\r\nOrigin: https://evil.example"),
            ("GET", "Host: 127.0.0.1:6463\r\nSec-Fetch-Dest: image"),
            ("PUT", "Host: 127.0.0.1:6463\r\nOrigin: https://discord.com"),
        ] {
            let r = ask(&format!("{method} /rpc?v=1 HTTP/1.1\r\n{fields}\r\n\r\n{body}"));
            assert_eq!((r.status, &r.handed, field(&r, "Access-Control-Allow-Origin")), ("403 Forbidden", &None, None), "{method} {fields}");
        }
        assert_eq!(ask("POST /other HTTP/1.1\r\nHost: 127.0.0.1:6463\r\nOrigin: https://discord.com\r\n\r\n").status, "404 Not Found");
    }

    #[test]
    fn other_commands_and_odd_tokens_are_refused() {
        for body in [
            r#"{"cmd":"AUTHORIZE","args":{"handoffToken":"tok"},"nonce":"n"}"#.to_string(),
            r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":7},"nonce":"n"}"#.to_string(),
            r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":"a b"},"nonce":"n"}"#.to_string(),
            r#"{"cmd":"BROWSER_HANDOFF","args":{"handoffToken":""},"nonce":"n"}"#.to_string(),
            format!(r#"{{"cmd":"BROWSER_HANDOFF","args":{{"handoffToken":"{}"}},"nonce":"n"}}"#, "x".repeat(2049)),
        ] {
            let r = ask(&format!("{CHROME}{body}"));
            assert_eq!((&r.handed, &serde_json::from_str::<Value>(&r.body).unwrap()["evt"]), (&None, &json!("ERROR")), "{body:.80}");
        }
        assert_eq!(ask(&format!("{CHROME}not json")).status, "400 Bad Request");
    }

    /// The real thing on a real port: a browser's silent spare connection and
    /// a stranger's page come first, and the token still arrives.
    #[tokio::test]
    async fn the_token_arrives_past_silent_and_strange_connections() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
        let waiting = tokio::spawn(answer(listener, port));
        let _silent = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
        let send = |origin: &'static str, token: &'static str| async move {
            let body = json!({ "cmd": "BROWSER_HANDOFF", "args": { "handoffToken": token }, "nonce": "n" }).to_string();
            let mut s = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.unwrap();
            let text = format!("POST /rpc?v=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Length: {}\r\n\r\n", body.len());
            // (In pieces, as a network may bring it.)
            for part in [&text[..20], &text[20..], &body[..5], &body[5..]] {
                s.write_all(part.as_bytes()).await.unwrap();
                s.flush().await.unwrap();
                tokio::task::yield_now().await;
            }
            let mut got = String::new();
            s.read_to_string(&mut got).await.unwrap();
            got
        };
        assert!(send("https://evil.example", "bad").await.starts_with("HTTP/1.1 403"));
        assert!(send(SITE, "good").await.starts_with("HTTP/1.1 200"));
        assert_eq!(waiting.await.unwrap(), Some("good".into()));
    }

    #[tokio::test]
    async fn a_request_that_never_ends_is_dropped() {
        let (mut ours, theirs) = tokio::io::duplex(64 * 1024);
        let served = tokio::spawn(serve(theirs, 6463));
        ours.write_all(&vec![b'a'; MAX_HEAD + 2048]).await.unwrap();
        assert_eq!(served.await.unwrap().unwrap(), None);
        let (mut ours, theirs) = tokio::io::duplex(1024);
        let served = tokio::spawn(serve(theirs, 6463));
        ours.write_all(b"POST /rpc HTTP/1.1\r\nHost: 127.0.0.1:6463\r\nContent-Length: 99999999\r\n\r\n").await.unwrap();
        let mut got = String::new();
        ours.read_to_string(&mut got).await.unwrap();
        assert!(got.starts_with("HTTP/1.1 413"), "{got}");
        assert_eq!(served.await.unwrap().unwrap(), None);
    }

    /// Discord's real page, by hand: run it with `--ignored --nocapture` and
    /// open the address it prints in a browser nobody is signed in to.
    #[tokio::test]
    #[ignore = "needs discord.com and a browser"]
    async fn discords_page_says_that_nobody_is_signed_in() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(run(Duration::from_secs(50), CancellationToken::new(), move |s| {
            let _ = tx.send(s);
        }));
        let Some(Step::Open(url)) = rx.recv().await else { panic!("no page to open") };
        println!("open {url}");
        assert!(matches!(rx.recv().await, Some(Step::Ended(Err(Ended::SignedOut)))));
    }

    #[tokio::test]
    async fn giving_up_ends_the_wait_and_frees_the_port() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let task = tokio::spawn(run(Duration::from_secs(60), stop.clone(), move |s| {
            let _ = tx.send(s);
        }));
        let Some(Step::Open(url)) = rx.recv().await else { panic!("no page to open") };
        let u = url::Url::parse(&url).unwrap();
        assert_eq!((u.host_str(), u.path()), (Some("discord.com"), "/handoff"));
        let port: u16 = u.query_pairs().find(|(n, _)| n == "rpc").unwrap().1.parse().unwrap();
        stop.cancel();
        assert!(matches!(rx.recv().await, Some(Step::Ended(Err(Ended::Cancelled)))));
        task.await.unwrap();
        TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await.expect("the port is free again");
    }
}
