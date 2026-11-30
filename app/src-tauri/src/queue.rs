//! The task queue: tasks you line up in the compose window for one Claude Code
//! session. The next task goes to the session through its outbox once the
//! session finished the last one (`Stop`) and is idle. The queue pauses and
//! keeps the rest when a task fails, when the session waits for you, when you
//! send a prompt of your own, or when a task does not start or ends without a
//! `Stop`. In memory only: quitting the app forgets the queues. Pure and tested;
//! `lib.rs` feeds it hook events and runs `tick` on every refresh.

use crate::outbox::Outbox;
use crate::sessions::{Session, Status};
use crate::texts::Texts;
use crate::watchdog;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// At most this many tasks wait in one queue.
pub const MAX_TASKS: usize = 20;
/// The next task goes this long after the last one finished.
pub const SETTLE_MS: i64 = 2000;
/// A task whose prompt has not reached the session this long after it went to
/// the outbox did not start. Like the app's own prompts (`OWN_PROMPT_MS`).
pub const START_MS: i64 = watchdog::OWN_PROMPT_MS;
/// A running task that the session shows idle this long, with no `Stop`, was
/// interrupted (Escape in Claude Code sends no `Stop`).
pub const IDLE_MS: i64 = 15_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Task {
    pub id: u64,
    pub text: String,
}

/// Why a queue paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Pause {
    /// A turn failed, and no auto-continue follows.
    Failed,
    /// The session waits for a permission or an answer.
    Waiting,
    /// You sent a prompt of your own.
    YourPrompt,
    /// A task's prompt did not reach the session in time.
    NotStarted,
    /// A task ended without a `Stop`.
    Interrupted,
}

impl Pause {
    pub fn text(self, t: &Texts) -> &'static str {
        match self {
            Pause::Failed => t.pause_failed,
            Pause::Waiting => t.pause_waiting,
            Pause::YourPrompt => t.pause_your_prompt,
            Pause::NotStarted => t.pause_not_started,
            Pause::Interrupted => t.pause_interrupted,
        }
    }

    /// The pet's bubble already says why: no note needed.
    pub fn shown_anyway(self) -> bool {
        matches!(self, Pause::Failed | Pause::Waiting)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Phase {
    /// The next task goes once the session is free, not before `go_at`.
    /// `since` is when this phase began.
    Ready { since: i64, go_at: i64 },
    /// `task` went to the outbox as message `msg` at `at`; its prompt has not
    /// reached the session yet.
    Sent { at: i64, task: Task, msg: String },
    /// `task`'s prompt reached the session at `at`.
    Running { at: i64, task: Task },
    /// Nothing goes until you resume or add a task.
    Paused(Pause),
}

#[derive(Clone, Debug)]
struct Queue {
    next: VecDeque<Task>,
    phase: Phase,
    /// Tasks that went to the session in this run, the one on its way included.
    sent: usize,
}

impl Queue {
    /// Pauses; the task on its way counts as gone. False when nothing is left,
    /// so the queue can go.
    fn pause(&mut self, why: Pause) -> bool {
        self.phase = Phase::Paused(why);
        !self.next.is_empty()
    }
}

/// What the app knows about a queue's session at a tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    /// The newer of the registry's and the hooks' status (`status_now`).
    pub status: Status,
    /// Free for the next task: idle by `status`, and by the registry too when
    /// it lists the session, so a `Stop` that came first waits for it.
    pub idle: bool,
    /// The registry says idle, since then (ms since epoch).
    pub registry_idle_since: Option<i64>,
    /// The session's unseen failure.
    pub failed_at: Option<i64>,
    /// Something of the app's own is under way in the session: its prompt on
    /// the way, a planned auto-continue, or a review being prepared or running.
    pub app_busy: bool,
}

/// The `Look` of a Claude session; `None` for Codex. `auto_continue` is the
/// watchdog setting.
pub fn look(s: &Session, auto_continue: bool, now: i64) -> Option<Look> {
    if s.agent != crate::sessions::Agent::Claude {
        return None;
    }
    let retry = auto_continue && s.watch.retry_at.is_some() && s.watch.auto_count < watchdog::MAX_AUTO;
    let review = s.review.preparing > 0 || s.review.view.running();
    let status = status_now(s);
    Some(Look {
        status,
        idle: status == Status::Idle && s.registry_status.is_none_or(|r| r == Status::Idle),
        registry_idle_since: (s.registry_status == Some(Status::Idle)).then_some(s.registry_at),
        failed_at: s.failed_at,
        app_busy: own_prompt_due(s, now) || retry || review,
    })
}

/// The session's status as the queue sees it: whichever of the registry and
/// the hooks changed last. The registry is read once a second, so a prompt
/// that just arrived by hook counts at once, and a busy hook status left over
/// from a turn you stopped with Escape (no `Stop` comes) gives way to the
/// registry's later `idle`.
pub fn status_now(s: &Session) -> Status {
    match (s.registry_status, s.hook_status) {
        (Some(r), Some(h)) => {
            if s.hook_at > s.registry_at {
                h
            } else {
                r
            }
        }
        (r, h) => r.or(h).unwrap_or(Status::Idle),
    }
}

/// The app queued a prompt of its own for this session lately (the continue
/// prompt or findings), so its next `UserPromptSubmit` is that prompt.
pub fn own_prompt_due(s: &Session, now: i64) -> bool {
    s.review.own_at.is_some_and(|t| now - t <= watchdog::OWN_PROMPT_MS)
}

/// For the compose window.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    /// Tasks that went to the session in this run, `current` included.
    pub sent: usize,
    /// The task on its way or running.
    pub current: Option<Task>,
    /// Its prompt reached the session.
    pub started: bool,
    pub next: Vec<Task>,
    pub paused: Option<Pause>,
    /// Why it paused, in words.
    pub reason: Option<&'static str>,
}

/// What the bubble says about a queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Task `n` of `total` is on its way, running, or goes next.
    Task {
        n: usize,
        total: usize,
    },
    /// Nothing went yet: `n` tasks wait for the session.
    Queued(usize),
    Paused,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Full;

#[derive(Debug, Default)]
pub struct Queues {
    map: HashMap<String, Queue>,
    next_id: u64,
    /// Changes with every change, so the compose window can follow.
    version: u64,
}

impl Queues {
    pub fn version(&self) -> u64 {
        self.version
    }

    fn changed(&mut self) {
        self.version += 1;
    }

    /// Adds a task. A paused queue goes on.
    pub fn add(&mut self, session: &str, text: String, now: i64) -> Result<u64, Full> {
        let fresh = Phase::Ready { since: now, go_at: now };
        let q = self.map.entry(session.to_string()).or_insert_with(|| Queue {
            next: VecDeque::new(),
            phase: fresh.clone(),
            sent: 0,
        });
        if q.next.len() >= MAX_TASKS {
            return Err(Full);
        }
        if matches!(q.phase, Phase::Paused(_)) {
            q.phase = fresh;
        }
        self.next_id += 1;
        q.next.push_back(Task { id: self.next_id, text });
        self.changed();
        Ok(self.next_id)
    }

    /// Removes a task that has not gone yet. True when it was there.
    pub fn remove(&mut self, session: &str, id: u64) -> bool {
        let Some(q) = self.map.get_mut(session) else { return false };
        let before = q.next.len();
        q.next.retain(|t| t.id != id);
        if q.next.len() == before {
            return false;
        }
        self.drop_if_done(session);
        self.changed();
        true
    }

    /// Removes the tasks that have not gone yet. The one on its way goes on.
    pub fn clear(&mut self, session: &str) {
        if let Some(q) = self.map.get_mut(session) {
            q.next.clear();
            self.drop_if_done(session);
            self.changed();
        }
    }

    /// A paused queue goes on.
    pub fn resume(&mut self, session: &str, now: i64) {
        if let Some(q) = self.map.get_mut(session).filter(|q| matches!(q.phase, Phase::Paused(_))) {
            q.phase = Phase::Ready { since: now, go_at: now };
            self.changed();
        }
    }

    /// The session ended.
    pub fn forget(&mut self, session: &str) {
        if self.map.remove(session).is_some() {
            self.changed();
        }
    }

    /// A queue with nothing on its way and nothing left goes.
    fn drop_if_done(&mut self, session: &str) {
        let done = self
            .map
            .get(session)
            .is_some_and(|q| q.next.is_empty() && matches!(q.phase, Phase::Ready { .. } | Phase::Paused(_)));
        if done {
            self.map.remove(session);
        }
    }

    /// A prompt reached the session. `app_own` says it is one the app queued
    /// itself (`own_prompt_due` before the hook was applied). Returns the pause
    /// when it was your own prompt and the queue paused for it.
    pub fn on_prompt(&mut self, session: &str, app_own: bool, now: i64) -> Option<Pause> {
        let q = self.map.get_mut(session)?;
        let paused = match &q.phase {
            Phase::Paused(_) => return None,
            // A continue prompt for the running task: its turn starts again.
            Phase::Running { task, .. } if app_own => {
                q.phase = Phase::Running { at: now, task: task.clone() };
                None
            }
            _ if app_own => return None,
            Phase::Sent { at, task, .. } if now - at <= START_MS => {
                q.phase = Phase::Running { at: now, task: task.clone() };
                None
            }
            _ => {
                if !q.pause(Pause::YourPrompt) {
                    self.map.remove(session);
                }
                Some(Pause::YourPrompt)
            }
        };
        self.changed();
        paused
    }

    /// A turn ended with `Stop`. True when another task follows, so the
    /// session's done mark can go: the queue goes on and says so itself.
    pub fn on_stop(&mut self, session: &str, now: i64) -> bool {
        let Some(q) = self.map.get_mut(session) else { return false };
        let next = match q.phase {
            Phase::Running { .. } if q.next.is_empty() => {
                self.map.remove(session);
                false
            }
            Phase::Running { .. } => {
                q.phase = Phase::Ready { since: now, go_at: now + SETTLE_MS };
                true
            }
            // A turn of yours from before the queue, or one of the app's own.
            Phase::Ready { since, go_at } => {
                q.phase = Phase::Ready { since, go_at: go_at.max(now + SETTLE_MS) };
                false
            }
            _ => return false,
        };
        self.changed();
        next
    }

    /// Sends the next task where it can go, through `outbox`, and pauses queues
    /// whose session needs a hand. `look` is `None` for a session that is gone.
    /// Returns the queues that paused now.
    pub fn tick(&mut self, now: i64, outbox: &mut Outbox, look: impl Fn(&str) -> Option<Look>) -> Vec<(String, Pause)> {
        let mut paused = Vec::new();
        let mut gone = Vec::new();
        let mut changed = false;
        for (id, q) in self.map.iter_mut() {
            let Some(l) = look(id) else {
                gone.push(id.clone());
                continue;
            };
            let failed_since = |t: i64| l.failed_at.is_some_and(|f| f >= t) && !l.app_busy;
            let pause = match &q.phase {
                Phase::Paused(_) => None,
                Phase::Ready { .. } if q.next.is_empty() => {
                    gone.push(id.clone());
                    continue;
                }
                Phase::Ready { since, .. } if failed_since(*since) => Some(Pause::Failed),
                Phase::Ready { go_at, .. } => {
                    let free = outbox.alive(id, now) && !outbox.pending(id);
                    if l.idle && !l.app_busy && now >= *go_at && free {
                        let task = q.next.pop_front().expect("not empty");
                        let msg = outbox.push(id, task.text.clone(), now).id;
                        q.phase = Phase::Sent { at: now, task, msg };
                        q.sent += 1;
                        changed = true;
                    }
                    None
                }
                Phase::Sent { .. } | Phase::Running { .. } if l.status == Status::Waiting => Some(Pause::Waiting),
                Phase::Sent { at, .. } | Phase::Running { at, .. } if failed_since(*at) => Some(Pause::Failed),
                Phase::Sent { at, task, msg } => {
                    if now - at <= START_MS {
                        None
                    } else {
                        // Still in the outbox: the session never got it.
                        if outbox.take_back(id, msg) {
                            q.next.push_front(task.clone());
                            q.sent -= 1;
                        }
                        Some(Pause::NotStarted)
                    }
                }
                Phase::Running { at, .. } => {
                    let quiet = l.registry_idle_since.filter(|t| t > at).is_some_and(|t| now - t > IDLE_MS);
                    (quiet && !l.app_busy && l.failed_at.is_none()).then_some(Pause::Interrupted)
                }
            };
            if let Some(why) = pause {
                if !q.pause(why) {
                    gone.push(id.clone());
                }
                paused.push((id.clone(), why));
                changed = true;
            }
        }
        for id in gone {
            self.map.remove(&id);
            changed = true;
        }
        if changed {
            self.changed();
        }
        paused
    }

    pub fn view(&self, session: &str, t: &Texts) -> Option<View> {
        let q = self.map.get(session)?;
        let (current, started) = match &q.phase {
            Phase::Sent { task, .. } => (Some(task.clone()), false),
            Phase::Running { task, .. } => (Some(task.clone()), true),
            _ => (None, false),
        };
        let paused = match q.phase {
            Phase::Paused(p) => Some(p),
            _ => None,
        };
        Some(View {
            sent: q.sent,
            current,
            started,
            next: q.next.iter().cloned().collect(),
            paused,
            reason: paused.map(|p| p.text(t)),
        })
    }

    pub fn progress(&self, session: &str) -> Option<Progress> {
        let q = self.map.get(session)?;
        let total = q.sent + q.next.len();
        Some(match q.phase {
            Phase::Paused(_) => Progress::Paused,
            Phase::Sent { .. } | Phase::Running { .. } => Progress::Task { n: q.sent, total },
            Phase::Ready { .. } if q.sent == 0 => Progress::Queued(q.next.len()),
            Phase::Ready { .. } => Progress::Task { n: q.sent + 1, total },
        })
    }
}

/// The hook event's session, when it is a Claude Code event.
pub fn claude_session(hook: &Value) -> Option<&str> {
    (hook.get("agent").and_then(Value::as_str) != Some("codex"))
        .then(|| hook.get("session_id").and_then(Value::as_str))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::Sessions;
    use crate::settings::Mode;
    use crate::texts::EN;
    use serde_json::json;

    const S: &str = "s";

    /// A session and its outbox, driven like the app drives them.
    struct World {
        sessions: Sessions,
        outbox: Outbox,
        queues: Queues,
        auto_continue: bool,
        now: i64,
    }

    impl World {
        fn new() -> World {
            let mut w = World {
                sessions: Sessions::default(),
                outbox: Outbox::default(),
                queues: Queues::default(),
                auto_continue: false,
                now: 1_000_000,
            };
            w.hook("SessionStart", json!({}));
            w.poll();
            w
        }

        fn at(&mut self, ms: i64) -> &mut World {
            self.now += ms;
            self
        }

        /// A hook event, the way `HttpBackend::hook` applies it.
        fn hook(&mut self, event: &str, extra: Value) -> Option<Pause> {
            let mut h = json!({"hook_event_name": event, "session_id": S, "cwd": "/work/app"});
            if let (Some(h), Some(extra)) = (h.as_object_mut(), extra.as_object()) {
                h.extend(extra.clone());
            }
            let now = self.now;
            let own = self.sessions.get(S).is_some_and(|s| own_prompt_due(s, now));
            self.sessions.apply_hook(&h, now);
            // What `opinion::on_hook` does to the review state.
            if let Some(s) = self.sessions.get_mut(S) {
                match event {
                    "UserPromptSubmit" => {
                        let _ = crate::review::on_prompt(&mut s.review, Mode::Off, now);
                    }
                    "Stop" => {
                        let _ = crate::review::on_stop(&mut s.review);
                    }
                    _ => {}
                }
            }
            match event {
                "UserPromptSubmit" => self.queues.on_prompt(S, own, now),
                "Stop" => {
                    if self.queues.on_stop(S, now) {
                        self.sessions.get_mut(S).unwrap().done_at = None;
                    }
                    None
                }
                "SessionEnd" => {
                    self.queues.forget(S);
                    None
                }
                _ => None,
            }
        }

        /// The mod's poll: the texts it gets.
        fn poll(&mut self) -> Vec<String> {
            self.outbox.poll(S, self.now).into_iter().map(|m| m.text).collect()
        }

        fn tick(&mut self) -> Vec<(String, Pause)> {
            let (sessions, ac, now) = (&self.sessions, self.auto_continue, self.now);
            self.queues.tick(now, &mut self.outbox, |id| sessions.get(id).and_then(|s| look(s, ac, now)))
        }

        /// The mod polls, then the app ticks: what reached the session.
        fn step(&mut self) -> Vec<String> {
            let mut got = self.poll();
            self.tick();
            got.extend(self.poll());
            got
        }

        fn add(&mut self, text: &str) -> u64 {
            self.queues.add(S, text.into(), self.now).unwrap()
        }

        fn progress(&self) -> Option<Progress> {
            self.queues.progress(S)
        }

        fn paused(&self) -> Option<Pause> {
            self.queues.view(S, &EN).and_then(|v| v.paused)
        }

        /// The session runs `text` and stops.
        fn run_and_stop(&mut self, text: &str) {
            assert_eq!(self.step(), [text]);
            self.at(500).hook("UserPromptSubmit", json!({}));
            assert!(self.at(1000).step().is_empty(), "nothing while busy");
            self.at(30_000).hook("Stop", json!({}));
        }
    }

    #[test]
    fn tasks_go_one_after_another() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.add("three");
        assert_eq!(w.progress(), Some(Progress::Queued(3)));
        // The session is idle: the first goes at once.
        assert_eq!(w.step(), ["one"]);
        assert_eq!(w.progress(), Some(Progress::Task { n: 1, total: 3 }));
        assert!(w.step().is_empty(), "one at a time");
        w.at(500).hook("UserPromptSubmit", json!({}));
        assert!(w.at(60_000).step().is_empty(), "nothing while the task runs");
        w.at(1000).hook("Stop", json!({}));
        // More follow, so the done mark goes; the next waits a moment.
        assert!(w.sessions.get(S).unwrap().done_at.is_none());
        assert_eq!(w.progress(), Some(Progress::Task { n: 2, total: 3 }));
        assert!(w.step().is_empty(), "not right after the stop");
        w.at(SETTLE_MS);
        w.run_and_stop("two");
        w.at(SETTLE_MS);
        w.run_and_stop("three");
        // The last one keeps its done mark, and the queue is gone.
        assert!(w.sessions.get(S).unwrap().done_at.is_some());
        assert_eq!(w.progress(), None);
        assert!(w.at(SETTLE_MS).step().is_empty());
    }

    #[test]
    fn the_first_task_waits_for_the_turn_that_runs() {
        let mut w = World::new();
        w.hook("UserPromptSubmit", json!({}));
        w.at(1000).add("next");
        assert!(w.step().is_empty(), "busy");
        w.at(20_000).hook("Stop", json!({}));
        assert!(w.sessions.get(S).unwrap().done_at.is_some(), "your own turn keeps its done mark");
        assert!(w.step().is_empty(), "a moment after the stop");
        assert_eq!(w.at(SETTLE_MS).step(), ["next"]);
    }

    #[test]
    fn nothing_goes_while_the_registry_says_busy() {
        let mut w = World::new();
        let busy = crate::sessions::RegEntry { session_id: S.into(), status: Some(Status::Busy), ..Default::default() };
        w.sessions.apply_registry(vec![busy.clone()], w.now);
        w.add("task");
        assert!(w.step().is_empty());
        w.sessions.apply_registry(vec![crate::sessions::RegEntry { status: Some(Status::Idle), ..busy }], w.now);
        assert_eq!(w.step(), ["task"]);
    }

    #[test]
    fn nothing_goes_without_a_live_link() {
        let mut w = World::new();
        w.add("task");
        w.at(crate::outbox::ALIVE_MS + 1);
        w.tick();
        assert!(!w.outbox.pending(S));
        assert_eq!(w.progress(), Some(Progress::Queued(1)), "still waiting");
        // The mod polls again: now it goes.
        assert_eq!(w.step(), ["task"]);
    }

    #[test]
    fn a_failure_pauses_the_queue() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(5000).hook("StopFailure", json!({"error": "rate_limit"}));
        assert_eq!(w.tick(), [(S.to_string(), Pause::Failed)]);
        assert_eq!(w.paused(), Some(Pause::Failed));
        assert!(w.at(60_000).step().is_empty());
        // Resume: the rest goes.
        w.queues.resume(S, w.now);
        assert_eq!(w.step(), ["two"]);
        assert_eq!(w.progress(), Some(Progress::Task { n: 2, total: 2 }));
    }

    #[test]
    fn a_server_error_with_auto_continue_keeps_the_queue() {
        let mut w = World::new();
        w.auto_continue = true;
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(5000).hook("StopFailure", json!({"error": "server_error"}));
        assert!(w.tick().is_empty(), "auto-continue follows");
        // The watchdog sends its prompt after 30 seconds, as `queue_own` does.
        w.at(watchdog::RETRY_DELAY_MS);
        let s = w.sessions.get_mut(S).unwrap();
        s.watch.retry_at = None;
        s.clear_marks();
        s.review.own_at = Some(w.now);
        w.outbox.push(S, "Continue where you stopped.".into(), w.now);
        assert_eq!(w.step(), ["Continue where you stopped."], "the app's prompt, nothing of the queue");
        assert_eq!(w.at(500).hook("UserPromptSubmit", json!({})), None, "not your own prompt");
        assert_eq!(w.paused(), None);
        w.at(20_000).hook("Stop", json!({}));
        assert_eq!(w.at(SETTLE_MS).step(), ["two"]);
    }

    #[test]
    fn a_server_error_without_auto_continue_pauses() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(5000).hook("StopFailure", json!({"error": "overloaded"}));
        assert_eq!(w.tick(), [(S.to_string(), Pause::Failed)]);
    }

    #[test]
    fn waiting_pauses_the_queue() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(5000).hook("PermissionRequest", json!({}));
        assert_eq!(w.tick(), [(S.to_string(), Pause::Waiting)]);
        // You answer, the task ends: the queue stays paused.
        w.at(60_000).hook("PostToolUse", json!({}));
        w.at(5000).hook("Stop", json!({}));
        assert!(w.at(SETTLE_MS).step().is_empty());
        assert_eq!(w.paused(), Some(Pause::Waiting));
        assert!(w.sessions.get(S).unwrap().done_at.is_some(), "a paused queue does not hide the done mark");
        // A new task goes on.
        w.add("three");
        assert_eq!(w.step(), ["two"]);
    }

    #[test]
    fn waiting_before_the_queue_starts_only_holds_it() {
        let mut w = World::new();
        w.hook("UserPromptSubmit", json!({}));
        w.add("next");
        w.at(1000).hook("Notification", json!({"notification_type": "permission_prompt"}));
        assert!(w.step().is_empty());
        assert_eq!(w.paused(), None);
        w.at(1000).hook("Stop", json!({}));
        assert_eq!(w.at(SETTLE_MS).step(), ["next"]);
    }

    #[test]
    fn your_own_prompt_pauses_the_queue() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        // While it runs you type something yourself.
        assert_eq!(w.at(10_000).hook("UserPromptSubmit", json!({})), Some(Pause::YourPrompt));
        w.at(10_000).hook("Stop", json!({}));
        assert!(w.at(SETTLE_MS).step().is_empty());
        assert_eq!(w.paused(), Some(Pause::YourPrompt));

        // Also before anything went.
        let mut w = World::new();
        w.hook("UserPromptSubmit", json!({}));
        w.add("next");
        assert_eq!(w.at(1000).hook("UserPromptSubmit", json!({})), Some(Pause::YourPrompt));
    }

    #[test]
    fn the_last_task_does_not_leave_a_paused_queue() {
        let mut w = World::new();
        w.add("only");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        assert_eq!(w.at(1000).hook("UserPromptSubmit", json!({})), Some(Pause::YourPrompt));
        assert_eq!(w.progress(), None, "nothing left to resume");
    }

    #[test]
    fn findings_sent_back_do_not_pause_the_queue() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        // The task stops and the git worker makes its diff (`opinion::on_hook`).
        w.at(20_000).hook("Stop", json!({}));
        w.sessions.get_mut(S).unwrap().review.preparing = 1;
        assert!(w.at(SETTLE_MS).step().is_empty(), "the review is being prepared");
        let s = w.sessions.get_mut(S).unwrap();
        s.review.preparing = 0;
        s.review.view = crate::review::View::Running { at: w.now };
        assert!(w.at(60_000).step().is_empty(), "the review runs");
        // Auto mode sends the important findings as the app's own prompt.
        let s = w.sessions.get_mut(S).unwrap();
        s.review.view = crate::review::View::None;
        s.review.own_at = Some(w.now);
        w.outbox.push(S, "findings".into(), w.now);
        assert_eq!(w.step(), ["findings"]);
        assert_eq!(w.at(500).hook("UserPromptSubmit", json!({})), None);
        assert!(w.at(1000).step().is_empty(), "the fix runs");
        w.at(20_000).hook("Stop", json!({}));
        assert_eq!(w.at(SETTLE_MS).step(), ["two"]);
    }

    /// A registry entry for the session, read now.
    fn read(w: &mut World, status: Status) {
        let e = crate::sessions::RegEntry { session_id: S.into(), status: Some(status), ..Default::default() };
        w.sessions.apply_registry(vec![e], w.now);
    }

    #[test]
    fn a_registry_that_lags_does_not_send_during_the_fix() {
        let mut w = World::new();
        read(&mut w, Status::Idle);
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(1000);
        read(&mut w, Status::Busy);
        w.at(20_000).hook("Stop", json!({}));
        w.sessions.get_mut(S).unwrap().review.preparing = 1;
        w.at(1000);
        read(&mut w, Status::Idle);
        // The review ran and Auto sends its findings as the app's own prompt.
        w.at(60_000);
        let s = w.sessions.get_mut(S).unwrap();
        s.review.preparing = 0;
        s.review.own_at = Some(w.now);
        w.outbox.push(S, "findings".into(), w.now);
        assert_eq!(w.step(), ["findings"]);
        // Its prompt arrives; the registry has not seen the new turn yet.
        assert_eq!(w.at(500).hook("UserPromptSubmit", json!({})), None);
        assert!(w.step().is_empty(), "the fix runs: the hook is newer than the registry");
        w.at(1000);
        read(&mut w, Status::Busy);
        assert!(w.at(30_000).step().is_empty());
        // The fix stops before the registry says so: still wait for it.
        w.hook("Stop", json!({}));
        assert!(w.at(SETTLE_MS).step().is_empty(), "the registry still says busy");
        read(&mut w, Status::Idle);
        assert_eq!(w.step(), ["two"]);
    }

    #[test]
    fn a_registry_that_lags_does_not_stop_auto_continue() {
        let mut w = World::new();
        w.auto_continue = true;
        read(&mut w, Status::Idle);
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(1000);
        read(&mut w, Status::Busy);
        w.at(5000).hook("StopFailure", json!({"error": "server_error"}));
        read(&mut w, Status::Idle);
        assert!(w.at(10_000).tick().is_empty());
        // The watchdog's continue prompt, 30 seconds after the failure.
        w.at(watchdog::RETRY_DELAY_MS - 10_000);
        let s = w.sessions.get_mut(S).unwrap();
        s.watch.retry_at = None;
        s.clear_marks();
        s.review.own_at = Some(w.now);
        w.outbox.push(S, "Continue where you stopped.".into(), w.now);
        assert_eq!(w.step(), ["Continue where you stopped."]);
        w.at(500).hook("UserPromptSubmit", json!({}));
        assert!(w.at(1000).tick().is_empty(), "idle in the registry since before the continue prompt");
        assert_eq!(w.paused(), None);
        read(&mut w, Status::Busy);
        w.at(30_000).hook("Stop", json!({}));
        read(&mut w, Status::Idle);
        assert_eq!(w.at(SETTLE_MS).step(), ["two"]);
    }

    #[test]
    fn a_busy_hook_left_by_escape_does_not_hold_a_new_queue() {
        let mut w = World::new();
        w.hook("UserPromptSubmit", json!({}));
        w.at(1000);
        read(&mut w, Status::Busy);
        // You pressed Escape: no Stop, only the registry says idle.
        w.at(5000);
        read(&mut w, Status::Idle);
        w.at(60_000).add("task");
        assert_eq!(w.step(), ["task"]);
    }

    #[test]
    fn a_new_queue_right_after_your_prompt_waits_for_its_turn() {
        let mut w = World::new();
        read(&mut w, Status::Idle);
        w.at(1000).hook("UserPromptSubmit", json!({}));
        w.add("next");
        assert!(w.step().is_empty(), "your prompt runs, the registry has not seen it yet");
    }

    #[test]
    fn a_task_that_never_starts_goes_back() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.tick();
        // The mod stops polling before it took the task.
        assert_eq!(w.at(START_MS + 1).tick(), [(S.to_string(), Pause::NotStarted)]);
        let v = w.queues.view(S, &EN).unwrap();
        assert_eq!(v.next.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        assert_eq!((v.sent, v.current), (0, None));
        assert!(w.poll().is_empty(), "taken out of the outbox");
        // Taken but its prompt never came: it counts as gone.
        let mut w = World::new();
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        assert_eq!(w.at(START_MS + 1).tick(), [(S.to_string(), Pause::NotStarted)]);
        assert_eq!(w.queues.view(S, &EN).unwrap().next.len(), 1);
    }

    #[test]
    fn a_task_that_ends_without_a_stop_pauses() {
        let mut w = World::new();
        let entry =
            |status| crate::sessions::RegEntry { session_id: S.into(), status: Some(status), ..Default::default() };
        w.sessions.apply_registry(vec![entry(Status::Idle)], w.now);
        w.add("one");
        w.add("two");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.sessions.apply_registry(vec![entry(Status::Busy)], w.now);
        // Escape: the registry says idle, no Stop comes.
        w.at(5000);
        w.sessions.apply_registry(vec![entry(Status::Idle)], w.now);
        assert!(w.at(IDLE_MS).tick().is_empty(), "a Stop may still be on its way");
        assert_eq!(w.at(1).tick(), [(S.to_string(), Pause::Interrupted)]);
    }

    #[test]
    fn a_stale_idle_from_before_the_prompt_is_not_an_interruption() {
        let mut w = World::new();
        let idle = crate::sessions::RegEntry { session_id: S.into(), status: Some(Status::Idle), ..Default::default() };
        w.sessions.apply_registry(vec![idle], w.now);
        w.add("one");
        w.step();
        w.at(500).hook("UserPromptSubmit", json!({}));
        // The registry has not caught up yet and still says idle.
        assert!(w.at(IDLE_MS * 2).tick().is_empty());
    }

    #[test]
    fn a_session_that_ends_takes_its_queue() {
        let mut w = World::new();
        w.add("one");
        w.add("two");
        w.step();
        w.hook("SessionEnd", json!({}));
        assert_eq!(w.progress(), None);
        // Gone from the table without a SessionEnd too.
        let mut w = World::new();
        w.add("one");
        w.sessions = Sessions::default();
        w.tick();
        assert_eq!(w.progress(), None);
    }

    #[test]
    fn remove_clear_and_limits() {
        let mut w = World::new();
        w.hook("UserPromptSubmit", json!({}));
        let a = w.add("a");
        let b = w.add("b");
        assert!(w.queues.remove(S, a));
        assert!(!w.queues.remove(S, a), "once");
        assert!(!w.queues.remove("other", b));
        assert_eq!(w.queues.view(S, &EN).unwrap().next, [Task { id: b, text: "b".into() }]);
        assert!(w.queues.remove(S, b));
        assert_eq!(w.progress(), None, "an empty queue goes");
        for i in 0..MAX_TASKS {
            w.add(&format!("t{i}"));
        }
        assert_eq!(w.queues.add(S, "one more".into(), w.now), Err(Full));
        w.queues.clear(S);
        assert_eq!(w.progress(), None);
        // Clear keeps the task on its way.
        let mut w = World::new();
        w.add("one");
        w.add("two");
        assert_eq!(w.step(), ["one"]);
        w.queues.clear(S);
        assert_eq!(w.progress(), Some(Progress::Task { n: 1, total: 1 }));
        w.at(500).hook("UserPromptSubmit", json!({}));
        w.at(5000).hook("Stop", json!({}));
        assert_eq!(w.progress(), None);
    }

    #[test]
    fn the_version_follows_changes() {
        let mut w = World::new();
        let v0 = w.queues.version();
        w.add("one");
        let v1 = w.queues.version();
        assert!(v1 > v0);
        w.at(1).tick();
        let v2 = w.queues.version();
        assert!(v2 > v1, "sent");
        w.tick();
        assert_eq!(w.queues.version(), v2, "nothing changed");
    }

    #[test]
    fn only_claude_sessions_have_a_look() {
        let mut t = Sessions::default();
        t.apply_hook(&json!({"hook_event_name": "SessionStart", "session_id": "c", "agent": "codex"}), 0);
        assert_eq!(look(t.get("c").unwrap(), true, 0), None);
        assert_eq!(claude_session(&json!({"session_id": "c", "agent": "codex"})), None);
        assert_eq!(claude_session(&json!({"session_id": "s"})), Some("s"));
    }
}
