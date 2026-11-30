//! Deskchap: a desktop pet for Claude Code.
//!
//! Threads: the HTTP server, the registry reader (1 s), the visibility check (2 s),
//! the cursor poll (40 ms near the pet, else 100 ms) and the second opinion's git
//! worker and reviews. They share `Core` behind one mutex.
//! Rule: never call a Tauri window or menu API while holding that mutex, because
//! those calls may wait for the main thread, which may be waiting for the mutex.
//! Changes to the tray menu, the `pet-state` event and show/hide run on the main
//! thread and read the latest state there, so they are applied in order.

mod codex;
mod compose;
mod cursor;
mod dialog;
mod dictation;
mod drag;
mod focus;
mod geometry;
mod menu;
mod opinion;
mod outbox;
mod pets;
mod proc;
mod queue;
mod quick;
mod review;
mod reviewer;
mod server;
mod sessions;
mod settings;
mod snapshot;
mod texts;
mod visibility;
mod watchdog;

use geometry::{Rect, BAR_SPACE, BUBBLE_SPACE};
use serde_json::{json, Value};
use settings::Settings;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tauri::tray::TrayIconBuilder;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_autostart::ManagerExt;

const PET_WINDOW: &str = "pet";
const SIZE_WINDOW: &str = "size";
const TRAY_ID: &str = "deskchap";

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Shared app state.
struct Core {
    home: PathBuf,
    sessions: sessions::Sessions,
    settings: Settings,
    settings_path: PathBuf,
    pet_roots: Vec<(PathBuf, &'static str)>,
    pets: Vec<pets::PetInfo>,
    pet_errors: Vec<String>,
    pet: Option<pets::PetInfo>,
    pet_state: sessions::PetState,
    hidden_for_now: bool,
    claude_running: bool,
    visible: bool,
    hit_rects: Vec<Rect>,
    moves: geometry::MoveTracker,
    tray_model: menu::MenuModel,
    reduced_motion: bool,
    /// Set when the window moved or changed scale, so the cursor poll reads its
    /// position again.
    window_moved: bool,
    /// Messages from the compose window for the plugin's mod.
    outbox: outbox::Outbox,
    /// A short bubble such as "Sent · label" and when it ends (ms since epoch).
    note: Option<(String, i64)>,
    /// Diffs already reviewed and today's count (`~/.deskchap/reviews.json`).
    reviews: review::Store,
    /// Task queues from the compose window, per session.
    queues: queue::Queues,
    /// The work area as the pet window sees it, last sent to the page.
    edges: Option<geometry::Edges>,
    /// The queues' version the compose window last heard of.
    queue_seen: u64,
}

impl Core {
    /// Queues a prompt of the app's own for a session: the continue prompt or
    /// review findings. It starts no new review round when it arrives.
    fn queue_own(&mut self, id: &str, text: String, now: i64) {
        self.outbox.push(id, text, now);
        if let Some(s) = self.sessions.get_mut(id) {
            s.review.own_at = Some(now);
        }
    }

    /// Shows `text` in the bubble for a moment, like `compose::show_note`, from
    /// code that holds the lock. The next refresh after it ends takes it away.
    fn note(&mut self, text: String, now: i64) {
        self.note = Some((text, now + compose::NOTE_MS));
    }

    /// A hook event for a Claude session with a queue: your own prompt pauses
    /// it, a `Stop` lets the next task go. `own` says the prompt is one the app
    /// queued itself, checked before the event was applied.
    fn queue_hook(&mut self, id: &str, event: &str, own: bool, now: i64) {
        match event {
            "UserPromptSubmit" => {
                if self.queues.on_prompt(id, own, now).is_some() {
                    let label = self.sessions.get(id).map(|s| s.label()).unwrap_or_default();
                    self.note(format!("{} \u{b7} {label}", texts::get().queue_paused), now);
                }
            }
            // The queue goes on and its bubble says so: no Done in between.
            "Stop" if self.queues.on_stop(id, now) => {
                if let Some(s) = self.sessions.get_mut(id) {
                    s.done_at = None;
                }
            }
            "SessionEnd" => self.queues.forget(id),
            _ => {}
        }
    }

    /// The bubble of the first queue in click order, when the pet is busy or
    /// idle: a queue that goes on first, then, when `paused_too`, a paused one.
    fn queue_bubble(&self, paused_too: bool) -> Option<String> {
        use queue::Progress;
        let t = texts::get();
        let ranked = self.sessions.ranked();
        let find = |paused: bool| {
            ranked.iter().find_map(|s| {
                let p = self.queues.progress(&s.session_id)?;
                ((p == Progress::Paused) == paused).then(|| (p, s.label()))
            })
        };
        let (p, label) = find(false).or_else(|| find(true).filter(|_| paused_too))?;
        let head = match p {
            Progress::Task { n, total } => format!("{} {n}/{total}", t.queue),
            Progress::Queued(n) => format!("{n} {}", t.queued),
            Progress::Paused => t.queue_paused.to_string(),
        };
        Some(format!("{head} \u{b7} {label}"))
    }

    fn menu_model(&self) -> menu::MenuModel {
        let t = texts::get();
        let mut ranked = self.sessions.ranked();
        // Category, then label: a stable order that does not jump on every update.
        ranked.sort_by_key(|s| (s.category(), s.label()));
        let sessions = ranked
            .iter()
            .map(|s| (s.session_id.clone(), format!("{} \u{b7} {}", s.label(), s.status_word(t))))
            .collect();
        menu::MenuModel {
            sessions,
            pets: self.pets.iter().map(|p| (p.id.clone(), p.display_name.clone())).collect(),
            pet: self.pet.as_ref().map(|p| p.id.clone()),
            size: self.settings.size,
            show: self.settings.show.clone(),
            launch_at_login: self.settings.launch_at_login,
            hidden: self.hidden_for_now,
            watchdog: self.settings.watchdog.clone(),
            second_opinion: self.settings.second_opinion.clone(),
            reviews_today: self.reviews.today(&review::today()),
        }
    }

    fn state_json(&self) -> Value {
        let sessions: Vec<Value> = self
            .sessions
            .ranked()
            .iter()
            .map(|s| {
                json!({
                    "sessionId": s.session_id,
                    "agent": s.agent,
                    "label": s.label(),
                    "status": s.status(),
                    "done": s.done_at.is_some(),
                    "failed": s.failed_at.is_some(),
                    "error": s.error,
                    "stuck": s.watch.stuck,
                    "entrypoint": s.entrypoint,
                    "pid": s.pid,
                    "inRegistry": s.in_registry,
                    "updatedAt": s.updated_at,
                    "review": s.review.view.json(),
                    "snapshot": s.review.before.is_some(),
                })
            })
            .collect();
        json!({
            "pet": self.pet_state,
            "petId": self.pet.as_ref().map(|p| &p.id),
            "sessions": sessions,
            "claudeRunning": self.claude_running,
            "visible": self.visible,
            "hiddenForNow": self.hidden_for_now,
            "hitRects": self.hit_rects,
            "settings": self.settings,
            "reviewsToday": self.reviews.today(&review::today()),
        })
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Core>>);

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Core> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn core(app: &AppHandle) -> Shared {
    app.state::<Shared>().inner().clone()
}

/// Recomputes the pet state, runs the watchdog, pushes changes to the frontend
/// and the tray, and applies the visibility rule.
fn refresh(app: &AppHandle) {
    let shared = core(app);
    let (state_changed, tray_changed, wave, queue_changed) = {
        let mut guard = shared.lock();
        let c = &mut *guard;
        let now = now_ms();
        let t = texts::get();
        c.sessions.expire(now);
        let cfg = watchdog::Config::from_settings(&c.settings);
        let outbox = &c.outbox;
        let events = watchdog::tick(c.sessions.iter_mut(), now, &cfg, |id| outbox.alive(id, now));
        let mut wave = false;
        for e in events {
            match e {
                watchdog::Event::Remind(_) => wave = true,
                watchdog::Event::Continue(id) => c.queue_own(&id, t.continue_prompt.to_string(), now),
            }
        }
        // The task queues, after the watchdog: a continue prompt it just queued holds them.
        let auto_continue = c.settings.watchdog.auto_continue;
        let sessions = &c.sessions;
        let look = |id: &str| sessions.get(id).and_then(|s| queue::look(s, auto_continue, now));
        for (id, why) in c.queues.tick(now, &mut c.outbox, look) {
            // Waiting and failed have bubbles of their own.
            if !why.shown_anyway() {
                let label = c.sessions.get(&id).map(|s| s.label()).unwrap_or_default();
                c.note(format!("{} \u{b7} {label}", t.queue_paused), now);
            }
        }
        let mut st = c.sessions.aggregate(t, now);
        if c.note.as_ref().is_some_and(|(_, until)| now >= *until) {
            c.note = None;
        }
        if let Some((text, _)) = &c.note {
            st.bubble = Some(text.clone());
        }
        // While Codex answers a question from the compose window.
        if let (None, Some(label)) = (&st.bubble, opinion::asking()) {
            st.bubble = Some(format!("{} \u{b7} {label}", t.asking_codex));
        }
        if st.bubble.is_none() && matches!(st.state, "running" | "idle") {
            st.bubble = c.queue_bubble(st.state == "idle");
        }
        if st.state != c.pet_state.state {
            // "Hide for now" lasts until the next state change.
            c.hidden_for_now = false;
        }
        let state_changed = st != c.pet_state;
        c.pet_state = st;
        let model = c.menu_model();
        let tray_changed = model != c.tray_model;
        if tray_changed {
            c.tray_model = model;
        }
        let queue_changed = c.queues.version() != c.queue_seen;
        c.queue_seen = c.queues.version();
        (state_changed, tray_changed, wave, queue_changed)
    };
    if queue_changed {
        let _ = app.emit_to(compose::WINDOW, "queue-changed", ());
    }
    // The waiting reminder.
    if wave {
        let _ = app.emit("oneshot", sessions::OneShot::Waving.row());
    }
    if state_changed || tray_changed {
        let a = app.clone();
        let _ = app.run_on_main_thread(move || apply_ui(&a, state_changed, tray_changed));
    }
    apply_visibility(app);
}

/// Main thread only. Sends the current pet state and sets the current tray menu.
fn apply_ui(app: &AppHandle, state: bool, tray: bool) {
    let (st, model) = {
        let shared = core(app);
        let c = shared.lock();
        (state.then(|| c.pet_state.clone()), tray.then(|| c.tray_model.clone()))
    };
    if let Some(st) = st {
        let _ = app.emit("pet-state", &st);
    }
    if let Some(m) = model {
        if let (Some(tray), Ok(menu)) = (app.tray_by_id(TRAY_ID), menu::build(app, &m, texts::get())) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

fn apply_visibility(app: &AppHandle) {
    let changed = {
        let shared = core(app);
        let mut c = shared.lock();
        let want = visibility::should_show(&c.settings.show, c.claude_running, c.hidden_for_now, c.pet.is_some());
        let changed = want != c.visible;
        c.visible = want;
        changed
    };
    if changed {
        let a = app.clone();
        let _ = app.run_on_main_thread(move || {
            let want = core(&a).lock().visible;
            let Some(w) = a.get_webview_window(PET_WINDOW) else { return };
            if want {
                let _ = w.show();
                // Windows gives a shown top-level window a taskbar button again.
                #[cfg(windows)]
                let _ = w.set_skip_taskbar(true);
            } else {
                let _ = w.hide();
            }
            // The page stops its animation while the window is hidden.
            let _ = a.emit_to(PET_WINDOW, "pet-visible", want);
        });
    }
}

/// Finds pets again and switches the pet when the selection changed.
fn rescan_pets(app: &AppHandle) {
    let shared = core(app);
    let roots = shared.lock().pet_roots.clone();
    let (mut found, errors) = pets::discover(&roots);
    pets::add_builtin(&mut found);
    let changed = {
        let mut c = shared.lock();
        if errors != c.pet_errors {
            for e in &errors {
                eprintln!("deskchap: skipping pet {e}");
            }
            c.pet_errors = errors;
        }
        c.pets = found;
        let selected = pets::select(&c.pets, &c.settings.pet).cloned();
        let changed = selected != c.pet;
        c.pet = selected;
        changed
    };
    if changed {
        let _ = app.emit("pet-changed", ());
    }
}

/// Changes settings, saves them and applies what changed.
fn update_settings(app: &AppHandle, f: impl FnOnce(&mut Settings)) {
    let shared = core(app);
    let (before, after) = {
        let mut c = shared.lock();
        let before = c.settings.clone();
        f(&mut c.settings);
        (before, c.settings.clone())
    };
    if before == after {
        return;
    }
    save_settings(&shared);
    if before.pet != after.pet {
        let changed = {
            let mut c = shared.lock();
            let selected = pets::select(&c.pets, &c.settings.pet).cloned();
            let changed = selected != c.pet;
            c.pet = selected;
            changed
        };
        if changed {
            let _ = app.emit("pet-changed", ());
        }
    }
    if before.size != after.size {
        resize_window(app, before.size, after.size);
        // Only the size: the frontend rescales without loading the sprite sheet again.
        let _ = app.emit("size-changed", after.size);
    }
    refresh(app);
}

/// Saves the current settings. One save at a time, and each writes the latest
/// values, so two threads saving together cannot leave the older ones on disk.
fn save_settings(shared: &Shared) {
    static SAVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    let (path, latest) = {
        let c = shared.lock();
        (c.settings_path.clone(), c.settings.clone())
    };
    if let Err(e) = settings::save(&path, &latest) {
        eprintln!("deskchap: cannot save settings: {e}");
    }
}

/// Resizes the window and keeps the pet centre where it was.
fn resize_window(app: &AppHandle, old: u32, new: u32) {
    let Some(w) = app.get_webview_window(PET_WINDOW) else { return };
    let (Ok(sf), Ok(pos)) = (w.scale_factor(), w.outer_position()) else { return };
    let (ox, oy) = geometry::center_offset(old);
    let (cx, cy) = (pos.x as f64 + ox * sf, pos.y as f64 + oy * sf);
    let (nw, nh) = geometry::window_size(new);
    let (nx, ny) = geometry::center_offset(new);
    core(app).lock().moves.programmatic(Instant::now());
    let _ = w.set_size(LogicalSize::new(nw, nh));
    let _ = w.set_position(PhysicalPosition::new((cx - nx * sf).round() as i32, (cy - ny * sf).round() as i32));
}

/// Restores the saved position, or the bottom-right corner when it is off every display.
fn place_window(app: &AppHandle) {
    let Some(w) = app.get_webview_window(PET_WINDOW) else { return };
    let monitors = app.available_monitors().unwrap_or_default();
    let Some(primary) = app.primary_monitor().ok().flatten().or_else(|| monitors.first().cloned()) else { return };
    let rect = |p: &PhysicalPosition<i32>, s: &tauri::PhysicalSize<u32>| Rect {
        x: p.x as f64,
        y: p.y as f64,
        w: s.width as f64,
        h: s.height as f64,
    };
    let rects: Vec<Rect> = monitors.iter().map(|m| rect(m.position(), m.size())).collect();
    let work = rect(&primary.work_area().position, &primary.work_area().size);
    let (size, saved) = {
        let shared = core(app);
        let c = shared.lock();
        (c.settings.size, c.settings.position.map(|p| (p.x as f64, p.y as f64)))
    };
    let (cx, cy) = geometry::restore_center(saved, &rects, work, size, primary.scale_factor());
    let monitor = monitors.iter().zip(&rects).find(|(_, r)| r.contains(cx, cy)).map_or(&primary, |(m, _)| m);
    let scale = monitor.scale_factor();
    let (cx, cy) =
        geometry::lift_into((cx, cy), rect(&monitor.work_area().position, &monitor.work_area().size), size, scale);
    let (ox, oy) = geometry::center_offset(size);
    core(app).lock().moves.programmatic(Instant::now());
    let _ = w.set_position(PhysicalPosition::new((cx - ox * scale).round() as i32, (cy - oy * scale).round() as i32));
}

fn save_position(app: &AppHandle) {
    let Some(w) = app.get_webview_window(PET_WINDOW) else { return };
    let (Ok(sf), Ok(pos)) = (w.scale_factor(), w.outer_position()) else { return };
    let size = core(app).lock().settings.size;
    let (ox, oy) = geometry::center_offset(size);
    let p =
        settings::Position { x: (pos.x as f64 + ox * sf).round() as i32, y: (pos.y as f64 + oy * sf).round() as i32 };
    update_settings(app, |s| s.position = Some(p));
}

/// Opens a session (the top-ranked one when `id` is `None`) and marks it seen.
/// When the top-ranked one stopped on a server error and its mod is alive, it
/// gets the continue prompt instead.
fn open_session(app: &AppHandle, id: Option<String>) {
    let t = texts::get();
    let (route, seen, resumed) = {
        let shared = core(app);
        let mut guard = shared.lock();
        let c = &mut *guard;
        let now = now_ms();
        let s = match &id {
            Some(id) => c.sessions.get(id),
            None => c.sessions.ranked().first().copied(),
        };
        let resume = id.is_none()
            && s.is_some_and(|s| s.category() == 2 && s.server_error() && c.outbox.alive(&s.session_id, now));
        let label = s.map(|s| s.label()).unwrap_or_default();
        let (route, seen) = (focus::route(s), s.map(|s| s.session_id.clone()));
        if let Some(sid) = seen.as_deref().filter(|_| resume) {
            c.queue_own(sid, t.continue_prompt.to_string(), now);
            c.sessions.mark_seen(sid);
        }
        (route, seen, resume.then_some(label))
    };
    if let Some(label) = resumed {
        compose::show_note(app, format!("{} \u{b7} {label}", t.sent));
        return;
    }
    if let Err(e) = focus::open(&route) {
        eprintln!("deskchap: cannot open {route:?}: {e}");
    }
    if let Some(id) = seen {
        core(app).lock().sessions.mark_seen(&id);
    }
    refresh(app);
}

fn spawn_open(app: &AppHandle, id: Option<String>) {
    let app = app.clone();
    std::thread::spawn(move || open_session(&app, id));
}

fn toggle_login(app: &AppHandle) {
    let enable = !core(app).lock().settings.launch_at_login;
    let auto = app.autolaunch();
    let result = if enable { auto.enable() } else { auto.disable() };
    match result {
        Ok(()) => update_settings(app, |s| s.launch_at_login = enable),
        Err(e) => eprintln!("deskchap: launch at login: {e}"),
    }
}

/// Turns Codex watching off, or on after the user agrees, and shows errors.
/// Runs on a thread of its own: the dialogs wait for an answer.
fn toggle_codex(app: &AppHandle) {
    static BUSY: Mutex<()> = Mutex::new(());
    let Ok(_one_at_a_time) = BUSY.try_lock() else { return };
    let t = texts::get();
    let (home, on) = {
        let shared = core(app);
        let c = shared.lock();
        (c.home.clone(), c.settings.watchdog.watch_codex)
    };
    if on {
        match codex::disable(&home) {
            Ok(()) => {
                core(app).lock().sessions.forget_agent(sessions::Agent::Codex);
                update_settings(app, |s| s.watchdog.watch_codex = false);
            }
            Err(e) => dialog::error(t.codex_failed, &e),
        }
    } else if dialog::confirm(t.codex_title, t.codex_confirm, t.codex_turn_on, t.cancel) {
        match codex::enable(&home) {
            Ok(done) => {
                update_settings(app, |s| s.watchdog.watch_codex = true);
                if done.needs_trust {
                    let mut text = format!("{} {}.\n\n{}", t.codex_added, done.hooks_file.display(), t.codex_trust);
                    if let Some(b) = &done.backup {
                        text.push_str(&format!("\n\n{} {}.", t.codex_backup, b.display()));
                    }
                    dialog::info(t.codex_title, &text);
                }
            }
            Err(e) => dialog::error(t.codex_failed, &e),
        }
    }
    rebuild_tray(app);
}

/// Sets who reviews `author`'s work. The first time a direction is turned on,
/// a dialog says what is sent where; it is turned on only after the user agrees.
/// Runs on a thread of its own: the dialog waits for an answer.
fn set_review(app: &AppHandle, author: sessions::Agent, mode: settings::Mode) {
    static BUSY: Mutex<()> = Mutex::new(());
    let Ok(_one_at_a_time) = BUSY.try_lock() else { return };
    let t = texts::get();
    let codex = author == sessions::Agent::Claude;
    let confirmed = {
        let shared = core(app);
        let c = shared.lock();
        let so = &c.settings.second_opinion;
        if codex {
            so.codex_confirmed
        } else {
            so.claude_confirmed
        }
    };
    let text = if codex { t.opinion_codex_confirm } else { t.opinion_claude_confirm };
    if mode == settings::Mode::Off || confirmed || dialog::confirm(t.opinion_title, text, t.codex_turn_on, t.cancel) {
        update_settings(app, |s| {
            let so = &mut s.second_opinion;
            if codex {
                so.codex_confirmed |= mode != settings::Mode::Off;
                so.codex_reviews_claude = mode;
            } else {
                so.claude_confirmed |= mode != settings::Mode::Off;
                so.claude_reviews_codex = mode;
            }
        });
    }
    rebuild_tray(app);
}

/// The menu toggles a check mark itself when it is clicked, even when the
/// setting does not change. Rebuilding the tray menu puts the marks right again.
fn rebuild_tray(app: &AppHandle) {
    core(app).lock().tray_model = Default::default();
    refresh(app);
}

fn on_menu(app: &AppHandle, id: &str) {
    use menu::Action;
    match menu::parse_id(id) {
        Some(Action::OpenTop) => spawn_open(app, None),
        Some(Action::OpenSession(id)) => spawn_open(app, Some(id)),
        Some(Action::Pet(id)) => {
            update_settings(app, |s| s.pet = id);
            rebuild_tray(app);
        }
        Some(Action::Size(n)) => {
            update_settings(app, |s| s.size = n.clamp(settings::MIN_SIZE, settings::MAX_SIZE));
            rebuild_tray(app);
        }
        Some(Action::CustomSize) => {
            // Built off the main thread: creating a window inside a menu handler can
            // deadlock on Windows.
            let a = app.clone();
            std::thread::spawn(move || open_size_window(&a));
            rebuild_tray(app);
        }
        Some(Action::Show(v)) if settings::valid_show(&v) => {
            update_settings(app, |s| s.show = v);
            rebuild_tray(app);
        }
        Some(Action::ToggleLogin) => {
            toggle_login(app);
            rebuild_tray(app);
        }
        Some(Action::Stuck(n)) => {
            update_settings(app, |s| s.watchdog.stuck_minutes = n);
            rebuild_tray(app);
        }
        Some(Action::ToggleAutoContinue) => {
            update_settings(app, |s| s.watchdog.auto_continue = !s.watchdog.auto_continue);
            rebuild_tray(app);
        }
        Some(Action::ToggleRemind) => {
            update_settings(app, |s| s.watchdog.remind_waiting = !s.watchdog.remind_waiting);
            rebuild_tray(app);
        }
        Some(Action::ToggleCodex) => {
            let a = app.clone();
            std::thread::spawn(move || toggle_codex(&a));
            rebuild_tray(app);
        }
        Some(Action::ReviewCodex(mode)) => {
            let a = app.clone();
            std::thread::spawn(move || set_review(&a, sessions::Agent::Claude, mode));
            rebuild_tray(app);
        }
        Some(Action::ReviewClaude(mode)) => {
            let a = app.clone();
            std::thread::spawn(move || set_review(&a, sessions::Agent::Codex, mode));
            rebuild_tray(app);
        }
        Some(Action::ReviewEffort(e)) => {
            update_settings(app, |s| s.second_opinion.effort = e);
            rebuild_tray(app);
        }
        Some(Action::Hide) => {
            core(app).lock().hidden_for_now = true;
            refresh(app);
        }
        Some(Action::ShowPet) => {
            core(app).lock().hidden_for_now = false;
            refresh(app);
        }
        Some(Action::Quit) => app.exit(0),
        _ => {}
    }
}

/// macOS keeps "Reduce motion" in the universal access defaults. The webview's
/// `prefers-reduced-motion` usually reflects it too; this is a second source.
fn system_reduced_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("defaults")
            .args(["read", "com.apple.universalaccess", "reduceMotion"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// `$CLAUDE_CONFIG_DIR/sessions` or `~/.claude/sessions`.
fn registry_dir(home: &Path) -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"))
        .join("sessions")
}

fn registry_loop(app: AppHandle, dir: PathBuf) {
    let mut sys = System::new();
    let mut reader = sessions::RegistryReader::default();
    let mut tick: u64 = 0;
    #[cfg(target_os = "macos")]
    let me = focus::own_uid();
    loop {
        let (ignored, entries): (Vec<_>, Vec<_>) = reader.read(&dir).into_iter().partition(|e| e.ignored);
        let pids: Vec<Pid> = entries.iter().filter_map(|e| e.pid).map(Pid::from_u32).collect();
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, ProcessRefreshKind::nothing());
        let live = entries
            .into_iter()
            .filter(|e| {
                e.pid.and_then(|p| sys.process(Pid::from_u32(p))).is_some_and(|proc_| {
                    // A pid that now belongs to another user is a dead session whose
                    // file was left behind. macOS hides those processes' details.
                    #[cfg(target_os = "macos")]
                    if me.is_some() && proc_.user_id() != me.as_ref() {
                        return false;
                    }
                    sessions::pid_matches(Some(proc_.start_time()), e.started_at)
                })
            })
            .collect();
        {
            let shared = core(&app);
            let mut c = shared.lock();
            c.sessions.set_ignored(ignored.into_iter().map(|e| e.session_id).collect());
            c.sessions.apply_registry(live, now_ms());
        }
        if tick.is_multiple_of(15) {
            rescan_pets(&app);
        }
        refresh(&app);
        tick += 1;
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn visibility_loop(app: AppHandle) {
    let mut watch = visibility::ClaudeWatch::default();
    let mut tick: u64 = 0;
    loop {
        // The process check decides the show rule only for "with-claude" without
        // a live registry session; then a Claude that starts is found at once.
        let eager = {
            let shared = core(&app);
            let c = shared.lock();
            c.settings.show != settings::SHOW_ALWAYS && !c.sessions.any_in_registry()
        };
        let running = watch.running(Instant::now(), eager);
        let reduced = tick.is_multiple_of(15).then(system_reduced_motion);
        let reduced_changed = {
            let shared = core(&app);
            let mut c = shared.lock();
            // A CLI installed with npm runs as `node`; the registry still lists it.
            c.claude_running = running || c.sessions.any_in_registry();
            match reduced {
                Some(r) if r != c.reduced_motion => {
                    c.reduced_motion = r;
                    Some(r)
                }
                _ => None,
            }
        };
        if let Some(r) = reduced_changed {
            let _ = app.emit("reduced-motion", r);
        }
        apply_visibility(&app);
        tick += 1;
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Click-through, look-direction cursor data and the end of drags. Polls fast
/// near the pet, during a drag and while the compose window is open, else slowly
/// (`cursor.rs`). A poll calls the main thread only when something changed.
/// `w` is the pet window, passed in once: looking a window up clones an event
/// loop proxy, which on macOS adds a source to the main run loop.
fn cursor_loop(app: AppHandle, w: WebviewWindow) {
    let mut ignoring: Option<bool> = None;
    let mut last_cursor_emit = Instant::now();
    let mut last_cursor = (f64::NAN, f64::NAN);
    // The cursor over the hit rects, for the bar under the pet.
    let mut last_hover: Option<(f64, f64)> = None;
    // Window position and scale, and when they were read. Read again after the
    // window moved or changed scale, and every 2 s.
    let mut geom: Option<(PhysicalPosition<i32>, f64, Instant)> = None;
    // Where the work-area edges were last worked out for, so the hover pill
    // stays on screen. Not during a drag: the pill is hidden then.
    let mut edges_at: Option<(PhysicalPosition<i32>, f64)> = None;
    let mut wait = cursor::SLOW;
    loop {
        std::thread::sleep(wait);
        wait = cursor::SLOW;
        let now = Instant::now();
        let (visible, rects, look, dragging, drag_ended, moved, size) = {
            let shared = core(&app);
            let mut c = shared.lock();
            let ended = c.moves.take_ended(now);
            // Look directions only matter while the pet is idle.
            let look = c.pet.as_ref().is_some_and(|p| p.version == 2) && c.pet_state.state == "idle";
            let moved = std::mem::take(&mut c.window_moved);
            (c.visible, c.hit_rects.clone(), look, c.moves.dragging(now), ended, moved, c.settings.size)
        };
        if drag_ended {
            let _ = app.emit("drag-end", ());
            save_position(&app);
            // Where it was dropped: read the position again now.
            geom = None;
        }
        if !visible {
            ignoring = None;
            geom = None;
            edges_at = None;
            if last_hover.take().is_some() {
                let _ = app.emit_to(PET_WINDOW, "hover", Value::Null);
            }
            continue;
        }
        if moved || geom.is_none_or(|(_, _, at)| now.duration_since(at) >= Duration::from_secs(2)) {
            let (Ok(pos), Ok(sf)) = (w.outer_position(), w.scale_factor()) else { continue };
            geom = Some((pos, sf, now));
        }
        let Some((pos, sf, _)) = geom else { continue };
        if !dragging && edges_at != Some((pos, sf)) {
            edges_at = Some((pos, sf));
            if let Ok(Some(m)) = w.current_monitor() {
                let (wp, ws) = (m.work_area().position, m.work_area().size);
                let work = Rect { x: wp.x as f64, y: wp.y as f64, w: ws.width as f64, h: ws.height as f64 };
                let e = geometry::edges((pos.x as f64, pos.y as f64), sf, work);
                let changed = core(&app).lock().edges.replace(e) != Some(e);
                if changed {
                    let _ = app.emit_to(PET_WINDOW, "edges", e);
                }
            }
        }
        let Some((cx, cy)) = cursor::logical(&app, sf) else { continue };
        // Window-relative logical pixels, like the hit rects.
        let x = cx - pos.x as f64 / sf;
        let y = cy - pos.y as f64 / sf;
        if dragging || compose::is_open() || cursor::near(x, y, geometry::window_size(size)) {
            wait = cursor::FAST;
        }
        let over = geometry::hit(&rects, x, y);
        // Never switch to click-through in the middle of a drag.
        let inside = dragging || over;
        if ignoring != Some(!inside) {
            let _ = w.set_ignore_cursor_events(!inside);
            ignoring = Some(!inside);
        }
        // The webview may not see the mouse in a window that is not focused, so
        // the bar follows the cursor from here.
        let hover = (over && !dragging).then_some((x, y));
        if hover != last_hover {
            last_hover = hover;
            let _ = app.emit_to(PET_WINDOW, "hover", hover.map(|(x, y)| json!({"x": x, "y": y})));
        }
        if look && now.duration_since(last_cursor_emit) >= Duration::from_millis(100) && (x, y) != last_cursor {
            last_cursor_emit = now;
            last_cursor = (x, y);
            let _ = app.emit("cursor", json!({"x": x, "y": y}));
        }
    }
}

/// The HTTP server talks to the app through this.
struct HttpBackend(AppHandle);

impl server::Backend for HttpBackend {
    fn hook(&self, event: Value) {
        let shot = {
            let shared = core(&self.0);
            let mut guard = shared.lock();
            let c = &mut *guard;
            let now = now_ms();
            // Before the event is applied, which forgets that the app queued a prompt.
            let queued = queue::claude_session(&event).map(|id| {
                let own = c.sessions.get(id).is_some_and(|s| queue::own_prompt_due(s, now));
                (id.to_string(), own)
            });
            let shot = c.sessions.apply_hook(&event, now);
            opinion::on_hook(c, &event, now);
            if let (Some((id, own)), Some(name)) = (queued, event["hook_event_name"].as_str()) {
                c.queue_hook(&id, name, own, now);
            }
            shot
        };
        if let Some(shot) = shot {
            let _ = self.0.emit("oneshot", shot.row());
        }
        refresh(&self.0);
    }

    fn config(&self, body: Value) {
        let incoming = settings::parse_plugin_config(&body);
        update_settings(&self.0, |s| {
            settings::merge_plugin_config(s, &incoming);
        });
    }

    fn state(&self) -> Value {
        core(&self.0).lock().state_json()
    }

    fn outbox(&self, session: &str, report: watchdog::ModReport) -> Value {
        let (messages, fresh_label) = {
            let shared = core(&self.0);
            let mut c = shared.lock();
            c.sessions.report(session, report);
            let s = c.sessions.get(session);
            let poller = outbox::Poller {
                cwd: s.and_then(|s| s.cwd.clone()),
                desktop: s.and_then(|s| s.entrypoint.as_deref()).map(focus::desktop_hosted),
                started_at: s.and_then(|s| s.started_at),
            };
            let label = s.map(|s| s.label()).unwrap_or_else(|| "Claude".into());
            let (messages, fresh) = c.outbox.poll_in(session, &poller, now_ms());
            (messages, fresh.then_some(label))
        };
        // The task held for a new session went to this one.
        if let Some(label) = fresh_label {
            compose::show_note(&self.0, format!("{} \u{b7} {label}", texts::get().sent));
        }
        json!(messages)
    }
}

#[tauri::command]
async fn get_pet(app: AppHandle) -> Result<Value, String> {
    let (pet, size) = {
        let shared = core(&app);
        let c = shared.lock();
        (c.pet.clone(), c.settings.size)
    };
    let Some(pet) = pet else { return Ok(Value::Null) };
    let atlas = pets::atlas_data_url(&pet)?;
    Ok(json!({"pet": pet, "atlas": atlas, "size": size, "bubbleSpace": BUBBLE_SPACE, "barSpace": BAR_SPACE}))
}

#[tauri::command]
fn get_state(app: AppHandle) -> Value {
    let shared = core(&app);
    let c = shared.lock();
    json!({"pet": c.pet_state, "reducedMotion": c.reduced_motion, "visible": c.visible, "edges": c.edges})
}

/// Starts a drag of the pet while the left button is down: on macOS the app
/// moves the window itself (`drag.rs`), elsewhere the system does.
#[tauri::command]
async fn drag_pet(app: AppHandle, window: WebviewWindow) {
    if window.label() != PET_WINDOW {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = app.run_on_main_thread(move || drag::run(&window));
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        let _ = window.start_dragging();
    }
}

#[tauri::command]
fn set_hit_rects(app: AppHandle, rects: Vec<Rect>) {
    core(&app).lock().hit_rects = rects.into_iter().take(8).collect();
}

/// Shows the "Pet size" window with the slider, or brings it to the front.
fn open_size_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window(SIZE_WINDOW) {
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, SIZE_WINDOW, WebviewUrl::App("size.html".into()))
        .title("Pet size")
        .inner_size(440.0, 96.0)
        .resizable(false)
        .minimizable(false)
        .maximizable(false)
        .always_on_top(true)
        .center()
        .focused(true)
        .build();
    match built {
        Ok(w) => {
            let _ = w.set_focus();
        }
        Err(e) => eprintln!("deskchap: cannot open the size window: {e}"),
    }
}

#[tauri::command]
fn get_size(app: AppHandle) -> Value {
    let size = core(&app).lock().settings.size;
    json!({"size": size, "min": settings::MIN_SIZE, "max": settings::MAX_SIZE, "default": settings::DEFAULT_SIZE})
}

#[tauri::command]
fn set_size(app: AppHandle, size: u32) {
    update_settings(&app, |s| s.size = size.clamp(settings::MIN_SIZE, settings::MAX_SIZE));
}

/// A click on the pet. A review question or findings in the bubble take the
/// click; else it opens the top-ranked session.
#[tauri::command]
fn open_top_session(app: AppHandle) {
    std::thread::spawn(move || {
        if !opinion::click(&app) {
            open_session(&app, None);
        }
    });
}

#[tauri::command]
async fn show_menu(app: AppHandle, window: tauri::Window) -> Result<(), String> {
    let model = core(&app).lock().menu_model();
    let m = menu::build(&app, &model, texts::get()).map_err(|e| e.to_string())?;
    window.popup_menu(&m).map_err(|e| e.to_string())
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);

    let handle = app.handle().clone();
    let home = app.path().home_dir()?;
    let settings_path = app.path().app_config_dir()?.join("settings.json");
    let mut loaded = settings::load(&settings_path);
    // The system is the truth for "launch at login".
    if let Ok(enabled) = app.autolaunch().is_enabled() {
        loaded.launch_at_login = enabled;
    }
    // And Codex's hooks file for "Watch Codex sessions". A hook script from an
    // older version is replaced by this one's.
    loaded.watchdog.watch_codex = codex::is_enabled(&home);
    if loaded.watchdog.watch_codex {
        if let Err(e) = codex::update_script(&home) {
            eprintln!("deskchap: {e}");
        }
    }
    let mut pet_roots = vec![(home.join(".deskchap/pets"), "deskchap"), (home.join(".codex/pets"), "codex")];
    if let Ok(res) = app.path().resource_dir() {
        pet_roots.push((res.join("pets"), "bundled"));
    }
    let size = loaded.size;
    let reviews = review::Store::load(&home.join(".deskchap/reviews.json"));
    app.manage(Shared(Arc::new(Mutex::new(Core {
        home: home.clone(),
        sessions: Default::default(),
        settings: loaded,
        settings_path,
        pet_roots,
        pets: Vec::new(),
        pet_errors: Vec::new(),
        pet: None,
        pet_state: Default::default(),
        hidden_for_now: false,
        claude_running: false,
        visible: false,
        hit_rects: Vec::new(),
        moves: Default::default(),
        tray_model: Default::default(),
        reduced_motion: system_reduced_motion(),
        window_moved: true,
        outbox: Default::default(),
        note: None,
        reviews,
        queues: Default::default(),
        queue_seen: 0,
        edges: None,
    }))));
    opinion::start(&handle);
    rescan_pets(&handle);

    let (w, h) = geometry::window_size(size);
    let win = WebviewWindowBuilder::new(app, PET_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Deskchap")
        .inner_size(w, h)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .visible(false)
        .build()?;
    let moved_app = handle.clone();
    win.on_window_event(move |e| match e {
        WindowEvent::Moved(p) => {
            let dir = {
                let shared = core(&moved_app);
                let mut c = shared.lock();
                c.window_moved = true;
                c.moves.on_moved(p.x, Instant::now())
            };
            if let Some(dir) = dir {
                let _ = moved_app.emit("drag-move", dir);
            }
        }
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => core(&moved_app).lock().window_moved = true,
        _ => {}
    });
    place_window(&handle);

    let model = core(&handle).lock().menu_model();
    let tray_menu = menu::build(&handle, &model, texts::get())?;
    core(&handle).lock().tray_model = model;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID).menu(&tray_menu).show_menu_on_left_click(true).tooltip("Deskchap");
    #[cfg(target_os = "macos")]
    {
        tray = tray
            .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?)
            .icon_as_template(true);
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;

    // A busy port is tried again in the background until it is free.
    let port = server::port_from_env();
    let backend = Arc::new(HttpBackend(handle.clone()));
    server::start_retrying(port, backend, Some(home.join(".deskchap")), server::RETRY_EVERY);

    let registry = registry_dir(&home);
    let a = handle.clone();
    std::thread::spawn(move || registry_loop(a, registry));
    let a = handle.clone();
    std::thread::spawn(move || visibility_loop(a));
    std::thread::spawn(move || cursor_loop(handle, win));
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
/// Clears "Hide for now". Can run before setup has created the shared state.
fn show_pet_again(app: &AppHandle) {
    if let Some(shared) = app.try_state::<Shared>() {
        shared.inner().lock().hidden_for_now = false;
        refresh(app);
    }
}

pub fn run() {
    tauri::Builder::default()
        // A second launch shows the pet again.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_pet_again(app)))
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .invoke_handler(tauri::generate_handler![
            get_pet,
            get_state,
            set_hit_rects,
            drag_pet,
            open_top_session,
            show_menu,
            get_size,
            set_size,
            compose::open_compose,
            compose::compose_fit,
            compose::compose_targets,
            compose::compose_send,
            compose::start_dictation,
            compose::compose_queue,
            compose::queue_add,
            compose::queue_remove,
            compose::queue_resume,
            compose::queue_clear,
            opinion::review_get,
            opinion::review_fit,
            opinion::review_send,
            opinion::review_dismiss,
            opinion::review_copy
        ])
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("error while building Deskchap")
        .run(|app, event| {
            // macOS: opening Deskchap again from Spotlight, Finder or Launchpad while it
            // runs sends a reopen event, not a second launch. It shows the pet too.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_pet_again(app);
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}
