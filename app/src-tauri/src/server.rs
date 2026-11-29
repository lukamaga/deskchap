//! The local HTTP server on 127.0.0.1. It takes hook events and plugin config,
//! hands compose messages to the plugin's mod and never answers with a hook decision.
//!
//! `/hook`, `/config`, `/state` and `/outbox` need the `X-Deskchap-Token` header. The app
//! writes it to `~/.deskchap/hook-header` (mode 0600) at start, and the plugin
//! scripts send that file with `curl -H @file`, so other users on the machine
//! cannot read the state or post events.
//!
//! `/outbox` replies also carry the outbox key from `~/.deskchap/outbox-key`. The
//! mod never sends it and submits text only from a reply with that key, so a
//! program that holds the port while the app does not cannot add text to a session.

use crate::watchdog::ModReport;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

pub const DEFAULT_PORT: u16 = 47823;
/// emit.sh sends only a few fields, so real bodies are well below this.
pub const MAX_BODY: usize = 64 * 1024;
pub const TOKEN_HEADER: &str = "X-Deskchap-Token";
/// The files the app writes at start, in `~/.deskchap`.
pub const TOKEN_FILE: &str = "hook-header";
pub const KEY_FILE: &str = "outbox-key";
/// tiny_http reads bodies up to this size before it hands out the request.
/// Bigger ones are read from the socket, so they get their own thread.
const BUFFERED_BODY: usize = 1024;

/// What the server needs from the app.
pub trait Backend: Send + Sync {
    fn hook(&self, event: Value);
    fn config(&self, body: Value);
    fn state(&self) -> Value;
    /// Returns and removes the messages queued for a session, as a JSON array.
    /// `report` is what the session's mod sent with the poll.
    fn outbox(&self, session: &str, report: ModReport) -> Value;
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: Option<String>,
}

impl Reply {
    fn empty(status: u16) -> Reply {
        Reply { status, body: None }
    }
    fn json(status: u16, v: Value) -> Reply {
        Reply { status, body: Some(v.to_string()) }
    }
}

pub fn port_from_env() -> u16 {
    std::env::var("DESKCHAP_PORT").ok().and_then(|p| p.trim().parse().ok()).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT)
}

/// Only loopback names are accepted in `Host`, which blocks DNS rebinding.
pub fn host_allowed(host: Option<&str>) -> bool {
    let Some(host) = host else { return true };
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host)
    };
    matches!(name.to_ascii_lowercase().as_str(), "127.0.0.1" | "localhost" | "::1")
}

/// A random 64-character hex token from the OS random source behind `RandomState`.
pub fn new_token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    (0..4u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(nanos);
            h.write_u32(std::process::id());
            format!("{:016x}", h.finish())
        })
        .collect()
}

/// Writes `text` to `path` through a temporary file, readable by this user only.
pub fn write_private_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// The value of `name` in the query string of `url`, as it is (not decoded).
fn query_param<'a>(url: &'a str, name: &str) -> Option<&'a str> {
    let (_, query) = url.split_once('?')?;
    query.split('&').find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

/// What the mod sends with a poll: `limit_reset` (epoch seconds), `activity`
/// (epoch ms) and `tool` (`0` or `1`). Values that are not plain positive
/// numbers of a sane length count as missing.
pub fn mod_report(url: &str) -> ModReport {
    let number = |name: &str, max_len: usize| {
        query_param(url, name)
            .filter(|v| (1..=max_len).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<i64>().ok())
            .filter(|n| *n > 0)
    };
    ModReport {
        limit_reset: number("limit_reset", 12),
        activity: number("activity", 15),
        tool: query_param(url, "tool") == Some("1"),
    }
}

/// Compares in constant time for equal lengths.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The request router, without any I/O. `body` is `None` when it was too big.
/// `token_ok` is false when the request lacks the right `X-Deskchap-Token`.
/// `key` is the outbox key; without one (no token or key file) `/outbox` answers 503.
#[allow(clippy::too_many_arguments)]
pub fn route(
    method: &str,
    url: &str,
    has_origin: bool,
    host_ok: bool,
    token_ok: bool,
    key: Option<&str>,
    body: Option<&[u8]>,
    app: &dyn Backend,
) -> Reply {
    if has_origin || !host_ok {
        return Reply::empty(403);
    }
    let path = url.split('?').next().unwrap_or("");
    if !token_ok && matches!(path, "/hook" | "/config" | "/state" | "/outbox") {
        return Reply::empty(401);
    }
    let Some(body) = body else { return Reply::empty(413) };
    match (method, path) {
        ("GET", "/health") => Reply::json(200, json!({"name": "deskchap", "version": env!("CARGO_PKG_VERSION")})),
        ("GET", "/state") => Reply::json(200, app.state()),
        ("GET", "/outbox") => {
            match (key, query_param(url, "session").filter(|id| crate::sessions::valid_hook_id(id))) {
                (None, _) => Reply::empty(503),
                (Some(key), Some(id)) => {
                    Reply::json(200, json!({"key": key, "messages": app.outbox(id, mod_report(url))}))
                }
                (Some(_), None) => Reply::empty(400),
            }
        }
        ("POST", "/hook") | ("POST", "/config") => {
            let Ok(v) = serde_json::from_slice::<Value>(body) else { return Reply::empty(400) };
            if path == "/hook" {
                app.hook(v);
            } else {
                app.config(v);
            }
            Reply::empty(204)
        }
        (_, "/health" | "/state" | "/hook" | "/config" | "/outbox") => Reply::empty(405),
        _ => Reply::empty(404),
    }
}

fn header<'a>(req: &'a tiny_http::Request, name: &'static str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str())
}

/// True when reading the body may wait on the socket: tiny_http has not read it yet.
fn body_on_socket(req: &tiny_http::Request) -> bool {
    match req.body_length() {
        Some(n) => n > BUFFERED_BODY || header(req, "Expect").is_some(),
        None => header(req, "Transfer-Encoding").is_some(),
    }
}

fn handle(mut req: tiny_http::Request, app: &dyn Backend, token: Option<&str>, key: Option<&str>) {
    let has_origin = header(&req, "Origin").is_some();
    let host_ok = host_allowed(header(&req, "Host"));
    let token_ok = match token {
        Some(t) => header(&req, TOKEN_HEADER).is_some_and(|v| same_token(v.trim(), t)),
        None => true,
    };
    let too_big = req.body_length().is_some_and(|n| n > MAX_BODY);
    // A refused request is answered without reading its body.
    let refused = has_origin || !host_ok || !token_ok;
    let mut buf = Vec::new();
    let body_ok = !too_big
        && (refused
            || req.as_reader().take(MAX_BODY as u64 + 1).read_to_end(&mut buf).is_ok() && buf.len() <= MAX_BODY);
    let method = req.method().as_str().to_string();
    let url = req.url().to_string();
    let reply = route(&method, &url, has_origin, host_ok, token_ok, key, body_ok.then_some(buf.as_slice()), app);
    let response = match reply.body {
        Some(b) => tiny_http::Response::from_string(b)
            .with_status_code(reply.status)
            .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
        None => tiny_http::Response::from_string("").with_status_code(reply.status),
    };
    let _ = req.respond(response);
}

/// Binds 127.0.0.1:`port` and serves requests on a background thread, in order.
/// A request whose body is still on the socket gets its own thread, so a client
/// that stops sending cannot stall the others.
///
/// After the bind succeeds, a new outbox key and then a new token are written to
/// `dir` (`KEY_FILE`, `TOKEN_FILE`), the key first, so a mod that reads the new
/// token also finds the new key. Without `dir`, or when the token cannot be
/// written, requests are not checked. Without a token or a key `/outbox` answers 503.
pub fn start(port: u16, app: Arc<dyn Backend>, dir: Option<&Path>) -> Result<(), String> {
    let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let write = |name: &str, text: String, value: String, failed: &str| {
        let path = dir?.join(name);
        match write_private_file(&path, &text) {
            Ok(()) => Some(Arc::<str>::from(value)),
            Err(e) => {
                eprintln!("deskchap: cannot write {}, {failed}: {e}", path.display());
                None
            }
        }
    };
    let key = new_token();
    let key = write(KEY_FILE, format!("{key}\n"), key, "text cannot reach a session");
    let token = new_token();
    let token = write(TOKEN_FILE, format!("{TOKEN_HEADER}: {token}\n"), token, "local requests are not checked");
    // Without a token anyone could fetch the outbox.
    let key = key.filter(|_| token.is_some());
    std::thread::Builder::new()
        .name("deskchap-http".into())
        .spawn(move || {
            for req in server.incoming_requests() {
                if body_on_socket(&req) {
                    let (app, token, key) = (app.clone(), token.clone(), key.clone());
                    let _ = std::thread::Builder::new()
                        .name("deskchap-http-body".into())
                        .spawn(move || handle(req, app.as_ref(), token.as_deref(), key.as_deref()));
                } else {
                    handle(req, app.as_ref(), token.as_deref(), key.as_deref());
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Mock {
        hooks: Mutex<Vec<Value>>,
        configs: Mutex<Vec<Value>>,
        polls: Mutex<Vec<(String, ModReport)>>,
    }
    impl Backend for Mock {
        fn hook(&self, v: Value) {
            self.hooks.lock().unwrap().push(v);
        }
        fn config(&self, v: Value) {
            self.configs.lock().unwrap().push(v);
        }
        fn state(&self) -> Value {
            json!({"pet": {"state": "idle"}})
        }
        fn outbox(&self, session: &str, report: ModReport) -> Value {
            self.polls.lock().unwrap().push((session.to_string(), report));
            json!([])
        }
    }

    #[test]
    fn router() {
        let m = Mock::default();
        let r = route("GET", "/health", false, true, true, Some("k"), Some(b""), &m);
        assert_eq!(r.status, 200);
        assert_eq!(r.body.unwrap(), r#"{"name":"deskchap","version":"1.0.0"}"#);
        assert_eq!(route("GET", "/health", true, true, true, Some("k"), Some(b""), &m).status, 403);
        assert_eq!(route("GET", "/health", false, false, true, Some("k"), Some(b""), &m).status, 403);
        assert_eq!(route("POST", "/hook", false, true, true, Some("k"), None, &m).status, 413);
        assert_eq!(route("POST", "/hook", false, true, true, Some("k"), Some(br#"{"a":1}"#), &m), Reply::empty(204));
        assert_eq!(route("POST", "/hook?x=1", false, true, true, Some("k"), Some(b"not json"), &m).status, 400);
        assert_eq!(route("POST", "/config", false, true, true, Some("k"), Some(br#"{"size":96}"#), &m).status, 204);
        assert_eq!(route("GET", "/hook", false, true, true, Some("k"), Some(b""), &m).status, 405);
        assert_eq!(route("GET", "/nope", false, true, true, Some("k"), Some(b""), &m).status, 404);
        assert_eq!(route("GET", "/state", false, true, true, Some("k"), Some(b""), &m).status, 200);
        // Without the token: only /health answers.
        assert_eq!(route("GET", "/health", false, true, false, Some("k"), Some(b""), &m).status, 200);
        for (method, path) in
            [("POST", "/hook"), ("POST", "/config"), ("GET", "/state"), ("GET", "/hook"), ("GET", "/outbox?session=s")]
        {
            assert_eq!(
                route(method, path, false, true, false, Some("k"), Some(b"{}"), &m).status,
                401,
                "{method} {path}"
            );
        }
        assert_eq!(
            route("GET", "/state", true, true, false, Some("k"), Some(b""), &m).status,
            403,
            "Origin is checked first"
        );
        assert_eq!(m.hooks.lock().unwrap().len(), 1);
        assert_eq!(m.configs.lock().unwrap().len(), 1);
    }

    #[test]
    fn outbox_route() {
        let m = Mock::default();
        let r = route("GET", "/outbox?session=abc-1_2", false, true, true, Some("k"), Some(b""), &m);
        assert_eq!(r, Reply::json(200, json!({"key": "k", "messages": []})));
        // No token or key file: no outbox, and the poll is not recorded.
        assert_eq!(route("GET", "/outbox?session=s3", false, true, true, None, Some(b""), &m).status, 503);
        assert_eq!(route("GET", "/outbox?x=1&session=s2", false, true, true, Some("k"), Some(b""), &m).status, 200);
        for bad in ["/outbox", "/outbox?session=", "/outbox?session=a%20b", "/outbox?session=a/b", "/outbox?sessions=a"]
        {
            assert_eq!(route("GET", bad, false, true, true, Some("k"), Some(b""), &m).status, 400, "{bad}");
        }
        let long = format!("/outbox?session={}", "a".repeat(129));
        assert_eq!(route("GET", &long, false, true, true, Some("k"), Some(b""), &m).status, 400);
        // No way to add messages over HTTP.
        assert_eq!(route("POST", "/outbox?session=s", false, true, true, Some("k"), Some(b"{}"), &m).status, 405);
        let ids: Vec<String> = m.polls.lock().unwrap().iter().map(|(id, _)| id.clone()).collect();
        assert_eq!(ids, ["abc-1_2", "s2"]);
        assert_eq!(query_param("/x?a=1&b=2", "b"), Some("2"));
        assert_eq!(query_param("/x?ab=1", "a"), None);
        assert_eq!(query_param("/x", "a"), None);
    }

    #[test]
    fn outbox_query_parsing() {
        let r = mod_report("/outbox?session=s&limit_reset=1700000000&activity=1700000000123&tool=1");
        assert_eq!(r, ModReport { limit_reset: Some(1_700_000_000), activity: Some(1_700_000_000_123), tool: true });
        assert_eq!(mod_report("/outbox?session=s"), ModReport::default(), "an older mod sends nothing");
        assert!(!mod_report("/outbox?session=s&tool=0").tool);
        for bad in ["-5", "0", "1e9", "12.5", "", "%31", "1+2", "abc"] {
            let r = mod_report(&format!("/outbox?session=s&limit_reset={bad}&activity={bad}&tool={bad}"));
            assert_eq!(r, ModReport::default(), "{bad}");
        }
        assert_eq!(mod_report(&format!("/outbox?limit_reset={}", "9".repeat(13))).limit_reset, None, "too long");
        assert_eq!(mod_report(&format!("/outbox?activity={}", "9".repeat(16))).activity, None, "too long");
        assert!(!mod_report("/outbox?tool=yes").tool);
        // Through the router: the report reaches the backend, a bad one does not fail the poll.
        let m = Mock::default();
        let r = route("GET", "/outbox?session=s&activity=5&tool=1", false, true, true, Some("k"), Some(b""), &m);
        assert_eq!(r.status, 200);
        let r = route("GET", "/outbox?session=s&activity=bad", false, true, true, Some("k"), Some(b""), &m);
        assert_eq!(r.status, 200);
        let polls = m.polls.lock().unwrap();
        assert_eq!(polls[0].1, ModReport { activity: Some(5), tool: true, ..Default::default() });
        assert_eq!(polls[1].1, ModReport::default());
    }

    #[test]
    fn tokens() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(same_token("abc", "abc") && !same_token("abc", "abd") && !same_token("abc", "ab"));

        let dir = std::env::temp_dir().join(format!("deskchap-token-{}", std::process::id()));
        let path = dir.join("hook-header");
        write_private_file(&path, "t1").unwrap();
        write_private_file(&path, &a).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), a);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp files left");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hosts() {
        for h in ["127.0.0.1:47823", "localhost:1", "LOCALHOST", "[::1]:47823", "127.0.0.1"] {
            assert!(host_allowed(Some(h)), "{h}");
        }
        for h in ["evil.example:47823", "127.0.0.1.evil.example", "[::2]:1", ""] {
            assert!(!host_allowed(Some(h)), "{h}");
        }
        assert!(host_allowed(None));
    }

    fn raw(port: u16, request: &[u8]) -> String {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        s.write_all(request).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn real_socket() {
        let m = Arc::new(Mock::default());
        // Find a free port, then serve on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("deskchap-socket-{}", std::process::id()));
        start(port, m.clone(), Some(&dir)).unwrap();
        let header_line = std::fs::read_to_string(dir.join(TOKEN_FILE)).unwrap();
        let key = std::fs::read_to_string(dir.join(KEY_FILE)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let secret = header_line.trim().strip_prefix("X-Deskchap-Token: ").unwrap().to_string();
        let key = key.strip_suffix('\n').unwrap();
        assert!(key.len() == 64 && key != secret);
        let with_secret = |r: &str| r.replace("secret", &secret);
        // The port is taken now: no second token or key file is written.
        assert!(start(port, m.clone(), Some(&dir)).is_err());
        assert!(!dir.exists());
        let o = raw(
            port,
            with_secret("GET /outbox?session=s HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 200") && o.ends_with(&format!(r#"{{"key":"{key}","messages":[]}}"#)), "{o}");
        let ok = raw(port, b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains(r#"{"name":"deskchap","version":"1.0.0"}"#));

        // A client that sends half a body must not block the others.
        let mut stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stalled
            .write_all(
                with_secret("POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nContent-Length: 5000\r\n\r\n{\"a\":")
                    .as_bytes(),
            )
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));

        let body = r#"{"hook_event_name":"Stop","session_id":"s"}"#;
        let req = |token: &str| {
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\n{token}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let o = raw(port, req(&with_secret("X-Deskchap-Token: secret\r\n")).as_bytes());
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert!(raw(port, req("").as_bytes()).starts_with("HTTP/1.1 401"));
        assert!(raw(port, req("X-Deskchap-Token: wrong\r\n").as_bytes()).starts_with("HTTP/1.1 401"));
        let o = raw(
            port,
            with_secret("GET /state HTTP/1.1\r\nHost: localhost\r\nOrigin: https://a.example\r\nX-Deskchap-Token: secret\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 403"), "{o}");
        let big = with_secret(&format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_BODY + 1
        ));
        assert!(raw(port, big.as_bytes()).starts_with("HTTP/1.1 413"));
        // A body bigger than tiny_http's buffer still works.
        let padded = format!(r#"{{"hook_event_name":"Stop","session_id":"s","pad":"{}"}}"#, "x".repeat(4000));
        let o = raw(
            port,
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{padded}",
                padded.len()
            )
            .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert_eq!(m.hooks.lock().unwrap().len(), 2);
        drop(stalled);
    }
}
