//! The local HTTP server on 127.0.0.1. It takes hook events and plugin config and
//! never answers with a hook decision.
//!
//! `/hook`, `/config` and `/state` need the `X-Tamagent-Token` header. The app
//! writes it to `~/.tamagent/hook-header` (mode 0600) at start, and the plugin
//! scripts send that file with `curl -H @file`, so other users on the machine
//! cannot read the state or post events.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

pub const DEFAULT_PORT: u16 = 47823;
/// emit.sh sends only a few fields, so real bodies are well below this.
pub const MAX_BODY: usize = 64 * 1024;
pub const TOKEN_HEADER: &str = "X-Tamagent-Token";
/// tiny_http reads bodies up to this size before it hands out the request.
/// Bigger ones are read from the socket, so they get their own thread.
const BUFFERED_BODY: usize = 1024;

/// What the server needs from the app.
pub trait Backend: Send + Sync {
    fn hook(&self, event: Value);
    fn config(&self, body: Value);
    fn state(&self) -> Value;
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
    std::env::var("TAMAGENT_PORT").ok().and_then(|p| p.trim().parse().ok()).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT)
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

/// Writes `X-Tamagent-Token: <token>` to `path`, readable by this user only.
pub fn write_token_file(path: &Path, token: &str) -> std::io::Result<()> {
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
    f.write_all(format!("{TOKEN_HEADER}: {token}\n").as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// Compares in constant time for equal lengths.
fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The request router, without any I/O. `body` is `None` when it was too big.
/// `token_ok` is false when the request lacks the right `X-Tamagent-Token`.
pub fn route(
    method: &str,
    url: &str,
    has_origin: bool,
    host_ok: bool,
    token_ok: bool,
    body: Option<&[u8]>,
    app: &dyn Backend,
) -> Reply {
    if has_origin || !host_ok {
        return Reply::empty(403);
    }
    let path = url.split('?').next().unwrap_or("");
    if !token_ok && matches!(path, "/hook" | "/config" | "/state") {
        return Reply::empty(401);
    }
    let Some(body) = body else { return Reply::empty(413) };
    match (method, path) {
        ("GET", "/health") => Reply::json(200, json!({"name": "tamagent", "version": env!("CARGO_PKG_VERSION")})),
        ("GET", "/state") => Reply::json(200, app.state()),
        ("POST", "/hook") | ("POST", "/config") => {
            let Ok(v) = serde_json::from_slice::<Value>(body) else { return Reply::empty(400) };
            if path == "/hook" {
                app.hook(v);
            } else {
                app.config(v);
            }
            Reply::empty(204)
        }
        (_, "/health" | "/state" | "/hook" | "/config") => Reply::empty(405),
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

fn handle(mut req: tiny_http::Request, app: &dyn Backend, token: Option<&str>) {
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
    let reply = route(&method, &url, has_origin, host_ok, token_ok, body_ok.then_some(buf.as_slice()), app);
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
/// After the bind succeeds, a new token is written to `token_file`. Without a
/// token file, or when it cannot be written, requests are not checked.
pub fn start(port: u16, app: Arc<dyn Backend>, token_file: Option<&Path>) -> Result<(), String> {
    let server = tiny_http::Server::http(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let token: Option<Arc<str>> = token_file.and_then(|path| {
        let token = new_token();
        match write_token_file(path, &token) {
            Ok(()) => Some(Arc::from(token)),
            Err(e) => {
                eprintln!("tamagent: cannot write {}, local requests are not checked: {e}", path.display());
                None
            }
        }
    });
    std::thread::Builder::new()
        .name("tamagent-http".into())
        .spawn(move || {
            for req in server.incoming_requests() {
                if body_on_socket(&req) {
                    let (app, token) = (app.clone(), token.clone());
                    let _ = std::thread::Builder::new()
                        .name("tamagent-http-body".into())
                        .spawn(move || handle(req, app.as_ref(), token.as_deref()));
                } else {
                    handle(req, app.as_ref(), token.as_deref());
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
    }

    #[test]
    fn router() {
        let m = Mock::default();
        let r = route("GET", "/health", false, true, true, Some(b""), &m);
        assert_eq!(r.status, 200);
        assert_eq!(r.body.unwrap(), r#"{"name":"tamagent","version":"0.1.1"}"#);
        assert_eq!(route("GET", "/health", true, true, true, Some(b""), &m).status, 403);
        assert_eq!(route("GET", "/health", false, false, true, Some(b""), &m).status, 403);
        assert_eq!(route("POST", "/hook", false, true, true, None, &m).status, 413);
        assert_eq!(route("POST", "/hook", false, true, true, Some(br#"{"a":1}"#), &m), Reply::empty(204));
        assert_eq!(route("POST", "/hook?x=1", false, true, true, Some(b"not json"), &m).status, 400);
        assert_eq!(route("POST", "/config", false, true, true, Some(br#"{"size":96}"#), &m).status, 204);
        assert_eq!(route("GET", "/hook", false, true, true, Some(b""), &m).status, 405);
        assert_eq!(route("GET", "/nope", false, true, true, Some(b""), &m).status, 404);
        assert_eq!(route("GET", "/state", false, true, true, Some(b""), &m).status, 200);
        // Without the token: only /health answers.
        assert_eq!(route("GET", "/health", false, true, false, Some(b""), &m).status, 200);
        for (method, path) in [("POST", "/hook"), ("POST", "/config"), ("GET", "/state"), ("GET", "/hook")] {
            assert_eq!(route(method, path, false, true, false, Some(b"{}"), &m).status, 401, "{method} {path}");
        }
        assert_eq!(route("GET", "/state", true, true, false, Some(b""), &m).status, 403, "Origin is checked first");
        assert_eq!(m.hooks.lock().unwrap().len(), 1);
        assert_eq!(m.configs.lock().unwrap().len(), 1);
    }

    #[test]
    fn tokens() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
        assert!(same_token("abc", "abc") && !same_token("abc", "abd") && !same_token("abc", "ab"));

        let dir = std::env::temp_dir().join(format!("tamagent-token-{}", std::process::id()));
        let path = dir.join("hook-header");
        write_token_file(&path, "t1").unwrap();
        write_token_file(&path, &a).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("X-Tamagent-Token: {a}\n"));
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
        let dir = std::env::temp_dir().join(format!("tamagent-socket-{}", std::process::id()));
        let file = dir.join("hook-header");
        start(port, m.clone(), Some(&file)).unwrap();
        let header_line = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let secret = header_line.trim().strip_prefix("X-Tamagent-Token: ").unwrap().to_string();
        let with_secret = |r: &str| r.replace("secret", &secret);
        // The port is taken now: no second token file is written.
        assert!(start(port, m.clone(), Some(&file)).is_err());
        assert!(!file.exists());
        let ok = raw(port, b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains(r#"{"name":"tamagent","version":"0.1.1"}"#));

        // A client that sends half a body must not block the others.
        let mut stalled = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        stalled
            .write_all(
                with_secret("POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Tamagent-Token: secret\r\nContent-Length: 5000\r\n\r\n{\"a\":")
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
        let o = raw(port, req(&with_secret("X-Tamagent-Token: secret\r\n")).as_bytes());
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert!(raw(port, req("").as_bytes()).starts_with("HTTP/1.1 401"));
        assert!(raw(port, req("X-Tamagent-Token: wrong\r\n").as_bytes()).starts_with("HTTP/1.1 401"));
        let o = raw(
            port,
            with_secret("GET /state HTTP/1.1\r\nHost: localhost\r\nOrigin: https://a.example\r\nX-Tamagent-Token: secret\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 403"), "{o}");
        let big = with_secret(&format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Tamagent-Token: secret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_BODY + 1
        ));
        assert!(raw(port, big.as_bytes()).starts_with("HTTP/1.1 413"));
        // A body bigger than tiny_http's buffer still works.
        let padded = format!(r#"{{"hook_event_name":"Stop","session_id":"s","pad":"{}"}}"#, "x".repeat(4000));
        let o = raw(
            port,
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Tamagent-Token: {secret}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{padded}",
                padded.len()
            )
            .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert_eq!(m.hooks.lock().unwrap().len(), 2);
        drop(stalled);
    }
}
