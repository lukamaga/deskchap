//! The watchdog: error reasons, stuck sessions, the waiting reminder and
//! auto-continue after server errors. Pure and tested; `lib.rs` runs `tick` on
//! every refresh and acts on the events it returns.

use crate::sessions::{Session, Status};
use crate::settings::Settings;
use crate::texts::Texts;

/// A session that waits this long gets one reminder.
pub const REMIND_AFTER_MS: i64 = 10 * 60 * 1000;
/// Auto-continue waits this long after a server error.
pub const RETRY_DELAY_MS: i64 = 30 * 1000;
/// At most this many automatic prompts in a row per session.
pub const MAX_AUTO: u8 = 2;
/// A `UserPromptSubmit` this soon after an automatic prompt is that prompt.
pub const OWN_PROMPT_MS: i64 = 60 * 1000;
/// A reset further ahead than this shows its weekday.
pub const WEEKDAY_AFTER_MS: i64 = 20 * 60 * 60 * 1000;

/// Why a turn failed, from the `error` field of `StopFailure`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Limit,
    Server,
    Login,
    Billing,
    Other,
}

impl Reason {
    /// The word for the bubble and the menu.
    pub fn word(self, t: &Texts) -> &'static str {
        match self {
            Reason::Limit => t.limit,
            Reason::Server => t.server_error,
            Reason::Login => t.log_in_again,
            Reason::Billing => t.billing,
            Reason::Other => t.failed,
        }
    }
}

/// Error kinds are kept only when they are 1 to 40 lowercase letters or `_`.
pub fn valid_error(e: &str) -> bool {
    (1..=40).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

pub fn reason(error: Option<&str>) -> Reason {
    match error {
        Some("rate_limit") => Reason::Limit,
        Some("overloaded" | "server_error") => Reason::Server,
        Some(
            "authentication_failed"
            | "oauth_org_not_allowed"
            | "account_on_hold"
            | "verification_required"
            | "cloud_credential_error",
        ) => Reason::Login,
        Some("billing_error") => Reason::Billing,
        _ => Reason::Other,
    }
}

/// What the mod sends with each `/outbox` poll. Missing or bad values are `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModReport {
    /// When work can go on after a usage limit: the latest reset of the limits
    /// at 100 percent, epoch seconds.
    pub limit_reset: Option<i64>,
    /// The last turn, step, tool or transcript event, epoch ms.
    pub activity: Option<i64>,
    /// A tool call is running.
    pub tool: bool,
}

/// The watchdog's state for one session.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub stuck: bool,
    /// `status_since` of the wait that got its reminder.
    pub reminded: Option<i64>,
    /// When auto-continue is due.
    pub retry_at: Option<i64>,
    /// Automatic prompts since your last own prompt.
    pub auto_count: u8,
    /// When the last automatic prompt was queued.
    pub auto_at: Option<i64>,
}

/// The watchdog settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub stuck_ms: Option<i64>,
    pub auto_continue: bool,
    pub remind_waiting: bool,
}

impl Config {
    pub fn from_settings(s: &Settings) -> Config {
        let w = &s.watchdog;
        Config {
            stuck_ms: (w.stuck_minutes > 0).then(|| i64::from(w.stuck_minutes) * 60 * 1000),
            auto_continue: w.auto_continue,
            remind_waiting: w.remind_waiting,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// Wave once: this session has been waiting for `REMIND_AFTER_MS`.
    Remind(String),
    /// Queue the continue prompt for this session.
    Continue(String),
}

/// True when a prompt that arrives at `now` is the one the app queued at
/// `sent_at`: within `OWN_PROMPT_MS`. Forgets `sent_at` either way.
pub fn is_own_prompt(sent_at: &mut Option<i64>, now: i64) -> bool {
    sent_at.take().is_some_and(|t| now - t <= OWN_PROMPT_MS)
}

/// A prompt reached the session. Your own prompt resets the auto-continue count.
pub fn on_prompt(w: &mut State, now: i64) {
    w.retry_at = None;
    if !is_own_prompt(&mut w.auto_at, now) {
        w.auto_count = 0;
    }
}

/// A turn failed: plan an auto-continue for server errors only.
pub fn on_failure(w: &mut State, reason: Reason, now: i64) {
    w.retry_at = (reason == Reason::Server).then_some(now + RETRY_DELAY_MS);
}

/// Busy, its mod alive, no tool call running and quiet for `limit_ms`: no
/// activity since the last one or since the start of the busy period, whichever
/// is later. An idle pause before a turn does not count.
pub fn is_stuck(s: &Session, now: i64, limit_ms: i64, mod_alive: bool) -> bool {
    let quiet_since = s.report.activity.map(|a| a.max(s.status_since));
    s.status() == Status::Busy && mod_alive && !s.report.tool && quiet_since.is_some_and(|q| now - q > limit_ms)
}

/// Updates the stuck marks and returns what to do now. `alive` says whether a
/// session's mod polled recently.
pub fn tick<'a>(
    sessions: impl Iterator<Item = &'a mut Session>,
    now: i64,
    cfg: &Config,
    alive: impl Fn(&str) -> bool,
) -> Vec<Event> {
    let mut events = Vec::new();
    for s in sessions {
        let live = alive(&s.session_id);
        s.watch.stuck = cfg.stuck_ms.is_some_and(|limit| is_stuck(s, now, limit, live));
        let waited = s.status() == Status::Waiting && now - s.status_since >= REMIND_AFTER_MS;
        if cfg.remind_waiting && waited && s.watch.reminded != Some(s.status_since) {
            s.watch.reminded = Some(s.status_since);
            events.push(Event::Remind(s.session_id.clone()));
        }
        if s.watch.retry_at.is_some_and(|t| now >= t) {
            s.watch.retry_at = None;
            let idle = s.status() == Status::Idle;
            if cfg.auto_continue && idle && live && s.watch.auto_count < MAX_AUTO {
                s.watch.auto_count += 1;
                s.watch.auto_at = Some(now);
                // Handled, so a click before the prompt arrives does not send another.
                s.clear_marks();
                events.push(Event::Continue(s.session_id.clone()));
            }
        }
    }
    events
}

/// The local time of epoch seconds as `HH:MM`, or `Tue HH:MM` when it is more
/// than `WEEKDAY_AFTER_MS` after `now` (epoch ms).
pub fn local_time(epoch_s: i64, now: i64) -> String {
    use chrono::TimeZone;
    let far = epoch_s.saturating_mul(1000).saturating_sub(now) > WEEKDAY_AFTER_MS;
    let format = if far { "%a %H:%M" } else { "%H:%M" };
    chrono::Local.timestamp_opt(epoch_s, 0).earliest().map(|t| t.format(format).to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::{RegEntry, Sessions};
    use serde_json::json;

    const MIN: i64 = 60 * 1000;

    fn cfg() -> Config {
        Config { stuck_ms: Some(5 * MIN), auto_continue: true, remind_waiting: true }
    }

    fn hook(t: &mut Sessions, event: &str, extra: serde_json::Value, now: i64) {
        let mut h = json!({"hook_event_name": event, "session_id": "s", "cwd": "/work/api"});
        if let (Some(h), Some(extra)) = (h.as_object_mut(), extra.as_object()) {
            h.extend(extra.clone());
        }
        t.apply_hook(&h, now);
    }

    fn run(t: &mut Sessions, now: i64, cfg: &Config, alive: bool) -> Vec<Event> {
        tick(t.iter_mut(), now, cfg, |_| alive)
    }

    #[test]
    fn error_reasons() {
        assert_eq!(reason(Some("rate_limit")), Reason::Limit);
        assert_eq!(reason(Some("overloaded")), Reason::Server);
        assert_eq!(reason(Some("server_error")), Reason::Server);
        for e in [
            "authentication_failed",
            "oauth_org_not_allowed",
            "account_on_hold",
            "verification_required",
            "cloud_credential_error",
        ] {
            assert_eq!(reason(Some(e)), Reason::Login, "{e}");
        }
        assert_eq!(reason(Some("billing_error")), Reason::Billing);
        assert_eq!(reason(Some("max_output_tokens")), Reason::Other);
        assert_eq!(reason(None), Reason::Other);
        assert!(valid_error("server_error") && valid_error(&"a".repeat(40)));
        for bad in ["", "Server", "rate-limit", "a b", "x1", &"a".repeat(41)] {
            assert!(!valid_error(bad), "{bad}");
        }
    }

    #[test]
    fn stuck_detection() {
        let mut s = Session { session_id: "s".into(), hook_status: Some(Status::Busy), ..Default::default() };
        s.report.activity = Some(0);
        assert!(is_stuck(&s, 5 * MIN + 1, 5 * MIN, true));
        assert!(!is_stuck(&s, 5 * MIN, 5 * MIN, true), "not older than the limit yet");
        assert!(!is_stuck(&s, 10 * MIN, 5 * MIN, false), "the mod is not alive");
        s.report.tool = true;
        assert!(!is_stuck(&s, 10 * MIN, 5 * MIN, true), "a tool call runs");
        s.report.tool = false;
        s.hook_status = Some(Status::Idle);
        assert!(!is_stuck(&s, 10 * MIN, 5 * MIN, true), "not busy");
        s.hook_status = Some(Status::Busy);
        s.report.activity = None;
        assert!(!is_stuck(&s, 10 * MIN, 5 * MIN, true), "no activity from an older mod");

        // Through the table: the stuck mark follows the setting.
        let mut t = Sessions::default();
        hook(&mut t, "UserPromptSubmit", json!({}), 0);
        t.report("s", ModReport { activity: Some(0), ..Default::default() });
        run(&mut t, 6 * MIN, &cfg(), true);
        assert!(t.get("s").unwrap().watch.stuck);
        run(&mut t, 6 * MIN, &Config { stuck_ms: None, ..cfg() }, true);
        assert!(!t.get("s").unwrap().watch.stuck, "off");
        run(&mut t, 6 * MIN, &cfg(), false);
        assert!(!t.get("s").unwrap().watch.stuck, "mod gone");

        // A turn after a long idle pause, before the mod reports new activity:
        // the quiet time counts from the start of the turn.
        let mut t = Sessions::default();
        hook(&mut t, "Stop", json!({}), 0);
        t.report("s", ModReport { activity: Some(0), ..Default::default() });
        hook(&mut t, "UserPromptSubmit", json!({}), 10 * MIN);
        run(&mut t, 10 * MIN + 200, &cfg(), true);
        assert!(!t.get("s").unwrap().watch.stuck, "hook: a new turn");
        run(&mut t, 15 * MIN + 1, &cfg(), true);
        assert!(t.get("s").unwrap().watch.stuck, "hook: quiet for 5 minutes of the turn");
        // The same when the registry says busy.
        let mut t = Sessions::default();
        let entry = |status, since| RegEntry {
            session_id: "s".into(),
            status: Some(status),
            status_updated_at: Some(since),
            ..Default::default()
        };
        t.apply_registry(vec![entry(Status::Idle, 0)], 0);
        t.report("s", ModReport { activity: Some(0), ..Default::default() });
        t.apply_registry(vec![entry(Status::Busy, 10 * MIN)], 10 * MIN);
        run(&mut t, 10 * MIN + 200, &cfg(), true);
        assert!(!t.get("s").unwrap().watch.stuck, "registry: a new turn");
        run(&mut t, 15 * MIN + 1, &cfg(), true);
        assert!(t.get("s").unwrap().watch.stuck, "registry: quiet for 5 minutes of the turn");
    }

    #[test]
    fn waiting_reminder_once_per_wait() {
        let mut t = Sessions::default();
        hook(&mut t, "PermissionRequest", json!({}), 0);
        assert!(run(&mut t, 10 * MIN - 1, &cfg(), false).is_empty());
        assert_eq!(run(&mut t, 10 * MIN, &cfg(), false), [Event::Remind("s".into())]);
        assert!(run(&mut t, 20 * MIN, &cfg(), false).is_empty(), "once per wait");
        // Another permission request while still waiting is the same wait.
        hook(&mut t, "PermissionRequest", json!({}), 21 * MIN);
        assert!(run(&mut t, 22 * MIN, &cfg(), false).is_empty());
        // A new wait gets its own reminder.
        hook(&mut t, "UserPromptSubmit", json!({}), 30 * MIN);
        hook(&mut t, "PermissionRequest", json!({}), 31 * MIN);
        assert!(run(&mut t, 40 * MIN, &cfg(), false).is_empty());
        assert_eq!(run(&mut t, 41 * MIN, &cfg(), false), [Event::Remind("s".into())]);
        // Off: no reminder.
        hook(&mut t, "UserPromptSubmit", json!({}), 50 * MIN);
        hook(&mut t, "PermissionRequest", json!({}), 51 * MIN);
        assert!(run(&mut t, 70 * MIN, &Config { remind_waiting: false, ..cfg() }, false).is_empty());
    }

    #[test]
    fn auto_continue_cap_reset_and_own_prompt() {
        let fail = |t: &mut Sessions, now| hook(t, "StopFailure", json!({"error": "server_error"}), now);
        let mut t = Sessions::default();
        fail(&mut t, 0);
        assert!(run(&mut t, RETRY_DELAY_MS - 1, &cfg(), true).is_empty(), "waits 30 s");
        assert_eq!(run(&mut t, RETRY_DELAY_MS, &cfg(), true), [Event::Continue("s".into())]);
        assert!(!t.get("s").unwrap().server_error(), "handled: a click does not send it again");
        assert!(run(&mut t, RETRY_DELAY_MS + 1, &cfg(), true).is_empty(), "once per failure");
        // Our prompt arrives: it does not reset the count.
        hook(&mut t, "UserPromptSubmit", json!({}), RETRY_DELAY_MS + 5_000);
        fail(&mut t, MIN);
        assert_eq!(run(&mut t, MIN + RETRY_DELAY_MS, &cfg(), true).len(), 1, "second in a row");
        hook(&mut t, "UserPromptSubmit", json!({}), MIN + RETRY_DELAY_MS + 1_000);
        fail(&mut t, 2 * MIN);
        assert!(run(&mut t, 2 * MIN + RETRY_DELAY_MS, &cfg(), true).is_empty(), "at most 2 in a row");

        // Your own prompt, later than 60 s after the automatic one, resets the count.
        hook(&mut t, "UserPromptSubmit", json!({}), 10 * MIN);
        fail(&mut t, 11 * MIN);
        assert_eq!(run(&mut t, 11 * MIN + RETRY_DELAY_MS, &cfg(), true).len(), 1);

        // Not when the session works again, was opened, the mod is gone or the setting is off.
        let mut t = Sessions::default();
        fail(&mut t, 0);
        hook(&mut t, "UserPromptSubmit", json!({}), 1_000);
        assert!(run(&mut t, RETRY_DELAY_MS, &cfg(), true).is_empty(), "busy again");
        fail(&mut t, MIN);
        t.mark_seen("s");
        assert!(run(&mut t, MIN + RETRY_DELAY_MS, &cfg(), true).is_empty(), "seen");
        fail(&mut t, 2 * MIN);
        assert!(run(&mut t, 2 * MIN + RETRY_DELAY_MS, &cfg(), false).is_empty(), "mod gone");
        fail(&mut t, 3 * MIN);
        assert!(run(&mut t, 3 * MIN + RETRY_DELAY_MS, &Config { auto_continue: false, ..cfg() }, true).is_empty());

        // Never for a usage limit or other errors.
        for e in ["rate_limit", "billing_error", "unknown"] {
            let mut t = Sessions::default();
            hook(&mut t, "StopFailure", json!({"error": e}), 0);
            assert!(run(&mut t, RETRY_DELAY_MS, &cfg(), true).is_empty(), "{e}");
        }
    }

    #[test]
    fn own_prompt_rule() {
        let mut w = State { auto_count: 2, auto_at: Some(0), ..Default::default() };
        on_prompt(&mut w, OWN_PROMPT_MS);
        assert_eq!((w.auto_count, w.auto_at), (2, None), "within 60 s: the automatic prompt");
        on_prompt(&mut w, OWN_PROMPT_MS + 1);
        assert_eq!(w.auto_count, 0, "then a prompt of your own");
        let mut w = State { auto_count: 1, auto_at: Some(0), retry_at: Some(5), ..Default::default() };
        on_prompt(&mut w, OWN_PROMPT_MS + 1);
        assert_eq!((w.auto_count, w.retry_at), (0, None));
    }

    #[test]
    fn local_times() {
        let at = 1_700_000_000;
        let hhmm =
            |t: &str| t.len() == 5 && t.as_bytes()[2] == b':' && t.bytes().all(|b| b == b':' || b.is_ascii_digit());
        let soon = local_time(at, at * 1000 - WEEKDAY_AFTER_MS);
        assert!(hhmm(&soon), "{soon}");
        let later = local_time(at, at * 1000 - WEEKDAY_AFTER_MS - 1);
        let (day, time) = later.split_once(' ').unwrap();
        assert!(day.len() == 3 && day.bytes().all(|b| b.is_ascii_alphabetic()), "{later}");
        assert_eq!(time, soon);
    }
}
