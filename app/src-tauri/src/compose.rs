//! The compose window: write or dictate a prompt for a session. Delivery goes
//! through the session's mod (the outbox), else the clipboard, or a
//! `claude://code/new` link for a new session. The text can also go to Codex
//! as a question ("Ask Codex", see `opinion.rs`), or into the session's task
//! queue (`queue.rs`). The review window is placed the same way as this panel.

use crate::geometry::{self, Rect, BAR_SPACE, PILL_ABOVE_SPACE};
use crate::{core, dictation, focus, now_ms, opinion, outbox, quick, refresh, reviewer, sessions, texts, PET_WINDOW};
use serde::Deserialize;
use serde_json::{json, Value};
use sessions::Agent;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tauri::{
    AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, PhysicalPosition, Position, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent,
};

pub(crate) const WINDOW: &str = "compose";
/// The target id for a new session.
const NEW_TARGET: &str = "new";
/// The target id for a question to Codex.
const ASK_CODEX_TARGET: &str = "ask-codex";
/// A panel window's size in logical pixels: its width before it is clamped to
/// the work area, its first height, and the height it goes under the pet with.
#[derive(Clone, Copy)]
pub(crate) struct Panel {
    pub width: f64,
    pub height: f64,
    pub max_height: f64,
}
/// One line of text first, 4 lines at most.
const PANEL: Panel = Panel { width: 320.0, height: 44.0, max_height: 104.0 };
/// Transparent room around the panel for its shadow: the `body` padding in compose.css.
const MARGIN: f64 = 8.0;
/// Gap between the pet and the panel when the panel is above the pet.
const GAP: f64 = 6.0;
/// How long the "Sent" and "Copied" bubbles stay.
pub(crate) const NOTE_MS: i64 = 3000;

/// Where the panel goes, from the pet window: logical pixels from its top.
/// `bottom` is the top of the hover pill, `top` the top of the pet.
#[derive(Clone, Copy, Deserialize)]
pub struct Anchor {
    top: f64,
    bottom: f64,
}

/// A panel window's place on the pet's display, physical pixels except
/// `width` and `height`, which are logical.
#[derive(Clone, Copy)]
pub(crate) struct Place {
    x: f64,
    /// The window edge next to the pet: its top, or its bottom when `above`.
    edge: f64,
    pub above: bool,
    pub scale: f64,
    work: Rect,
    /// The window width.
    width: f64,
    /// The panel height, as the page last reported it.
    pub height: f64,
}

/// The open window's place. Never held while calling a window API.
static PLACE: Mutex<Option<Place>> = Mutex::new(None);

fn place_lock() -> MutexGuard<'static, Option<Place>> {
    PLACE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the compose window is open. Cheap, for the cursor poll.
pub fn is_open() -> bool {
    place_lock().is_some()
}

/// A panel window's place for the pet's current position, with the panel's
/// top where the pill is, or its bottom just above the pet when there is no
/// room below for `panel.max_height`.
pub(crate) fn placement(app: &AppHandle, at: Option<Anchor>, panel: Panel) -> Option<Place> {
    let pet = app.get_webview_window(PET_WINDOW)?;
    let (pos, size, sf) = (pet.outer_position().ok()?, pet.outer_size().ok()?, pet.scale_factor().ok()?);
    let monitor = pet.current_monitor().ok().flatten()?;
    let scale = monitor.scale_factor();
    let wa = monitor.work_area();
    let work =
        Rect { x: wa.position.x as f64, y: wa.position.y as f64, w: wa.size.width as f64, h: wa.size.height as f64 };
    let window_h = size.height as f64 / sf;
    let at = at
        .filter(|a| a.top.is_finite() && a.bottom.is_finite())
        // Without an anchor (the review window): under the pet where the pill is,
        // or above the bubble.
        .unwrap_or(Anchor { top: PILL_ABOVE_SPACE, bottom: window_h - BAR_SPACE + 6.0 });
    let (top, bottom) = (at.top.clamp(0.0, window_h), at.bottom.clamp(0.0, window_h));
    let width = (panel.width + 2.0 * MARGIN).min(work.w / scale);
    let (x, edge, above) = geometry::compose_place(
        pos.x as f64 + size.width as f64 / 2.0,
        pos.y as f64 + bottom * sf - MARGIN * scale,
        pos.y as f64 + top * sf - (GAP - MARGIN) * scale,
        work,
        width * scale,
        (panel.max_height + 2.0 * MARGIN) * scale,
    );
    Some(Place { x, edge, above, scale, work, width, height: panel.height })
}

/// The window's top-left corner and logical size for `p`.
pub(crate) fn frame(p: &Place) -> (PhysicalPosition<f64>, LogicalSize<f64>) {
    let h = ((p.height + 2.0 * MARGIN) * p.scale).min(p.work.h);
    let y = geometry::compose_top(p.edge, p.above, h, p.work);
    (PhysicalPosition::new(p.x, y), LogicalSize::new(p.width, h / p.scale))
}

/// tao on macOS converts a physical position with the window's own scale, not
/// the scale of the pet's display, so it gets a logical one there.
fn position(p: PhysicalPosition<f64>, scale: f64) -> Position {
    if cfg!(target_os = "macos") {
        LogicalPosition::new(p.x / scale, p.y / scale).into()
    } else {
        PhysicalPosition::new(p.x.round() as i32, p.y.round() as i32).into()
    }
}

pub(crate) fn apply(w: &WebviewWindow, p: &Place) {
    let (at, size) = frame(p);
    let _ = w.set_size(size);
    let _ = w.set_position(position(at, p.scale));
}

/// Shows the compose window in the pill's place, or moves the open one there,
/// and gives it the keyboard. Runs off the main thread: building a window inside
/// a command or menu handler can deadlock on Windows.
fn open_window(app: &AppHandle, dictate: bool, at: Option<Anchor>) {
    static OPENING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let existing = app.get_webview_window(WINDOW);
    let place = placement(app, at, PANEL).map(|mut p| {
        // An open panel keeps its height; a new one starts with one line.
        if let (Some(_), Some(old)) = (&existing, *place_lock()) {
            p.height = old.height;
        }
        p
    });
    *place_lock() = place;
    let options = json!({"dictate": dictate, "above": place.is_some_and(|p| p.above)});
    let w = match existing.clone() {
        Some(w) => w,
        None => {
            let builder = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("compose.html".into()))
                .title("Write to Claude")
                .resizable(false)
                .minimizable(false)
                .maximizable(false)
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .visible_on_all_workspaces(true)
                .skip_taskbar(true)
                .focused(true)
                .initialization_script(format!("window.__DESKCHAP_COMPOSE__ = {options};"));
            // Logical position on the pet's display, so the window opens there.
            let builder = match place {
                Some(p) => {
                    let (at, size) = frame(&p);
                    builder.inner_size(size.width, size.height).position(at.x / p.scale, at.y / p.scale)
                }
                None => builder.inner_size(PANEL.width + 2.0 * MARGIN, PANEL.height + 2.0 * MARGIN).center(),
            };
            match builder.build() {
                Ok(w) => {
                    let a = app.clone();
                    w.on_window_event(move |e| match e {
                        // Back from another app: that app gets the keyboard back on close.
                        WindowEvent::Focused(true) => front::remember(),
                        WindowEvent::Destroyed => {
                            *place_lock() = None;
                            let _ = a.emit_to(PET_WINDOW, "compose", false);
                            front::restore();
                        }
                        _ => {}
                    });
                    w
                }
                Err(e) => {
                    eprintln!("deskchap: cannot open the compose window: {e}");
                    *place_lock() = None;
                    front::forget();
                    return;
                }
            }
        }
    };
    if let Some(p) = &place {
        apply(&w, p);
    }
    let _ = w.show();
    // Windows gives a shown top-level window a taskbar button again.
    #[cfg(windows)]
    let _ = w.set_skip_taskbar(true);
    // The app is an accessory app on macOS: activate it, then give the web view
    // the keyboard, so the text field gets the typing.
    let _ = w.set_focus();
    let _ = w.as_ref().set_focus();
    let _ = app.emit_to(PET_WINDOW, "compose", true);
    if existing.is_some() {
        let _ = app.emit_to(WINDOW, "compose-open", options);
    }
}

/// Opens the compose window. `place` says where the pill and the pet are.
#[tauri::command]
pub fn open_compose(app: AppHandle, dictate: bool, place: Option<Anchor>) {
    front::remember();
    std::thread::spawn(move || open_window(&app, dictate, place));
}

/// Fits the window to the panel, `height` logical pixels, keeping the edge
/// next to the pet in place.
#[tauri::command]
pub fn compose_fit(window: WebviewWindow, height: f64) {
    if window.label() != WINDOW || !height.is_finite() || height <= 0.0 {
        return;
    }
    let place = place_lock().as_mut().map(|p| {
        p.height = height;
        *p
    });
    if let Some(p) = place {
        apply(&window, &p);
    }
}

/// Sessions ranked like a click, so the first is the default target, then Ask
/// Codex when the Codex CLI is here, then a new session. `kind` picks the
/// colour of the status dot; `queue` says the session can take a task queue.
#[tauri::command]
pub fn compose_targets(app: AppHandle) -> Value {
    // A stuck session gets the colour of one that needs you.
    const KINDS: [&str; 6] = ["waiting", "waiting", "failed", "done", "busy", "idle"];
    let t = texts::get();
    let home = core(&app).lock().home.clone();
    let codex = reviewer::find(reviewer::Tool::Codex, &home).is_some();
    let shared = core(&app);
    let c = shared.lock();
    let mut list: Vec<Value> = c
        .sessions
        .ranked()
        .iter()
        .map(|s| {
            let kind = KINDS[usize::from(s.category()).min(5)];
            let queue = s.agent == Agent::Claude;
            json!({"id": s.session_id, "label": s.label(), "status": s.status_word(t), "kind": kind, "queue": queue})
        })
        .collect();
    if codex && !list.is_empty() {
        list.push(json!({"id": ASK_CODEX_TARGET, "label": t.ask_codex, "status": "", "kind": "codex"}));
    }
    list.push(json!({"id": NEW_TARGET, "label": t.new_session, "status": "", "kind": "new"}));
    Value::Array(list)
}

/// Sends `text` to `target`, a session id, `ask-codex` or `new`. Errors are
/// shown in the window.
#[tauri::command]
pub async fn compose_send(app: AppHandle, target: String, text: String) -> Result<(), String> {
    let t = texts::get();
    let text = clean(&text)?;
    if let Some(done) = quick::run(&text) {
        show_note(&app, format!("{} \u{b7} {done}", t.opened));
        return Ok(());
    }
    if target == NEW_TARGET {
        return send_to_new_session(&app, text);
    }
    if target == ASK_CODEX_TARGET {
        return opinion::ask(&app, text);
    }
    if !sessions::valid_hook_id(&target) {
        return Err(format!("unknown target {target:?}"));
    }
    deliver(&app, &target, text, false)
}

/// The text to send or queue, or why not, in words.
fn clean(text: &str) -> Result<String, String> {
    let t = texts::get();
    outbox::clean(text).map_err(|e| match e {
        outbox::TextError::Empty => t.message_empty.to_string(),
        outbox::TextError::TooLong => t.message_too_long.to_string(),
    })
}

/// The queue of session `target` for the compose window, or `null`.
#[tauri::command]
pub fn compose_queue(app: AppHandle, target: String) -> Value {
    json!(core(&app).lock().queues.view(&target, texts::get()))
}

/// Adds `text` to the queue of session `target`; it goes once the session is
/// free. Only a Claude session whose mod polls takes a queue. Returns the queue.
#[tauri::command]
pub async fn queue_add(app: AppHandle, target: String, text: String) -> Result<Value, String> {
    let t = texts::get();
    let text = clean(&text)?;
    {
        let shared = core(&app);
        let mut c = shared.lock();
        let now = now_ms();
        let agent = c.sessions.get(&target).map(|s| s.agent).ok_or(t.session_gone)?;
        if agent != Agent::Claude {
            return Err(t.queue_claude_only.into());
        }
        if !c.outbox.alive(&target, now) {
            return Err(t.queue_no_link.into());
        }
        c.queues.add(&target, text, now).map_err(|_| t.queue_full)?;
    }
    // When the session is idle, the task goes now.
    refresh(&app);
    Ok(compose_queue(app, target))
}

/// Removes task `id` from the queue of `target`, if it has not gone yet.
#[tauri::command]
pub async fn queue_remove(app: AppHandle, target: String, id: u64) -> Value {
    core(&app).lock().queues.remove(&target, id);
    refresh(&app);
    compose_queue(app, target)
}

/// A paused queue goes on.
#[tauri::command]
pub async fn queue_resume(app: AppHandle, target: String) -> Value {
    core(&app).lock().queues.resume(&target, now_ms());
    refresh(&app);
    compose_queue(app, target)
}

/// Removes the tasks of `target` that have not gone yet.
#[tauri::command]
pub async fn queue_clear(app: AppHandle, target: String) -> Value {
    core(&app).lock().queues.clear(&target);
    refresh(&app);
    compose_queue(app, target)
}

/// Starts a new Code session for `text`. Where mods run (one polled lately) the
/// session opens empty and its mod fetches the text, so it is sent at once;
/// otherwise the text is filled in and you press Enter. A held text nobody took
/// in time goes to the clipboard.
fn send_to_new_session(app: &AppHandle, text: String) -> Result<(), String> {
    let t = texts::get();
    let now = now_ms();
    let (use_mod, folder, known) = {
        let shared = core(app);
        let c = shared.lock();
        let ranked = c.sessions.ranked();
        let folder = ranked.first().and_then(|s| s.cwd.clone());
        let known = ranked.iter().map(|s| s.session_id.clone()).collect::<Vec<_>>();
        (c.outbox.mods_seen(now), folder, known)
    };
    let opened = if use_mod {
        focus::open_empty_session(folder.as_deref()).map(|()| {
            let id = core(app).lock().outbox.hold_for_new(text.clone(), folder, known, now);
            let handle = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(outbox::NEW_SESSION_TTL_MS as u64 + 500));
                let left = core(&handle).lock().outbox.take_expired_new(id, now_ms());
                if let Some(text) = left {
                    if copy(&text).is_ok() {
                        show_note(&handle, texts::get().copied.to_string());
                    }
                }
            });
            show_note(app, t.starting_session.to_string());
        })
    } else {
        focus::open_new_session(&text)
    };
    match opened {
        // The Claude app takes the keyboard; do not give it back to the app before.
        Ok(()) => front::forget(),
        Err(e) => {
            eprintln!("deskchap: cannot open a new session: {e}");
            copy(&text)?;
            show_note(app, t.copied.to_string());
        }
    }
    Ok(())
}

/// Sends `text` to a session as a prompt: through its mod when it polls, else
/// copied to the clipboard while the session opens like a click. `own` marks
/// it as the app's prompt (findings from a review), so it starts no new round.
pub(crate) fn deliver(app: &AppHandle, target: &str, text: String, own: bool) -> Result<(), String> {
    let t = texts::get();
    let now = now_ms();
    let (queued, label) = {
        let shared = core(app);
        let mut c = shared.lock();
        let label = c.sessions.get(target).map(|s| s.label());
        // A session that just ended may still count as alive for a moment.
        let alive = label.is_some() && c.outbox.alive(target, now);
        if alive {
            c.outbox.push(target, text.clone(), now);
        }
        if let Some(s) = c.sessions.get_mut(target).filter(|_| own) {
            s.review.own_at = Some(now);
        }
        (alive, label.unwrap_or_else(|| "Claude".into()))
    };
    if queued {
        show_note(app, format!("{} \u{b7} {label}", t.sent));
    } else {
        // No mod fetches for this session: copy, then open it like a click.
        copy(&text)?;
        show_note(app, format!("{} \u{b7} {} {label}", t.copied, t.paste_in));
        front::forget();
        crate::spawn_open(app, Some(target.to_string()));
    }
    Ok(())
}

/// Starts system dictation into the compose window's focused text field.
#[tauri::command]
pub fn start_dictation(app: AppHandle, window: WebviewWindow) {
    let _ = window.set_focus();
    let _ = app.run_on_main_thread(move || dictation::start(&window));
}

pub(crate) fn copy(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| format!("Cannot copy: {e}"))
}

/// Shows `text` in the bubble for `NOTE_MS`, then the usual bubble again.
pub(crate) fn show_note(app: &AppHandle, text: String) {
    core(app).lock().note = Some((text, now_ms() + NOTE_MS));
    refresh(app);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(NOTE_MS as u64 + 50));
        refresh(&app);
    });
}

/// macOS: the app that had the keyboard before the compose window opened gets it
/// back when the window closes. Windows does that by itself.
#[cfg(target_os = "macos")]
mod front {
    use objc2::rc::Retained;
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
    use std::sync::{Mutex, MutexGuard};

    static PREVIOUS: Mutex<Option<Retained<NSRunningApplication>>> = Mutex::new(None);

    fn previous() -> MutexGuard<'static, Option<Retained<NSRunningApplication>>> {
        PREVIOUS.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Remembers the frontmost app, on open and whenever the window gets the
    /// keyboard, so a window left open while the user worked elsewhere goes back
    /// to the app they came from last. Once Deskchap is frontmost, the app before
    /// it still owns the menu bar, since an accessory app does not take it. Keeps
    /// the last one when neither is another app.
    pub fn remember() {
        let me = NSRunningApplication::currentApplication();
        let ws = NSWorkspace::sharedWorkspace();
        if let Some(app) =
            [ws.frontmostApplication(), ws.menuBarOwningApplication()].into_iter().flatten().find(|a| *a != me)
        {
            *previous() = Some(app);
        }
    }

    /// Forgets the app: the window opened another one.
    pub fn forget() {
        previous().take();
    }

    /// Activates the remembered app, only while Deskchap is still the active app:
    /// a click into another app closes the window too, and that app keeps the keyboard.
    pub fn restore() {
        let Some(app) = previous().take() else { return };
        if NSRunningApplication::currentApplication().isActive() {
            app.activateWithOptions(NSApplicationActivationOptions::empty());
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod front {
    pub fn remember() {}
    pub fn forget() {}
    pub fn restore() {}
}
