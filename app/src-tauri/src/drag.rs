//! Dragging the pet. macOS keeps the top of a window that the system drags
//! under the menu bar, and the pet window has room above the bubble for the
//! hover pill (`PILL_ABOVE_SPACE`), so a system drag would stop the pet that
//! much lower than before. On macOS the app therefore moves the window itself
//! while the left button is down: it follows the mouse everywhere, and only
//! the bubble's space has to stay under the menu bar, so the pet reaches the
//! top as far as before the room was added. Elsewhere the system drags it.

use crate::geometry::PILL_ABOVE_SPACE;

/// Where the window's bottom-left corner goes during a drag, in AppKit screen
/// coordinates (points, y up): it moves with the mouse from where the drag
/// started. With `top`, the top of the visible area (under the menu bar) of a
/// display with no other display above it, the window's top stays at most
/// `PILL_ABOVE_SPACE` above it.
pub fn follow(
    start: (f64, f64),
    start_mouse: (f64, f64),
    mouse: (f64, f64),
    height: f64,
    top: Option<f64>,
) -> (f64, f64) {
    let x = start.0 + mouse.0 - start_mouse.0;
    let y = start.1 + mouse.1 - start_mouse.1;
    match top {
        Some(top) => (x, y.min(top + PILL_ABOVE_SPACE - height)),
        None => (x, y),
    }
}

/// A display in AppKit screen coordinates (points, y up): its frame and its
/// visible frame (`NSScreen.visibleFrame`, without the menu bar and the Dock),
/// each `(x, y, width, height)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub frame: (f64, f64, f64, f64),
    pub visible: (f64, f64, f64, f64),
}

fn contains(r: (f64, f64, f64, f64), p: (f64, f64)) -> bool {
    p.0 >= r.0 && p.0 < r.0 + r.2 && p.1 >= r.1 && p.1 < r.1 + r.3
}

/// The top `follow` keeps the window under: the top of the visible area of
/// the display under the mouse, unless another display sits right above it
/// there, so the window can go on up into that one. `None` in a gap between
/// displays or with a display above.
pub fn top_limit(mouse: (f64, f64), screens: &[Screen]) -> Option<f64> {
    let s = screens.iter().find(|s| contains(s.frame, mouse))?;
    let above = (mouse.0, s.frame.1 + s.frame.3 + 1.0);
    if screens.iter().any(|o| contains(o.frame, above)) {
        return None;
    }
    Some(s.visible.1 + s.visible.3)
}

/// Moves the pet window with the mouse until the left button goes up. Main
/// thread only, outside a web view callback (`run_on_main_thread`).
#[cfg(target_os = "macos")]
pub fn run(window: &tauri::WebviewWindow) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{
        NSApplication, NSEvent, NSEventMask, NSEventTrackingRunLoopMode, NSEventType, NSScreen, NSWindow,
    };
    use objc2_foundation::{NSDate, NSPoint};

    let Some(mtm) = MainThreadMarker::new() else { return };
    let Ok(ptr) = window.ns_window() else { return };
    if ptr.is_null() || NSEvent::pressedMouseButtons() & 1 == 0 {
        return;
    }
    // SAFETY: Tauri gives the window's own NSWindow, which lives as long as
    // `window`; it is only used here, on the main thread.
    let ns: &NSWindow = unsafe { &*(ptr as *const NSWindow) };
    let app = NSApplication::sharedApplication(mtm);
    let start_mouse = NSEvent::mouseLocation();
    let frame = ns.frame();
    let start = (frame.origin.x, frame.origin.y);
    let height = frame.size.height;
    let screens: Vec<Screen> = NSScreen::screens(mtm)
        .iter()
        .map(|s| {
            let (f, v) = (s.frame(), s.visibleFrame());
            Screen {
                frame: (f.origin.x, f.origin.y, f.size.width, f.size.height),
                visible: (v.origin.x, v.origin.y, v.size.width, v.size.height),
            }
        })
        .collect();
    let mask = NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp;
    loop {
        let until = NSDate::dateWithTimeIntervalSinceNow(0.25);
        // SAFETY: a constant string of AppKit.
        let mode = unsafe { NSEventTrackingRunLoopMode };
        let event = app.nextEventMatchingMask_untilDate_inMode_dequeue(mask, Some(&until), mode, true);
        match event {
            Some(e) if e.r#type() == NSEventType::LeftMouseUp => {
                // The page gets its mouse up, as after a click.
                ns.sendEvent(&e);
                break;
            }
            Some(_) => {}
            // The button went up where this window could not see it.
            None if NSEvent::pressedMouseButtons() & 1 == 0 => break,
            None => continue,
        }
        let m = NSEvent::mouseLocation();
        let top = top_limit((m.x, m.y), &screens);
        let (x, y) = follow(start, (start_mouse.x, start_mouse.y), (m.x, m.y), height, top);
        ns.setFrameOrigin(NSPoint::new(x, y));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{window_size, BUBBLE_SPACE};

    #[test]
    fn the_window_follows_the_mouse_everywhere_else() {
        let start = (500.0, 300.0);
        let mouse = (600.0, 400.0);
        // Down, left and right: no limit, also far off the screen.
        assert_eq!(follow(start, mouse, (100.0, -900.0), 250.0, Some(875.0)), (0.0, -1000.0));
        assert_eq!(follow(start, mouse, (4000.0, 410.0), 250.0, Some(875.0)), (3900.0, 310.0));
        // Up while there is room below the menu bar.
        assert_eq!(follow(start, mouse, (600.0, 700.0), 250.0, Some(875.0)), (500.0, 600.0));
    }

    #[test]
    fn the_pet_reaches_the_top_as_before() {
        // A Chap of 120 points on a display whose visible area ends under the
        // menu bar at y 875.
        let (_, height) = window_size(120);
        let menu = 875.0;
        let (_, y) = follow((500.0, 300.0), (600.0, 400.0), (600.0, 5000.0), height, Some(menu));
        let window_top = y + height;
        // Only the pill's room goes up behind the menu bar: the bubble's space
        // starts right under it, as a window without that room stopped there.
        assert_eq!(window_top - PILL_ABOVE_SPACE, menu);
        let pet_top = window_top - PILL_ABOVE_SPACE - BUBBLE_SPACE;
        assert_eq!(menu - pet_top, BUBBLE_SPACE);
    }

    /// This Mac, read live: 1512 x 982 points, the visible frame from y 54
    /// (the Dock) to y 944 (under a 38 point menu bar with the notch).
    const THIS_MAC: Screen = Screen { frame: (0.0, 0.0, 1512.0, 982.0), visible: (0.0, 54.0, 1512.0, 890.0) };

    #[test]
    fn the_limit_is_the_top_of_the_visible_area() {
        assert_eq!(top_limit((700.0, 500.0), &[THIS_MAC]), Some(944.0));
        // A 24 point menu bar without a notch, the Dock on the left.
        let plain = Screen { frame: (0.0, 0.0, 1440.0, 900.0), visible: (70.0, 0.0, 1370.0, 876.0) };
        assert_eq!(top_limit((20.0, 800.0), &[plain]), Some(876.0), "also over the Dock");
        // A menu bar that hides by itself: the visible area reaches the top.
        let hidden = Screen { frame: (0.0, 0.0, 1440.0, 900.0), visible: (0.0, 0.0, 1440.0, 900.0) };
        assert_eq!(top_limit((700.0, 899.0), &[hidden]), Some(900.0));
    }

    #[test]
    fn several_displays() {
        // A 1x display left of this Mac, at negative x and a different height.
        let left = Screen { frame: (-1920.0, -200.0, 1920.0, 1080.0), visible: (-1920.0, -200.0, 1920.0, 1055.0) };
        // A display above this Mac's left part.
        let above = Screen { frame: (0.0, 982.0, 1000.0, 600.0), visible: (0.0, 982.0, 1000.0, 575.0) };
        let all = [THIS_MAC, left, above];
        assert_eq!(top_limit((-500.0, 300.0), &all), Some(855.0), "each display its own top");
        assert_eq!(top_limit((500.0, 900.0), &all), None, "under the display above: go on up");
        assert_eq!(top_limit((1300.0, 900.0), &all), Some(944.0), "right of it: this Mac's top");
        assert_eq!(top_limit((500.0, 1200.0), &all), Some(1557.0), "on the display above");
        assert_eq!(top_limit((1300.0, 1200.0), &all), None, "in a gap: free");
    }

    #[test]
    fn a_display_above_lets_the_window_go_on_up() {
        let (_, height) = window_size(120);
        assert_eq!(follow((500.0, 300.0), (600.0, 400.0), (600.0, 1500.0), height, None), (500.0, 1400.0));
    }
}
