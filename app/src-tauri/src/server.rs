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
//!
//! The transport is a small HTTP/1.1 server on `std::net`, one request per
//! connection. Each connection is read on a thread of its own, with `MAX_HEAD`
//! bytes for the request line and the headers and `READ_TIME` for the whole
//! request. At most `MAX_READERS` connections are read at once. When all those
//! places are taken, a new connection waits for one, or takes the place of the
//! oldest connection that has been sending its headers for `EVICT_AFTER`, so
//! idle clients cannot lock out a real one. A place is given back as soon as
//! the request is read. Nothing is allocated from a claimed length: a body over
//! `MAX_BODY` is refused before any of it is read. Read requests go over a
//! channel to one handler thread, in the order they finished arriving, so the
//! hook events of a session keep their order.

use crate::watchdog::ModReport;
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 47823;
/// emit.sh sends only a few fields, so real bodies are well below this.
pub const MAX_BODY: usize = 64 * 1024;
pub const TOKEN_HEADER: &str = "X-Deskchap-Token";
/// The files the app writes at start, in `~/.deskchap`.
pub const TOKEN_FILE: &str = "hook-header";
pub const KEY_FILE: &str = "outbox-key";
/// The request line and the headers, with the empty line after them, fit in this.
pub const MAX_HEAD: usize = 8 * 1024;
/// At most this many connections are read at once.
pub const MAX_READERS: usize = 128;
/// When every place is taken, a connection that has sent no full head for this
/// long gives its place to a new one. Real clients send the head at once.
const EVICT_AFTER: Duration = Duration::from_millis(200);
/// At most this many connections are open at once: being read, waiting for the
/// handler or getting their reply. Over that, a new one is closed at once.
pub const MAX_OPEN: usize = 256;
/// A client has this long to send its whole request.
const READ_TIME: Duration = Duration::from_secs(5);
/// The reply has this long to be written.
const WRITE_TIME: Duration = Duration::from_secs(5);
/// After the reply, what the client still sends is read and dropped, up to this
/// much and this long, so the client sees the reply and not a reset. At most
/// `MAX_DRAINS` connections are drained at once; others are closed after the
/// reply, which loses nothing for a client that sent only its request.
const DRAIN_BYTES: u64 = 64 * 1024;
const DRAIN_TIME: Duration = Duration::from_secs(1);
const MAX_DRAINS: usize = 32;
/// How often `start_retrying` tries a busy port again.
pub const RETRY_EVERY: Duration = Duration::from_secs(5);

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

/// One request as the transport read it.
#[derive(Debug)]
struct Request {
    method: String,
    url: String,
    has_origin: bool,
    host_ok: bool,
    token_ok: bool,
    /// `None` when it is over `MAX_BODY`. The body of a refused request is not
    /// read and counts as empty.
    body: Option<Vec<u8>>,
}

/// Answers one request. Without a token (it could not be written) nothing can
/// prove that it may ask, so every path but `/health` answers 503, after the
/// Origin and Host checks.
fn answer(req: &Request, has_token: bool, key: Option<&str>, app: &dyn Backend) -> Reply {
    let path = req.url.split('?').next().unwrap_or("");
    if !has_token && !req.has_origin && req.host_ok && path != "/health" {
        return Reply::empty(503);
    }
    route(&req.method, &req.url, req.has_origin, req.host_ok, req.token_ok, key, req.body.as_deref(), app)
}

/// The request line and the headers.
#[derive(Debug, Default, PartialEq, Eq)]
struct Head {
    method: String,
    url: String,
    /// HTTP/1.1, else HTTP/1.0.
    http11: bool,
    headers: Vec<(String, String)>,
}

impl Head {
    /// The values of header `name`, in any case.
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.headers.iter().filter(move |(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The body length, 0 without `Content-Length`. 411 for `Transfer-Encoding`,
    /// 400 for a length that is not a plain decimal number or comes twice. A
    /// number too big for `u64` is `u64::MAX`, over `MAX_BODY` like any big one.
    fn body_length(&self) -> Result<u64, u16> {
        if self.get("Transfer-Encoding").is_some() {
            return Err(411);
        }
        let mut lengths = self.all("Content-Length");
        let len = match (lengths.next(), lengths.next()) {
            (None, _) => return Ok(0),
            (Some(v), None) => v,
            (Some(_), Some(_)) => return Err(400),
        };
        if len.is_empty() || !len.bytes().all(|b| b.is_ascii_digit()) {
            return Err(400);
        }
        Ok(len.bytes().fold(0u64, |n, b| n.saturating_mul(10).saturating_add(u64::from(b - b'0'))))
    }
}

/// A character of a method or a header name (`tchar` in RFC 9110).
fn token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

/// Parses the request line and the headers, without the empty line after them.
/// What this server cannot read for sure is a 400: a line folded onto the one
/// before, control characters, a second `Host`, another HTTP version.
fn parse_head(bytes: &[u8]) -> Result<Head, u16> {
    let text = std::str::from_utf8(bytes).map_err(|_| 400u16)?;
    let mut lines = text.split("\r\n");
    let mut parts = lines.next().unwrap_or("").split(' ');
    let (Some(method), Some(url), Some(version), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(400);
    };
    let visible = |s: &str| !s.is_empty() && s.bytes().all(|b| b > b' ' && b != 0x7f);
    if method.is_empty() || !method.bytes().all(token_char) || !visible(url) {
        return Err(400);
    }
    let http11 = match version {
        "HTTP/1.1" => true,
        "HTTP/1.0" => false,
        _ => return Err(400),
    };
    let mut headers = Vec::new();
    for line in lines {
        // A folded line starts with a space or a tab, which no name has.
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.is_empty() || !name.bytes().all(token_char) {
            return Err(400);
        }
        let value = value.trim_matches([' ', '\t']);
        if value.bytes().any(|b| (b < b' ' && b != b'\t') || b == 0x7f) {
            return Err(400);
        }
        headers.push((name.to_string(), value.to_string()));
    }
    let head = Head { method: method.into(), url: url.into(), http11, headers };
    if head.all("Host").count() > 1 {
        return Err(400);
    }
    Ok(head)
}

/// A connection whose reads all end by `deadline`.
struct Conn {
    stream: TcpStream,
    deadline: Instant,
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buf)
    }
}

/// Why a connection has no request for the handler.
#[derive(Debug, PartialEq, Eq)]
enum Stop {
    /// Answer with this status before any body byte is read, then close.
    Status(u16),
    /// Close without an answer: the client went away or was too slow.
    Close,
}

impl From<io::Error> for Stop {
    fn from(_: io::Error) -> Stop {
        Stop::Close
    }
}

/// Reads one request. The body is read only when it fits in `MAX_BODY` and
/// the request is not refused for its Origin, Host or token. Once the head is
/// in, `place` keeps its place for the body.
fn read_request(conn: &mut Conn, token: Option<&str>, place: &Place) -> Result<Request, Stop> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let end = loop {
        let n = conn.read(&mut chunk)?;
        if n == 0 {
            return Err(Stop::Close);
        }
        let from = buf.len().saturating_sub(3);
        buf.extend_from_slice(&chunk[..n]);
        if let Some(i) = buf[from..].windows(4).position(|w| w == b"\r\n\r\n") {
            break from + i;
        }
        if buf.len() >= MAX_HEAD {
            return Err(Stop::Status(431));
        }
    };
    if end + 4 > MAX_HEAD {
        return Err(Stop::Status(431));
    }
    // A connection that lost its place was closed: its reply could not arrive,
    // so its request must not run (an /outbox poll would lose its messages).
    if !place.head_read() {
        return Err(Stop::Close);
    }
    let head = parse_head(&buf[..end]).map_err(Stop::Status)?;
    let len = head.body_length().map_err(Stop::Status)?;
    let has_origin = head.get("Origin").is_some();
    let host_ok = host_allowed(head.get("Host"));
    let token_ok = token.is_some_and(|t| head.get(TOKEN_HEADER).is_some_and(|v| same_token(v.trim(), t)));
    // A refused request is answered without reading its body.
    let refused = has_origin || !host_ok || !token_ok;
    let body = if len > MAX_BODY as u64 {
        None
    } else if refused || len == 0 {
        Some(Vec::new())
    } else {
        let len = len as usize;
        let mut body = buf.split_off(end + 4);
        body.truncate(len);
        if body.len() < len {
            if head.http11 && head.get("Expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
                conn.stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
            }
            let more = (len - body.len()) as u64;
            Read::by_ref(conn).take(more).read_to_end(&mut body)?;
            if body.len() < len {
                return Err(Stop::Close);
            }
        }
        Some(body)
    };
    Ok(Request { method: head.method, url: head.url, has_origin, host_ok, token_ok, body })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        431 => "Request Header Fields Too Large",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// The reply as bytes, with `Content-Length` (a 204 has none, as HTTP says),
/// `Content-Type: application/json` when there is a body, and `Connection:
/// close`. A reply to HEAD has the headers only.
fn reply_bytes(reply: &Reply, head_only: bool) -> Vec<u8> {
    let body = reply.body.as_deref().unwrap_or("");
    let mut out = format!("HTTP/1.1 {} {}\r\n", reply.status, reason(reply.status));
    if reply.body.is_some() {
        out.push_str("Content-Type: application/json\r\n");
    }
    if reply.status != 204 {
        out.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    out.push_str("Connection: close\r\n\r\n");
    if !head_only {
        out.push_str(body);
    }
    out.into_bytes()
}

/// Ends the reply, then reads what the client still sends for a moment and
/// drops it: closing a socket with unread data resets the connection, and the
/// client could lose the reply.
fn drain(stream: TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let mut conn = Conn { stream, deadline: Instant::now() + DRAIN_TIME };
    let _ = io::copy(&mut Read::by_ref(&mut conn).take(DRAIN_BYTES), &mut io::sink());
}

/// A request for the handler thread, and where its reply goes.
struct Job {
    req: Request,
    reply: Sender<Reply>,
}

/// Counts one of at most `max` at once until it is dropped.
struct Count(Arc<AtomicUsize>);

impl Count {
    fn take(n: &Arc<AtomicUsize>, max: usize) -> Option<Count> {
        if n.fetch_add(1, Ordering::SeqCst) >= max {
            n.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Count(n.clone()))
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The connections being read, oldest first.
#[derive(Default)]
struct Readers {
    list: Mutex<Vec<Reader>>,
    /// Told when a place is given back.
    freed: Condvar,
    /// How many connections are read at once: `MAX_READERS`, fewer in tests.
    max: usize,
}

struct Reader {
    id: u64,
    /// A handle of the connection, to close it when another takes its place.
    stream: TcpStream,
    since: Instant,
    head_read: bool,
}

impl Readers {
    fn lock(&self) -> MutexGuard<'_, Vec<Reader>> {
        self.list.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A place for connection `id`. When all are taken, waits until one is
    /// given back, or until the oldest connection still sending its head has
    /// had `EVICT_AFTER`; that one is then closed and its place is taken.
    /// `None` when the connection cannot be handled at all.
    fn take(self: &Arc<Self>, id: u64, stream: &TcpStream) -> Option<Place> {
        let handle = stream.try_clone().ok()?;
        let mut list = self.lock();
        loop {
            if list.len() < self.max {
                break;
            }
            // Only token holders get to send a body, so a place that is
            // reading one is not taken away.
            let wait = match list.iter().position(|r| !r.head_read) {
                Some(i) if list[i].since.elapsed() >= EVICT_AFTER => {
                    let _ = list.remove(i).stream.shutdown(Shutdown::Both);
                    break;
                }
                Some(i) => EVICT_AFTER.saturating_sub(list[i].since.elapsed()),
                None => READ_TIME,
            };
            list = self.freed.wait_timeout(list, wait).unwrap_or_else(|e| e.into_inner()).0;
        }
        list.push(Reader { id, stream: handle, since: Instant::now(), head_read: false });
        Some(Place { readers: self.clone(), id })
    }
}

/// A connection's place among the readers, given back when dropped. A place
/// that was taken away is not there any more, and nothing happens.
struct Place {
    readers: Arc<Readers>,
    id: u64,
}

impl Place {
    /// The head is in: the place is no longer taken away for a new connection.
    /// False when it was already taken away, and the connection closed.
    fn head_read(&self) -> bool {
        match self.readers.lock().iter_mut().find(|r| r.id == self.id) {
            Some(r) => {
                r.head_read = true;
                true
            }
            None => false,
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.readers.lock().retain(|r| r.id != self.id);
        self.readers.freed.notify_one();
    }
}

/// Reads one request, gives the place back, has the handler thread answer it,
/// writes the reply and closes the connection.
fn connection(stream: TcpStream, place: Place, token: Option<&str>, jobs: &Sender<Job>, drains: &Arc<AtomicUsize>) {
    let _ = stream.set_write_timeout(Some(WRITE_TIME));
    let _ = stream.set_nodelay(true);
    let mut conn = Conn { stream, deadline: Instant::now() + READ_TIME };
    let read = read_request(&mut conn, token, &place);
    // Waiting for the handler and writing the reply do not hold a place.
    drop(place);
    let (reply, head_only) = match read {
        Ok(req) => {
            let head_only = req.method == "HEAD";
            let (tx, rx) = channel();
            if jobs.send(Job { req, reply: tx }).is_err() {
                return;
            }
            let Ok(reply) = rx.recv() else { return };
            (reply, head_only)
        }
        Err(Stop::Status(status)) => (Reply::empty(status), false),
        Err(Stop::Close) => return,
    };
    if conn.stream.write_all(&reply_bytes(&reply, head_only)).is_ok() {
        if let Some(_draining) = Count::take(drains, MAX_DRAINS) {
            drain(conn.stream);
        }
    }
}

/// Accepts connections and reads each on a thread of its own, with a place
/// from `Readers`. Over `MAX_OPEN` open connections a new one is closed at
/// once, so a handler that is stuck cannot pile up threads.
fn accept(listener: TcpListener, token: Option<Arc<str>>, jobs: Sender<Job>, max_readers: usize) {
    let readers = Arc::new(Readers { max: max_readers, ..Readers::default() });
    let (open, drains) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    for (id, stream) in (0u64..).zip(listener.incoming()) {
        let Ok(stream) = stream else {
            // Out of file handles, for example: wait a little instead of spinning.
            std::thread::sleep(Duration::from_millis(50));
            continue;
        };
        let Some(count) = Count::take(&open, MAX_OPEN) else { continue };
        let Some(place) = readers.take(id, &stream) else { continue };
        let (token, jobs, drains) = (token.clone(), jobs.clone(), drains.clone());
        // When the thread cannot start, the closure is dropped: the place and
        // the count are given back and the connection closed.
        let _ = std::thread::Builder::new().name("deskchap-http-conn".into()).spawn(move || {
            let _count = count;
            connection(stream, place, token.as_deref(), &jobs, &drains);
        });
    }
}

/// Binds 127.0.0.1:`port` and serves requests on background threads: one that
/// accepts, one per open connection, and one that answers, in order.
///
/// After the bind succeeds, a new outbox key and then a new token are written to
/// `dir` (`KEY_FILE`, `TOKEN_FILE`), the key first, so a mod that reads the new
/// token also finds the new key. Without `dir`, or when the token cannot be
/// written, the server fails closed: every path but `/health` answers 503.
/// Without a token or a key `/outbox` answers 503.
pub fn start(port: u16, app: Arc<dyn Backend>, dir: Option<&Path>) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    start_on(listener, app, dir)
}

/// `start` on a listener that is already bound. Tests bind port 0 and pass the
/// listener, so no other test can take the port in between.
pub fn start_on(listener: TcpListener, app: Arc<dyn Backend>, dir: Option<&Path>) -> Result<(), String> {
    serve_on(listener, app, dir, MAX_READERS)
}

/// `start_on` with at most `max_readers` connections read at once.
fn serve_on(
    listener: TcpListener,
    app: Arc<dyn Backend>,
    dir: Option<&Path>,
    max_readers: usize,
) -> Result<(), String> {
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
    let token = write(TOKEN_FILE, format!("{TOKEN_HEADER}: {token}\n"), token, "only /health answers");
    // Without a token anyone could fetch the outbox.
    let key = key.filter(|_| token.is_some());
    let has_token = token.is_some();
    let (jobs, queue) = channel::<Job>();
    std::thread::Builder::new()
        .name("deskchap-http".into())
        .spawn(move || {
            for job in queue {
                let _ = job.reply.send(answer(&job.req, has_token, key.as_deref(), app.as_ref()));
            }
        })
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("deskchap-http-accept".into())
        .spawn(move || accept(listener, token, jobs, max_readers))
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Like `start`, but when the port is busy it tries again every `every` in the
/// background until the bind succeeds. Only the first failure and the late
/// success are printed, so a busy port does not fill the log.
pub fn start_retrying(port: u16, app: Arc<dyn Backend>, dir: Option<PathBuf>, every: Duration) {
    let Err(e) = start(port, app.clone(), dir.as_deref()) else { return };
    eprintln!("deskchap: cannot listen on 127.0.0.1:{port}: {e}; trying again every {every:?}");
    let retry = move || loop {
        std::thread::sleep(every);
        if start(port, app.clone(), dir.as_deref()).is_ok() {
            eprintln!("deskchap: listening on 127.0.0.1:{port}");
            return;
        }
    };
    if let Err(e) = std::thread::Builder::new().name("deskchap-http-retry".into()).spawn(retry) {
        eprintln!("deskchap: cannot try 127.0.0.1:{port} again: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests read at most this many connections at once, so the load
    /// tests need only a few dozen of them.
    const TEST_READERS: usize = 16;

    #[derive(Default)]
    struct Mock {
        hooks: Mutex<Vec<Value>>,
        configs: Mutex<Vec<Value>>,
        polls: Mutex<Vec<(String, ModReport)>>,
        /// How long each hook event takes.
        delay: Duration,
    }
    impl Backend for Mock {
        fn hook(&self, v: Value) {
            std::thread::sleep(self.delay);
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

    const HEALTH: &str = concat!(r#"{"name":"deskchap","version":""#, env!("CARGO_PKG_VERSION"), r#""}"#);

    #[test]
    fn router() {
        let m = Mock::default();
        let r = route("GET", "/health", false, true, true, Some("k"), Some(b""), &m);
        assert_eq!(r.status, 200);
        assert_eq!(r.body.unwrap(), r#"{"name":"deskchap","version":"1.1.0"}"#);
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
    fn without_a_token_only_health_answers() {
        let m = Mock::default();
        let req = |method: &str, url: &str, has_origin: bool, host_ok: bool| Request {
            method: method.into(),
            url: url.into(),
            has_origin,
            host_ok,
            token_ok: false,
            body: Some(b"{}".to_vec()),
        };
        assert_eq!(answer(&req("GET", "/health", false, true), false, None, &m).status, 200);
        for (method, url) in [
            ("POST", "/hook"),
            ("POST", "/config"),
            ("GET", "/state"),
            ("GET", "/outbox?session=s"),
            ("GET", "/nope"),
            ("GET", "/health/"),
        ] {
            assert_eq!(answer(&req(method, url, false, true), false, None, &m).status, 503, "{method} {url}");
        }
        // Origin and Host are still checked first.
        assert_eq!(answer(&req("GET", "/state", true, true), false, None, &m).status, 403);
        assert_eq!(answer(&req("GET", "/state", false, false), false, None, &m).status, 403);
        // With a token the router decides as before.
        assert_eq!(answer(&req("GET", "/state", false, true), true, Some("k"), &m).status, 401);
        assert!(m.hooks.lock().unwrap().is_empty() && m.configs.lock().unwrap().is_empty());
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

    #[test]
    fn parses_heads() {
        let h = parse_head(b"POST /hook?x=1 HTTP/1.1\r\nHost: 127.0.0.1\r\ncontent-LENGTH:  12 \r\nX-A:\r\nX-B: a\tb")
            .unwrap();
        assert_eq!((h.method.as_str(), h.url.as_str(), h.http11), ("POST", "/hook?x=1", true));
        assert_eq!(h.get("Content-Length"), Some("12"), "names in any case, values trimmed");
        assert_eq!((h.get("x-a"), h.get("X-B"), h.get("Origin")), (Some(""), Some("a\tb"), None));
        assert_eq!(h.body_length(), Ok(12));
        assert!(!parse_head(b"GET / HTTP/1.0").unwrap().http11);
        assert_eq!(parse_head(b"GET / HTTP/1.1").unwrap().body_length(), Ok(0), "no length: no body");
        for bad in [
            &b""[..],
            b"GET",
            b"GET /",
            b"GET  / HTTP/1.1",
            b"GET / HTTP/1.1 x",
            b"GET / HTTP/2.0",
            b"GET / http/1.1",
            b"G(T / HTTP/1.1",
            b"GET /a\x7f HTTP/1.1",
            b"GET / HTTP/1.1\r\nHost 127.0.0.1",
            b"GET / HTTP/1.1\r\n: x",
            b"GET / HTTP/1.1\r\nHost : 127.0.0.1",
            b"GET / HTTP/1.1\r\nX-A: 1\r\n folded",
            b"GET / HTTP/1.1\r\nX-A: a\nb",
            b"GET / HTTP/1.1\r\nX-A: a\x00b",
            b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nhost: localhost",
            b"GET / HTTP/1.1\r\nX-A: \xff",
        ] {
            assert_eq!(parse_head(bad), Err(400), "{:?}", String::from_utf8_lossy(bad));
        }
        let length =
            |v: &str| parse_head(format!("POST / HTTP/1.1\r\nContent-Length: {v}").as_bytes()).unwrap().body_length();
        assert_eq!(length("0"), Ok(0));
        assert_eq!(length("65536"), Ok(65536));
        assert_eq!(length("18446744073709551615"), Ok(u64::MAX));
        assert_eq!(length("99999999999999999999999999999"), Ok(u64::MAX), "too big for u64 is still too big");
        for bad in ["", "+5", "-1", "5 5", "0x10", "1e3", "12abc", "5,5"] {
            assert_eq!(length(bad), Err(400), "{bad:?}");
        }
        let two = parse_head(b"POST / HTTP/1.1\r\nContent-Length: 5\r\ncontent-length: 5").unwrap();
        assert_eq!(two.body_length(), Err(400));
        let chunked = parse_head(b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 5").unwrap();
        assert_eq!(chunked.body_length(), Err(411));
    }

    #[test]
    fn writes_replies() {
        let text = |r: &Reply, head_only| String::from_utf8(reply_bytes(r, head_only)).unwrap();
        assert_eq!(
            text(&Reply::json(200, json!({"a": 1})), false),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\nConnection: close\r\n\r\n{\"a\":1}"
        );
        assert_eq!(
            text(&Reply::json(200, json!({"a": 1})), true),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\nConnection: close\r\n\r\n",
            "HEAD: no body"
        );
        assert_eq!(text(&Reply::empty(204), false), "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        assert_eq!(
            text(&Reply::empty(413), false),
            "HTTP/1.1 413 Content Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        assert!(text(&Reply::empty(431), false).starts_with("HTTP/1.1 431 Request Header Fields Too Large\r\n"));
    }

    /// A listener on a free port and the port. The server takes the listener,
    /// so no other test can take the port in between.
    fn listener() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        (l, port)
    }

    /// A server on a free port, with its token and outbox key.
    struct Served {
        port: u16,
        secret: String,
        key: String,
        mock: Arc<Mock>,
    }

    fn serve(name: &str) -> Served {
        serve_mock(name, Mock::default())
    }

    fn serve_mock(name: &str, mock: Mock) -> Served {
        let mock = Arc::new(mock);
        let (listener, port) = listener();
        let dir = std::env::temp_dir().join(format!("deskchap-{name}-{}", std::process::id()));
        serve_on(listener, mock.clone(), Some(&dir), TEST_READERS).unwrap();
        let header_line = std::fs::read_to_string(dir.join(TOKEN_FILE)).unwrap();
        let key = std::fs::read_to_string(dir.join(KEY_FILE)).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let secret = header_line.trim().strip_prefix("X-Deskchap-Token: ").unwrap().to_string();
        Served { port, secret, key: key.trim().to_string(), mock }
    }

    fn connect(port: u16) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s
    }

    /// Sends `request` and returns all the server writes back until it closes.
    /// A write the server cut short does not fail the test: the reply counts.
    fn raw(port: u16, request: &[u8]) -> String {
        let mut s = connect(port);
        let _ = s.write_all(request);
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        String::from_utf8_lossy(&out).into_owned()
    }

    fn health(port: u16) -> String {
        raw(port, b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n")
    }

    /// A hook event for session `id`, with the token.
    fn hook_request(secret: &str, id: &str) -> String {
        let body = format!(r#"{{"hook_event_name":"Stop","session_id":"{id}"}}"#);
        format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    fn hook_ids(m: &Mock) -> Vec<String> {
        m.hooks.lock().unwrap().iter().map(|h| h["session_id"].as_str().unwrap_or("").to_string()).collect()
    }

    #[test]
    fn real_socket() {
        let Served { port, secret, key, mock: m } = serve("socket");
        assert!(key.len() == 64 && key != secret);
        let with_secret = |r: &str| r.replace("secret", &secret);
        // The port is taken now: no second token or key file is written.
        let dir = std::env::temp_dir().join(format!("deskchap-socket-again-{}", std::process::id()));
        assert!(start(port, m.clone(), Some(&dir)).is_err());
        assert!(!dir.exists());
        let o = raw(
            port,
            with_secret("GET /outbox?session=s HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 200") && o.ends_with(&format!(r#"{{"key":"{key}","messages":[]}}"#)), "{o}");
        assert!(o.contains("\r\nContent-Type: application/json\r\n") && o.contains("\r\nConnection: close\r\n"), "{o}");
        let ok = health(port);
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.ends_with(&format!("\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{HEALTH}", HEALTH.len())));
        assert!(ok.contains(r#"{"name":"deskchap","version":"1.1.0"}"#));

        // A client that sends half a body must not block the others.
        let mut stalled = connect(port);
        stalled
            .write_all(
                with_secret("POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nContent-Length: 5000\r\n\r\n{\"a\":")
                    .as_bytes(),
            )
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));

        let body = r#"{"hook_event_name":"Stop","session_id":"s"}"#;
        let req = |token: &str| {
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\n{token}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
        };
        let o = raw(port, req(&with_secret("X-Deskchap-Token: secret\r\n")).as_bytes());
        assert_eq!(o, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        assert!(raw(port, req("").as_bytes()).starts_with("HTTP/1.1 401"));
        assert!(raw(port, req("X-Deskchap-Token: wrong\r\n").as_bytes()).starts_with("HTTP/1.1 401"));
        assert!(raw(port, req(&with_secret("x-deskchap-token:   secret  \r\n")).as_bytes()).starts_with("HTTP/1.1 204"));
        let o = raw(
            port,
            with_secret("GET /state HTTP/1.1\r\nHost: localhost\r\nOrigin: https://a.example\r\nX-Deskchap-Token: secret\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 403"), "{o}");
        let o = raw(
            port,
            with_secret("GET /state HTTP/1.1\r\nHost: evil.example\r\nX-Deskchap-Token: secret\r\n\r\n").as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 403"), "{o}");
        let big = with_secret(&format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: secret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_BODY + 1
        ));
        assert!(raw(port, big.as_bytes()).starts_with("HTTP/1.1 413"));
        // A body of a few KiB, sent in pieces after the headers, still works.
        let padded = format!(r#"{{"hook_event_name":"Stop","session_id":"s","pad":"{}"}}"#, "x".repeat(4000));
        let mut s = connect(port);
        s.write_all(
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: {}\r\n\r\n",
                padded.len()
            )
            .as_bytes(),
        )
        .unwrap();
        for part in padded.as_bytes().chunks(1500) {
            std::thread::sleep(Duration::from_millis(20));
            s.write_all(part).unwrap();
        }
        let mut o = String::new();
        s.read_to_string(&mut o).unwrap();
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        // A body of exactly MAX_BODY bytes is read.
        let (start, end) = (r#"{"hook_event_name":"Stop","session_id":"s","pad":""#, r#""}"#);
        let exact = format!("{start}{}{end}", "x".repeat(MAX_BODY - start.len() - end.len()));
        assert_eq!(exact.len(), MAX_BODY);
        let o = raw(
            port,
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: {}\r\n\r\n{exact}",
                exact.len()
            )
            .as_bytes(),
        );
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert_eq!(m.hooks.lock().unwrap().len(), 4);
        // HTTP/1.0 and HEAD.
        assert!(raw(port, b"GET /health HTTP/1.0\r\n\r\n").ends_with(HEALTH));
        assert_eq!(
            raw(port, b"HEAD /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
            "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        drop(stalled);
    }

    /// A huge Content-Length is refused before the body is read, and nothing is
    /// allocated for it (tiny_http allocated the claimed length and crashed).
    #[test]
    fn huge_lengths_are_refused_unread() {
        let Served { port, secret, mock: m, .. } = serve("huge");
        for len in ["18446744073709551615", "99999999999999999999999999999", "9223372036854775807", "65537"] {
            let o = raw(
                port,
                format!("POST /health HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {len}\r\n\r\n").as_bytes(),
            );
            assert!(o.starts_with("HTTP/1.1 413 "), "{len}: {o}");
            // Without the token a path that needs it says so first, as before.
            let o = raw(
                port,
                format!("POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {len}\r\n\r\n").as_bytes(),
            );
            assert!(o.starts_with("HTTP/1.1 401 "), "{len}: {o}");
            let o = raw(
                port,
                format!("POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: {len}\r\n\r\n{{}}")
                    .as_bytes(),
            );
            assert!(o.starts_with("HTTP/1.1 413 "), "{len}: {o}");
        }
        // Still alive, and none of them reached the backend.
        assert!(health(port).ends_with(HEALTH));
        assert!(raw(port, hook_request(&secret, "after").as_bytes()).starts_with("HTTP/1.1 204"));
        assert_eq!(hook_ids(&m), ["after"]);
    }

    #[test]
    fn refuses_what_it_cannot_frame() {
        let Served { port, secret, mock: m, .. } = serve("frame");
        // Headers over 8 KiB: one long header, many short ones, a long URL, no end at all.
        let long = format!("GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(MAX_HEAD));
        assert!(raw(port, long.as_bytes()).starts_with("HTTP/1.1 431 "));
        let many = format!("GET /health HTTP/1.1\r\n{}\r\n", "X-Pad: aaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n".repeat(400));
        assert!(raw(port, many.as_bytes()).starts_with("HTTP/1.1 431 "));
        let url = format!("GET /health?{} HTTP/1.1\r\n\r\n", "q".repeat(MAX_HEAD));
        assert!(raw(port, url.as_bytes()).starts_with("HTTP/1.1 431 "));
        assert!(raw(port, &vec![b'a'; MAX_HEAD + 10]).starts_with("HTTP/1.1 431 "));
        // Just under the limit is fine.
        let head = "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Pad: \r\n\r\n";
        let fits = head.replace("X-Pad: ", &format!("X-Pad: {}", "a".repeat(MAX_HEAD - head.len())));
        assert_eq!(fits.len(), MAX_HEAD);
        assert!(raw(port, fits.as_bytes()).ends_with(HEALTH));
        // Transfer-Encoding: 411, before the body.
        let chunked = format!(
            "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nTransfer-Encoding: chunked\r\n\r\n5\r\n{{\"a\":\r\n0\r\n\r\n"
        );
        assert!(raw(port, chunked.as_bytes()).starts_with("HTTP/1.1 411 "));
        // Malformed heads and lengths: 400.
        for bad in [
            "GARBAGE\r\n\r\n".to_string(),
            "GET /health HTTP/1.1\r\nHost 127.0.0.1\r\n\r\n".into(),
            "GET /health HTTP/1.1\r\nX-A: 1\r\n folded\r\n\r\n".into(),
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nHost: localhost\r\n\r\n".into(),
            format!("POST /hook HTTP/1.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: 2x\r\n\r\n{{}}"),
            format!("POST /hook HTTP/1.1\r\nX-Deskchap-Token: {secret}\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{{}}"),
        ] {
            assert!(raw(port, bad.as_bytes()).starts_with("HTTP/1.1 400 "), "{bad:?}");
        }
        assert!(health(port).ends_with(HEALTH), "still answers");
        assert!(m.hooks.lock().unwrap().is_empty());
    }

    #[test]
    fn slow_and_silent_clients_do_not_block_others() {
        let Served { port, secret, mock: m, .. } = serve("silent");
        // A client that connects and sends nothing.
        let silent = connect(port);
        let started = Instant::now();
        assert!(health(port).ends_with(HEALTH));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        // A client that stops after half of its headers.
        let mut half = connect(port);
        half.write_all(b"POST /hook HTTP/1.1\r\nHost: 127.0.").unwrap();
        assert!(raw(port, hook_request(&secret, "quick").as_bytes()).starts_with("HTTP/1.1 204"));
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
        // Both are closed without an answer once their time is up.
        for mut s in [silent, half] {
            let mut out = Vec::new();
            let _ = s.read_to_end(&mut out);
            assert!(out.is_empty(), "{:?}", String::from_utf8_lossy(&out));
        }
        assert!(started.elapsed() < Duration::from_secs(9), "{:?}", started.elapsed());
        assert_eq!(hook_ids(&m), ["quick"]);
    }

    #[test]
    fn idle_connections_cannot_lock_out_a_request() {
        let Served { port, .. } = serve("idle");
        // Twice as many idle connections as there are places.
        let idle: Vec<TcpStream> = (0..2 * TEST_READERS).map(|_| connect(port)).collect();
        // The new ones take the places of the old ones, well before those time out.
        let started = Instant::now();
        let mut closed = vec![false; idle.len()];
        while closed.iter().filter(|c| **c).count() < TEST_READERS && started.elapsed() < Duration::from_secs(3) {
            for (mut s, done) in idle.iter().zip(closed.iter_mut()).filter(|(_, done)| !**done) {
                s.set_read_timeout(Some(Duration::from_millis(10))).unwrap();
                match s.read(&mut [0u8; 1]) {
                    Ok(0) => *done = true,
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => *done = true,
                    _ => {}
                }
            }
        }
        let first = closed[..TEST_READERS].iter().filter(|c| **c).count();
        assert_eq!(first, TEST_READERS, "the oldest go first, after {:?}", started.elapsed());
        // A normal request gets through at once, in the place of an idle one.
        let started = Instant::now();
        assert!(health(port).ends_with(HEALTH));
        assert!(started.elapsed() < Duration::from_secs(2), "locked out for {:?}", started.elapsed());
        drop(idle);
    }

    /// Clients that connect, send one byte and connect again as soon as they
    /// are closed, without end: real requests still get through.
    #[test]
    fn reconnecting_idle_clients_cannot_lock_out_a_request() {
        use std::sync::atomic::AtomicBool;
        let Served { port, secret, mock: m, .. } = serve("reconnect");
        let stop = Arc::new(AtomicBool::new(false));
        let attackers: Vec<_> = (0..3 * TEST_READERS)
            .map(|_| {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { continue };
                        let _ = s.write_all(b"G");
                        let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
                        while !stop.load(Ordering::SeqCst) {
                            match s.read(&mut [0u8; 1]) {
                                Ok(0) => break,
                                Err(e)
                                    if e.kind() != io::ErrorKind::WouldBlock && e.kind() != io::ErrorKind::TimedOut =>
                                {
                                    break
                                }
                                _ => {}
                            }
                        }
                    }
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(500));
        for i in 0..4 {
            let started = Instant::now();
            assert!(health(port).ends_with(HEALTH), "health {i}");
            let o = raw(port, hook_request(&secret, &format!("r{i}")).as_bytes());
            assert!(o.starts_with("HTTP/1.1 204"), "hook {i}: {o}");
            assert!(started.elapsed() < Duration::from_secs(3), "request {i} took {:?}", started.elapsed());
        }
        stop.store(true, Ordering::SeqCst);
        for a in attackers {
            a.join().unwrap();
        }
        assert_eq!(hook_ids(&m), ["r0", "r1", "r2", "r3"]);
    }

    /// A burst of hook events, more than there are places, while the app takes
    /// a while for each: none is dropped, and they keep their order per client.
    #[test]
    fn a_slow_handler_does_not_drop_a_burst() {
        let Served { port, secret, mock: m, .. } =
            serve_mock("burst", Mock { delay: Duration::from_millis(20), ..Default::default() });
        let n = 3 * TEST_READERS;
        let clients: Vec<_> = (0..n)
            .map(|i| {
                let request = hook_request(&secret, &format!("h{i}"));
                std::thread::spawn(move || raw(port, request.as_bytes()))
            })
            .collect();
        for (i, c) in clients.into_iter().enumerate() {
            let o = c.join().unwrap();
            assert!(o.starts_with("HTTP/1.1 204"), "client {i}: {o:?}");
        }
        let mut ids = hook_ids(&m);
        ids.sort();
        let mut want: Vec<String> = (0..n).map(|i| format!("h{i}")).collect();
        want.sort();
        assert_eq!(ids, want);
    }

    #[test]
    fn requests_are_handled_in_the_order_they_arrived() {
        let Served { port, secret, mock: m, .. } = serve("order");
        // One after another, each waiting for its answer.
        for i in 0..20 {
            assert!(raw(port, hook_request(&secret, &format!("a{i}")).as_bytes()).starts_with("HTTP/1.1 204"));
        }
        // Each on its own connection, without waiting for the answers.
        let mut open = Vec::new();
        for i in 0..10 {
            let mut s = connect(port);
            s.write_all(hook_request(&secret, &format!("b{i}")).as_bytes()).unwrap();
            open.push(s);
            std::thread::sleep(Duration::from_millis(50));
        }
        // A request that finishes later is handled later, even when it started first.
        let full = hook_request(&secret, "late");
        let (head, body) = full.split_at(full.len() - 10);
        let mut late = connect(port);
        late.write_all(head.as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(raw(port, hook_request(&secret, "early").as_bytes()).starts_with("HTTP/1.1 204"));
        late.write_all(body.as_bytes()).unwrap();
        for mut s in open.into_iter().chain([late]) {
            let mut o = String::new();
            s.read_to_string(&mut o).unwrap();
            assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        }
        let mut want: Vec<String> = (0..20).map(|i| format!("a{i}")).collect();
        want.extend((0..10).map(|i| format!("b{i}")));
        want.extend(["early".to_string(), "late".to_string()]);
        assert_eq!(hook_ids(&m), want);
    }

    #[test]
    fn answers_expect_continue() {
        let Served { port, secret, mock: m, .. } = serve("expect");
        let body = r#"{"hook_event_name":"Stop","session_id":"e1"}"#;
        let mut s = connect(port);
        s.write_all(
            format!(
                "POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: {secret}\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .as_bytes(),
        )
        .unwrap();
        let mut go = [0u8; 25];
        s.read_exact(&mut go).unwrap();
        assert_eq!(&go, b"HTTP/1.1 100 Continue\r\n\r\n");
        s.write_all(body.as_bytes()).unwrap();
        let mut o = String::new();
        s.read_to_string(&mut o).unwrap();
        assert!(o.starts_with("HTTP/1.1 204"), "{o}");
        assert_eq!(hook_ids(&m), ["e1"]);
        // A refused request gets its answer at once, without the 100.
        let o =
            raw(port, b"POST /hook HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nContent-Length: 2\r\n\r\n");
        assert!(o.starts_with("HTTP/1.1 401"), "{o}");
    }

    /// The token file cannot be written: only /health answers, nothing is read.
    #[test]
    fn fails_closed_without_a_token() {
        let m = Arc::new(Mock::default());
        // A file where the folder should be, so nothing can be written in it.
        let blocker = std::env::temp_dir().join(format!("deskchap-blocked-{}", std::process::id()));
        std::fs::write(&blocker, "not a folder").unwrap();
        let ((first, port), (second, other)) = (listener(), listener());
        start_on(first, m.clone(), Some(&blocker.join(".deskchap"))).unwrap();
        start_on(second, m.clone(), None).unwrap();
        std::fs::remove_file(&blocker).unwrap();
        for port in [port, other] {
            assert!(health(port).ends_with(HEALTH));
            for path in ["/state", "/outbox?session=s", "/nope", "/hook"] {
                let o = raw(
                    port,
                    format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nX-Deskchap-Token: \r\n\r\n").as_bytes(),
                );
                assert!(o.starts_with("HTTP/1.1 503 "), "{path}: {o}");
            }
            let o = raw(port, hook_request("anything", "x").as_bytes());
            assert!(o.starts_with("HTTP/1.1 503 "), "{o}");
            let o = raw(port, b"GET /state HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: https://a.example\r\n\r\n");
            assert!(o.starts_with("HTTP/1.1 403 "), "{o}");
        }
        assert!(m.hooks.lock().unwrap().is_empty());
    }

    #[test]
    fn retries_a_busy_port() {
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = busy.local_addr().unwrap().port();
        let dir = std::env::temp_dir().join(format!("deskchap-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        start_retrying(port, Arc::new(Mock::default()), Some(dir.clone()), Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(350));
        assert!(!dir.exists(), "no token is written while the port is busy");
        drop(busy);
        let started = Instant::now();
        while !dir.join(TOKEN_FILE).exists() {
            assert!(started.elapsed() < Duration::from_secs(5), "never bound");
            std::thread::sleep(Duration::from_millis(50));
        }
        let started = Instant::now();
        while !health(port).ends_with(HEALTH) {
            assert!(started.elapsed() < Duration::from_secs(5), "no answer");
            std::thread::sleep(Duration::from_millis(50));
        }
        std::fs::remove_dir_all(&dir).unwrap();
        // A free port binds at once. Another test can take a port that is free
        // for a moment, so a few are tried.
        let bound = (0..5).any(|_| {
            let port = listener().1;
            start_retrying(port, Arc::new(Mock::default()), None, Duration::from_secs(60));
            TcpStream::connect(("127.0.0.1", port)).is_ok() && health(port).ends_with(HEALTH)
        });
        assert!(bound);
    }

    /// The clients the app has, against the real server: curl in the plugin
    /// scripts and the Codex hook, fetch in Node (the hooks module) and urllib
    /// in Python (the smoke test), when they are installed.
    #[cfg(unix)]
    #[test]
    fn real_clients() {
        use std::process::{Command, Stdio};
        let root = std::env::temp_dir().join(format!("deskchap-clients-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let m = Arc::new(Mock::default());
        let (listener, port) = listener();
        start_on(listener, m.clone(), Some(&home.join(".deskchap"))).unwrap();
        let url = format!("http://127.0.0.1:{port}");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let run = |program: &str, args: &[&std::ffi::OsStr], input: &str, env: &[(&str, &str)]| -> Option<String> {
            let mut c = Command::new(program);
            c.args(args).env_clear().env("PATH", std::env::var_os("PATH").unwrap_or_default());
            c.env("HOME", &home).env("DESKCHAP_URL", &url).envs(env.iter().copied());
            let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let emit = repo.join("plugin/scripts/emit.sh");
        let emit = &[emit.as_os_str()];
        run("/bin/sh", emit, r#"{"hook_event_name":"Stop","session_id":"c1","cwd":"/w","prompt":"p"}"#, &[]);
        let start_sh = repo.join("plugin/scripts/start.sh");
        let opts =
            [("CLAUDE_PLUGIN_OPTION_SIZE", "96"), ("DESKCHAP_NO_DOWNLOAD", "1"), ("DESKCHAP_APP", "/usr/bin/true")];
        run("/bin/sh", &[start_sh.as_os_str()], "", &opts);
        let codex = repo.join("app/src-tauri/resources/codex-hook.sh");
        let codex = &[codex.as_os_str()];
        run("/bin/sh", codex, r#"{"session_id":"c2","cwd":"/w","hook_event_name":"Stop","model":"m"}"#, &[]);
        // Off: nothing more arrives.
        run("/bin/sh", emit, r#"{"hook_event_name":"Stop","session_id":"c3"}"#, &[("DESKCHAP_OFF", "1")]);
        run("/bin/sh", codex, r#"{"hook_event_name":"Stop","session_id":"c4"}"#, &[("DESKCHAP_OFF", "1")]);
        assert_eq!(
            *m.hooks.lock().unwrap(),
            [
                json!({"hook_event_name": "Stop", "session_id": "c1", "cwd": "/w"}),
                json!({"hook_event_name": "Stop", "session_id": "c2", "cwd": "/w", "agent": "codex"}),
            ]
        );
        assert_eq!(*m.configs.lock().unwrap(), [json!({"size": 96})]);

        let token_file = home.join(".deskchap").join(TOKEN_FILE);
        let header = std::fs::read_to_string(&token_file).unwrap();
        let secret = header.trim().strip_prefix("X-Deskchap-Token: ").unwrap().to_string();
        let key = std::fs::read_to_string(home.join(".deskchap").join(KEY_FILE)).unwrap();
        let want = format!(r#"200 {{"key":"{}","messages":[]}}"#, key.trim());
        let fetch = "fetch(process.argv[1], { headers: { 'X-Deskchap-Token': process.argv[2] } })\
                     .then(async r => console.log(r.status, await r.text()))";
        let poll = format!("{url}/outbox?session=n1&activity=5&tool=0");
        let os = std::ffi::OsStr::new;
        if let Some(out) = run("node", &[os("-e"), os(fetch), os(&poll), os(&secret)], "", &[]) {
            assert_eq!(out.trim(), want);
        }
        let urllib = "import sys, urllib.request\n\
                      r = urllib.request.Request(sys.argv[1], data=b'{\"size\": 120}', method='POST',\n\
                      headers={'X-Deskchap-Token': sys.argv[2], 'Content-Type': 'application/json'})\n\
                      print(urllib.request.urlopen(r, timeout=5).status)";
        let config = format!("{url}/config");
        if let Some(out) = run("python3", &[os("-I"), os("-c"), os(urllib), os(&config), os(&secret)], "", &[]) {
            assert_eq!(out.trim(), "204");
            assert_eq!(m.configs.lock().unwrap().last(), Some(&json!({"size": 120})));
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}
