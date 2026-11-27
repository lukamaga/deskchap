//! The compose window: write or dictate a prompt for a session. Delivery goes
//! through the session's mod (the outbox), else the clipboard, or a
//! `claude://code/new` link for a new session.

use crate::geometry::{self, Rect};
use crate::{core, dictation, focus, now_ms, outbox, refresh, sessions, texts, PET_WINDOW};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, PhysicalPosition, Position, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};

const WINDOW: &str = "compose";
/// The target id for a new session.
const NEW_TARGET: &str = "new";
const WIDTH: f64 = 380.0;
const HEIGHT: f64 = 120.0;
/// Gap between the pet and the compose window, logical pixels.
const GAP: f64 = 4.0;
/// How long the "Sent" and "Copied" bubbles stay.
const NOTE_MS: i64 = 3000;

/// The compose window's top-left corner for the pet's current place (physical
/// pixels), the scale of the pet's display and whether it sits above the pet.
fn placement(app: &AppHandle) -> Option<(PhysicalPosition<i32>, f64, bool)> {
    let pet = app.get_webview_window(PET_WINDOW)?;
    let (pos, size, sf) = (pet.outer_position().ok()?, pet.outer_size().ok()?, pet.scale_factor().ok()?);
    let monitor = pet.current_monitor().ok().flatten()?;
    let scale = monitor.scale_factor();
    let wa = monitor.work_area();
    let work =
        Rect { x: wa.position.x as f64, y: wa.position.y as f64, w: wa.size.width as f64, h: wa.size.height as f64 };
    // The pet and its bar: the window without the bubble space.
    let top = pos.y as f64 + geometry::BUBBLE_SPACE * sf;
    let pet_rect = Rect { x: pos.x as f64, y: top, w: size.width as f64, h: pos.y as f64 + size.height as f64 - top };
    let (x, y, above) = geometry::compose_origin(pet_rect, work, WIDTH * scale, HEIGHT * scale, GAP * scale);
    Some((PhysicalPosition::new(x.round() as i32, y.round() as i32), scale, above))
}

/// Shows the compose window next to the pet, or moves the open one there, and
/// gives it the keyboard. Runs off the main thread: building a window inside a
/// command or menu handler can deadlock on Windows.
fn open_window(app: &AppHandle, dictate: bool) {
    static OPENING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = OPENING.lock().unwrap_or_else(|e| e.into_inner());
    let place = placement(app);
    let options = json!({"dictate": dictate, "above": place.is_some_and(|p| p.2)});
    let existing = app.get_webview_window(WINDOW);
    let w = match existing.clone() {
        Some(w) => w,
        None => {
            let builder = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("compose.html".into()))
                .title("Write to Claude")
                .inner_size(WIDTH, HEIGHT)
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
                .initialization_script(format!("window.__TAMAGENT_COMPOSE__ = {options};"));
            // Logical position on the pet's display, so the window opens there.
            let builder = match place {
                Some((p, scale, _)) => builder.position(p.x as f64 / scale, p.y as f64 / scale),
                None => builder.center(),
            };
            match builder.build() {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("tamagent: cannot open the compose window: {e}");
                    return;
                }
            }
        }
    };
    if let Some((p, scale, _)) = place {
        // tao on macOS converts a physical position with the window's own scale,
        // not the scale of the pet's display, so it gets the logical position.
        let at: Position = if cfg!(target_os = "macos") {
            LogicalPosition::new(p.x as f64 / scale, p.y as f64 / scale).into()
        } else {
            p.into()
        };
        let _ = w.set_position(at);
    }
    let _ = w.show();
    // Windows gives a shown top-level window a taskbar button again.
    #[cfg(windows)]
    let _ = w.set_skip_taskbar(true);
    // The app is an accessory app on macOS: activate it, then give the web view
    // the keyboard, so the text field gets the typing.
    let _ = w.set_focus();
    let _ = w.as_ref().set_focus();
    if existing.is_some() {
        let _ = app.emit_to(WINDOW, "compose-open", options);
    }
}

#[tauri::command]
pub fn open_compose(app: AppHandle, dictate: bool) {
    std::thread::spawn(move || open_window(&app, dictate));
}

/// Sessions ranked like a click, so the first is the default target, then a new session.
#[tauri::command]
pub fn compose_targets(app: AppHandle) -> Value {
    let t = texts::get();
    let shared = core(&app);
    let c = shared.lock();
    let mut list: Vec<Value> = c
        .sessions
        .ranked()
        .iter()
        .map(|s| json!({"id": s.session_id, "label": s.label(), "status": s.status_word(t)}))
        .collect();
    list.push(json!({"id": NEW_TARGET, "label": t.new_session, "status": ""}));
    Value::Array(list)
}

/// Sends `text` to `target`, a session id or `new`. Errors are shown in the window.
#[tauri::command]
pub async fn compose_send(app: AppHandle, target: String, text: String) -> Result<(), String> {
    let t = texts::get();
    let text = outbox::clean(&text).map_err(|e| match e {
        outbox::TextError::Empty => t.message_empty.to_string(),
        outbox::TextError::TooLong => t.message_too_long.to_string(),
    })?;
    if target == NEW_TARGET {
        if let Err(e) = focus::open_new_session(&text) {
            eprintln!("tamagent: cannot open a new session: {e}");
            copy(&text)?;
            show_note(&app, t.copied.to_string());
        }
        return Ok(());
    }
    if !sessions::valid_hook_id(&target) {
        return Err(format!("unknown target {target:?}"));
    }
    let now = now_ms();
    let (queued, label) = {
        let shared = core(&app);
        let mut c = shared.lock();
        let label = c.sessions.get(&target).map(|s| s.label());
        // A session that just ended may still count as alive for a moment.
        let alive = label.is_some() && c.outbox.alive(&target, now);
        if alive {
            c.outbox.push(&target, text.clone(), now);
        }
        (alive, label.unwrap_or_else(|| "Claude".into()))
    };
    if queued {
        show_note(&app, format!("{} \u{b7} {label}", t.sent));
    } else {
        // No mod fetches for this session: copy, then open it like a click.
        copy(&text)?;
        show_note(&app, format!("{} \u{b7} {} {label}", t.copied, t.paste_in));
        crate::spawn_open(&app, Some(target));
    }
    Ok(())
}

/// Starts system dictation into the compose window's focused text field.
#[tauri::command]
pub fn start_dictation(app: AppHandle, window: WebviewWindow) {
    let _ = window.set_focus();
    let _ = app.run_on_main_thread(move || dictation::start(&window));
}

fn copy(text: &str) -> Result<(), String> {
    arboard::Clipboard::new().and_then(|mut c| c.set_text(text)).map_err(|e| format!("Cannot copy: {e}"))
}

/// Shows `text` in the bubble for `NOTE_MS`, then the usual bubble again.
fn show_note(app: &AppHandle, text: String) {
    core(app).lock().note = Some((text, now_ms() + NOTE_MS));
    refresh(app);
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(NOTE_MS as u64 + 50));
        refresh(&app);
    });
}
