//! Watch Codex sessions: Deskchap's hook script and its groups in Codex's
//! `hooks.json`.
//!
//! `enable` writes the hook script (`~/.deskchap/codex-hook.sh`, on Windows
//! `codex-hook.ps1`) and adds one hook group per event to `~/.codex/hooks.json`,
//! after the groups already there, so their trust keys stay the same. `CODEX_HOME` is not read: an app started from Finder or at
//! login does not get the shell's variables, so the folder would depend on how
//! the app was started. `disable` removes
//! exactly those groups, recognised by their command. The rest of the file keeps
//! its order, and every part this module does not change is copied as written.
//! Codex runs new hooks only after the user trusts them: this module never
//! writes trust entries and never touches `config.toml`.

use serde::de::{Deserializer, MapAccess, Visitor};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::Value;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(not(windows))]
const SCRIPT: &str = include_str!("../resources/codex-hook.sh");
#[cfg(windows)]
const SCRIPT: &str = include_str!("../resources/codex-hook.ps1");
const SCRIPT_NAME: &str = if cfg!(windows) { "codex-hook.ps1" } else { "codex-hook.sh" };
/// The copy of `hooks.json` from just before a change, next to it.
const BACKUP: &str = "hooks.json.deskchap-backup";
/// What follows the program in the Windows command, before the script.
const POWERSHELL_ARGS: &str = "-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File";

/// The events Deskchap hooks, each with its handler timeout in seconds.
const EVENTS: [(&str, u32); 9] = [
    ("SessionStart", 5),
    ("UserPromptSubmit", 5),
    ("PreToolUse", 5),
    ("PermissionRequest", 5),
    ("PostToolUse", 5),
    ("PostModelRequest", 5),
    ("Stop", 5),
    ("Interrupt", 1),
    ("SessionEnd", 1),
];

/// What `enable` did.
pub struct EnableOutcome {
    /// The hooks file that holds Deskchap's groups.
    pub hooks_file: PathBuf,
    /// The copy of the hooks file from just before this change, when there was one.
    pub backup: Option<PathBuf>,
    /// Codex runs the hooks only after the user trusts them (`/hooks` in the CLI,
    /// Settings > Hooks in the app).
    pub needs_trust: bool,
}

/// Writes the hook script and adds Deskchap's groups to Codex's `hooks.json`.
/// Refuses a file that is not valid JSON or has top-level keys Codex does not
/// allow, and leaves it as it is.
pub fn enable(home: &Path) -> Result<EnableOutcome, String> {
    enable_in(home, &codex_dir(home))
}

/// Removes Deskchap's groups from Codex's `hooks.json`.
pub fn disable(home: &Path) -> Result<(), String> {
    disable_in(home, &codex_dir(home))
}

/// Whether Codex's `hooks.json` has any of Deskchap's groups.
pub fn is_enabled(home: &Path) -> bool {
    is_enabled_in(home, &codex_dir(home))
}

/// Writes the hook script again when it is not the one of this version, so an
/// update reaches hooks turned on by an older one. Codex trusts the command in
/// `hooks.json`, which stays the same. Returns true when it wrote the script.
pub fn update_script(home: &Path) -> Result<bool, String> {
    if fs::read(script_path(home)).is_ok_and(|now| now == SCRIPT.as_bytes()) {
        return Ok(false);
    }
    write_script(home).map(|()| true)
}

fn codex_dir(home: &Path) -> PathBuf {
    home.join(".codex")
}

fn enable_in(home: &Path, codex: &Path) -> Result<EnableOutcome, String> {
    let hooks_file = codex.join("hooks.json");
    let backup = codex.join(BACKUP);
    let existing = read(&hooks_file)?;
    let existed = existing.is_some();
    let mut file = existing.unwrap_or_default();
    let command = hook_command(home)?;
    write_script(home)?;
    let changed = add_ours(&mut file, &command)?;
    // The file as it is now, replacing an older copy.
    let backup = (changed && existed).then_some(backup);
    if let Some(b) = &backup {
        fs::copy(&hooks_file, b).map_err(|e| format!("Cannot write {}: {e}", b.display()))?;
    }
    if changed {
        save(&hooks_file, &file)?;
    }
    Ok(EnableOutcome { hooks_file, backup, needs_trust: true })
}

fn write_script(home: &Path) -> Result<(), String> {
    let script = script_path(home);
    write_atomic(&script, SCRIPT.as_bytes(), executable())
        .map_err(|e| format!("Cannot write {}: {e}", script.display()))
}

/// Adds our group to each of our events that has none, after the groups
/// already there. Returns true when it added any.
fn add_ours(file: &mut HooksFile, command: &str) -> Result<bool, String> {
    let mut changed = false;
    for (event, timeout) in EVENTS {
        let i = match file.events.iter().position(|(name, _)| name == event) {
            Some(i) => i,
            None => {
                file.events.push((event.to_string(), Vec::new()));
                file.events.len() - 1
            }
        };
        let groups = &mut file.events[i].1;
        if !groups.iter().any(|group| is_ours(group, command)) {
            groups.push(our_group(command, timeout).map_err(|e| e.to_string())?);
            changed = true;
        }
    }
    Ok(changed)
}

fn disable_in(home: &Path, codex: &Path) -> Result<(), String> {
    let path = codex.join("hooks.json");
    let Some(mut file) = read(&path)? else {
        return Ok(());
    };
    let command = hook_command(home)?;
    let mut changed = false;
    file.events.retain_mut(|(_, groups)| {
        let before = groups.len();
        groups.retain(|group| !is_ours(group, &command));
        changed |= groups.len() < before;
        // Drop an event only when removing ours left it empty.
        !groups.is_empty() || before == 0
    });
    if changed {
        save(&path, &file)?;
    }
    Ok(())
}

fn is_enabled_in(home: &Path, codex: &Path) -> bool {
    let (Ok(Some(file)), Ok(command)) = (read(&codex.join("hooks.json")), hook_command(home)) else {
        return false;
    };
    file.events.iter().any(|(_, groups)| groups.iter().any(|group| is_ours(group, &command)))
}

fn script_path(home: &Path) -> PathBuf {
    home.join(".deskchap").join(SCRIPT_NAME)
}

/// The handler's command for this system.
fn hook_command(home: &Path) -> Result<String, String> {
    let script = script_path(home);
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        windows_command(&script, &root)
    } else {
        unix_command(&script)
    }
}

/// Codex runs a command with `sh -lc`: the script path, quoted only when it
/// needs it.
fn unix_command(script: &Path) -> Result<String, String> {
    let path = script.to_str().ok_or("The home folder path is not valid UTF-8")?;
    let plain = path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    Ok(if plain { path.to_string() } else { format!("'{}'", path.replace('\'', r"'\''")) })
}

/// On Windows Codex runs a command with `cmd.exe /C`, or with PowerShell when
/// the user set it as the shell. The command is Windows PowerShell running the
/// script, written so both read it the same way: the program unquoted (a
/// quoted first word is a string to PowerShell) and the script in double
/// quotes. A path with `%` (cmd), `$` or a backquote (PowerShell) would change
/// in one of them, so it is refused.
fn windows_command(script: &Path, system_root: &str) -> Result<String, String> {
    let path = script.to_str().ok_or("The home folder path is not valid UTF-8")?;
    if path.contains(['%', '$', '`', '"']) {
        return Err(format!("The path {path} has a %, $, ` or \" in it, which the shell would change"));
    }
    let program = format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    let plain = program.bytes().all(|b| b.is_ascii_alphanumeric() || b"\\:._-".contains(&b));
    let program = if plain { program.as_str() } else { "powershell.exe" };
    Ok(format!("{program} {POWERSHELL_ARGS} \"{path}\""))
}

/// A group is Deskchap's when it has handlers and each runs our command.
fn is_ours(group: &RawValue, command: &str) -> bool {
    let Ok(group) = serde_json::from_str::<Value>(group.get()) else {
        return false;
    };
    match group.get("hooks").and_then(Value::as_array) {
        Some(handlers) if !handlers.is_empty() => {
            handlers.iter().all(|h| h.get("command").and_then(Value::as_str) == Some(command))
        }
        _ => false,
    }
}

#[derive(Serialize)]
struct Group<'a> {
    hooks: [Handler<'a>; 1],
}

#[derive(Serialize)]
struct Handler<'a> {
    r#type: &'a str,
    command: &'a str,
    r#async: bool,
    timeout: u32,
}

fn our_group(command: &str, timeout: u32) -> Result<Box<RawValue>, serde_json::Error> {
    let group = Group { hooks: [Handler { r#type: "command", command, r#async: true, timeout }] };
    // Indented for its place in the file: in an event's list inside "hooks".
    let text = serde_json::to_string_pretty(&group)?.replace('\n', "\n      ");
    RawValue::from_string(text)
}

/// `hooks.json`: its top-level entries in file order, and each event's groups,
/// all as written.
#[derive(Default)]
struct HooksFile {
    top: Vec<(String, Box<RawValue>)>,
    events: Vec<(String, Vec<Box<RawValue>>)>,
}

impl HooksFile {
    /// Parses the file, or says why Codex would not take it.
    fn parse(text: &str) -> Result<Self, String> {
        let Entries(top) = serde_json::from_str(text).map_err(|e| format!("is not valid JSON ({e})"))?;
        // Codex refuses any other top-level key.
        if let Some((key, _)) = top.iter().find(|(key, _)| key != "description" && key != "hooks") {
            return Err(format!("has an unknown top-level key \"{key}\""));
        }
        let mut events = Vec::new();
        if let Some((_, hooks)) = top.iter().find(|(key, _)| key == "hooks") {
            let Entries(list) =
                serde_json::from_str(hooks.get()).map_err(|e| format!("has \"hooks\" that is not an object ({e})"))?;
            for (event, groups) in list {
                let groups = serde_json::from_str(groups.get())
                    .map_err(|e| format!("has \"{event}\" that is not a list ({e})"))?;
                events.push((event, groups));
            }
        }
        Ok(HooksFile { top, events })
    }
}

impl Serialize for HooksFile {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let events = Events(&self.events);
        let mut map = s.serialize_map(None)?;
        for (key, value) in &self.top {
            if key == "hooks" {
                map.serialize_entry(key, &events)?;
            } else {
                map.serialize_entry(key, value)?;
            }
        }
        if !self.top.iter().any(|(key, _)| key == "hooks") {
            map.serialize_entry("hooks", &events)?;
        }
        map.end()
    }
}

struct Events<'a>(&'a [(String, Vec<Box<RawValue>>)]);

impl Serialize for Events<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_map(self.0.iter().map(|(event, groups)| (event, groups)))
    }
}

/// A JSON object's entries in file order, each value as written.
struct Entries(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Entries {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Of;
        impl<'de> Visitor<'de> for Of {
            type Value = Entries;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entries, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }
        d.deserialize_map(Of)
    }
}

/// Reads `hooks.json`; `None` when it does not exist.
fn read(path: &Path) -> Result<Option<HooksFile>, String> {
    match fs::read_to_string(path) {
        Ok(text) => HooksFile::parse(&text)
            .map(Some)
            .map_err(|why| format!("{} {why}. Deskchap did not change it.", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read {}: {e}", path.display())),
    }
}

/// Writes `hooks.json` as pretty JSON. A symbolic link is followed, and the
/// file keeps its permissions.
fn save(path: &Path, file: &HooksFile) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(file).map_err(|e| e.to_string())?;
    text.push('\n');
    let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let permissions = fs::metadata(&target).ok().map(|m| m.permissions());
    write_atomic(&target, text.as_bytes(), permissions).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}

/// Writes `bytes` to `path` through a temporary file in the same folder and a
/// rename.
fn write_atomic(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("deskchap-{}.tmp", std::process::id()));
    let result = fs::write(&tmp, bytes)
        .and_then(|()| permissions.map_or(Ok(()), |p| fs::set_permissions(&tmp, p)))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(unix)]
fn executable() -> Option<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt;
    Some(fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn executable() -> Option<fs::Permissions> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("deskchap-codex-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    fn hooks_text(home: &Path) -> String {
        fs::read_to_string(home.join(".codex/hooks.json")).unwrap()
    }

    fn hooks_value(home: &Path) -> Value {
        serde_json::from_str(&hooks_text(home)).unwrap()
    }

    /// A user's file, written the way serde_json writes pretty JSON.
    const USER_FILE: &str = r#"{
  "description": "my hooks",
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "notify-me",
            "timeout": 30
          }
        ]
      }
    ],
    "PreCompact": [
      {
        "matcher": "auto",
        "hooks": [
          {
            "type": "command",
            "command": "save-notes"
          }
        ]
      }
    ]
  }
}
"#;

    #[test]
    fn creates_the_file_and_the_script() {
        let t = tmp("create");
        let home = &t.0;
        let out = enable_in(home, &home.join(".codex")).unwrap();
        assert_eq!(out.hooks_file, home.join(".codex/hooks.json"));
        assert!(out.backup.is_none());
        assert!(out.needs_trust);

        let script = script_path(home);
        assert_eq!(fs::read_to_string(&script).unwrap(), SCRIPT);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);
        }

        let command = hook_command(home).unwrap();
        let v = hooks_value(home);
        let hooks = v["hooks"].as_object().unwrap();
        assert_eq!(hooks.len(), 9);
        for (event, timeout) in EVENTS {
            let want = serde_json::json!([{ "hooks": [
                { "type": "command", "command": command, "async": true, "timeout": timeout }
            ] }]);
            assert_eq!(hooks[event], want, "{event}");
        }
        assert_eq!(v["hooks"]["Interrupt"][0]["hooks"][0]["timeout"], 1);
        assert_eq!(v["hooks"]["SessionEnd"][0]["hooks"][0]["timeout"], 1);
        // Handler keys in the contract's order.
        assert!(hooks_text(home).contains(&format!(
            "\"type\": \"command\",\n            \"command\": {},\n            \"async\": true,",
            serde_json::to_string(&command).unwrap()
        )));
        assert!(is_enabled_in(home, &home.join(".codex")));
    }

    #[test]
    fn merges_after_the_user_groups() {
        let t = tmp("merge");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("hooks.json"), USER_FILE).unwrap();
        assert!(!is_enabled_in(home, &codex));

        let out = enable_in(home, &codex).unwrap();
        assert_eq!(out.backup, Some(codex.join("hooks.json.deskchap-backup")));
        assert_eq!(fs::read_to_string(codex.join("hooks.json.deskchap-backup")).unwrap(), USER_FILE);

        let text = hooks_text(home);
        let v = hooks_value(home);
        assert_eq!(v["description"], "my hooks");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "notify-me");
        assert_eq!(stop[1]["hooks"][0]["command"], hook_command(home).unwrap());
        assert_eq!(v["hooks"]["PreCompact"].as_array().unwrap().len(), 1);
        // Key order kept: the user's keys first, as they were; new events after.
        let at = |s: &str| text.find(s).unwrap();
        assert!(at("\"description\"") < at("\"hooks\": {"));
        assert!(at("\"Stop\"") < at("\"PreCompact\"") && at("\"PreCompact\"") < at("\"SessionStart\""));
        assert!(text.contains("\"matcher\": \"auto\",\n        \"hooks\""));
    }

    #[test]
    fn enable_twice_changes_nothing() {
        let t = tmp("twice");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("hooks.json"), USER_FILE).unwrap();
        enable_in(home, &codex).unwrap();
        let first = hooks_text(home);
        fs::write(codex.join("hooks.json.deskchap-backup"), "kept").unwrap();
        let out = enable_in(home, &codex).unwrap();
        assert_eq!(hooks_text(home), first);
        assert!(out.backup.is_none(), "nothing changed, so no backup to name");
        assert_eq!(fs::read_to_string(codex.join("hooks.json.deskchap-backup")).unwrap(), "kept");
    }

    #[test]
    fn the_backup_is_the_file_from_just_before() {
        let t = tmp("backup");
        let home = &t.0;
        let codex = home.join(".codex");
        let backup = codex.join("hooks.json.deskchap-backup");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("hooks.json"), USER_FILE).unwrap();
        enable_in(home, &codex).unwrap();
        disable_in(home, &codex).unwrap();
        // The user edits the file, then turns watching on again.
        let edited = USER_FILE.replace("notify-me", "notify-you");
        fs::write(codex.join("hooks.json"), &edited).unwrap();
        let out = enable_in(home, &codex).unwrap();
        assert_eq!(out.backup.as_ref(), Some(&backup));
        assert_eq!(fs::read_to_string(&backup).unwrap(), edited);
        // No file before this change: an older backup is not named.
        disable_in(home, &codex).unwrap();
        fs::remove_file(codex.join("hooks.json")).unwrap();
        assert!(enable_in(home, &codex).unwrap().backup.is_none());
        assert_eq!(fs::read_to_string(&backup).unwrap(), edited);
    }

    #[test]
    fn disable_keeps_the_rest_as_it_was() {
        let t = tmp("disable");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        fs::write(codex.join("hooks.json"), USER_FILE).unwrap();
        enable_in(home, &codex).unwrap();
        disable_in(home, &codex).unwrap();
        assert_eq!(hooks_text(home), USER_FILE);
        assert!(!is_enabled_in(home, &codex));

        // A compact file and an empty event of the user's stay as written.
        let compact = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"x"}]}],"PreCompact":[]}}"#;
        fs::write(codex.join("hooks.json"), compact).unwrap();
        enable_in(home, &codex).unwrap();
        assert!(hooks_text(home).contains(r#"{"hooks":[{"type":"command","command":"x"}]}"#));
        disable_in(home, &codex).unwrap();
        let v = hooks_value(home);
        assert_eq!(v, serde_json::from_str::<Value>(compact).unwrap());

        // Nothing of ours: the file is not written.
        fs::write(codex.join("hooks.json"), compact).unwrap();
        disable_in(home, &codex).unwrap();
        assert_eq!(hooks_text(home), compact);
        fs::remove_file(codex.join("hooks.json")).unwrap();
        disable_in(home, &codex).unwrap();
        assert!(!codex.join("hooks.json").exists());
    }

    #[test]
    fn refuses_a_file_that_is_not_json() {
        let t = tmp("invalid");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        for bad in ["{ \"hooks\": ", "", "[]", r#"{"hooks":[]}"#, r#"{"hooks":{"Stop":{}}}"#] {
            fs::write(codex.join("hooks.json"), bad).unwrap();
            let err = enable_in(home, &codex).err().unwrap();
            assert!(err.contains("Deskchap did not change it"), "{err}");
            assert_eq!(hooks_text(home), bad);
            assert!(disable_in(home, &codex).is_err());
            assert!(!is_enabled_in(home, &codex));
        }
        assert!(!codex.join("hooks.json.deskchap-backup").exists());
        assert!(!home.join(".deskchap").exists());
    }

    #[test]
    fn refuses_an_unknown_top_level_key() {
        let t = tmp("unknown");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        let text = r#"{"hooks":{},"version":1}"#;
        fs::write(codex.join("hooks.json"), text).unwrap();
        let err = enable_in(home, &codex).err().unwrap();
        assert!(err.contains("unknown top-level key \"version\""), "{err}");
        assert_eq!(hooks_text(home), text);
    }

    #[test]
    fn quotes_a_path_with_spaces() {
        let sh = |p: &str| unix_command(Path::new(p)).unwrap();
        assert_eq!(sh("/Users/ann/.deskchap/codex-hook.sh"), "/Users/ann/.deskchap/codex-hook.sh");
        assert_eq!(sh("/Users/a b'c/.deskchap/codex-hook.sh"), r"'/Users/a b'\''c/.deskchap/codex-hook.sh'");

        let ps = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File";
        let win = |p: &str, root: &str| windows_command(Path::new(p), root);
        assert_eq!(
            win(r"C:\Users\Ann Lee\.deskchap\codex-hook.ps1", r"C:\Windows").unwrap(),
            format!(r#"{ps} "C:\Users\Ann Lee\.deskchap\codex-hook.ps1""#)
        );
        // A system folder that needs quotes: PowerShell from PATH instead.
        assert!(win(r"C:\Users\ann\.deskchap\codex-hook.ps1", r"D:\My Windows")
            .unwrap()
            .starts_with("powershell.exe -NoLogo "));
        for bad in ["100%", "a$b", "a`b"] {
            let err = win(&format!(r"C:\Users\{bad}\.deskchap\codex-hook.ps1"), r"C:\Windows").unwrap_err();
            assert!(err.contains("the shell would change"), "{err}");
        }
    }

    /// Runs Deskchap's hook command the way Codex does (`cmd.exe /C` with the
    /// command in quotes on Windows, a shell elsewhere) with `input` on stdin,
    /// `url` as the app and `env` added. Returns the HTTP request the server
    /// got, if any, and how long the hook took.
    fn run_hook(
        home: &Path,
        input: &[u8],
        url: &str,
        server: Option<std::net::TcpListener>,
        env: &[(&str, &str)],
    ) -> (Option<String>, u128) {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let server = server.map(|listener| {
            listener.set_nonblocking(true).unwrap();
            std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(60);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((s, _)) => break s,
                        Err(_) if stop.load(Ordering::SeqCst) || Instant::now() > deadline => return None,
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                let mut got = Vec::new();
                let mut chunk = [0u8; 65536];
                loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    got.extend_from_slice(&chunk[..n]);
                    let Some(end) = got.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&got[..end]).to_lowercase();
                    let len = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if got.len() >= end + 4 + len {
                        break;
                    }
                }
                let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                Some(String::from_utf8(got).unwrap())
            })
        });

        let command = hook_command(home).unwrap();
        let mut shell = if cfg!(windows) { Command::new("cmd.exe") } else { Command::new("/bin/sh") };
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            shell.arg("/C").raw_arg(format!("\"{command}\""));
        }
        #[cfg(not(windows))]
        shell.arg("-c").arg(&command);
        let started = Instant::now();
        let mut child = shell
            .env_remove("DESKCHAP_OFF")
            .env("DESKCHAP_URL", url)
            .env("HOME", home)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A hook that is off exits without reading its input.
        let _ = child.stdin.take().unwrap().write_all(input);
        let out = child.wait_with_output().unwrap();
        let took = started.elapsed().as_millis();
        done.store(true, Ordering::SeqCst);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "exit {:?}, stderr {stderr}", out.status);
        assert!(out.stdout.is_empty(), "stdout {:?}, stderr {stderr}", String::from_utf8_lossy(&out.stdout));
        (server.and_then(|s| s.join().unwrap()), took)
    }

    /// The body of a request, after checking its headers.
    fn body_of(request: &str) -> &str {
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        let head = head.to_lowercase();
        assert!(head.starts_with("post /hook http/1.1\r\n"), "{head}");
        assert!(head.contains("\r\nx-deskchap-token: tokcx"), "{head}");
        assert!(head.contains("\r\ncontent-type: application/json"), "{head}");
        assert!(!head.contains("\r\norigin:"), "{head}");
        body
    }

    #[test]
    fn the_hook_posts_only_the_fields_as_codex_runs_it() {
        let t = tmp("run hook");
        let home = &t.0;
        enable_in(home, &home.join(".codex")).unwrap();
        fs::write(home.join(".deskchap/hook-header"), "X-Deskchap-Token: tokcx\n").unwrap();
        let post = |input: &[u8]| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let (request, _) = run_hook(home, input, &url, Some(listener), &[]);
            body_of(&request.expect("the hook posted nothing")).to_string()
        };

        let body = post(br#"{"session_id":"c1","transcript_path":null,"cwd":"/w/p","hook_event_name":"SessionStart","model":"gpt-5","source":"startup"}"#);
        assert_eq!(body, r#"{"hook_event_name":"SessionStart","session_id":"c1","cwd":"/w/p","agent":"codex"}"#);

        let body = post(br#"{"session_id":"c2","transcript_path":"/t","cwd":"/w","hook_event_name":"PostModelRequest","model":"m","turn_id":"t1","status":"failed","error":"stream disconnected","attempt_number":1,"token_usage":null}"#);
        assert_eq!(
            body,
            r#"{"hook_event_name":"PostModelRequest","session_id":"c2","cwd":"/w","status":"failed","agent":"codex"}"#
        );

        let body = post(br#"{"session_id":"c3","transcript_path":"/t","cwd":"/w","hook_event_name":"PreToolUse","model":"m","turn_id":"t1","tool_name":"update_plan","tool_input":{"plan":[{"step":"a","status":"completed"}],"cwd":"/nested","session_id":"nested"}}"#);
        assert_eq!(body, r#"{"hook_event_name":"PreToolUse","session_id":"c3","cwd":"/w","agent":"codex"}"#);

        // Pretty, large, with escapes and text in other scripts: the prompt is
        // dropped and the cwd arrives byte for byte.
        let cwd = "C:\\w\\caf\u{e9} \u{4e16} \"q\" \\b";
        let input = serde_json::to_string_pretty(&serde_json::json!({
            "session_id": "c4",
            "transcript_path": "/t/x.jsonl",
            "cwd": cwd,
            "hook_event_name": "UserPromptSubmit",
            "model": "m",
            "prompt": format!("secret \"status\": \"failed\" {}", "x".repeat(300_000)),
        }))
        .unwrap();
        let body = post(input.as_bytes());
        let want = format!(
            r#"{{"hook_event_name":"UserPromptSubmit","session_id":"c4","cwd":{},"agent":"codex"}}"#,
            serde_json::to_string(cwd).unwrap()
        );
        assert_eq!(body, want);
        assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["cwd"], cwd);

        assert_eq!(post(b""), r#"{"agent":"codex"}"#);

        // The app is not running: silent, exit 0, soon.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let (_, took) = run_hook(
            home,
            br#"{"hook_event_name":"Stop","session_id":"c5"}"#,
            &format!("http://127.0.0.1:{port}"),
            None,
            &[],
        );
        assert!(took < 15_000, "took {took} ms");

        // The app's review runs set DESKCHAP_OFF: no request at all.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let input = br#"{"hook_event_name":"Stop","session_id":"c6"}"#;
        let (request, took) = run_hook(home, input, &url, Some(listener), &[("DESKCHAP_OFF", "1")]);
        assert_eq!(request, None, "DESKCHAP_OFF must send nothing");
        assert!(took < 15_000, "took {took} ms");
        // And port 0, where review runs point DESKCHAP_URL for older hooks, fails at once.
        let (_, took) = run_hook(home, input, "http://127.0.0.1:0", None, &[]);
        assert!(took < 15_000, "took {took} ms");

        // A DESKCHAP_URL that is not loopback gets nothing, here ones that would
        // reach the listener through a user name or a path.
        for form in ["http://127.0.0.1:80@{addr}", "http://{addr}/x"] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = form.replace("{addr}", &listener.local_addr().unwrap().to_string());
            let (request, _) = run_hook(home, input, &url, Some(listener), &[]);
            assert_eq!(request, None, "{url} must get nothing");
        }
    }

    /// The hook against the app's own server, with the token it wrote: curl on
    /// macOS and Linux, HttpWebRequest in PowerShell on Windows.
    #[test]
    fn the_hook_reaches_the_real_server() {
        use std::sync::{Arc, Mutex};
        #[derive(Default)]
        struct Hooks(Mutex<Vec<Value>>);
        impl crate::server::Backend for Hooks {
            fn hook(&self, event: Value) {
                self.0.lock().unwrap().push(event);
            }
            fn config(&self, _: Value) {}
            fn state(&self) -> Value {
                Value::Null
            }
            fn outbox(&self, _: &str, _: crate::watchdog::ModReport) -> Value {
                Value::Array(Vec::new())
            }
        }
        let t = tmp("real server");
        let home = &t.0;
        enable_in(home, &home.join(".codex")).unwrap();
        let hooks = Arc::new(Hooks::default());
        // The server takes the listener, so no other test can take the port first.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        crate::server::start_on(listener, hooks.clone(), Some(&home.join(".deskchap"))).unwrap();
        let input = br#"{"session_id":"c7","transcript_path":"/t","cwd":"/w","hook_event_name":"Stop","model":"m"}"#;
        run_hook(home, input, &url, None, &[]);
        run_hook(home, input, &url, None, &[("DESKCHAP_OFF", "1")]);
        let want = serde_json::json!({"hook_event_name": "Stop", "session_id": "c7", "cwd": "/w", "agent": "codex"});
        assert_eq!(*hooks.0.lock().unwrap(), [want]);
    }

    #[test]
    fn an_older_script_is_replaced() {
        let t = tmp("update");
        let home = &t.0;
        enable_in(home, &home.join(".codex")).unwrap();
        let before = hooks_text(home);
        let script = script_path(home);
        assert!(!update_script(home).unwrap(), "the current script stays as it is");
        // The script of 1.0.0 had no DESKCHAP_OFF check.
        fs::write(&script, "#!/bin/sh\ncurl -H @hook-header http://127.0.0.1:47823/hook\n").unwrap();
        assert!(update_script(home).unwrap());
        assert_eq!(fs::read_to_string(&script).unwrap(), SCRIPT);
        assert!(SCRIPT.contains("DESKCHAP_OFF"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);
        }
        assert!(!update_script(home).unwrap());
        assert_eq!(hooks_text(home), before, "hooks.json is not touched");
        // A missing script is written too.
        fs::remove_file(&script).unwrap();
        assert!(update_script(home).unwrap() && script.exists());
    }

    #[cfg(unix)]
    #[test]
    fn follows_a_linked_file_and_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("link");
        let home = &t.0;
        let codex = home.join(".codex");
        fs::create_dir_all(&codex).unwrap();
        let real = home.join("dotfiles-hooks.json");
        fs::write(&real, USER_FILE).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, codex.join("hooks.json")).unwrap();
        enable_in(home, &codex).unwrap();
        assert!(fs::symlink_metadata(codex.join("hooks.json")).unwrap().file_type().is_symlink());
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(is_enabled_in(home, &codex));
    }
}
