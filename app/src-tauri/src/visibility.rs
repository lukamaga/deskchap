//! The show rule: with `show = "with-claude"` the pet is visible while any process
//! named `claude` or `Claude` (`claude.exe` on Windows) runs.

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// Case-insensitive exact match on the process name.
pub fn is_claude_process(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "claude" || n == "claude.exe"
}

/// Refreshes the process list (names only) and looks for Claude.
pub fn claude_running(sys: &mut System) -> bool {
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    sys.processes().values().any(|p| is_claude_process(&p.name().to_string_lossy()))
}

/// Whether the pet window should be on screen.
pub fn should_show(show: &str, claude_running: bool, hidden_for_now: bool, has_pet: bool) -> bool {
    has_pet && !hidden_for_now && (show == crate::settings::SHOW_ALWAYS || claude_running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_names() {
        for n in ["claude", "Claude", "CLAUDE", "claude.exe", "Claude.EXE"] {
            assert!(is_claude_process(n), "{n}");
        }
        for n in ["claude-code", "Claude Helper", "node", "claude.app", "xclaude", ""] {
            assert!(!is_claude_process(n), "{n}");
        }
    }

    #[test]
    fn show_rule() {
        assert!(should_show("with-claude", true, false, true));
        assert!(!should_show("with-claude", false, false, true));
        assert!(should_show("always", false, false, true));
        assert!(!should_show("always", true, true, true));
        assert!(!should_show("always", true, false, false));
    }

    #[test]
    fn process_scan_runs() {
        // Smoke check only: the result depends on the machine.
        let mut sys = System::new();
        let _ = claude_running(&mut sys);
        assert!(!sys.processes().is_empty());
    }
}
