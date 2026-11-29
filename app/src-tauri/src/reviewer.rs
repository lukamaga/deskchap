//! The reviewers: your own Codex CLI and Claude Code, found on this machine and
//! run read-only in the session folder. A run uses your own plan.

use crate::proc;
use crate::settings::Effort;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// A review or an answer takes at most this long.
pub const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// The output is read up to this many bytes.
const MAX_OUTPUT: usize = 4 * 1024 * 1024;
/// The hooks of a review run see `DESKCHAP_OFF` and send nothing. Copies from
/// 1.0.0, which do not know it, post here: nothing can listen on port 0, so the
/// connection fails at once and the token header never leaves the machine's
/// network stack.
const NOWHERE: &str = "http://127.0.0.1:0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Codex,
    Claude,
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Codex => "Codex",
            Tool::Claude => "Claude",
        }
    }

    fn file_names(self) -> &'static [&'static str] {
        match (self, cfg!(windows)) {
            (Tool::Codex, false) => &["codex"],
            (Tool::Codex, true) => &["codex.exe", "codex.cmd"],
            (Tool::Claude, false) => &["claude"],
            (Tool::Claude, true) => &["claude.exe", "claude.cmd"],
        }
    }
}

/// `v20.18.0` or `2.1.331` as numbers, for picking the newest folder.
fn version(name: &str) -> Vec<u64> {
    name.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect()
}

/// The subfolders of `dir`, newest version first.
fn newest_first(dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort_by_key(|p| std::cmp::Reverse(version(&p.file_name().unwrap_or_default().to_string_lossy())));
    dirs
}

/// System folders where CLIs are often installed.
const SYSTEM_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// Folders where CLIs are often installed. An app started from Finder or at
/// login gets only a short PATH, so these are searched after it.
fn usual_dirs(home: &Path, system: &[&str]) -> Vec<PathBuf> {
    let mut dirs = if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home.join("AppData/Roaming"));
        vec![appdata.join("npm"), home.join(".local/bin")]
    } else {
        let mut d = vec![home.join(".local/bin"), home.join(".claude/local")];
        d.extend(system.iter().map(PathBuf::from));
        d.extend([home.join(".npm-global/bin"), home.join(".bun/bin"), home.join(".volta/bin")]);
        d
    };
    dirs.extend(newest_first(&home.join(".nvm/versions/node")).into_iter().map(|d| d.join("bin")));
    dirs
}

/// The copies inside the desktop apps.
fn app_copies(tool: Tool, home: &Path) -> Vec<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Vec::new();
    }
    match tool {
        Tool::Codex => ["/Applications", &home.join("Applications").to_string_lossy()]
            .iter()
            .map(|a| Path::new(a).join("ChatGPT.app/Contents/Resources/codex-cli/bin/codex"))
            .collect(),
        Tool::Claude => newest_first(&home.join("Library/Application Support/Claude/claude-code"))
            .iter()
            .flat_map(|v| newest_first(v))
            .map(|d| d.join("claude.app/Contents/MacOS/claude"))
            .collect(),
    }
}

fn runnable(p: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(p) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The CLI on PATH, else in the usual folders, else inside the desktop app.
pub fn find(tool: Tool, home: &Path) -> Option<PathBuf> {
    find_in(tool, home, std::env::var_os("PATH"), &SYSTEM_DIRS)
}

fn find_in(tool: Tool, home: &Path, path: Option<OsString>, system: &[&str]) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = path.map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(usual_dirs(home, system));
    let on_path = dirs.iter().flat_map(|d| tool.file_names().iter().map(move |n| d.join(n)));
    on_path.chain(app_copies(tool, home)).find(|p| runnable(p))
}

/// `codex exec`, read-only, in `folder`. With a schema it is a review whose
/// result goes to `out`; without one it is a plain question.
pub fn codex_args(folder: &Path, effort: Effort, schema: Option<&Path>, out: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = ["exec", "-s", "read-only", "--ephemeral", "--skip-git-repo-check", "-C"]
        .into_iter()
        .map(OsString::from)
        .collect();
    a.push(folder.into());
    a.push("-c".into());
    a.push(format!("model_reasoning_effort={}", effort.codex()).into());
    if let Some(s) = schema {
        a.push("--output-schema".into());
        a.push(s.into());
    }
    a.push("-o".into());
    a.push(out.into());
    a.push("-".into());
    a
}

/// `claude -p` in plan mode with only the read-only tools, no MCP servers and
/// no saved session. Only your user settings load, not the reviewed project's
/// own, and no hooks run. The prompt goes on stdin.
pub fn claude_args(effort: Effort, schema: &str) -> Vec<OsString> {
    let effort = effort.claude();
    let tools = "Read,Grep,Glob";
    ["-p", "--permission-mode", "plan", "--tools", tools, "--allowedTools", tools, "--strict-mcp-config"]
        .into_iter()
        .chain(["--setting-sources", "user", "--settings", r#"{"disableAllHooks":true}"#])
        .chain(["--no-session-persistence", "--effort", effort, "--json-schema", schema, "--output-format", "json"])
        .map(OsString::from)
        .collect()
}

/// A temporary folder for the schema and the result, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<TempDir, String> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("deskchap-review-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make a temporary folder: {e}"))?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn command(program: &Path, folder: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(folder);
    // A CLI installed with npm is a script that needs `node` from its own folder.
    let mut path: Vec<PathBuf> = program.parent().map(Path::to_path_buf).into_iter().collect();
    path.extend(std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect::<Vec<_>>()).unwrap_or_default());
    if let Ok(p) = std::env::join_paths(path) {
        cmd.env("PATH", p);
    }
    // A Claude Code started inside a session must not think it is nested.
    cmd.env_remove("CLAUDECODE").env_remove("CLAUDE_CODE_ENTRYPOINT");
    // Deskchap's own hooks and hooks module, and the Codex hook, do nothing in a
    // review or an answer: no file reads, no requests. NOWHERE is for copies
    // that do not know DESKCHAP_OFF.
    cmd.env("DESKCHAP_OFF", "1").env("DESKCHAP_URL", NOWHERE);
    // Such an old start script finds no app at NOWHERE: it must not download one
    // or reopen the running app, which would show a hidden pet. DESKCHAP_APP is
    // a path inside the CLI's own file, which cannot exist on any system, so the
    // script finds no app to start and then stops, as DESKCHAP_APP is set.
    cmd.env("DESKCHAP_NO_DOWNLOAD", "1").env("DESKCHAP_APP", no_app(program));
    cmd
}

/// A path that cannot exist: a name inside the file `program`.
fn no_app(program: &Path) -> PathBuf {
    program.join("deskchap-no-app")
}

/// Runs a review: Codex with the schema file and the result file, Claude with
/// the schema inline and its JSON reply on stdout. Returns the raw result.
pub fn review(
    tool: Tool,
    program: &Path,
    folder: &Path,
    effort: Effort,
    prompt: &str,
    schema: &str,
) -> Result<String, String> {
    let tmp = TempDir::new()?;
    let out = tmp.0.join("result.json");
    let args = match tool {
        Tool::Codex => {
            let file = tmp.0.join("schema.json");
            std::fs::write(&file, schema).map_err(|e| format!("cannot write the schema: {e}"))?;
            codex_args(folder, effort, Some(&file), &out)
        }
        Tool::Claude => claude_args(effort, schema),
    };
    let mut cmd = command(program, folder);
    cmd.args(args);
    let run = proc::run(cmd, prompt.as_bytes(), TIMEOUT, MAX_OUTPUT).map_err(|e| format!("{}: {e}", tool.name()))?;
    let written = std::fs::read_to_string(&out).unwrap_or_default();
    let text = if written.trim().is_empty() { String::from_utf8_lossy(&run.stdout).into_owned() } else { written };
    if !run.success && (tool == Tool::Codex || text.trim().is_empty()) {
        return Err(format!("{} failed: {}", tool.name(), run.error_text()));
    }
    Ok(text)
}

/// Asks Codex a question about `folder`, read-only. Returns its answer.
pub fn ask(program: &Path, folder: &Path, effort: Effort, question: &str) -> Result<String, String> {
    let tmp = TempDir::new()?;
    let out = tmp.0.join("answer.txt");
    let mut cmd = command(program, folder);
    cmd.args(codex_args(folder, effort, None, &out));
    let run = proc::run(cmd, question.as_bytes(), TIMEOUT, MAX_OUTPUT).map_err(|e| format!("Codex: {e}"))?;
    if !run.success {
        return Err(format!("Codex failed: {}", run.error_text()));
    }
    let answer = std::fs::read_to_string(&out).unwrap_or_default();
    let answer = if answer.trim().is_empty() { String::from_utf8_lossy(&run.stdout).into_owned() } else { answer };
    Ok(answer.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(a: &[OsString]) -> Vec<String> {
        a.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn codex_command_is_read_only() {
        let a =
            codex_args(Path::new("/work/app"), Effort::Max, Some(Path::new("/t/schema.json")), Path::new("/t/r.json"));
        assert_eq!(
            strings(&a),
            [
                "exec",
                "-s",
                "read-only",
                "--ephemeral",
                "--skip-git-repo-check",
                "-C",
                "/work/app",
                "-c",
                "model_reasoning_effort=xhigh",
                "--output-schema",
                "/t/schema.json",
                "-o",
                "/t/r.json",
                "-"
            ]
        );
        let ask = strings(&codex_args(Path::new("/w"), Effort::Low, None, Path::new("/t/a.txt")));
        assert!(!ask.contains(&"--output-schema".to_string()));
        assert!(ask.contains(&"model_reasoning_effort=low".to_string()) && ask.contains(&"read-only".to_string()));
    }

    #[test]
    fn claude_command_is_plan_mode() {
        assert_eq!(
            strings(&claude_args(Effort::High, "{}")),
            [
                "-p",
                "--permission-mode",
                "plan",
                "--tools",
                "Read,Grep,Glob",
                "--allowedTools",
                "Read,Grep,Glob",
                "--strict-mcp-config",
                "--setting-sources",
                "user",
                "--settings",
                r#"{"disableAllHooks":true}"#,
                "--no-session-persistence",
                "--effort",
                "high",
                "--json-schema",
                "{}",
                "--output-format",
                "json"
            ]
        );
        assert!(strings(&claude_args(Effort::Max, "{}")).contains(&"max".to_string()));
        // --bare would skip the OAuth login of your plan.
        let args = strings(&claude_args(Effort::Low, "{}"));
        assert!(!args.contains(&"--bare".to_string()));
        let at = args.iter().position(|a| a == "--settings").unwrap();
        let settings: serde_json::Value = serde_json::from_str(&args[at + 1]).unwrap();
        assert_eq!(settings, serde_json::json!({"disableAllHooks": true}));
    }

    #[test]
    fn effort_levels() {
        let codex: Vec<&str> =
            [Effort::Low, Effort::Medium, Effort::High, Effort::Max].iter().map(|e| e.codex()).collect();
        let claude: Vec<&str> =
            [Effort::Low, Effort::Medium, Effort::High, Effort::Max].iter().map(|e| e.claude()).collect();
        assert_eq!(codex, ["low", "medium", "high", "xhigh"]);
        assert_eq!(claude, ["low", "medium", "high", "max"]);
    }

    #[test]
    fn versions_sort_as_numbers() {
        assert!(version("v20.18.0") > version("v9.11.2"));
        assert!(version("2.1.331") > version("2.1.177"));
    }

    #[cfg(unix)]
    #[test]
    fn finds_on_path_then_in_the_usual_folders() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("deskchap-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (bin, home) = (root.join("bin"), root.join("home"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(home.join(".nvm/versions/node/v9.0.0/bin")).unwrap();
        std::fs::create_dir_all(home.join(".nvm/versions/node/v20.1.0/bin")).unwrap();
        let make = |p: PathBuf, mode: u32| {
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p
        };
        let old = make(home.join(".nvm/versions/node/v9.0.0/bin/claude"), 0o755);
        let new = make(home.join(".nvm/versions/node/v20.1.0/bin/claude"), 0o755);
        assert_eq!(
            find_in(Tool::Claude, &home, Some(bin.clone().into()), &[]),
            Some(new.clone()),
            "the newest node first"
        );
        make(bin.join("claude"), 0o644);
        assert_eq!(find_in(Tool::Claude, &home, Some(bin.clone().into()), &[]), Some(new), "not runnable");
        let first = make(bin.join("claude"), 0o755);
        assert_eq!(find_in(Tool::Claude, &home, Some(bin.into()), &[]), Some(first), "PATH first");
        let _ = old;
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Without Claude Code on PATH or in the usual folders: the newest copy
    /// inside the Claude desktop app.
    #[cfg(target_os = "macos")]
    #[test]
    fn finds_the_claude_inside_the_desktop_app() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("deskchap-find-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let base = home.join("Library/Application Support/Claude/claude-code");
        let mut made = Vec::new();
        for v in ["2.1.177/aaa", "2.1.331/5cdc", "2.1.40/bbb"] {
            let dir = base.join(v).join("claude.app/Contents/MacOS");
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join("claude");
            std::fs::write(&p, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            made.push(p);
        }
        assert_eq!(find_in(Tool::Claude, &home, None, &[]), Some(made[1].clone()), "the newest version");
        // A copy on PATH comes first.
        let bin = home.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let on_path = bin.join("claude");
        std::fs::write(&on_path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&on_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(find_in(Tool::Claude, &home, Some(bin.into()), &[]), Some(on_path));
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Fake CLIs that record their arguments and stdin and write a result.
    #[cfg(unix)]
    #[test]
    fn runs_a_fake_codex_and_claude() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("deskchap-fake-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let fake = root.join("codex");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{log}'\ncat > '{log}.in'\necho \"$DESKCHAP_OFF $DESKCHAP_URL $DESKCHAP_APP $DESKCHAP_NO_DOWNLOAD\" > '{log}.url'\n\
             while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done\nprintf '{{\"findings\":[]}}' > \"$out\"\n",
            log = root.join("log").display()
        );
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let got = review(Tool::Codex, &fake, &root, Effort::Medium, "the prompt", "{\"type\":\"object\"}").unwrap();
        assert_eq!(got, "{\"findings\":[]}");
        let args = std::fs::read_to_string(root.join("log")).unwrap();
        assert!(
            args.starts_with("exec\n-s\nread-only\n") && args.contains("model_reasoning_effort=medium\n"),
            "{args}"
        );
        assert_eq!(std::fs::read_to_string(root.join("log.in")).unwrap(), "the prompt");
        let env = std::fs::read_to_string(root.join("log.url")).unwrap();
        let no_app = fake.join("deskchap-no-app");
        assert_eq!(env.trim(), format!("1 http://127.0.0.1:0 {} 1", no_app.display()), "hooks are off");
        assert!(!no_app.exists(), "the start script finds no app");
        // Ask Codex: the same read-only run without a schema; the answer is the -o file.
        assert_eq!(ask(&fake, &root, Effort::Low, "where?").unwrap(), "{\"findings\":[]}");
        let args = std::fs::read_to_string(root.join("log")).unwrap();
        assert!(!args.contains("--output-schema") && args.contains("model_reasoning_effort=low\n"), "{args}");
        assert_eq!(std::fs::read_to_string(root.join("log.in")).unwrap(), "where?");
        // A fake Claude answers on stdout, with the schema inline and the prompt on stdin.
        let claude = root.join("claude");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{log}'\ncat > '{log}.in'\npwd > '{log}.pwd'\n\
             printf '{{\"type\":\"result\",\"structured_output\":{{\"findings\":[]}}}}'\n",
            log = root.join("clog").display()
        );
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        let got = review(Tool::Claude, &claude, &root, Effort::Max, "review this", "{\"s\":1}").unwrap();
        assert_eq!(crate::review::parse(Tool::Claude, &got).unwrap(), []);
        let args = std::fs::read_to_string(root.join("clog")).unwrap();
        assert_eq!(args, strings(&claude_args(Effort::Max, "{\"s\":1}")).join("\n") + "\n");
        assert_eq!(std::fs::read_to_string(root.join("clog.in")).unwrap(), "review this");
        let pwd = std::fs::read_to_string(root.join("clog.pwd")).unwrap();
        assert_eq!(Path::new(pwd.trim()).canonicalize().unwrap(), root.canonicalize().unwrap(), "in the folder");
        // A failing run is an error with its message.
        std::fs::write(&fake, "#!/bin/sh\necho 'not logged in' >&2\nexit 1\n").unwrap();
        let err = review(Tool::Codex, &fake, &root, Effort::Medium, "p", "{}").unwrap_err();
        assert_eq!(err, "Codex failed: not logged in");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
