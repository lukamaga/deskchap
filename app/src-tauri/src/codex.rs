//! Watch Codex sessions: Tamagent's hook script and its groups in Codex's
//! `hooks.json`.
//!
//! `enable` writes `~/.tamagent/codex-hook.sh` and adds one hook group per event
//! to `~/.codex/hooks.json`, after the groups already there, so their trust keys
//! stay the same. `CODEX_HOME` is not read: an app started from Finder or at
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

const SCRIPT: &str = include_str!("../resources/codex-hook.sh");

/// The events Tamagent hooks, each with its handler timeout in seconds.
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
    /// The hooks file that holds Tamagent's groups.
    pub hooks_file: PathBuf,
    /// The copy of the hooks file from just before this change, when there was one.
    pub backup: Option<PathBuf>,
    /// Codex runs the hooks only after the user trusts them (`/hooks` in the CLI,
    /// Settings > Hooks in the app).
    pub needs_trust: bool,
}

/// Writes the hook script and adds Tamagent's groups to Codex's `hooks.json`.
/// Refuses a file that is not valid JSON or has top-level keys Codex does not
/// allow, and leaves it as it is.
pub fn enable(home: &Path) -> Result<EnableOutcome, String> {
    if cfg!(windows) {
        return Err("Watching Codex is not supported on Windows yet".into());
    }
    enable_in(home, &codex_dir(home))
}

/// Removes Tamagent's groups from Codex's `hooks.json`.
pub fn disable(home: &Path) -> Result<(), String> {
    disable_in(home, &codex_dir(home))
}

/// Whether Codex's `hooks.json` has any of Tamagent's groups.
pub fn is_enabled(home: &Path) -> bool {
    is_enabled_in(home, &codex_dir(home))
}

fn codex_dir(home: &Path) -> PathBuf {
    home.join(".codex")
}

fn enable_in(home: &Path, codex: &Path) -> Result<EnableOutcome, String> {
    let hooks_file = codex.join("hooks.json");
    let backup = codex.join("hooks.json.tamagent-backup");
    let existing = read(&hooks_file)?;
    let existed = existing.is_some();
    let mut file = existing.unwrap_or_default();
    let command = hook_command(home)?;

    let script = script_path(home);
    write_atomic(&script, SCRIPT.as_bytes(), executable())
        .map_err(|e| format!("Cannot write {}: {e}", script.display()))?;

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
        if !groups.iter().any(|group| is_ours(group, &command)) {
            groups.push(our_group(&command, timeout).map_err(|e| e.to_string())?);
            changed = true;
        }
    }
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
    home.join(".tamagent").join("codex-hook.sh")
}

/// The handler's command: the script path, quoted for the shell only when it
/// needs it.
fn hook_command(home: &Path) -> Result<String, String> {
    let path = script_path(home);
    let path = path.to_str().ok_or("The home folder path is not valid UTF-8")?;
    let plain = path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b));
    Ok(if plain { path.to_string() } else { format!("'{}'", path.replace('\'', r"'\''")) })
}

/// A group is Tamagent's when it has handlers and each runs our command.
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
            .map_err(|why| format!("{} {why}. Tamagent did not change it.", path.display())),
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
    let tmp = path.with_extension(format!("tamagent-{}.tmp", std::process::id()));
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

// Watching Codex is macOS and Linux only (enable() refuses on Windows), and these
// tests build Unix paths, so they run on Unix only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn tmp(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("tamagent-codex-{}-{name}", std::process::id()));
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

        let script = home.join(".tamagent/codex-hook.sh");
        assert_eq!(fs::read_to_string(&script).unwrap(), SCRIPT);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o755);
        }

        let command = script.to_str().unwrap();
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
            "\"type\": \"command\",\n            \"command\": \"{command}\",\n            \"async\": true,"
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
        assert_eq!(out.backup, Some(codex.join("hooks.json.tamagent-backup")));
        assert_eq!(fs::read_to_string(codex.join("hooks.json.tamagent-backup")).unwrap(), USER_FILE);

        let text = hooks_text(home);
        let v = hooks_value(home);
        assert_eq!(v["description"], "my hooks");
        let stop = v["hooks"]["Stop"].as_array().unwrap();
        assert_eq!(stop.len(), 2);
        assert_eq!(stop[0]["hooks"][0]["command"], "notify-me");
        assert_eq!(stop[1]["hooks"][0]["command"], home.join(".tamagent/codex-hook.sh").to_str().unwrap());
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
        fs::write(codex.join("hooks.json.tamagent-backup"), "kept").unwrap();
        let out = enable_in(home, &codex).unwrap();
        assert_eq!(hooks_text(home), first);
        assert!(out.backup.is_none(), "nothing changed, so no backup to name");
        assert_eq!(fs::read_to_string(codex.join("hooks.json.tamagent-backup")).unwrap(), "kept");
    }

    #[test]
    fn the_backup_is_the_file_from_just_before() {
        let t = tmp("backup");
        let home = &t.0;
        let codex = home.join(".codex");
        let backup = codex.join("hooks.json.tamagent-backup");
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
            assert!(err.contains("Tamagent did not change it"), "{err}");
            assert_eq!(hooks_text(home), bad);
            assert!(disable_in(home, &codex).is_err());
            assert!(!is_enabled_in(home, &codex));
        }
        assert!(!codex.join("hooks.json.tamagent-backup").exists());
        assert!(!home.join(".tamagent").exists());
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
        assert_eq!(hook_command(Path::new("/Users/ann")).unwrap(), "/Users/ann/.tamagent/codex-hook.sh");
        assert_eq!(hook_command(Path::new("/Users/a b'c")).unwrap(), r"'/Users/a b'\''c/.tamagent/codex-hook.sh'");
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
