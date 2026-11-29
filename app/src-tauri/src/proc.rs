//! Runs an external program with a time limit: git for the snapshots, and the
//! Codex or Claude CLI for a second opinion. Never call it on the main thread.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// stderr is kept up to this many bytes.
const MAX_STDERR: usize = 64 * 1024;
/// How long the output may stay open after the program exits.
const DRAIN: Duration = Duration::from_secs(3);

pub struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// stdout was longer than the limit and was cut.
    pub truncated: bool,
}

impl Output {
    /// The first lines of stderr, for an error message.
    pub fn error_text(&self) -> String {
        let text = String::from_utf8_lossy(&self.stderr);
        let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(3).collect();
        lines.join(" ").chars().take(400).collect()
    }
}

/// Runs `cmd` with `stdin` as its input. Keeps at most `max_stdout` bytes of its
/// output. After `timeout` the program and its children are killed and this
/// returns an error. A child left running after the program exits may hold its
/// output open; it gets `DRAIN` to finish, then it is stopped too.
pub fn run(mut cmd: Command, stdin: &[u8], timeout: Duration, max_stdout: usize) -> Result<Output, String> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    own_group(&mut cmd);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let input = stdin.to_vec();
    if let Some(mut pipe) = child.stdin.take() {
        // Never joined: a program that stops reading must not hold this up.
        std::thread::spawn(move || {
            let _ = pipe.write_all(&input);
        });
    }
    let out = child.stdout.take().map(|p| reader(p, max_stdout));
    let err = child.stderr.take().map(|p| reader(p, MAX_STDERR));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if started.elapsed() >= timeout => {
                kill_tree(&mut child);
                return Err(format!("timed out after {} seconds", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(if started.elapsed() < Duration::from_secs(2) {
                10
            } else {
                100
            })),
            Err(e) => return Err(e.to_string()),
        }
    };
    let until = Instant::now() + DRAIN;
    let mut stopped = false;
    let mut take = |p: Option<Pipe>| -> (Vec<u8>, bool) {
        let Some(p) = p else { return Default::default() };
        if p.done.recv_timeout(until.saturating_duration_since(Instant::now())).is_err() && !stopped {
            // Only on Unix: the group cannot have been reused while a member
            // lives, but a Windows process id can belong to another program now.
            #[cfg(unix)]
            kill_group(child.id());
            stopped = true;
            let _ = p.done.recv_timeout(Duration::from_secs(1));
        }
        let data = std::mem::take(&mut *p.data.lock().unwrap_or_else(|e| e.into_inner()));
        data
    };
    let (stdout, truncated) = take(out);
    let (stderr, _) = take(err);
    Ok(Output { success: status.success(), stdout, stderr, truncated })
}

/// A pipe being read: what was read so far, and a signal at its end.
struct Pipe {
    data: Arc<Mutex<(Vec<u8>, bool)>>,
    done: Receiver<()>,
}

/// Reads a pipe to its end, keeping at most `max` bytes, so the program never
/// blocks on a full pipe.
fn reader(mut pipe: impl Read + Send + 'static, max: usize) -> Pipe {
    let (tx, done) = channel();
    let data = Arc::new(Mutex::new((Vec::new(), false)));
    let shared = Arc::clone(&data);
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            let mut d = shared.lock().unwrap_or_else(|e| e.into_inner());
            let room = max.saturating_sub(d.0.len());
            d.0.extend_from_slice(&buf[..n.min(room)]);
            d.1 |= n > room;
        }
        let _ = tx.send(());
    });
    Pipe { data, done }
}

/// A group of its own, so a timeout can stop the program's children too. On
/// Windows no console window opens.
fn own_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Stops what is left of the program's group (Unix) or tree (Windows).
fn kill_group(pid: u32) {
    let pid = pid.to_string();
    #[cfg(unix)]
    let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{pid}")]).stderr(Stdio::null()).status();
    #[cfg(windows)]
    {
        let mut kill = Command::new("taskkill");
        kill.args(["/T", "/F", "/PID", &pid]).stdout(Stdio::null()).stderr(Stdio::null());
        own_group(&mut kill);
        let _ = kill.status();
    }
}

fn kill_tree(child: &mut Child) {
    kill_group(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn passes_stdin_and_keeps_output() {
        let out = run(sh("tr a-z A-Z; echo oops >&2"), b"hello", Duration::from_secs(10), 1024).unwrap();
        assert!(out.success);
        assert_eq!(out.stdout, b"HELLO");
        assert_eq!(out.error_text(), "oops");
        let out = run(sh("exit 3"), b"", Duration::from_secs(10), 1024).unwrap();
        assert!(!out.success);
    }

    #[test]
    fn cuts_long_output() {
        let out = run(sh("head -c 100000 /dev/zero"), b"", Duration::from_secs(10), 1000).unwrap();
        assert_eq!((out.stdout.len(), out.truncated), (1000, true));
    }

    #[test]
    fn a_child_left_running_does_not_hold_it_up() {
        let started = Instant::now();
        let out = run(sh("sleep 30 & echo done"), b"", Duration::from_secs(60), 1024).unwrap();
        assert_eq!((out.success, out.stdout.as_slice()), (true, b"done\n".as_slice()));
        assert!(started.elapsed() < DRAIN + Duration::from_secs(3), "{:?}", started.elapsed());
    }

    #[test]
    fn a_program_that_does_not_read_its_input() {
        let big = vec![b'x'; 1024 * 1024];
        let out = run(sh("echo ok"), &big, Duration::from_secs(10), 1024).unwrap();
        assert_eq!(out.stdout, b"ok\n");
    }

    #[test]
    fn kills_after_the_timeout() {
        let started = Instant::now();
        let err = run(sh("sleep 30 & sleep 30"), b"", Duration::from_millis(300), 1024).err().unwrap();
        assert!(err.contains("timed out"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
