//! Messages from the compose window that wait for a session's mod to fetch them.
//!
//! Only the compose window adds messages, through a Tauri command. The plugin's
//! mod fetches them with `GET /outbox?session=<id>`, which also tells the app
//! that the mod is alive. Pure and tested; the app keeps one `Outbox` in `Core`.

use serde::Serialize;
use std::collections::HashMap;

/// Queued messages are dropped after this long.
pub const MESSAGE_TTL_MS: i64 = 2 * 60 * 1000;
/// A session's mod counts as alive this long after its last poll.
pub const ALIVE_MS: i64 = 3000;
/// Longest message, in characters.
pub const MAX_CHARS: usize = 20_000;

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
    pub fn poll(&mut self, session: &str, now: i64) -> Vec<Message> {
        self.expire(now);
        // Old poll times are useless; dropping them keeps the map small.
        self.polls.retain(|_, t| now - *t <= ALIVE_MS);
        self.polls.insert(session.to_string(), now);
        self.queues.remove(session).unwrap_or_default()
    }

    fn expire(&mut self, now: i64) {
        for q in self.queues.values_mut() {
            q.retain(|m| now - m.created <= MESSAGE_TTL_MS);
        }
        self.queues.retain(|_, q| !q.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
