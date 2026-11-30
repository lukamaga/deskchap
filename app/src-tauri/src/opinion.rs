//! Second opinion in the app: a snapshot when you send a prompt, a review when
//! the task finishes, the review window, and the findings sent back. Git runs
//! on one worker thread, so a task's second snapshot always follows its first;
//! each review and each question to Codex runs on a thread of its own.

use crate::compose::{self, Panel, Place};
use crate::review::{self, Finding, Report, View, Work};
use crate::reviewer::{self, Tool};
use crate::sessions::Agent;
use crate::settings::Mode;
use crate::snapshot::{self, Prepared};
use crate::{core, now_ms, refresh, texts, Core};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const WINDOW: &str = "review";
/// Findings scroll inside the panel once it is this tall.
const PANEL: Panel = Panel { width: 380.0, height: 150.0, max_height: 460.0 };

/// A job for the git worker.
enum Job {
    /// Your prompt arrived: the snapshot before the task.
    Before { id: String, round: u64, folder: PathBuf },
    /// The task finished: the snapshot after it, the diff, then a review.
    After { id: String, round: u64, folder: PathBuf },
}

static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();

/// Starts the git worker.
pub fn start(app: &AppHandle) {
    let (tx, rx) = channel::<Job>();
    if JOBS.set(Mutex::new(tx)).is_err() {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        for job in rx {
            if let Err(e) = work(&app, job) {
                eprintln!("deskchap: second opinion: {e}");
            }
        }
    });
}

/// Hands `job` to the git worker. False when there is no worker.
fn send(job: Job) -> bool {
    JOBS.get().is_some_and(|tx| tx.lock().unwrap_or_else(|e| e.into_inner()).send(job).is_ok())
}

/// A hook event was applied to the session table: starts or ends a round.
pub fn on_hook(c: &mut Core, hook: &Value, now: i64) {
    let (Some(event), Some(id)) = (hook["hook_event_name"].as_str(), hook["session_id"].as_str()) else { return };
    let agent = if hook["agent"].as_str() == Some("codex") { Agent::Codex } else { Agent::Claude };
    let mode = review::mode(&c.settings, agent);
    let Some(s) = c.sessions.get_mut(id).filter(|s| s.agent == agent) else { return };
    let (round, first) = match event {
        "UserPromptSubmit" => (review::on_prompt(&mut s.review, mode, now), true),
        "Stop" => (review::on_stop(&mut s.review), false),
        _ => return,
    };
    let (Some(round), Some(folder)) = (round, s.cwd.clone()) else { return };
    let (id, folder) = (id.to_string(), PathBuf::from(folder));
    if first {
        send(Job::Before { id, round, folder });
    } else if send(Job::After { id, round, folder }) {
        // A task queue waits for this (`queue::look`).
        s.review.preparing = s.review.preparing.saturating_add(1);
    }
}

fn work(app: &AppHandle, job: Job) -> Result<(), String> {
    match job {
        Job::Before { id, round, folder } => {
            // Not a git work tree: nothing to review, and nothing to say.
            let Some(top) = snapshot::work_tree(&folder) else { return Ok(()) };
            let tree = snapshot::snapshot(&top)?;
            let shared = core(app);
            let mut c = shared.lock();
            if let Some(s) = c.sessions.get_mut(&id).filter(|s| s.review.round == round) {
                s.review.before = Some(tree);
            }
            Ok(())
        }
        Job::After { id, round, folder } => {
            let done = after(app, &id, round, &folder);
            // Set up, or nothing to review: the session's task queue may go on.
            if let Some(s) = core(app).lock().sessions.get_mut(&id) {
                s.review.preparing = s.review.preparing.saturating_sub(1);
            }
            done
        }
    }
}

/// Compares the task's snapshots and asks or starts the review.
fn after(app: &AppHandle, id: &str, round: u64, folder: &Path) -> Result<(), String> {
    let before = {
        let shared = core(app);
        let mut c = shared.lock();
        c.sessions.get_mut(id).filter(|s| s.review.round == round).and_then(|s| s.review.before.take())
    };
    let Some(before) = before else { return Ok(()) };
    let top = snapshot::work_tree(folder).ok_or("the folder is no longer a git work tree")?;
    let after = snapshot::snapshot(&top)?;
    let Prepared::Review(diff) = snapshot::diff(&top, &before, &after)? else { return Ok(()) };
    let hash = review::hash(&top, &diff.text);
    let work = Work { top, diff, hash };
    let now = now_ms();
    let start = {
        let shared = core(app);
        let mut guard = shared.lock();
        let c = &mut *guard;
        let seen = c.reviews.seen(&work.hash);
        // A new task started meanwhile: this one is not asked about any more.
        let Some(s) = c.sessions.get_mut(id).filter(|s| s.review.round == round) else { return Ok(()) };
        let mode = if seen || s.review.view.running() { Mode::Off } else { review::mode(&c.settings, s.agent) };
        match mode {
            Mode::Off => None,
            Mode::Ask => {
                s.review.view = View::Asking { at: now, work };
                None
            }
            Mode::Auto => {
                s.review.view = View::Running { at: now };
                Some((s.agent, work))
            }
        }
    };
    if let Some((author, work)) = start {
        spawn_review(app, id.to_string(), author, work, round);
    }
    refresh(app);
    Ok(())
}

/// Runs the review of `round`'s change on a thread of its own.
fn spawn_review(app: &AppHandle, id: String, author: Agent, work: Work, round: u64) {
    let app = app.clone();
    std::thread::spawn(move || {
        let (home, effort) = {
            let shared = core(&app);
            let c = shared.lock();
            (c.home.clone(), c.settings.second_opinion.effort)
        };
        let tool = review::reviewer_of(author);
        let t = texts::get();
        let result = reviewer::find(tool, &home)
            .ok_or_else(|| (if tool == Tool::Codex { t.no_codex } else { t.no_claude }).to_string())
            .and_then(|program| {
                let prompt = review::instructions(&work.diff);
                reviewer::review(tool, &program, &work.top, effort, &prompt, review::SCHEMA)
            })
            .and_then(|raw| review::parse(tool, &raw))
            .map(|findings| Report { findings, partial: work.diff.partial });
        if let Err(e) = &result {
            eprintln!("deskchap: {} review: {e}", tool.name());
        }
        finish(&app, &id, author, &work, round, result);
    });
}

/// Shows the result. In Auto mode, critical and important findings go to a
/// Claude author at once, unless you started a new task meanwhile; the rest
/// wait in the review window.
fn finish(app: &AppHandle, id: &str, author: Agent, work: &Work, round: u64, mut result: Result<Report, String>) {
    let t = texts::get();
    let now = now_ms();
    let (store, sent) = {
        let shared = core(app);
        let mut guard = shared.lock();
        let c = &mut *guard;
        if result.is_ok() {
            c.reviews.record(&work.hash, &review::today());
        }
        let same_task = c.sessions.get(id).is_some_and(|s| s.review.round == round);
        let auto = same_task
            && author == Agent::Claude
            && review::mode(&c.settings, author) == Mode::Auto
            && c.outbox.alive(id, now);
        let mut sent = None;
        if let (Some(s), Ok(rep), true) = (c.sessions.get_mut(id), &mut result, auto) {
            let important = review::take_important(rep);
            if !important.is_empty() {
                let refs: Vec<&Finding> = important.iter().collect();
                sent = Some((review::message(review::reviewer_of(author), &refs, t), s.label()));
            }
        }
        if let Some(s) = c.sessions.get_mut(id) {
            let nothing_left = sent.is_some() && result.as_ref().is_ok_and(|r| r.findings.is_empty());
            s.review.view = if nothing_left { View::None } else { View::Done { at: now, result } };
        }
        if let Some((text, _)) = &sent {
            c.queue_own(id, text.clone(), now);
        }
        ((c.reviews.clone(), c.home.join(".deskchap/reviews.json")), sent.map(|(_, label)| label))
    };
    // Two reviews may end at once; they share the temporary file.
    static SAVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = lock(&SAVING);
    if let Err(e) = store.0.save(&store.1) {
        eprintln!("deskchap: cannot save {}: {e}", store.1.display());
    }
    match sent {
        Some(label) => compose::show_note(app, format!("{} \u{b7} {label}", t.sent)),
        None => refresh(app),
    }
}

/// The pet was clicked. Starts the review the bubble asks about, or opens the
/// findings. False when the click opens the session as usual.
pub fn click(app: &AppHandle) -> bool {
    enum Act {
        Start(String, Agent, Work, u64),
        Show(Doc),
    }
    let act = {
        let shared = core(app);
        let mut c = shared.lock();
        let Some(id) = c.sessions.ranked().first().filter(|s| s.category() == 3).map(|s| s.session_id.clone()) else {
            return false;
        };
        let Some(agent) = c.sessions.get(&id).map(|s| s.agent) else { return false };
        // Turned off since the question: nothing is sent, the click opens the session.
        let off = review::mode(&c.settings, agent) == Mode::Off;
        let Some(s) = c.sessions.get_mut(&id) else { return false };
        let act = match &s.review.view {
            View::Asking { .. } if off => {
                s.review.view = View::None;
                return false;
            }
            View::Asking { work, .. } => Act::Start(id.clone(), s.agent, work.clone(), s.review.round),
            View::Done { .. } => Act::Show(Doc::of(s)),
            _ => return false,
        };
        // Seen: the Done mark goes, the review stays.
        s.done_at = None;
        if let Act::Start(..) = act {
            s.review.view = View::Running { at: now_ms() };
        }
        act
    };
    match act {
        Act::Start(id, author, work, round) => {
            spawn_review(app, id, author, work, round);
            refresh(app);
        }
        Act::Show(doc) => {
            open_window(app, doc, true);
            refresh(app);
        }
    }
    true
}

/// What the review window shows: a session's findings, or Codex's answer.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Doc {
    /// The session, or empty for an answer.
    session: String,
    label: String,
    reviewer: &'static str,
    author: &'static str,
    /// The review's time, to match it on Send and Dismiss.
    at: i64,
    findings: Vec<Finding>,
    partial: bool,
    error: Option<String>,
    answer: Option<String>,
}

impl Doc {
    fn of(s: &crate::sessions::Session) -> Doc {
        let (at, result) = match &s.review.view {
            View::Done { at, result } => (*at, result.clone()),
            _ => (0, Ok(Report { findings: Vec::new(), partial: false })),
        };
        let (findings, partial, error) = match result {
            Ok(r) => (r.findings, r.partial, None),
            Err(e) => (Vec::new(), false, Some(e)),
        };
        let author = if s.agent == Agent::Codex { "Codex" } else { "Claude" };
        Doc {
            session: s.session_id.clone(),
            label: s.label(),
            reviewer: review::reviewer_of(s.agent).name(),
            author,
            at,
            findings,
            partial,
            error,
            answer: None,
        }
    }
}

static DOC: Mutex<Option<Doc>> = Mutex::new(None);
static PLACE: Mutex<Option<Place>> = Mutex::new(None);
/// The label of the session whose folder Codex is answering about.
static ASKING: Mutex<Option<String>> = Mutex::new(None);

fn lock<T>(m: &'static Mutex<T>) -> MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// While Codex answers a question: the session label for the bubble.
pub fn asking() -> Option<String> {
    lock(&ASKING).clone()
}

/// Opens the review window with `doc`, or shows it in the open one. Built off
/// the main thread, like the compose window.
fn open_window(app: &AppHandle, doc: Doc, focus: bool) {
    *lock(&DOC) = Some(doc);
    let app = app.clone();
    std::thread::spawn(move || {
        static OPENING: Mutex<()> = Mutex::new(());
        let _one_at_a_time = lock(&OPENING);
        let existing = app.get_webview_window(WINDOW);
        let place = compose::placement(&app, None, PANEL).map(|mut p| {
            if let (Some(_), Some(old)) = (&existing, *lock(&PLACE)) {
                p.height = old.height;
            }
            p
        });
        *lock(&PLACE) = place;
        let w = match existing.clone() {
            Some(w) => w,
            None => match build(&app, place, focus) {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("deskchap: cannot open the review window: {e}");
                    *lock(&PLACE) = None;
                    return;
                }
            },
        };
        if let Some(p) = &place {
            compose::apply(&w, p);
        }
        let _ = w.show();
        #[cfg(windows)]
        let _ = w.set_skip_taskbar(true);
        if focus {
            let _ = w.set_focus();
        }
        if existing.is_some() {
            let _ = app.emit_to(WINDOW, "review-open", ());
        }
    });
}

fn build(app: &AppHandle, place: Option<Place>, focus: bool) -> tauri::Result<WebviewWindow> {
    let builder = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("review.html".into()))
        .title("Second opinion")
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(focus);
    let builder = match place {
        Some(p) => {
            let (at, size) = compose::frame(&p);
            builder.inner_size(size.width, size.height).position(at.x / p.scale, at.y / p.scale)
        }
        None => builder.inner_size(PANEL.width + 16.0, PANEL.height + 16.0).center(),
    };
    let w = builder.build()?;
    w.on_window_event(|e| {
        if let WindowEvent::Destroyed = e {
            *lock(&PLACE) = None;
            *lock(&DOC) = None;
        }
    });
    Ok(w)
}

/// Asks Codex `question`, read-only, in the folder of the top-ranked session.
/// The answer opens in the review window.
pub fn ask(app: &AppHandle, question: String) -> Result<(), String> {
    let t = texts::get();
    let (home, effort, folder, label) = {
        let shared = core(app);
        let c = shared.lock();
        let top = c.sessions.ranked().first().and_then(|s| Some((s.cwd.clone()?, s.label())));
        let (folder, label) = top.ok_or(t.no_folder)?;
        (c.home.clone(), c.settings.second_opinion.effort, PathBuf::from(folder), label)
    };
    let program = reviewer::find(Tool::Codex, &home).ok_or(t.no_codex)?;
    {
        let mut asking = lock(&ASKING);
        if asking.is_some() {
            return Err(t.still_asking.into());
        }
        *asking = Some(label.clone());
    }
    let a = app.clone();
    std::thread::spawn(move || {
        let result = reviewer::ask(&program, &folder, effort, &question);
        *lock(&ASKING) = None;
        let (answer, error) = match result {
            Ok(answer) => (Some(answer), None),
            Err(e) => (None, Some(e)),
        };
        let doc = Doc {
            session: String::new(),
            label,
            reviewer: "Codex",
            author: "",
            at: 0,
            findings: Vec::new(),
            partial: false,
            error,
            answer,
        };
        open_window(&a, doc, false);
        refresh(&a);
    });
    refresh(app);
    Ok(())
}

/// Clears the session's findings when they are the ones in `doc`.
fn clear(app: &AppHandle, doc: &Doc) {
    if let Some(s) = core(app).lock().sessions.get_mut(&doc.session) {
        if s.review.view.at() == Some(doc.at) && matches!(s.review.view, View::Done { .. }) {
            s.review.view = View::None;
        }
    }
    *lock(&DOC) = None;
    refresh(app);
}

/// What the review window shows, and whether it is above the pet.
#[tauri::command]
pub fn review_get() -> Value {
    let above = lock(&PLACE).is_some_and(|p| p.above);
    match &*lock(&DOC) {
        Some(doc) => json!({"doc": doc, "above": above}),
        None => Value::Null,
    }
}

/// Fits the window to the panel, `height` logical pixels.
#[tauri::command]
pub fn review_fit(window: WebviewWindow, height: f64) {
    if window.label() != WINDOW || !height.is_finite() || height <= 0.0 {
        return;
    }
    let place = lock(&PLACE).as_mut().map(|p| {
        p.height = height;
        *p
    });
    if let Some(p) = place {
        compose::apply(&window, &p);
    }
}

/// Sends the findings, all or only critical and important, to the author as
/// one prompt. A Codex author gets them on the clipboard and its thread opens.
#[tauri::command]
pub async fn review_send(app: AppHandle, important: bool) -> Result<(), String> {
    let doc = lock(&DOC).clone().filter(|d| !d.session.is_empty()).ok_or("Nothing to send")?;
    let chosen: Vec<&Finding> = doc.findings.iter().filter(|f| !important || f.important()).collect();
    if chosen.is_empty() {
        return Err("Nothing to send".into());
    }
    let reviewer = if doc.reviewer == "Claude" { Tool::Claude } else { Tool::Codex };
    let text = review::message(reviewer, &chosen, texts::get());
    compose::deliver(&app, &doc.session, text, true)?;
    clear(&app, &doc);
    Ok(())
}

/// Forgets the findings in the window.
#[tauri::command]
pub fn review_dismiss(app: AppHandle) {
    if let Some(doc) = lock(&DOC).clone() {
        clear(&app, &doc);
    }
}

/// Copies Codex's answer.
#[tauri::command]
pub fn review_copy() -> Result<(), String> {
    let answer = lock(&DOC).as_ref().and_then(|d| d.answer.clone()).ok_or("Nothing to copy")?;
    compose::copy(&answer)
}
