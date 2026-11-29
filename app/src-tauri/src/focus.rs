//! Click routing: open the session the pet points at.
//!
//! The ancestor walk for terminal sessions follows the idea in kill4n/codepets
//! (`src-tauri/src/focus.rs`, MIT): find the outermost `.app` bundle of an ancestor
//! process and activate it with `open`, which needs no Automation permission.

use crate::sessions::{Agent, Session};
#[cfg(any(target_os = "macos", windows))]
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[cfg(target_os = "macos")]
const CLAUDE_BUNDLE_ID: &str = "com.anthropic.claudefordesktop";
/// Longer `claude://code/new` links fall back to the clipboard. Windows passes the
/// link on a command line of at most 32767 characters.
const MAX_NEW_SESSION_URL: usize = 16_000;
/// The Claude app keeps only this many UTF-16 code units of the link's text.
const MAX_NEW_SESSION_TEXT: usize = 14_336;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// Claude desktop app session: `claude://code/continue?session=<hostSessionId>`.
    Desktop(String),
    /// VS Code extension session: `vscode://anthropic.claude-code/open?session=<sessionId>`.
    VsCode(String),
    /// Terminal session: bring the window of an ancestor of this pid to the front.
    Terminal(u32),
    /// Codex session: `codex://threads/<sessionId>`.
    Codex(String),
    /// No session, or nothing better to do: open the Claude desktop app.
    ClaudeApp,
    /// A session we cannot open.
    Nothing,
}

/// Ids go into URLs, so only plain characters are accepted.
pub fn safe_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Entrypoints of sessions that the Claude desktop app runs.
pub fn desktop_hosted(entrypoint: &str) -> bool {
    entrypoint.starts_with("claude-desktop") || entrypoint == "local-agent"
}

pub fn route(session: Option<&Session>) -> Route {
    let Some(s) = session else { return Route::ClaudeApp };
    if s.agent == Agent::Codex {
        return if safe_id(&s.session_id) { Route::Codex(s.session_id.clone()) } else { Route::Nothing };
    }
    match s.entrypoint.as_deref() {
        Some(e) if desktop_hosted(e) => match s.host_session_id.as_deref().filter(|h| safe_id(h)) {
            Some(h) => Route::Desktop(h.to_string()),
            None => Route::ClaudeApp,
        },
        Some("claude-vscode") if safe_id(&s.session_id) => Route::VsCode(s.session_id.clone()),
        Some("claude-vscode") => Route::Nothing,
        // `cli`, or an unknown host with a process: try the terminal walk.
        _ => match s.pid {
            Some(pid) => Route::Terminal(pid),
            None => Route::Nothing,
        },
    }
}

pub fn desktop_url(host_session_id: &str) -> String {
    format!("claude://code/continue?session={host_session_id}")
}

pub fn vscode_url(session_id: &str) -> String {
    format!("vscode://anthropic.claude-code/open?session={session_id}")
}

pub fn codex_url(session_id: &str) -> String {
    format!("codex://threads/{session_id}")
}

/// Percent-encodes everything except the unreserved characters of RFC 3986.
pub fn url_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A new Code session in the Claude desktop app, with `text` filled in. `None`
/// when the link would be too long or the app would cut the text.
pub fn new_session_url(text: &str) -> Option<String> {
    let url = format!("claude://code/new?q={}", url_encode(text));
    (url.len() <= MAX_NEW_SESSION_URL && text.encode_utf16().count() <= MAX_NEW_SESSION_TEXT).then_some(url)
}

/// A new, empty Code session in the Claude desktop app, in `folder` when given.
pub fn empty_session_url(folder: Option<&str>) -> String {
    match folder {
        Some(f) => format!("claude://code/new?folder={}", url_encode(f)),
        None => "claude://code/new".into(),
    }
}

/// Opens a new, empty Code session in the Claude desktop app. The text then
/// comes through the new session's mod, so it is sent, not only filled in.
pub fn open_empty_session(folder: Option<&str>) -> Result<(), String> {
    open_claude_link(&empty_session_url(folder))
}

/// Opens a new Code session in the Claude desktop app with `text` filled in.
/// Fails when the app is not installed or the text is too long for a link.
pub fn open_new_session(text: &str) -> Result<(), String> {
    let url = new_session_url(text).ok_or("the text is too long for a link")?;
    open_claude_link(&url)
}

fn open_claude_link(url: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    open_claude_app()?;
    // Without a handler Windows asks which app should open the link.
    #[cfg(windows)]
    if !win::has_url_handler("claude") {
        return Err("the Claude app is not installed".into());
    }
    open_url(url)
}

/// `/Applications/iTerm.app/Contents/MacOS/iTerm2` gives `/Applications/iTerm.app`.
/// The outermost bundle wins, so helper apps inside VS Code map to VS Code.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn bundle_of(exe: &str) -> Option<&str> {
    if let Some(i) = exe.find(".app/") {
        return Some(&exe[..i + 4]);
    }
    exe.ends_with(".app").then_some(exe)
}

/// Walks `pid` and its parents (at most 32 steps) and returns the first value
/// `pick` accepts. `parent` gives the parent pid of a pid.
pub fn walk_ancestors<T>(
    pid: u32,
    mut parent: impl FnMut(u32) -> Option<u32>,
    mut pick: impl FnMut(u32) -> Option<T>,
) -> Option<T> {
    let mut cur = pid;
    for _ in 0..32 {
        if let Some(found) = pick(cur) {
            return Some(found);
        }
        match parent(cur) {
            Some(p) if p > 1 && p != cur => cur = p,
            _ => return None,
        }
    }
    None
}

#[cfg(any(target_os = "macos", windows))]
fn process_table() -> System {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::OnlyIfNotSet),
    );
    sys
}

#[cfg(target_os = "macos")]
fn parent_of(sys: &System, pid: u32) -> Option<u32> {
    sys.process(Pid::from_u32(pid))?.parent().map(|p| p.as_u32())
}

/// The user id of this app's process.
#[cfg(target_os = "macos")]
pub fn own_uid() -> Option<sysinfo::Uid> {
    let me = sysinfo::get_current_pid().ok()?;
    let mut sys = System::new();
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[me]), true, ProcessRefreshKind::nothing());
    sys.process(me)?.user_id().cloned()
}

/// Opens a route. Errors are only logged by the caller.
pub fn open(route: &Route) -> Result<(), String> {
    match route {
        Route::Desktop(host) => {
            #[cfg(target_os = "macos")]
            {
                open_claude_app()?;
            }
            open_url(&desktop_url(host))
        }
        Route::VsCode(id) => open_url(&vscode_url(id)),
        Route::Terminal(pid) => focus_terminal(*pid),
        Route::Codex(id) => open_codex(id),
        Route::ClaudeApp => open_claude_app(),
        Route::Nothing => Ok(()),
    }
}

fn open_url(url: &str) -> Result<(), String> {
    // Let the app that handles the link bring its window to the front.
    #[cfg(windows)]
    win::allow_foreground();
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

#[cfg(target_os = "macos")]
fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let st = std::process::Command::new(cmd).args(args).status().map_err(|e| e.to_string())?;
    if st.success() {
        Ok(())
    } else {
        Err(format!("{cmd} {args:?} failed"))
    }
}

fn open_codex(id: &str) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        run("open", &[&codex_url(id)])
    }
    #[cfg(not(target_os = "macos"))]
    {
        // Without a handler Windows asks which app should open the link.
        #[cfg(windows)]
        if !win::has_url_handler("codex") {
            return Err("the Codex app is not installed".into());
        }
        open_url(&codex_url(id))
    }
}

fn open_claude_app() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        run("open", &["-b", CLAUDE_BUNDLE_ID])
    }
    #[cfg(windows)]
    {
        // Without a handler Windows asks which app should open the link.
        if !win::has_url_handler("claude") {
            return Err("the Claude app is not installed".into());
        }
        open_url("claude://")
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        open_url("claude://")
    }
}

/// The parent of `pid`. macOS hides the details of other users' processes, for
/// example the root-owned `login` between Terminal and the shell, so `ps` fills in.
#[cfg(target_os = "macos")]
fn mac_parent(sys: &System, pid: u32) -> Option<u32> {
    if let Some(p) = parent_of(sys, pid) {
        return Some(p);
    }
    let out = std::process::Command::new("/bin/ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

/// The `.app` bundle of the first ancestor of `pid` that lives inside one and
/// belongs to this user. The walk starts at the parent: a session that the
/// Claude app hosts runs from a background-only bundle inside that app.
#[cfg(target_os = "macos")]
pub fn terminal_bundle(pid: u32) -> Option<String> {
    let sys = process_table();
    let me = own_uid();
    walk_ancestors(
        mac_parent(&sys, pid)?,
        |p| mac_parent(&sys, p),
        |p| {
            let proc_ = sys.process(Pid::from_u32(p))?;
            if me.is_some() && proc_.user_id() != me.as_ref() {
                return None;
            }
            let exe = proc_.exe()?.to_string_lossy().into_owned();
            bundle_of(&exe).map(str::to_string)
        },
    )
}

#[cfg(target_os = "macos")]
fn focus_terminal(pid: u32) -> Result<(), String> {
    let bundle = terminal_bundle(pid).ok_or("no ancestor app found")?;
    if !std::path::Path::new(&bundle).exists() {
        return Err(format!("{bundle} does not exist"));
    }
    run("open", &["-a", &bundle])
}

#[cfg(windows)]
fn focus_terminal(pid: u32) -> Result<(), String> {
    let sys = process_table();
    // A shell started from the Start menu or Win+R has explorer.exe as its
    // parent, whose windows are the taskbar and folders: stop there.
    let is_explorer =
        |p: u32| sys.process(Pid::from_u32(p)).is_some_and(|p| p.name().eq_ignore_ascii_case("explorer.exe"));
    let parent = |p: u32| {
        if is_explorer(p) {
            return None;
        }
        let child = sys.process(Pid::from_u32(p))?;
        let parent = child.parent()?;
        let started = sys.process(parent)?.start_time();
        // A parent younger than its child is a reused pid of a process that exited.
        if child.start_time() > 0 && started > child.start_time() {
            return None;
        }
        Some(parent.as_u32())
    };
    let pick = |p: u32| if is_explorer(p) { None } else { win::focus_window_of(p) };
    let found = walk_ancestors(pid, parent, pick);
    found.map(|_| ()).ok_or_else(|| "no ancestor window found".to_string())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn focus_terminal(_pid: u32) -> Result<(), String> {
    Err("not supported on this system".into())
}

/// Windows only: the first visible top-level window of a process, the
/// foreground rules and URL handlers. Compiled on macOS only with
/// `--target x86_64-pc-windows-msvc`, never run there.
#[cfg(windows)]
mod win {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CLASSES_ROOT, KEY_READ};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_MENU,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, EnumWindows, GetWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SetForegroundWindow, ShowWindow, ASFW_ANY, GW_OWNER, SW_RESTORE,
    };

    /// Windows lets a process bring a window to the front only when it is in
    /// the foreground or got the last input event. The pet window never takes
    /// focus and its clicks reach WebView2's process, so this sends an Alt press
    /// first, the same trick tao uses for its own windows.
    fn press_alt() {
        let key = |flags| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VK_MENU, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        };
        let inputs = [key(0), key(KEYEVENTF_KEYUP)];
        unsafe {
            SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
        }
    }

    /// Before opening a link: let the app that handles it take the foreground.
    pub fn allow_foreground() {
        press_alt();
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
        }
    }

    /// True when a handler is registered for `scheme:` links.
    pub fn has_url_handler(scheme: &str) -> bool {
        let name: Vec<u16> = scheme.encode_utf16().chain(Some(0)).collect();
        let mut key: HKEY = std::ptr::null_mut();
        unsafe {
            if RegOpenKeyExW(HKEY_CLASSES_ROOT, name.as_ptr(), 0, KEY_READ, &mut key) != 0 {
                return false;
            }
            RegCloseKey(key);
        }
        true
    }

    struct Search {
        pid: u32,
        hwnd: HWND,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam as *mut Search);
        let mut owner_pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut owner_pid);
        if owner_pid == search.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            search.hwnd = hwnd;
            return 0; // stop
        }
        1
    }

    /// Brings the window to the front. `Some(())` when the process had a window.
    pub fn focus_window_of(pid: u32) -> Option<()> {
        let mut search = Search { pid, hwnd: std::ptr::null_mut() };
        unsafe {
            EnumWindows(Some(visit), &mut search as *mut Search as LPARAM);
            if search.hwnd.is_null() {
                return None;
            }
            if IsIconic(search.hwnd) != 0 {
                ShowWindow(search.hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(search.hwnd) == 0 {
                press_alt();
                SetForegroundWindow(search.hwnd);
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(entry: Option<&str>, host: Option<&str>, pid: Option<u32>) -> Session {
        Session {
            session_id: "0b7e-sess_1".into(),
            entrypoint: entry.map(str::to_string),
            host_session_id: host.map(str::to_string),
            pid,
            ..Default::default()
        }
    }

    #[test]
    fn routing_table() {
        assert_eq!(route(None), Route::ClaudeApp);
        assert_eq!(
            route(Some(&session(Some("claude-desktop"), Some("local_abc-1"), Some(5)))),
            Route::Desktop("local_abc-1".into())
        );
        assert_eq!(route(Some(&session(Some("claude-desktop"), None, Some(5)))), Route::ClaudeApp);
        for e in ["claude-desktop-3p", "local-agent"] {
            assert_eq!(
                route(Some(&session(Some(e), Some("local_x"), Some(5)))),
                Route::Desktop("local_x".into()),
                "{e}"
            );
            assert_eq!(route(Some(&session(Some(e), None, Some(5)))), Route::ClaudeApp, "{e}");
        }
        assert_eq!(route(Some(&session(Some("claude-desktop"), Some("a&b=c"), Some(5)))), Route::ClaudeApp);
        assert_eq!(route(Some(&session(Some("claude-vscode"), None, Some(5)))), Route::VsCode("0b7e-sess_1".into()));
        assert_eq!(route(Some(&session(Some("cli"), None, Some(42)))), Route::Terminal(42));
        assert_eq!(route(Some(&session(None, None, Some(42)))), Route::Terminal(42));
        assert_eq!(route(Some(&session(Some("cli"), None, None))), Route::Nothing);
        let mut bad = session(Some("claude-vscode"), None, None);
        bad.session_id = "x/../y".into();
        assert_eq!(route(Some(&bad)), Route::Nothing);
        let mut c = session(None, None, Some(42));
        c.agent = Agent::Codex;
        assert_eq!(route(Some(&c)), Route::Codex("0b7e-sess_1".into()));
        c.session_id = "a?b".into();
        assert_eq!(route(Some(&c)), Route::Nothing);
    }

    #[test]
    fn urls() {
        assert_eq!(desktop_url("local_1"), "claude://code/continue?session=local_1");
        assert_eq!(vscode_url("abc"), "vscode://anthropic.claude-code/open?session=abc");
        assert_eq!(codex_url("019a-b"), "codex://threads/019a-b");
        assert!(safe_id("local_c5964453-e666"));
        assert!(!safe_id(""));
        assert!(!safe_id("a b"));
        assert!(!safe_id("a?b"));
        assert_eq!(url_encode("Fix it, please & thanks!"), "Fix%20it%2C%20please%20%26%20thanks%21");
        assert_eq!(url_encode("a-b_c.d~e\nf"), "a-b_c.d~e%0Af");
        assert_eq!(new_session_url("héllo?").as_deref(), Some("claude://code/new?q=h%C3%A9llo%3F"));
        assert!(new_session_url(&"a".repeat(MAX_NEW_SESSION_TEXT)).is_some());
        assert!(new_session_url(&"a".repeat(MAX_NEW_SESSION_TEXT + 1)).is_none(), "the app would cut it");
        assert_eq!(empty_session_url(None), "claude://code/new");
        assert_eq!(empty_session_url(Some("/Users/a b/app")), "claude://code/new?folder=%2FUsers%2Fa%20b%2Fapp");
        assert!(new_session_url(&"é".repeat(3000)).is_none(), "the link would be too long");
    }

    #[test]
    fn bundles() {
        assert_eq!(bundle_of("/Applications/iTerm.app/Contents/MacOS/iTerm2"), Some("/Applications/iTerm.app"));
        assert_eq!(
            bundle_of(
                "/Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper.app/Contents/MacOS/Code Helper"
            ),
            Some("/Applications/Visual Studio Code.app")
        );
        assert_eq!(bundle_of("/Applications/Ghostty.app"), Some("/Applications/Ghostty.app"));
        assert_eq!(bundle_of("/bin/zsh"), None);
        assert_eq!(bundle_of("/usr/bin/login"), None);
    }

    /// Machine-dependent: run with `cargo test -- --ignored` to see the real walk.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_ancestor_walk() {
        let found = terminal_bundle(std::process::id());
        eprintln!("terminal bundle of this test process: {found:?}");
        assert!(found.is_some());
    }

    #[test]
    fn ancestor_walk() {
        let parents = |p: u32| match p {
            500 => Some(400),
            400 => Some(300),
            300 => Some(200),
            200 => Some(1),
            _ => None,
        };
        let apps = |p: u32| match p {
            300 => Some("/Applications/iTerm.app"),
            200 => Some("/Applications/Other.app"),
            _ => None,
        };
        assert_eq!(walk_ancestors(500, parents, apps), Some("/Applications/iTerm.app"));
        assert_eq!(walk_ancestors(500, parents, |_| None::<()>), None);
        // A loop in the table must end.
        assert_eq!(walk_ancestors(7, |_| Some(8), |_| None::<()>), None);
    }
}
