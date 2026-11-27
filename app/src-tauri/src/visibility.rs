//! The show rule: with `show = "with-claude"` the pet is visible while any process
//! named `claude` or `Claude` (`claude.exe` on Windows) runs.

use std::time::{Duration, Instant};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// With no Claude process known and no need to know at once, every process is
/// scanned this often.
const IDLE_SCAN_EVERY: Duration = Duration::from_secs(20);

/// Case-insensitive exact match on the process name.
pub fn is_claude_process(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "claude" || n == "claude.exe"
}

/// Looks for Claude cheaply. While Claude runs it checks only the remembered
/// pids, and scans every process again when one of them exited or is no longer
/// Claude (a restart gets a new pid). While none runs it scans every process on
/// each call when `eager`, else every 20 s.
#[derive(Default)]
pub struct ClaudeWatch {
    sys: System,
    pids: Vec<Pid>,
    scanned: Option<Instant>,
}

impl ClaudeWatch {
    /// `eager`: the answer decides whether the pet shows, so a Claude that
    /// starts is found on the next call.
    pub fn running(&mut self, now: Instant, eager: bool) -> bool {
        let scan = if self.pids.is_empty() {
            eager || self.scanned.is_none_or(|t| now.duration_since(t) >= IDLE_SCAN_EVERY)
        } else {
            !self.known_alive()
        };
        if scan {
            self.sys.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
            self.pids = self.sys.processes().iter().filter(|(_, p)| is_claude(p)).map(|(pid, _)| *pid).collect();
            self.scanned = Some(now);
        }
        !self.pids.is_empty()
    }

    /// Refreshes only the remembered pids (names only). False when one of them
    /// exited or now belongs to another program.
    fn known_alive(&mut self) -> bool {
        self.sys.refresh_processes_specifics(ProcessesToUpdate::Some(&self.pids), true, ProcessRefreshKind::nothing());
        self.pids.iter().all(|pid| self.sys.process(*pid).is_some_and(is_claude))
    }
}

fn is_claude(p: &sysinfo::Process) -> bool {
    is_claude_process(&p.name().to_string_lossy())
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
        let mut w = ClaudeWatch::default();
        let t0 = Instant::now();
        let s = |n| t0 + Duration::from_secs(n);
        w.running(t0, false);
        assert!(!w.sys.processes().is_empty());
        // No Claude known: scanned every 20 s, or on every call when eager.
        w.pids.clear();
        w.running(s(2), false);
        assert_eq!(w.scanned, Some(t0));
        w.running(s(4), true);
        assert_eq!(w.scanned, Some(s(4)));
        w.pids.clear();
        w.running(s(6), false);
        assert_eq!(w.scanned, Some(s(4)));
        w.running(s(24), false);
        assert_eq!(w.scanned, Some(s(24)));
    }

    #[test]
    fn a_gone_pid_scans_again() {
        let mut w = ClaudeWatch { pids: vec![Pid::from_u32(u32::MAX - 1)], ..Default::default() };
        let t0 = Instant::now();
        w.scanned = Some(t0);
        w.running(t0 + Duration::from_secs(2), false);
        assert_eq!(w.scanned, Some(t0 + Duration::from_secs(2)));
        assert!(!w.pids.contains(&Pid::from_u32(u32::MAX - 1)));
    }
}
