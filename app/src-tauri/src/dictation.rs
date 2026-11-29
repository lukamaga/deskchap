//! System dictation into the focused text field: Dictation on macOS, voice typing
//! (Win+H) on Windows. Both are part of the system and free. Elsewhere it does nothing.

use tauri::WebviewWindow;

/// Starts dictation into `window`. Main thread only.
#[cfg(target_os = "macos")]
pub fn start(_window: &WebviewWindow) {
    use objc2::{sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;
    let Some(mtm) = MainThreadMarker::new() else { return };
    // What Edit > Start Dictation does: send `startDictation:` to the first
    // responder, the web view with the focused text field. When Dictation is off,
    // macOS asks the user to turn it on.
    let app = NSApplication::sharedApplication(mtm);
    let handled = unsafe { app.sendAction_to_from(sel!(startDictation:), None, None) };
    if !handled {
        eprintln!("deskchap: dictation did not start");
    }
}

/// Starts voice typing with Win+H, only while `window` is in front: Win+H types
/// into whatever window has the keyboard.
#[cfg(windows)]
pub fn start(window: &WebviewWindow) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LWIN,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    let front = unsafe { GetForegroundWindow() } as isize;
    if !window.hwnd().is_ok_and(|h| h.0 as isize == front) {
        eprintln!("deskchap: dictation did not start, the compose window is not in front");
        return;
    }
    const VK_H: u16 = 0x48;
    let key = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let inputs = [key(VK_LWIN, 0), key(VK_H, 0), key(VK_H, KEYEVENTF_KEYUP), key(VK_LWIN, KEYEVENTF_KEYUP)];
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        eprintln!("deskchap: dictation did not start");
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn start(_window: &WebviewWindow) {}
