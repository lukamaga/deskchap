//! Session table built from the Claude Code session registry and from hook events,
//! plus the ranking and the aggregate pet state. Everything here is pure and tested;
//! the thread that reads the registry lives in `lib.rs`.

use crate::texts::Texts;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// `done` and `failed` are forgotten after this long.
pub const MARK_TTL_MS: i64 = 30 * 60 * 1000;
/// A session we only know from hooks (never seen in the registry) is dropped after
/// this long without any hook event. Protects against a lost `SessionEnd`.
pub const HOOK_ONLY_TTL_MS: i64 = 2 * 60 * 60 * 1000;
/// Registry files bigger than this are skipped.
const MAX_REGISTRY_FILE: u64 = 256 * 1024;
/// At most this many sessions known only from hooks; the quietest one goes first.
pub const MAX_HOOK_ONLY: usize = 32;
/// A `cwd` from a hook longer than this is ignored.
const MAX_CWD_BYTES: usize = 4096;
/// A registry session is dropped after this many reads in a row without it. A
/// file that Claude Code is rewriting can be empty for one read.
const MISSING_READS_TO_DROP: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Busy,
    Idle,
    Waiting,
}

impl Status {
    fn parse(s: &str) -> Option<Status> {
        match s {
            "busy" => Some(Status::Busy),
            "idle" => Some(Status::Idle),
            "waiting" => Some(Status::Waiting),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub session_id: String,
    pub pid: Option<u32>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub entrypoint: Option<String>,
    pub host_session_id: Option<String>,
    pub registry_status: Option<Status>,
    pub hook_status: Option<Status>,
    /// When the effective status last changed (ms since epoch).
    pub status_since: i64,
    pub updated_at: i64,
    /// Set by `Stop`, unseen until cleared.
    pub done_at: Option<i64>,
    /// Set by `StopFailure`, unseen until cleared.
    pub failed_at: Option<i64>,
    pub in_registry: bool,
    pub last_hook_at: i64,
    /// Registry reads in a row that did not list this session.
    #[serde(skip)]
    pub missing_reads: u8,
}

impl Session {
    fn new(id: &str, now: i64) -> Session {
        Session {
            session_id: id.to_string(),
            status_since: now,
            updated_at: now,
            last_hook_at: now,
            ..Default::default()
        }
    }

    /// The registry wins for status; hooks fill in when the registry has none.
    pub fn status(&self) -> Status {
        self.registry_status.or(self.hook_status).unwrap_or(Status::Idle)
    }

    /// Registry `name`, else the folder name of `cwd`, else "Claude".
    pub fn label(&self) -> String {
        if let Some(n) = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            return n.to_string();
        }
        self.cwd
            .as_deref()
            .and_then(|c| Path::new(c).file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| "Claude".to_string())
    }

    fn clear_marks(&mut self) {
        self.done_at = None;
        self.failed_at = None;
    }

    fn set_hook_status(&mut self, st: Status, now: i64) {
        let before = self.status();
        self.hook_status = Some(st);
        if self.status() != before {
            self.status_since = now;
        }
        self.updated_at = self.updated_at.max(now);
    }

    /// 0 waiting, 1 unseen failed, 2 unseen done, 3 busy, 4 idle.
    pub fn category(&self) -> u8 {
        match self.status() {
            Status::Waiting => 0,
            _ if self.failed_at.is_some() => 1,
            _ if self.done_at.is_some() => 2,
            Status::Busy => 3,
            Status::Idle => 4,
        }
    }

    /// The status word the menu and the compose window show.
    pub fn status_word(&self, t: &Texts) -> &'static str {
        match self.category() {
            0 => t.needs_you,
            1 => t.failed,
            2 => t.done,
            3 => t.status_busy,
            _ => t.status_idle,
        }
    }

    fn needs_attention(&self) -> bool {
        self.category() <= 2
    }
}

/// One `~/.claude/sessions/<pid>.json` file. Every field is optional.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RegEntry {
    /// A session the pet does not show (non-interactive kind, SDK entrypoint).
    /// Hook events for it are dropped too.
    pub ignored: bool,
    pub pid: Option<u32>,
    pub session_id: String,
    pub cwd: Option<String>,
    pub entrypoint: Option<String>,
    pub host_session_id: Option<String>,
    pub name: Option<String>,
    pub status: Option<Status>,
    pub updated_at: Option<i64>,
    pub status_updated_at: Option<i64>,
    pub started_at: Option<i64>,
}

/// False when the process behind a registry file is younger than the session,
/// which means the pid was reused after the session died. `proc_start` is in
/// seconds, `started_at` in milliseconds. Unknown values count as a match.
pub fn pid_matches(proc_start: Option<u64>, started_at: Option<i64>) -> bool {
    match (proc_start.filter(|s| *s > 0), started_at) {
        (Some(p), Some(s)) => (p as i64) <= s / 1000 + 60,
        _ => true,
    }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

fn int_field(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(|x| x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)))
}

/// Parses one registry file. Returns `None` for broken files and files without a
/// `sessionId`. Sessions we ignore (non-interactive kinds, SDK entrypoints) come
/// back with `ignored` set.
pub fn parse_registry_entry(text: &str) -> Option<RegEntry> {
    let v: Value = serde_json::from_str(text).ok()?;
    let session_id = str_field(&v, "sessionId").filter(|s| !s.is_empty())?;
    let entrypoint = str_field(&v, "entrypoint");
    let ignored = v.get("kind").and_then(Value::as_str).is_some_and(|k| k != "interactive")
        || entrypoint.as_deref().is_some_and(|e| e.starts_with("sdk"));
    if ignored {
        return Some(RegEntry { ignored, session_id, ..Default::default() });
    }
    Some(RegEntry {
        ignored: false,
        pid: int_field(&v, "pid").and_then(|p| u32::try_from(p).ok()).filter(|p| *p > 0),
        session_id,
        cwd: str_field(&v, "cwd"),
        entrypoint,
        host_session_id: str_field(&v, "hostSessionId"),
        name: str_field(&v, "name"),
        status: v.get("status").and_then(Value::as_str).and_then(Status::parse),
        updated_at: int_field(&v, "updatedAt"),
        status_updated_at: int_field(&v, "statusUpdatedAt"),
        started_at: int_field(&v, "startedAt"),
    })
}

/// A file read this long after its modification time saw every write with that
/// time, also on a file system that keeps times in whole seconds (or 2 s on FAT).
const REGISTRY_SETTLED: Duration = Duration::from_secs(2);

/// Reads the registry folder and parses a file again only when its modification
/// time or size changed. A cached entry counts only when it was read at least
/// 2 seconds after that time, so a quick rewrite that kept both is read too.
#[derive(Default)]
pub struct RegistryReader {
    /// Per file: modification time, size, when it was read, and the entry.
    files: HashMap<PathBuf, (SystemTime, u64, SystemTime, Option<RegEntry>)>,
}

impl RegistryReader {
    /// Every `*.json` in the folder. Never opens `*.key` files.
    pub fn read(&mut self, dir: &Path) -> Vec<RegEntry> {
        self.read_at(dir, SystemTime::now())
    }

    fn read_at(&mut self, dir: &Path, now: SystemTime) -> Vec<RegEntry> {
        let mut files = HashMap::new();
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() || meta.len() > MAX_REGISTRY_FILE {
                continue;
            }
            let (modified, len) = (meta.modified().ok(), meta.len());
            let cached = self.files.remove(&path).filter(|(m, l, at, _)| {
                Some(*m) == modified && *l == len && at.duration_since(*m).is_ok_and(|d| d >= REGISTRY_SETTLED)
            });
            let (read_at, parsed) = match cached {
                Some((_, _, at, e)) => (at, e),
                None => match std::fs::read_to_string(&path) {
                    Ok(text) => (now, parse_registry_entry(&text)),
                    Err(_) => continue,
                },
            };
            out.extend(parsed.clone());
            if let Some(m) = modified {
                files.insert(path, (m, len, read_at, parsed));
            }
        }
        self.files = files;
        out
    }
}

/// One-shot animations triggered by hook events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OneShot {
    Waving,
    Jumping,
    Failed,
}

impl OneShot {
    pub fn row(self) -> &'static str {
        match self {
            OneShot::Waving => "waving",
            OneShot::Jumping => "jumping",
            OneShot::Failed => "failed",
        }
    }
}

/// What the pet shows for all sessions together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PetState {
    /// Animation row: `waiting`, `running`, `failed`, `review` or `idle`.
    pub state: &'static str,
    pub bubble: Option<String>,
    /// Changes when a new `failed` or `done` arrives, so the 3 loops play again.
    pub token: i64,
}

impl Default for PetState {
    fn default() -> Self {
        PetState { state: "idle", bubble: None, token: 0 }
    }
}

/// Hook session ids are UUIDs. Anything that is not a short plain word is refused.
pub fn valid_hook_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Default, Debug)]
pub struct Sessions {
    map: HashMap<String, Session>,
    /// Session ids the registry lists as ignored (see `RegEntry::ignored`).
    ignored: HashSet<String>,
}

impl Sessions {
    pub fn get(&self, id: &str) -> Option<&Session> {
        self.map.get(id)
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// Replaces the set of ignored session ids and forgets those sessions.
    pub fn set_ignored(&mut self, ids: HashSet<String>) {
        self.map.retain(|id, _| !ids.contains(id));
        self.ignored = ids;
    }

    /// True while the registry lists at least one live session.
    pub fn any_in_registry(&self) -> bool {
        self.map.values().any(|s| s.in_registry)
    }

    /// Applies one registry read. `entries` must already be filtered to live pids
    /// and must not contain ignored entries.
    pub fn apply_registry(&mut self, entries: Vec<RegEntry>, now: i64) {
        let mut seen = HashSet::new();
        for e in entries {
            seen.insert(e.session_id.clone());
            let is_new = !self.map.contains_key(&e.session_id);
            let s = self.map.entry(e.session_id.clone()).or_insert_with(|| Session::new(&e.session_id, now));
            if is_new {
                s.updated_at = e.updated_at.unwrap_or(now);
            }
            let before = s.status();
            s.in_registry = true;
            s.missing_reads = 0;
            s.pid = e.pid.or(s.pid);
            s.cwd = e.cwd.or(s.cwd.take());
            s.name = e.name.or(s.name.take());
            s.entrypoint = e.entrypoint.or(s.entrypoint.take());
            s.host_session_id = e.host_session_id.or(s.host_session_id.take());
            s.registry_status = e.status;
            if let Some(u) = e.updated_at {
                s.updated_at = s.updated_at.max(u);
            }
            let after = s.status();
            let reg_since = e.status_updated_at.filter(|_| e.status.is_some());
            if is_new || after != before {
                s.status_since = reg_since.unwrap_or(now);
            }
            if after == Status::Busy {
                // Busy again clears done and failed. With a registry timestamp we only
                // clear marks set before the session became busy, so a stale `busy`
                // read right after `Stop` does not wipe the fresh `done`.
                let mark = s.done_at.max(s.failed_at);
                let clear = match (mark, reg_since) {
                    (Some(m), Some(since)) => since > m,
                    (Some(_), None) => before != Status::Busy,
                    (None, _) => false,
                };
                if clear {
                    s.clear_marks();
                }
            }
        }
        self.map.retain(|id, s| {
            if !s.in_registry || seen.contains(id) {
                return true;
            }
            s.missing_reads = s.missing_reads.saturating_add(1);
            s.missing_reads < MISSING_READS_TO_DROP
        });
    }

    /// Applies one hook event (the JSON Claude Code gives a hook on stdin).
    pub fn apply_hook(&mut self, hook: &Value, now: i64) -> Option<OneShot> {
        let event = hook.get("hook_event_name")?.as_str()?;
        let id = hook.get("session_id")?.as_str().filter(|s| valid_hook_id(s))?;
        if self.ignored.contains(id) {
            return None;
        }
        let cwd = str_field(hook, "cwd").filter(|c| c.len() <= MAX_CWD_BYTES);
        if event == "SessionEnd" {
            self.map.remove(id);
            return None;
        }
        if event == "PostToolUseFailure" {
            if let Some(s) = self.map.get_mut(id) {
                s.last_hook_at = now;
            }
            return Some(OneShot::Failed);
        }
        let notification_wait = event == "Notification"
            && matches!(
                hook.get("notification_type").and_then(Value::as_str),
                Some("permission_prompt" | "elicitation_dialog" | "agent_needs_input")
            );
        let known = matches!(event, "SessionStart" | "UserPromptSubmit" | "PermissionRequest" | "Stop" | "StopFailure");
        if !known && !notification_wait {
            return None;
        }
        if !self.map.contains_key(id) {
            self.make_room_for_hook_only();
        }
        let s = self.map.entry(id.to_string()).or_insert_with(|| Session::new(id, now));
        s.last_hook_at = now;
        if s.cwd.is_none() {
            s.cwd = cwd;
        }
        match event {
            "SessionStart" => {
                s.updated_at = s.updated_at.max(now);
                Some(OneShot::Waving)
            }
            "UserPromptSubmit" => {
                s.set_hook_status(Status::Busy, now);
                s.clear_marks();
                Some(OneShot::Jumping)
            }
            "Stop" => {
                s.set_hook_status(Status::Idle, now);
                s.done_at = Some(now);
                None
            }
            "StopFailure" => {
                s.set_hook_status(Status::Idle, now);
                s.failed_at = Some(now);
                None
            }
            _ => {
                // PermissionRequest or a Notification that waits for the user.
                s.set_hook_status(Status::Waiting, now);
                None
            }
        }
    }

    /// Keeps the number of hook-only sessions below `MAX_HOOK_ONLY` before one is added.
    fn make_room_for_hook_only(&mut self) {
        let hook_only = || self.map.values().filter(|s| !s.in_registry);
        if hook_only().count() < MAX_HOOK_ONLY {
            return;
        }
        let quietest = hook_only().min_by_key(|s| (s.last_hook_at, s.session_id.clone())).map(|s| s.session_id.clone());
        if let Some(id) = quietest {
            self.map.remove(&id);
        }
    }

    /// Forgets old marks and hook-only sessions that went quiet.
    pub fn expire(&mut self, now: i64) {
        for s in self.map.values_mut() {
            if s.done_at.is_some_and(|t| now - t > MARK_TTL_MS) {
                s.done_at = None;
            }
            if s.failed_at.is_some_and(|t| now - t > MARK_TTL_MS) {
                s.failed_at = None;
            }
        }
        self.map.retain(|_, s| s.in_registry || now - s.last_hook_at <= HOOK_ONLY_TTL_MS);
    }

    /// The user opened this session from the pet.
    pub fn mark_seen(&mut self, id: &str) {
        if let Some(s) = self.map.get_mut(id) {
            s.clear_marks();
        }
    }

    /// Waiting (oldest first), unseen failed, unseen done, busy (latest first), idle (latest first).
    pub fn ranked(&self) -> Vec<&Session> {
        let mut v: Vec<&Session> = self.map.values().collect();
        v.sort_by(|a, b| {
            let (ca, cb) = (a.category(), b.category());
            ca.cmp(&cb)
                .then_with(|| match ca {
                    0 => a.status_since.cmp(&b.status_since),
                    1 => b.failed_at.cmp(&a.failed_at),
                    2 => b.done_at.cmp(&a.done_at),
                    _ => b.updated_at.cmp(&a.updated_at),
                })
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        v
    }

    pub fn aggregate(&self, t: &Texts) -> PetState {
        let ranked = self.ranked();
        let attention = ranked.iter().filter(|s| s.needs_attention()).count();
        let bubble = |text: &str, s: &Session| {
            let mut b = format!("{text} \u{b7} {}", s.label());
            if attention > 1 {
                b.push_str(&format!(" +{}", attention - 1));
            }
            Some(b)
        };
        if let Some(s) = ranked.iter().find(|s| s.status() == Status::Waiting) {
            return PetState { state: "waiting", bubble: bubble(t.needs_you, s), token: 0 };
        }
        if ranked.iter().any(|s| s.status() == Status::Busy) {
            return PetState { state: "running", bubble: None, token: 0 };
        }
        if let Some(s) = ranked.iter().find(|s| s.failed_at.is_some()) {
            let token = ranked.iter().filter_map(|s| s.failed_at).max().unwrap_or(0);
            return PetState { state: "failed", bubble: bubble(t.failed, s), token };
        }
        if let Some(s) = ranked.iter().find(|s| s.done_at.is_some()) {
            let token = ranked.iter().filter_map(|s| s.done_at).max().unwrap_or(0);
            return PetState { state: "review", bubble: bubble(t.done, s), token };
        }
        PetState::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texts::EN;
    use serde_json::json;

    fn reg(id: &str, status: Option<Status>, updated: i64, since: Option<i64>) -> RegEntry {
        RegEntry {
            pid: Some(100),
            session_id: id.into(),
            cwd: Some(format!("/work/{id}")),
            entrypoint: Some("cli".into()),
            status,
            updated_at: Some(updated),
            status_updated_at: since,
            ..Default::default()
        }
    }

    fn hook(event: &str, id: &str) -> Value {
        json!({"hook_event_name": event, "session_id": id, "cwd": "/work/proj"})
    }

    #[test]
    fn parses_registry_files_leniently() {
        let e = parse_registry_entry(
            r#"{"pid":15443,"sessionId":"abc","cwd":"/x/claude-pet","kind":"interactive","entrypoint":"claude-desktop",
               "hostSessionId":"local_1","name":"Pet","status":"busy","updatedAt":5,"statusUpdatedAt":4,"extra":[1]}"#,
        )
        .unwrap();
        assert_eq!(e.pid, Some(15443));
        assert_eq!(e.status, Some(Status::Busy));
        assert_eq!(e.host_session_id.as_deref(), Some("local_1"));
        assert_eq!(e.status_updated_at, Some(4));
        // Missing fields are fine, unknown status is ignored.
        let e = parse_registry_entry(r#"{"sessionId":"x","status":"thinking"}"#).unwrap();
        assert_eq!(e.status, None);
        assert_eq!(e.pid, None);
        assert!(!e.ignored);
        // Ignored entries keep only the session id.
        let e = parse_registry_entry(r#"{"sessionId":"x","kind":"bg","pid":7}"#).unwrap();
        assert!(e.ignored && e.session_id == "x" && e.pid.is_none());
        assert!(parse_registry_entry(r#"{"sessionId":"x","entrypoint":"sdk-ts"}"#).unwrap().ignored);
        // Broken entries.
        assert!(parse_registry_entry(r#"{"pid":1}"#).is_none());
        assert!(parse_registry_entry("not json").is_none());
        assert!(parse_registry_entry(r#"[1,2]"#).is_none());
        assert!(parse_registry_entry(r#"{"sessionId":"x","pid":"oops"}"#).is_some());
    }

    #[test]
    fn reused_pids_are_detected() {
        assert!(pid_matches(Some(1_000), Some(1_000_000)));
        assert!(pid_matches(Some(1_050), Some(1_000_000)));
        assert!(!pid_matches(Some(5_000), Some(1_000_000)));
        assert!(pid_matches(None, Some(1)));
        assert!(pid_matches(Some(0), Some(1)));
        assert!(pid_matches(Some(5), None));
    }

    #[test]
    fn registry_reader_skips_key_files() {
        let dir = std::env::temp_dir().join(format!("tamagent-reg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1.json"), r#"{"pid":1,"sessionId":"a","kind":"interactive"}"#).unwrap();
        std::fs::write(dir.join("1.abc.key"), r#"{"pid":1,"sessionId":"secret"}"#).unwrap();
        std::fs::write(dir.join("2.json"), "garbage").unwrap();
        let got = RegistryReader::default().read(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].session_id, "a");
        assert!(RegistryReader::default().read(Path::new("/no/such/dir")).is_empty());
    }

    #[test]
    fn registry_reader_parses_only_changed_files() {
        let dir = std::env::temp_dir().join(format!("tamagent-reg-cache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("1.json");
        let old = SystemTime::now() - Duration::from_secs(3600);
        let write = |id: &str, at: SystemTime| {
            std::fs::write(&file, format!(r#"{{"pid":1,"sessionId":"{id}","kind":"interactive"}}"#)).unwrap();
            std::fs::File::options().write(true).open(&file).unwrap().set_modified(at).unwrap();
        };
        let ids = |r: &mut RegistryReader| r.read(&dir).into_iter().map(|e| e.session_id).collect::<Vec<_>>();
        let mut r = RegistryReader::default();
        write("a", old);
        assert_eq!(ids(&mut r), ["a"]);
        // Same time and size: the cached entry is used.
        write("b", old);
        assert_eq!(ids(&mut r), ["a"]);
        write("b", old + Duration::from_secs(1));
        assert_eq!(ids(&mut r), ["b"]);
        // A file that changed in the last 2 seconds is always read.
        write("c", SystemTime::now());
        assert_eq!(ids(&mut r), ["c"]);
        write("d", SystemTime::now());
        assert_eq!(ids(&mut r), ["d"]);
        std::fs::remove_file(&file).unwrap();
        assert!(ids(&mut r).is_empty());

        // Coarse times: read 1 s after the time, rewritten with the same time and
        // size, read again 3 s after it. The first read was too early to cache.
        let t = old - Duration::from_secs(60);
        let at = |r: &mut RegistryReader, s: u64| {
            r.read_at(&dir, t + Duration::from_secs(s)).into_iter().map(|e| e.session_id).collect::<Vec<_>>()
        };
        write("e", t);
        assert_eq!(at(&mut r, 1), ["e"]);
        write("f", t);
        assert_eq!(at(&mut r, 3), ["f"]);
        // Read late enough: cached from now on.
        write("g", t);
        assert_eq!(at(&mut r, 4), ["f"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hook_effects_follow_the_table() {
        let mut t = Sessions::default();
        assert_eq!(t.apply_hook(&hook("SessionStart", "s"), 10), Some(OneShot::Waving));
        assert_eq!(t.get("s").unwrap().status(), Status::Idle);
        assert_eq!(t.get("s").unwrap().cwd.as_deref(), Some("/work/proj"));

        assert_eq!(t.apply_hook(&hook("UserPromptSubmit", "s"), 20), Some(OneShot::Jumping));
        assert_eq!(t.get("s").unwrap().status(), Status::Busy);

        assert_eq!(t.apply_hook(&hook("PermissionRequest", "s"), 30), None);
        assert_eq!(t.get("s").unwrap().status(), Status::Waiting);

        assert_eq!(t.apply_hook(&hook("PostToolUseFailure", "s"), 35), Some(OneShot::Failed));
        assert_eq!(t.get("s").unwrap().status(), Status::Waiting);

        assert_eq!(t.apply_hook(&hook("Stop", "s"), 40), None);
        let s = t.get("s").unwrap();
        assert_eq!((s.status(), s.done_at), (Status::Idle, Some(40)));

        t.apply_hook(&hook("UserPromptSubmit", "s"), 50);
        assert_eq!(t.get("s").unwrap().done_at, None);

        t.apply_hook(&hook("StopFailure", "s"), 60);
        let s = t.get("s").unwrap();
        assert_eq!((s.status(), s.failed_at), (Status::Idle, Some(60)));

        assert_eq!(t.apply_hook(&hook("SessionEnd", "s"), 70), None);
        assert!(t.get("s").is_none());
    }

    #[test]
    fn notification_waits_only_for_some_types() {
        let mut t = Sessions::default();
        let mut n = hook("Notification", "s");
        n["notification_type"] = json!("idle_prompt");
        t.apply_hook(&n, 1);
        assert!(t.get("s").is_none());
        for kind in ["permission_prompt", "elicitation_dialog", "agent_needs_input"] {
            let mut t = Sessions::default();
            n["notification_type"] = json!(kind);
            t.apply_hook(&n, 1);
            assert_eq!(t.get("s").unwrap().status(), Status::Waiting, "{kind}");
        }
        // Unknown events and broken payloads do nothing.
        assert_eq!(t.apply_hook(&hook("PreToolUse", "s"), 1), None);
        assert_eq!(t.apply_hook(&json!({"session_id": "s"}), 1), None);
        assert_eq!(t.apply_hook(&json!("text"), 1), None);
        assert_eq!(t.len(), 0);
    }

    #[test]
    fn registry_wins_for_status_hooks_for_marks() {
        let mut t = Sessions::default();
        t.apply_hook(&hook("PermissionRequest", "s"), 10);
        t.apply_registry(vec![reg("s", Some(Status::Busy), 11, Some(5))], 12);
        assert_eq!(t.get("s").unwrap().status(), Status::Busy);
        // Without a registry status the hook status is used.
        t.apply_registry(vec![reg("s", None, 13, None)], 14);
        assert_eq!(t.get("s").unwrap().status(), Status::Waiting);
    }

    #[test]
    fn stale_busy_read_does_not_clear_fresh_done() {
        let mut t = Sessions::default();
        t.apply_registry(vec![reg("s", Some(Status::Busy), 100, Some(100))], 100);
        t.apply_hook(&hook("Stop", "s"), 200);
        // The registry file still says busy since 100: keep `done`.
        t.apply_registry(vec![reg("s", Some(Status::Busy), 100, Some(100))], 201);
        assert_eq!(t.get("s").unwrap().done_at, Some(200));
        t.apply_registry(vec![reg("s", Some(Status::Idle), 202, Some(202))], 202);
        assert_eq!(t.get("s").unwrap().done_at, Some(200));
        // Busy again after the mark: cleared.
        t.apply_registry(vec![reg("s", Some(Status::Busy), 300, Some(300))], 300);
        assert_eq!(t.get("s").unwrap().done_at, None);
    }

    #[test]
    fn busy_transition_without_timestamps_clears_marks() {
        let mut t = Sessions::default();
        t.apply_registry(vec![reg("s", Some(Status::Idle), 1, None)], 1);
        t.apply_hook(&hook("StopFailure", "s"), 2);
        t.apply_registry(vec![reg("s", Some(Status::Idle), 3, None)], 3);
        assert!(t.get("s").unwrap().failed_at.is_some());
        t.apply_registry(vec![reg("s", Some(Status::Busy), 4, None)], 4);
        assert!(t.get("s").unwrap().failed_at.is_none());
    }

    #[test]
    fn registry_removal_and_expiry() {
        let mut t = Sessions::default();
        t.apply_registry(vec![reg("a", Some(Status::Idle), 1, None)], 1);
        t.apply_hook(&hook("SessionStart", "hook-only"), 1);
        t.apply_hook(&hook("Stop", "a"), 2);
        // `a` left the registry (process gone): removed after two reads without it,
        // so one torn read keeps it and its mark. The hook-only one stays.
        t.apply_registry(vec![], 3);
        assert_eq!(t.get("a").unwrap().done_at, Some(2));
        t.apply_registry(vec![reg("a", Some(Status::Idle), 1, None)], 4);
        t.apply_registry(vec![], 5);
        assert!(t.get("a").is_some(), "a good read in between resets the count");
        t.apply_registry(vec![], 6);
        assert!(t.get("a").is_none());
        assert!(t.get("hook-only").is_some());
        t.expire(1 + HOOK_ONLY_TTL_MS + 1);
        assert!(t.get("hook-only").is_none());

        t.apply_registry(vec![reg("b", Some(Status::Idle), 1, None)], 1);
        t.apply_hook(&hook("Stop", "b"), 1000);
        t.expire(1000 + MARK_TTL_MS);
        assert!(t.get("b").unwrap().done_at.is_some());
        t.expire(1000 + MARK_TTL_MS + 1);
        assert!(t.get("b").unwrap().done_at.is_none());
    }

    #[test]
    fn ranking_order() {
        let mut t = Sessions::default();
        t.apply_registry(
            vec![
                reg("idle-old", Some(Status::Idle), 10, None),
                reg("idle-new", Some(Status::Idle), 20, None),
                reg("busy-old", Some(Status::Busy), 30, None),
                reg("busy-new", Some(Status::Busy), 40, None),
                reg("wait-new", Some(Status::Waiting), 50, Some(50)),
                reg("wait-old", Some(Status::Waiting), 60, Some(5)),
                reg("done", Some(Status::Idle), 1, None),
                reg("failed", Some(Status::Idle), 1, None),
            ],
            100,
        );
        t.apply_hook(&hook("Stop", "done"), 101);
        t.apply_hook(&hook("StopFailure", "failed"), 102);
        let ids: Vec<&str> = t.ranked().iter().map(|s| s.session_id.as_str()).collect();
        assert_eq!(ids, ["wait-old", "wait-new", "failed", "done", "busy-new", "busy-old", "idle-new", "idle-old"]);
    }

    #[test]
    fn aggregate_priority_and_bubbles() {
        let mut t = Sessions::default();
        assert_eq!(t.aggregate(&EN), PetState::default());

        let mut idle = reg("a", Some(Status::Idle), 1, None);
        idle.name = Some("claude-pet".into());
        t.apply_registry(vec![idle.clone()], 1);
        t.apply_hook(&hook("Stop", "a"), 5);
        let s = t.aggregate(&EN);
        assert_eq!((s.state, s.bubble.as_deref(), s.token), ("review", Some("Done \u{b7} claude-pet"), 5));

        t.apply_hook(&hook("StopFailure", "b"), 6);
        let s = t.aggregate(&EN);
        assert_eq!((s.state, s.bubble.as_deref()), ("failed", Some("Failed \u{b7} proj +1")));

        t.apply_registry(vec![idle.clone(), reg("c", Some(Status::Busy), 7, None)], 7);
        let s = t.aggregate(&EN);
        assert_eq!((s.state, s.bubble), ("running", None));

        t.apply_hook(&hook("PermissionRequest", "d"), 8);
        let s = t.aggregate(&EN);
        assert_eq!((s.state, s.bubble.as_deref()), ("waiting", Some("Needs you \u{b7} proj +2")));

        t.mark_seen("a");
        t.apply_hook(&hook("SessionEnd", "b"), 9);
        t.apply_hook(&hook("SessionEnd", "d"), 9);
        assert_eq!(t.aggregate(&EN).state, "running");
    }

    #[test]
    fn hook_ids_and_sizes_are_limited() {
        let mut t = Sessions::default();
        for id in ["", "a b", "x/../y", &"a".repeat(129)] {
            assert_eq!(t.apply_hook(&hook("SessionStart", id), 1), None, "{id}");
        }
        assert_eq!(t.len(), 0);
        assert!(valid_hook_id("0b7e7d2a-1c3f-4e5a-9b8c-7d6e5f4a3b2c"));
        let mut h = hook("SessionStart", "long-cwd");
        h["cwd"] = json!(format!("/{}", "d".repeat(5000)));
        t.apply_hook(&h, 1);
        assert_eq!(t.get("long-cwd").unwrap().cwd, None);

        // Hook-only sessions are capped; the quietest one is dropped.
        let mut t = Sessions::default();
        t.apply_registry(vec![reg("reg", Some(Status::Idle), 1, None)], 1);
        for i in 0..MAX_HOOK_ONLY + 5 {
            t.apply_hook(&hook("SessionStart", &format!("h{i}")), i as i64);
        }
        assert_eq!(t.len(), MAX_HOOK_ONLY + 1);
        assert!(t.get("h0").is_none() && t.get(&format!("h{}", MAX_HOOK_ONLY + 4)).is_some());
        assert!(t.get("reg").is_some(), "registry sessions do not count");
    }

    #[test]
    fn ignored_sessions_drop_hooks() {
        let mut t = Sessions::default();
        t.apply_hook(&hook("UserPromptSubmit", "bg"), 1);
        assert!(t.get("bg").is_some());
        t.set_ignored(HashSet::from(["bg".to_string()]));
        assert!(t.get("bg").is_none());
        assert_eq!(t.apply_hook(&hook("UserPromptSubmit", "bg"), 2), None);
        assert!(t.get("bg").is_none());
        assert_eq!(t.aggregate(&EN).state, "idle");
        assert!(!t.any_in_registry());
        t.apply_registry(vec![reg("a", Some(Status::Idle), 1, None)], 3);
        assert!(t.any_in_registry());
    }

    #[test]
    fn labels() {
        let mut s = Session::new("x", 0);
        assert_eq!(s.label(), "Claude");
        s.cwd = Some("/Users/me/claude-pet/".into());
        assert_eq!(s.label(), "claude-pet");
        s.name = Some("  ".into());
        assert_eq!(s.label(), "claude-pet");
        s.name = Some("My task".into());
        assert_eq!(s.label(), "My task");
    }
}
