//! Messages from the compose window that wait for a session's mod to fetch them.
//!
//! Only the compose window adds messages, through a Tauri command. The plugin's
//! mod fetches them with `GET /outbox?session=<id>`, which also tells the app
//! that the mod is alive. Pure and tested; the app keeps one `Outbox` in `Core`.

use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Queued messages are dropped after this long.
pub const MESSAGE_TTL_MS: i64 = 2 * 60 * 1000;
/// A session's mod counts as alive this long after its last poll.
pub const ALIVE_MS: i64 = 3000;
/// Longest message, in characters.
pub const MAX_CHARS: usize = 20_000;
/// A prompt held for the next new session waits this long, then goes to the clipboard.
pub const NEW_SESSION_TTL_MS: i64 = 90_000;
/// Some mod polled this recently: mods run here, so a new session will fetch too.
pub const MODS_SEEN_MS: i64 = 60_000;

/// A prompt for the next new session: given to the first session that polls,
/// did not exist when it was held, and runs in `folder`. Without a folder, only
/// to a session of the Claude desktop app that started after it was held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingNew {
    pub id: u64,
    pub text: String,
    pub created: i64,
    pub folder: Option<String>,
    known: HashSet<String>,
}

/// What the app knows about a session when its mod polls: the folder, from its
/// hooks or the registry, and from the registry whether the Claude desktop app
/// hosts it and when it started. Each is `None` while unknown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Poller {
    pub cwd: Option<String>,
    pub desktop: Option<bool>,
    /// ms since epoch.
    pub started_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Message {
    pub id: String,
    pub text: String,
    /// When it was queued, ms since epoch.
    pub created: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TextError {
    Empty,
    TooLong,
}

/// The text to send: trimmed, not empty, at most `MAX_CHARS` characters.
pub fn clean(text: &str) -> Result<String, TextError> {
    let t = text.trim();
    if t.is_empty() {
        Err(TextError::Empty)
    } else if t.chars().count() > MAX_CHARS {
        Err(TextError::TooLong)
    } else {
        Ok(t.to_string())
    }
}

#[derive(Debug, Default)]
pub struct Outbox {
    queues: HashMap<String, Vec<Message>>,
    /// Last poll per session id.
    polls: HashMap<String, i64>,
    /// Last poll of any session.
    last_poll: i64,
    pending_new: Option<PendingNew>,
    next_id: u64,
}

impl Outbox {
    /// True when the session's mod polled in the last `ALIVE_MS`.
    pub fn alive(&self, session: &str, now: i64) -> bool {
        self.polls.get(session).is_some_and(|t| now - t <= ALIVE_MS)
    }

    /// Queues a message for a session.
    pub fn push(&mut self, session: &str, text: String, now: i64) -> Message {
        self.expire(now);
        self.next_id += 1;
        let m = Message { id: format!("{now}-{}", self.next_id), text, created: now };
        self.queues.entry(session.to_string()).or_default().push(m.clone());
        m
    }

    /// True when a message waits for the session's mod.
    pub fn pending(&self, session: &str) -> bool {
        self.queues.get(session).is_some_and(|q| !q.is_empty())
    }

    /// Takes message `id` back when the session's mod has not fetched it yet.
    /// True when it was still there.
    pub fn take_back(&mut self, session: &str, id: &str) -> bool {
        let Some(q) = self.queues.get_mut(session) else { return false };
        let before = q.len();
        q.retain(|m| m.id != id);
        let taken = q.len() < before;
        self.queues.retain(|_, q| !q.is_empty());
        taken
    }

    /// Returns and removes the session's queued messages and records the poll.
    #[cfg(test)]
    pub fn poll(&mut self, session: &str, now: i64) -> Vec<Message> {
        self.poll_in(session, &Poller::default(), now).0
    }

    /// Like `poll`, for a session the app knows `poller` about. Also hands it the
    /// prompt held for a new session when it is that new session; the bool says so.
    pub fn poll_in(&mut self, session: &str, poller: &Poller, now: i64) -> (Vec<Message>, bool) {
        self.expire(now);
        // Old poll times are useless; dropping them keeps the map small.
        self.polls.retain(|_, t| now - *t <= ALIVE_MS);
        self.polls.insert(session.to_string(), now);
        self.last_poll = now;
        let fits = self.pending_new.as_ref().is_some_and(|p| is_the_new_session(p, session, poller, now));
        if fits {
            let p = self.pending_new.take().expect("checked above");
            self.queues.entry(session.to_string()).or_default().push(Message {
                id: format!("{now}-new-{}", p.id),
                text: p.text,
                created: now,
            });
        }
        (self.queues.remove(session).unwrap_or_default(), fits)
    }

    /// True when some mod polled in the last `MODS_SEEN_MS`.
    pub fn mods_seen(&self, now: i64) -> bool {
        self.last_poll > 0 && now - self.last_poll <= MODS_SEEN_MS
    }

    /// Holds `text` for the next new session. `known` are the sessions that exist
    /// now; sessions that polled lately count as known too. Replaces an older one.
    pub fn hold_for_new(&mut self, text: String, folder: Option<String>, known: Vec<String>, now: i64) -> u64 {
        self.next_id += 1;
        let mut known: HashSet<String> = known.into_iter().collect();
        known.extend(self.polls.keys().cloned());
        self.pending_new = Some(PendingNew { id: self.next_id, text, created: now, folder, known });
        self.next_id
    }

    /// The held text when held prompt `id` is still waiting after its time ran
    /// out; it is then dropped. `None` when a new session took it.
    pub fn take_expired_new(&mut self, id: u64, now: i64) -> Option<String> {
        let expired = self.pending_new.as_ref().is_some_and(|p| p.id == id && now - p.created > NEW_SESSION_TTL_MS);
        expired.then(|| self.pending_new.take().expect("checked above").text)
    }

    fn expire(&mut self, now: i64) {
        for q in self.queues.values_mut() {
            q.retain(|m| now - m.created <= MESSAGE_TTL_MS);
        }
        self.queues.retain(|_, q| !q.is_empty());
    }
}

/// Whether the session that polls is the one the held prompt waits for. Its
/// folder must be the held one; while the folder is not known yet the prompt
/// stays held, and the next poll asks again, once the session's SessionStart
/// hook or the registry has filled the folder in. When no folder was held, only
/// a session of the Claude desktop app takes it, and only one that started after
/// the prompt was held when its start time is known.
fn is_the_new_session(p: &PendingNew, session: &str, poller: &Poller, now: i64) -> bool {
    if now - p.created > NEW_SESSION_TTL_MS || p.known.contains(session) {
        return false;
    }
    match (p.folder.as_deref(), poller.cwd.as_deref()) {
        (Some(folder), Some(cwd)) => same_folder(folder, cwd),
        (Some(_), None) => false,
        (None, _) => poller.desktop == Some(true) && poller.started_at.is_none_or(|t| t >= p.created),
    }
}

/// Folder paths compared without a trailing slash, and case-insensitively on
/// macOS and Windows, whose file systems usually ignore case.
fn same_folder(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim_end_matches(['/', '\\']), b.trim_end_matches(['/', '\\']));
    if cfg!(any(target_os = "macos", windows)) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session in `cwd` that the registry does not list (yet).
    fn in_folder(cwd: &str) -> Poller {
        Poller { cwd: Some(cwd.into()), ..Default::default() }
    }

    fn texts(got: &[Message]) -> Vec<&str> {
        got.iter().map(|m| m.text.as_str()).collect()
    }

    #[test]
    fn a_new_session_gets_the_held_prompt() {
        let mut o = Outbox::default();
        assert!(!o.mods_seen(1000));
        o.poll("old", 1000);
        assert!(o.mods_seen(2000));
        let id = o.hold_for_new("send the mail".into(), Some("/work/app".into()), vec!["idle".into()], 2000);
        // Sessions that existed are not the new one, whatever their folder.
        assert!(o.poll_in("old", &in_folder("/work/app"), 3000).0.is_empty());
        assert!(o.poll_in("idle", &in_folder("/work/app"), 3000).0.is_empty());
        // A new session in another folder is not it either.
        assert!(o.poll_in("other", &in_folder("/elsewhere"), 3500).0.is_empty());
        // The new session in the folder: on time, at its first poll.
        let (got, fresh) = o.poll_in("fresh", &in_folder("/work/app/"), 4000);
        assert!(fresh);
        assert_eq!(texts(&got), ["send the mail"]);
        // Given once; nothing left to expire.
        assert!(o.poll_in("fresh2", &in_folder("/work/app"), 4100).0.is_empty());
        assert_eq!(o.take_expired_new(id, 2000 + NEW_SESSION_TTL_MS + 1), None);
    }

    #[test]
    fn a_session_whose_folder_is_not_known_yet_is_asked_again() {
        let mut o = Outbox::default();
        o.hold_for_new("task".into(), Some("/work/app".into()), vec![], 1000);
        // The first poll comes before the SessionStart hook: the text stays held.
        let (got, fresh) = o.poll_in("new", &Poller::default(), 2000);
        assert!(got.is_empty() && !fresh);
        // Its next poll, with the folder from the hook.
        let (got, fresh) = o.poll_in("new", &in_folder("/work/app"), 3000);
        assert!(fresh);
        assert_eq!(texts(&got), ["task"]);
    }

    #[test]
    fn another_new_session_at_the_same_time_does_not_get_it() {
        let mut o = Outbox::default();
        o.hold_for_new("task".into(), Some("/work/app".into()), vec![], 1000);
        // Two sessions start together: the other one polls first, before and
        // after its folder is known, and polls again later.
        assert!(o.poll_in("other", &Poller::default(), 1500).0.is_empty());
        assert!(o.poll_in("other", &in_folder("/work/web"), 1600).0.is_empty());
        let desktop_elsewhere = Poller { desktop: Some(true), started_at: Some(1200), ..in_folder("/work/web") };
        assert!(o.poll_in("other", &desktop_elsewhere, 1700).0.is_empty());
        assert!(o.poll_in("mine", &Poller::default(), 1800).0.is_empty());
        assert_eq!(texts(&o.poll_in("mine", &in_folder("/work/app"), 2500).0), ["task"]);
        assert!(o.poll_in("other", &desktop_elsewhere, 3000).0.is_empty());
    }

    #[test]
    fn without_a_folder_only_a_new_desktop_session_gets_it() {
        let mut o = Outbox::default();
        o.hold_for_new("task".into(), None, vec![], 10_000);
        let desktop = |started_at| Poller { desktop: Some(true), started_at, ..in_folder("/somewhere") };
        // Hook-only, a terminal CLI, and a desktop session from before the link.
        assert!(o.poll_in("hooks-only", &in_folder("/somewhere"), 11_000).0.is_empty());
        assert!(o.poll_in("cli", &Poller { desktop: Some(false), ..in_folder("/x") }, 11_000).0.is_empty());
        assert!(o.poll_in("older", &desktop(Some(9_999)), 11_000).0.is_empty());
        // Not in the registry yet, then listed: it takes it.
        assert!(o.poll_in("new", &Poller::default(), 11_500).0.is_empty());
        assert_eq!(texts(&o.poll_in("new", &desktop(Some(10_500)), 12_000).0), ["task"]);
        // A start time the registry does not give does not hold it back.
        o.hold_for_new("again".into(), None, vec![], 20_000);
        assert_eq!(texts(&o.poll_in("newer", &desktop(None), 21_000).0), ["again"]);
    }

    #[test]
    fn a_held_prompt_nobody_takes_expires() {
        let mut o = Outbox::default();
        let id = o.hold_for_new("hello".into(), None, vec![], 0);
        assert_eq!(o.take_expired_new(id, NEW_SESSION_TTL_MS), None, "not yet");
        let desktop = Poller { desktop: Some(true), started_at: Some(1), ..Default::default() };
        assert!(o.poll_in("late", &desktop, NEW_SESSION_TTL_MS + 1).0.is_empty(), "too late for a session");
        assert_eq!(o.take_expired_new(id, NEW_SESSION_TTL_MS + 1), Some("hello".into()));
        assert_eq!(o.take_expired_new(id, NEW_SESSION_TTL_MS + 2), None);
    }

    #[test]
    fn cleans_text() {
        assert_eq!(clean("  hi there \n"), Ok("hi there".into()));
        assert_eq!(clean(" \n\t "), Err(TextError::Empty));
        assert_eq!(clean(""), Err(TextError::Empty));
        assert_eq!(clean(&"é".repeat(MAX_CHARS)).map(|t| t.chars().count()), Ok(MAX_CHARS), "characters, not bytes");
        assert_eq!(clean(&"a".repeat(MAX_CHARS + 1)), Err(TextError::TooLong));
        assert!(clean(&format!("  {}  ", "a".repeat(MAX_CHARS))).is_ok(), "trimmed first");
    }

    #[test]
    fn queue_and_poll() {
        let mut o = Outbox::default();
        let a = o.push("s1", "one".into(), 1000);
        let b = o.push("s1", "two".into(), 1001);
        o.push("s2", "other".into(), 1002);
        assert_ne!(a.id, b.id);
        assert_eq!(o.poll("s1", 1100), vec![a, b]);
        assert!(o.poll("s1", 1200).is_empty(), "a poll removes what it returned");
        assert_eq!(o.poll("s2", 1300).len(), 1);
        assert!(o.poll("unknown", 1400).is_empty());
    }

    #[test]
    fn pending_and_take_back() {
        let mut o = Outbox::default();
        assert!(!o.pending("s"));
        let a = o.push("s", "one".into(), 1000);
        let b = o.push("s", "two".into(), 1001);
        assert!(o.pending("s") && !o.pending("t"));
        assert!(o.take_back("s", &a.id));
        assert!(!o.take_back("s", &a.id), "once");
        assert!(!o.take_back("t", &b.id), "per session");
        assert_eq!(o.poll("s", 1100), vec![b.clone()]);
        assert!(!o.take_back("s", &b.id), "the mod has it");
        assert!(!o.pending("s"));
    }

    #[test]
    fn messages_expire() {
        let mut o = Outbox::default();
        o.push("s", "old".into(), 0);
        o.push("s", "new".into(), 60_000);
        let got = o.poll("s", MESSAGE_TTL_MS + 1);
        assert_eq!(got.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["new"]);
        o.push("s", "late".into(), 0);
        assert!(o.poll("s", 10 * MESSAGE_TTL_MS).is_empty());
    }

    #[test]
    fn polls_mark_sessions_alive() {
        let mut o = Outbox::default();
        assert!(!o.alive("s", 0));
        o.poll("s", 10_000);
        assert!(o.alive("s", 10_000));
        assert!(o.alive("s", 10_000 + ALIVE_MS));
        assert!(!o.alive("s", 10_001 + ALIVE_MS));
        assert!(!o.alive("t", 10_000), "per session");
        // Stale poll times are forgotten on the next poll.
        o.poll("t", 20_000);
        assert_eq!(o.polls.len(), 1);
    }
}
