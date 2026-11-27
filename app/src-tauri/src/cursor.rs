//! Helpers for the cursor poll in `lib.rs`: how often it runs and where the
//! cursor is. The position comes straight from the system, so a poll does not
//! wake the main thread.

use std::time::Duration;
use tauri::AppHandle;

/// The poll interval while the cursor is near the pet, during a drag and while
/// the compose window is open.
pub const FAST: Duration = Duration::from_millis(40);
/// The poll interval otherwise: the look direction still gets its 10 updates a
/// second, and the pill shows at most 100 ms after a fast move onto the pet.
pub const SLOW: Duration = Duration::from_millis(100);
/// The cursor is near the pet within this many logical pixels of its window.
const NEAR: f64 = 150.0;

/// Whether a window-relative logical point is near a window `w` x `h`.
pub fn near(x: f64, y: f64, (w, h): (f64, f64)) -> bool {
    x >= -NEAR && y >= -NEAR && x <= w + NEAR && y <= h + NEAR
}

/// The cursor in logical pixels of the window position's space: points on
/// macOS (the window position is points times the window's `scale` there),
/// physical pixels divided by `scale` on Windows.
#[cfg(target_os = "macos")]
pub fn logical(app: &AppHandle, scale: f64) -> Option<(f64, f64)> {
    use std::ffi::c_void;
    #[repr(C)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> CGPoint;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }
    let _ = (app, scale);
    // SAFETY: a null source is allowed and gives an event at the cursor, in
    // global points from the top-left of the main display. It is released once.
    unsafe {
        let event = CGEventCreate(std::ptr::null());
        if event.is_null() {
            return None;
        }
        let p = CGEventGetLocation(event);
        CFRelease(event);
        Some((p.x, p.y))
    }
}

#[cfg(windows)]
pub fn logical(app: &AppHandle, scale: f64) -> Option<(f64, f64)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let _ = app;
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: GetCursorPos only writes the point it is given.
    (unsafe { GetCursorPos(&mut p) } != 0).then(|| (p.x as f64 / scale, p.y as f64 / scale))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn logical(app: &AppHandle, scale: f64) -> Option<(f64, f64)> {
    app.cursor_position().ok().map(|p| (p.x / scale, p.y / scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_the_window() {
        let size = (220.0, 222.0);
        assert!(near(100.0, 100.0, size));
        assert!(near(-150.0, 372.0, size));
        assert!(!near(-151.0, 100.0, size));
        assert!(!near(100.0, 373.0, size));
    }
}
