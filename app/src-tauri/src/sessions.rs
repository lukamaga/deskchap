//! Session table built from the Claude Code session registry and from hook events,
//! plus the ranking and the aggregate pet state. Everything here is pure and tested;
//! the thread that reads the registry lives in `lib.rs`.

use crate::review;
use crate::texts::Texts;
use crate::watchdog::{self, ModReport, Reason};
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

/// Who runs a session. Codex sessions are known only from hooks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[default]
    Claude,
    Codex,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub session_id: String,
    pub agent: Agent,
    pub pid: Option<u32>,
    pub cwd: Option<String>,
    pub name: Option<String>,
    pub entrypoint: Option<String>,
    pub host_session_id: Option<String>,
    /// The registry's `startedAt`, ms since epoch.
    pub started_at: Option<i64>,
    pub registry_status: Option<Status>,
    pub hook_status: Option<Status>,
    /// When the registry status last changed (its `statusUpdatedAt`, else when
    /// it was read), ms since epoch.
    #[serde(skip)]
    pub registry_at: i64,
    /// When a hook last set the hook status, ms since epoch.
    #[serde(skip)]
    pub hook_at: i64,
    /// When the effective status last changed (ms since epoch).
    pub status_since: i64,
    pub updated_at: i64,
    /// Set by `Stop`, unseen until cleared.
    pub done_at: Option<i64>,
    /// Set by `StopFailure`, unseen until cleared.
    pub failed_at: Option<i64>,
    /// The `error` of that `StopFailure`, such as `server_error`.
    pub error: Option<String>,
    pub in_registry: bool,
    pub last_hook_at: i64,
    /// Registry reads in a row that did not list this session.
    #[serde(skip)]
    pub missing_reads: u8,
    /// What the session's mod reported with its last poll.
    #[serde(skip)]
    pub report: ModReport,
    #[serde(skip)]
    pub watch: watchdog::State,
    /// The second opinion on this session's last task.
    #[serde(skip)]
    pub review: review::State,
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

    /// Registry `name`, else the folder name of `cwd`, else "Claude". Codex
    /// sessions get " (Codex)" after the folder name, or are just "Codex".
    pub fn label(&self) -> String {
        let named = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(str::to_string);
        let found = named.or_else(|| {
            self.cwd
                .as_deref()
                .and_then(|c| Path::new(c).file_name())
                .map(|f| f.to_string_lossy().into_owned())
                .filter(|f| !f.is_empty())
        });
        match (self.agent, found) {
            (Agent::Claude, f) => f.unwrap_or_else(|| "Claude".to_string()),
            (Agent::Codex, Some(f)) => format!("{f}{}", crate::texts::get().codex_suffix),
            (Agent::Codex, None) => "Codex".to_string(),
        }
    }

    /// Why the last turn failed.
    pub fn reason(&self) -> Reason {
        watchdog::reason(self.error.as_deref())
    }

    /// An unseen failure from a server error.
    pub fn server_error(&self) -> bool {
        self.failed_at.is_some() && self.reason() == Reason::Server
    }

    /// Clears `done` and `failed` with its reason.
    pub fn clear_marks(&mut self) {
        self.done_at = None;
        self.failed_at = None;
        self.error = None;
    }

    fn set_hook_status(&mut self, st: Status, now: i64) {
        let before = self.status();
        self.hook_status = Some(st);
        self.hook_at = now;
        if self.status() != before {
            self.status_since = now;
        }
        self.updated_at = self.updated_at.max(now);
    }

    /// 0 waiting, 1 stuck, 2 unseen failed, 3 unseen done or a review to see
    /// (asking, running or with findings), 4 busy, 5 idle.
    pub fn category(&self) -> u8 {
        match self.status() {
            Status::Waiting => 0,
            Status::Busy if self.watch.stuck => 1,
            _ if self.failed_at.is_some() => 2,
            _ if self.done_at.is_some() => 3,
            Status::Idle if self.review.view.at().is_some() => 3,
            Status::Busy => 4,
            Status::Idle => 5,
        }
    }

    /// When the done mark or the review view last changed.
    fn done_or_review_at(&self) -> Option<i64> {
        self.done_at.max(self.review.view.at())
    }

    /// The bubble text for category 3: the review, else "Done".
    fn done_text(&self, t: &Texts) -> String {
        self.review.view.bubble(review::reviewer_of(self.agent), t).unwrap_or_else(|| t.done.to_string())
    }

    /// The status word the menu and the compose window show.
    pub fn status_word(&self, t: &Texts) -> &'static str {
        match self.category() {
            0 => t.needs_you,
            1 => t.stuck,
            2 => self.reason().word(t),
            3 => t.done,
            4 => t.status_busy,
            _ => t.status_idle,
        }
    }

    fn needs_attention(&self) -> bool {
        self.category() <= 3
    }

    /// The failed bubble's text: the reason, and for a usage limit the reset time
    /// when it is known and still ahead.
    fn failed_text(&self, t: &Texts, now: i64) -> String {
        let reset = self.report.limit_reset.filter(|r| r.saturating_mul(1000) > now);
        match (self.reason(), reset) {
            (Reason::Limit, Some(r)) => format!("{}, {} {}", t.limit, t.resets, watchdog::local_time(r, now)),
            (reason, _) => reason.word(t).to_string(),
        }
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

/// What a hook event does to its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    Start,
    Prompt,
    Work,
    Wait,
    ToolFailed,
    Done,
    Fail,
    Idle,
    End,
}

/// Claude Code hook events. Others are ignored.
fn claude_effect(event: &str, hook: &Value) -> Option<Effect> {
    let notification = hook.get("notification_type").and_then(Value::as_str);
    Some(match event {
        "SessionStart" => Effect::Start,
        "UserPromptSubmit" => Effect::Prompt,
        "PermissionRequest" => Effect::Wait,
        "Notification"
            if matches!(notification, Some("permission_prompt" | "elicitation_dialog" | "agent_needs_input")) =>
        {
            Effect::Wait
        }
        "PostToolUseFailure" => Effect::ToolFailed,
        "Stop" => Effect::Done,
        "StopFailure" => Effect::Fail,
        "SessionEnd" => Effect::End,
        _ => return None,
    })
}

/// Codex hook events. Codex has no `StopFailure`: a failed model request counts.
fn codex_effect(event: &str, hook: &Value) -> Option<Effect> {
    let failed = hook.get("status").and_then(Value::as_str) == Some("failed");
    Some(match event {
        "SessionStart" => Effect::Start,
        "UserPromptSubmit" => Effect::Prompt,
        "PostModelRequest" if failed => Effect::Fail,
        "PreToolUse" | "PostToolUse" | "PostModelRequest" => Effect::Work,
        "PermissionRequest" => Effect::Wait,
        "Stop" => Effect::Done,
        "Interrupt" => Effect::Idle,
        "SessionEnd" => Effect::End,
        _ => return None,
    })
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
    /// `waiting`, `stuck`, `running`, `failed`, `review`, `reviewing` (a second
    /// opinion runs, drawn with the `review` row) or `idle`.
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

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Session> {
        self.map.get_mut(id)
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
            s.started_at = e.started_at.or(s.started_at);
            let reg_before = s.registry_status;
            s.registry_status = e.status;
            if let Some(u) = e.updated_at {
                s.updated_at = s.updated_at.max(u);
            }
            let after = s.status();
            let reg_since = e.status_updated_at.filter(|_| e.status.is_some());
            if is_new || e.status != reg_before {
                s.registry_at = reg_since.unwrap_or(now);
            }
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

    /// Applies one hook event: the fields `emit.sh` posts from Claude Code, or
    /// the ones `codex-hook.sh` posts from Codex with `"agent":"codex"`.
    pub fn apply_hook(&mut self, hook: &Value, now: i64) -> Option<OneShot> {
        let event = hook.get("hook_event_name")?.as_str()?;
        let id = hook.get("session_id")?.as_str().filter(|s| valid_hook_id(s))?;
        if self.ignored.contains(id) {
            return None;
        }
        let agent = match hook.get("agent").and_then(Value::as_str) {
            Some("codex") => Agent::Codex,
            _ => Agent::Claude,
        };
        let effect = match agent {
            Agent::Claude => claude_effect(event, hook),
            Agent::Codex => codex_effect(event, hook),
        }?;
        // An event never changes a session of the other agent.
        if self.map.get(id).is_some_and(|s| s.agent != agent) {
            return None;
        }
        match effect {
            Effect::End => {
                self.map.remove(id);
                return None;
            }
            Effect::ToolFailed => {
                if let Some(s) = self.map.get_mut(id) {
                    s.last_hook_at = now;
                }
                return Some(OneShot::Failed);
            }
            _ => {}
        }
        let cwd = str_field(hook, "cwd").filter(|c| c.len() <= MAX_CWD_BYTES);
        if !self.map.contains_key(id) {
            self.make_room_for_hook_only();
        }
        let s = self.map.entry(id.to_string()).or_insert_with(|| Session { agent, ..Session::new(id, now) });
        s.last_hook_at = now;
        if s.cwd.is_none() {
            s.cwd = cwd;
        }
        match effect {
            Effect::Start => {
                s.updated_at = s.updated_at.max(now);
                Some(OneShot::Waving)
            }
            Effect::Prompt => {
                s.set_hook_status(Status::Busy, now);
                s.clear_marks();
                watchdog::on_prompt(&mut s.watch, now);
                Some(OneShot::Jumping)
            }
            Effect::Work => {
                s.set_hook_status(Status::Busy, now);
                s.clear_marks();
                None
            }
            Effect::Wait => {
                s.set_hook_status(Status::Waiting, now);
                None
            }
            Effect::Done => {
                s.set_hook_status(Status::Idle, now);
                s.done_at = Some(now);
                None
            }
            Effect::Fail => {
                s.set_hook_status(Status::Idle, now);
                s.failed_at = Some(now);
                s.error = str_field(hook, "error").filter(|e| watchdog::valid_error(e));
                let reason = s.reason();
                watchdog::on_failure(&mut s.watch, reason, now);
                None
            }
            Effect::Idle => {
                s.set_hook_status(Status::Idle, now);
                None
            }
            Effect::End | Effect::ToolFailed => None,
        }
    }

    /// Stores what a session's mod reported with its `/outbox` poll.
    pub fn report(&mut self, id: &str, report: ModReport) {
        if let Some(s) = self.map.get_mut(id) {
            s.report = report;
        }
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut Session> {
        self.map.values_mut()
    }

    /// Forgets every session of one agent.
    pub fn forget_agent(&mut self, agent: Agent) {
        self.map.retain(|_, s| s.agent != agent);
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
            review::expire(&mut s.review, now, MARK_TTL_MS);
        }
        self.map.retain(|_, s| s.in_registry || now - s.last_hook_at <= HOOK_ONLY_TTL_MS);
    }

    /// The user opened this session from the pet, or sent it the continue
    /// prompt with a click: no automatic one follows, and a question whether to
    /// review counts as declined.
    pub fn mark_seen(&mut self, id: &str) {
        if let Some(s) = self.map.get_mut(id) {
            s.clear_marks();
            s.watch.retry_at = None;
            if matches!(s.review.view, review::View::Asking { .. }) {
                s.review.view = review::View::None;
            }
        }
    }

    /// Waiting and stuck (oldest first), unseen failed, unseen done (newest first),
    /// busy and idle (latest first).
    pub fn ranked(&self) -> Vec<&Session> {
        let mut v: Vec<&Session> = self.map.values().collect();
        v.sort_by(|a, b| {
            let (ca, cb) = (a.category(), b.category());
            ca.cmp(&cb)
                .then_with(|| match ca {
                    0 | 1 => a.status_since.cmp(&b.status_since),
                    2 => b.failed_at.cmp(&a.failed_at),
                    3 => b.done_or_review_at().cmp(&a.done_or_review_at()),
                    _ => b.updated_at.cmp(&a.updated_at),
                })
                .then_with(|| a.session_id.cmp(&b.session_id))
        });
        v
    }

    pub fn aggregate(&self, t: &Texts, now: i64) -> PetState {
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
            let text = if s.watch.reminded == Some(s.status_since) { t.still_waiting } else { t.needs_you };
            return PetState { state: "waiting", bubble: bubble(text, s), token: 0 };
        }
        if let Some(s) = ranked.iter().find(|s| s.category() == 1) {
            return PetState { state: "stuck", bubble: bubble(t.stuck, s), token: 0 };
        }
        if ranked.iter().any(|s| s.status() == Status::Busy) {
            return PetState { state: "running", bubble: None, token: 0 };
        }
        if let Some(s) = ranked.iter().find(|s| s.failed_at.is_some()) {
            let token = ranked.iter().filter_map(|s| s.failed_at).max().unwrap_or(0);
            return PetState { state: "failed", bubble: bubble(&s.failed_text(t, now), s), token };
        }
        if let Some(s) = ranked.iter().find(|s| s.category() == 3) {
            let token = ranked.iter().filter_map(|s| s.done_or_review_at()).max().unwrap_or(0);
            // A running review loops the review animation until it ends.
            let state = if s.review.view.running() { "reviewing" } else { "review" };
            return PetState { state, bubble: bubble(&s.done_text(t), s), token };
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
        let dir = std::env::temp_dir().join(format!("deskchap-reg-{}", std::process::id()));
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
        let dir = std::env::temp_dir().join(format!("deskchap-reg-cache-{}", std::process::id()));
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
        assert_eq!(t.aggregate(&EN, 0), PetState::default());

        let mut idle = reg("a", Some(Status::Idle), 1, None);
        idle.name = Some("claude-pet".into());
        t.apply_registry(vec![idle.clone()], 1);
        t.apply_hook(&hook("Stop", "a"), 5);
        let s = t.aggregate(&EN, 0);
        assert_eq!((s.state, s.bubble.as_deref(), s.token), ("review", Some("Done \u{b7} claude-pet"), 5));

        t.apply_hook(&hook("StopFailure", "b"), 6);
        let s = t.aggregate(&EN, 0);
        assert_eq!((s.state, s.bubble.as_deref()), ("failed", Some("Failed \u{b7} proj +1")));

        t.apply_registry(vec![idle.clone(), reg("c", Some(Status::Busy), 7, None)], 7);
        let s = t.aggregate(&EN, 0);
        assert_eq!((s.state, s.bubble), ("running", None));

        t.apply_hook(&hook("PermissionRequest", "d"), 8);
        let s = t.aggregate(&EN, 0);
        assert_eq!((s.state, s.bubble.as_deref()), ("waiting", Some("Needs you \u{b7} proj +2")));

        t.mark_seen("a");
        t.apply_hook(&hook("SessionEnd", "b"), 9);
        t.apply_hook(&hook("SessionEnd", "d"), 9);
        assert_eq!(t.aggregate(&EN, 0).state, "running");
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
        assert_eq!(t.aggregate(&EN, 0).state, "idle");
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
        let mut c = Session { agent: Agent::Codex, ..Session::new("c", 0) };
        assert_eq!(c.label(), "Codex");
        c.cwd = Some("/work/web".into());
        assert_eq!(c.label(), "web (Codex)");
    }

    fn codex(event: &str, id: &str) -> Value {
        json!({"hook_event_name": event, "session_id": id, "cwd": "/work/web", "agent": "codex"})
    }

    #[test]
    fn codex_events_follow_the_table() {
        let mut t = Sessions::default();
        assert_eq!(t.apply_hook(&codex("SessionStart", "c"), 1), Some(OneShot::Waving));
        let s = t.get("c").unwrap();
        assert_eq!((s.agent, s.status(), s.in_registry), (Agent::Codex, Status::Idle, false));
        assert_eq!(t.apply_hook(&codex("UserPromptSubmit", "c"), 2), Some(OneShot::Jumping));
        assert_eq!(t.get("c").unwrap().status(), Status::Busy);
        t.apply_hook(&codex("PermissionRequest", "c"), 3);
        assert_eq!(t.get("c").unwrap().status(), Status::Waiting);
        for event in ["PreToolUse", "PostToolUse", "PostModelRequest"] {
            t.apply_hook(&codex("PermissionRequest", "c"), 4);
            assert_eq!(t.apply_hook(&codex(event, "c"), 5), None);
            assert_eq!(t.get("c").unwrap().status(), Status::Busy, "{event} means working");
        }
        let mut failed = codex("PostModelRequest", "c");
        failed["status"] = json!("failed");
        t.apply_hook(&failed, 6);
        let s = t.get("c").unwrap();
        assert_eq!((s.status(), s.failed_at, s.reason()), (Status::Idle, Some(6), Reason::Other));
        // A retry that works clears the failure.
        t.apply_hook(&codex("PostModelRequest", "c"), 7);
        assert_eq!(t.get("c").unwrap().failed_at, None);
        t.apply_hook(&codex("Stop", "c"), 8);
        let s = t.get("c").unwrap();
        assert_eq!((s.status(), s.done_at), (Status::Idle, Some(8)));
        t.apply_hook(&codex("UserPromptSubmit", "c"), 9);
        t.apply_hook(&codex("Interrupt", "c"), 10);
        let s = t.get("c").unwrap();
        assert_eq!((s.status(), s.done_at, s.failed_at), (Status::Idle, None, None));
        assert_eq!(t.aggregate(&EN, 10).state, "idle");
        // Events Codex has but the pet does not use.
        assert_eq!(t.apply_hook(&codex("PreCompact", "c"), 11), None);
        assert_eq!(t.apply_hook(&codex("StopFailure", "c"), 11), None);
        assert_eq!(t.get("c").unwrap().failed_at, None);
        t.apply_hook(&codex("SessionEnd", "c"), 12);
        assert!(t.get("c").is_none());

        // A Codex event never changes a Claude session, and the other way round.
        t.apply_hook(&hook("UserPromptSubmit", "s"), 1);
        t.apply_hook(&codex("Stop", "s"), 2);
        assert_eq!(t.get("s").unwrap().agent, Agent::Claude);
        assert_eq!(t.get("s").unwrap().status(), Status::Busy);
        t.apply_hook(&codex("PermissionRequest", "c2"), 3);
        t.apply_hook(&hook("SessionEnd", "c2"), 4);
        assert!(t.get("c2").is_some());
        let b = t.aggregate(&EN, 4);
        assert_eq!((b.state, b.bubble.as_deref()), ("waiting", Some("Needs you \u{b7} web (Codex)")));
        t.forget_agent(Agent::Codex);
        assert!(t.get("c2").is_none() && t.get("s").is_some());
    }

    #[test]
    fn failed_bubbles_name_the_reason() {
        let bubble = |error: Option<&str>, reset: Option<i64>| {
            let mut t = Sessions::default();
            let mut h = hook("StopFailure", "s");
            if let Some(e) = error {
                h["error"] = json!(e);
            }
            t.apply_hook(&h, 1000);
            t.report("s", ModReport { limit_reset: reset, ..Default::default() });
            let st = t.aggregate(&EN, 1000);
            assert_eq!(st.state, "failed");
            st.bubble.unwrap()
        };
        assert_eq!(bubble(Some("server_error"), None), "Server error \u{b7} proj");
        assert_eq!(bubble(Some("overloaded"), None), "Server error \u{b7} proj");
        assert_eq!(bubble(Some("authentication_failed"), None), "Log in again \u{b7} proj");
        assert_eq!(bubble(Some("billing_error"), None), "Billing \u{b7} proj");
        assert_eq!(bubble(Some("max_output_tokens"), None), "Failed \u{b7} proj");
        assert_eq!(bubble(Some("Server Error!"), None), "Failed \u{b7} proj", "a bad value is dropped");
        assert_eq!(bubble(None, None), "Failed \u{b7} proj");
        assert_eq!(bubble(Some("rate_limit"), None), "Limit \u{b7} proj");
        assert_eq!(bubble(Some("rate_limit"), Some(1)), "Limit \u{b7} proj", "the reset is past");
        let at = 1_700_000_000;
        let expected = format!("Limit, resets {} \u{b7} proj", watchdog::local_time(at, 1000));
        assert_eq!(bubble(Some("rate_limit"), Some(at)), expected);
        // The menu word, and the reason is gone with the mark.
        let mut t = Sessions::default();
        let mut h = hook("StopFailure", "s");
        h["error"] = json!("server_error");
        t.apply_hook(&h, 1);
        assert!(t.get("s").unwrap().server_error());
        assert_eq!(t.get("s").unwrap().status_word(&EN), "Server error");
        t.mark_seen("s");
        assert_eq!((t.get("s").unwrap().error.as_deref(), t.get("s").unwrap().server_error()), (None, false));
    }

    #[test]
    fn reviews_take_the_place_of_done() {
        use crate::review::{Finding, Report, Severity, View};
        let done = |n: usize, at: i64| View::Done {
            at,
            result: Ok(Report {
                findings: vec![
                    Finding {
                        severity: Severity::Minor,
                        file: String::new(),
                        line: 0,
                        title: "t".into(),
                        why: String::new(),
                        fix: String::new()
                    };
                    n
                ],
                partial: false,
            }),
        };
        let mut t = Sessions::default();
        t.apply_hook(&hook("Stop", "s"), 10);
        t.get_mut("s").unwrap().review.view = View::Running { at: 20 };
        let st = t.aggregate(&EN, 20);
        assert_eq!(
            (st.state, st.bubble.as_deref(), st.token),
            ("reviewing", Some("Codex is reviewing \u{b7} proj"), 20)
        );
        t.get_mut("s").unwrap().review.view = done(2, 30);
        let st = t.aggregate(&EN, 30);
        assert_eq!((st.state, st.bubble.as_deref(), st.token), ("review", Some("Codex: 2 issues \u{b7} proj"), 30));
        // Opening the session clears Done, not the findings.
        t.mark_seen("s");
        assert_eq!(t.get("s").unwrap().category(), 3);
        assert_eq!(t.aggregate(&EN, 31).bubble.as_deref(), Some("Codex: 2 issues \u{b7} proj"));
        // A question whether to review counts as declined.
        let work = crate::review::Work {
            top: "/w".into(),
            diff: crate::snapshot::Diff { text: String::new(), lines: 3, partial: false },
            hash: "h".into(),
        };
        t.get_mut("s").unwrap().review.view = View::Asking { at: 40, work };
        assert_eq!(t.aggregate(&EN, 40).bubble.as_deref(), Some("Review with Codex? \u{b7} proj"));
        t.mark_seen("s");
        assert_eq!((t.get("s").unwrap().category(), t.aggregate(&EN, 41).state), (5, "idle"));
        // Claude reviews a Codex session; a busy session is just busy.
        t.apply_hook(&codex("Stop", "c"), 50);
        t.get_mut("c").unwrap().review.view = View::Running { at: 50 };
        assert_eq!(t.aggregate(&EN, 50).bubble.as_deref(), Some("Claude is reviewing \u{b7} web (Codex)"));
        t.apply_hook(&codex("UserPromptSubmit", "c"), 60);
        assert_eq!((t.get("c").unwrap().category(), t.aggregate(&EN, 60).state), (4, "running"));
        // The newest review ranks first.
        t.apply_hook(&codex("Stop", "c"), 70);
        t.get_mut("s").unwrap().review.view = done(1, 80);
        t.mark_seen("c");
        t.get_mut("c").unwrap().review.view = done(0, 90);
        assert_eq!(t.ranked()[0].session_id, "c");
        assert_eq!(t.aggregate(&EN, 90).bubble.as_deref(), Some("Claude: looks good \u{b7} web (Codex) +1"));
    }

    #[test]
    fn stuck_comes_right_after_waiting() {
        let mut t = Sessions::default();
        t.apply_registry(vec![reg("busy", Some(Status::Busy), 1, Some(1))], 1);
        t.apply_hook(&hook("Stop", "done"), 2);
        t.apply_hook(&hook("UserPromptSubmit", "stuck"), 3);
        t.report("stuck", ModReport { activity: Some(3), ..Default::default() });
        let cfg = watchdog::Config { stuck_ms: Some(1000), auto_continue: false, remind_waiting: true };
        watchdog::tick(t.iter_mut(), 2000, &cfg, |id| id == "stuck");
        let st = t.aggregate(&EN, 2000);
        assert_eq!((st.state, st.bubble.as_deref()), ("stuck", Some("Stuck? \u{b7} proj +1")));
        assert_eq!(t.ranked()[0].session_id, "stuck", "a click opens it");
        assert_eq!(t.get("stuck").unwrap().status_word(&EN), "Stuck?");
        t.apply_hook(&hook("PermissionRequest", "wait"), 2001);
        assert_eq!(t.aggregate(&EN, 2001).state, "waiting");
        // The reminder changes the waiting bubble.
        watchdog::tick(t.iter_mut(), 2001 + watchdog::REMIND_AFTER_MS, &cfg, |_| true);
        let st = t.aggregate(&EN, 0);
        assert_eq!(st.bubble.as_deref(), Some("Still waiting \u{b7} proj +2"));
        // Activity again: no longer stuck.
        t.apply_hook(&hook("SessionEnd", "wait"), 3000);
        t.report("stuck", ModReport { activity: Some(2500), ..Default::default() });
        watchdog::tick(t.iter_mut(), 3000, &cfg, |_| true);
        assert_eq!(t.aggregate(&EN, 3000).state, "running");
    }
}
