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

/// A prompt for the next new session: given to the first session that polls
/// and did not exist when it was held (and, when both are known, runs in `folder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingNew {
    pub id: u64,
    pub text: String,
    pub created: i64,
    pub folder: Option<String>,
    known: HashSet<String>,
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

    /// Returns and removes the session's queued messages and records the poll.
    #[cfg(test)]
    pub fn poll(&mut self, session: &str, now: i64) -> Vec<Message> {
        self.poll_in(session, None, now).0
    }

    /// Like `poll`, for a session running in `cwd` (when known). Also hands it the
    /// prompt held for a new session when it is that new session; the bool says so.
    pub fn poll_in(&mut self, session: &str, cwd: Option<&str>, now: i64) -> (Vec<Message>, bool) {
        self.expire(now);
        // Old poll times are useless; dropping them keeps the map small.
        self.polls.retain(|_, t| now - *t <= ALIVE_MS);
        self.polls.insert(session.to_string(), now);
        self.last_poll = now;
        let fits = self.pending_new.as_ref().is_some_and(|p| {
            now - p.created <= NEW_SESSION_TTL_MS
                && !p.known.contains(session)
                && match (p.folder.as_deref(), cwd) {
                    (Some(f), Some(c)) => same_folder(f, c),
                    _ => true,
                }
        });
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

    #[test]
    fn a_new_session_gets_the_held_prompt() {
        let mut o = Outbox::default();
        assert!(!o.mods_seen(1000));
        o.poll("old", 1000);
        assert!(o.mods_seen(2000));
        let id = o.hold_for_new("send the mail".into(), Some("/work/app".into()), vec!["idle".into()], 2000);
        // Sessions that existed are not the new one, whatever their folder.
        assert!(o.poll_in("old", Some("/work/app"), 3000).0.is_empty());
        assert!(o.poll_in("idle", Some("/work/app"), 3000).0.is_empty());
        // A new session in another folder is not it either.
        assert!(o.poll_in("other", Some("/elsewhere"), 3500).0.is_empty());
        let (got, fresh) = o.poll_in("fresh", Some("/work/app/"), 4000);
        assert!(fresh);
        assert_eq!(got.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["send the mail"]);
        // Given once; nothing left to expire.
        assert!(o.poll_in("fresh2", None, 4100).0.is_empty());
        assert_eq!(o.take_expired_new(id, 2000 + NEW_SESSION_TTL_MS + 1), None);
    }

    #[test]
    fn a_held_prompt_nobody_takes_expires() {
        let mut o = Outbox::default();
        let id = o.hold_for_new("hello".into(), None, vec![], 0);
        assert_eq!(o.take_expired_new(id, NEW_SESSION_TTL_MS), None, "not yet");
        assert!(o.poll_in("late", None, NEW_SESSION_TTL_MS + 1).0.is_empty(), "too late for a session");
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
