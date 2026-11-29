//! `settings.json` in the app config folder and the `/config` merge rule.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::path::Path;

pub const MIN_SIZE: u32 = 48;
pub const MAX_SIZE: u32 = 320;
pub const DEFAULT_SIZE: u32 = 120;
pub const SHOW_WITH_CLAUDE: &str = "with-claude";
pub const SHOW_ALWAYS: &str = "always";
/// The stuck alert choices in minutes; 0 is off.
pub const STUCK_MINUTES: [u32; 4] = [0, 3, 5, 10];
pub const DEFAULT_STUCK_MINUTES: u32 = 5;

/// Window position: the centre of the pet sprite in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: i32,
    pub y: i32,
}

/// The fields that `/config` can carry. `None` means "not sent".
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pet: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show: Option<String>,
}

/// The Watchdog submenu.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Watchdog {
    /// Minutes without activity before a busy session counts as stuck; 0 is off.
    pub stuck_minutes: u32,
    pub auto_continue: bool,
    pub remind_waiting: bool,
    pub watch_codex: bool,
}

impl Default for Watchdog {
    fn default() -> Self {
        Watchdog {
            stuck_minutes: DEFAULT_STUCK_MINUTES,
            auto_continue: false,
            remind_waiting: true,
            watch_codex: false,
        }
    }
}

/// A second opinion direction: off, ask after each task, or review by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Ask,
    Auto,
}

/// How hard the reviewer thinks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    Low,
    #[default]
    Medium,
    High,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 4] = [Effort::Low, Effort::Medium, Effort::High, Effort::Max];

    /// Codex's `model_reasoning_effort`.
    pub fn codex(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Max => "xhigh",
        }
    }

    /// Claude Code's `--effort`.
    pub fn claude(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Max => "max",
        }
    }
}

/// A value that does not parse gets its default, so one bad value in a hand
/// edit does not reset the whole file.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    Ok(T::deserialize(Value::deserialize(d)?).unwrap_or_default())
}

/// The Second opinion submenu.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SecondOpinion {
    #[serde(deserialize_with = "lenient")]
    pub codex_reviews_claude: Mode,
    #[serde(deserialize_with = "lenient")]
    pub claude_reviews_codex: Mode,
    #[serde(deserialize_with = "lenient")]
    pub effort: Effort,
    /// The user agreed to send diffs to Codex (the privacy dialog).
    pub codex_confirmed: bool,
    /// The user agreed to send diffs to Claude.
    pub claude_confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Pet id. Empty means automatic.
    pub pet: String,
    pub size: u32,
    pub show: String,
    pub position: Option<Position>,
    pub launch_at_login: bool,
    pub last_plugin_config: PluginConfig,
    pub watchdog: Watchdog,
    pub second_opinion: SecondOpinion,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            pet: String::new(),
            size: DEFAULT_SIZE,
            show: SHOW_WITH_CLAUDE.into(),
            position: None,
            launch_at_login: false,
            last_plugin_config: PluginConfig::default(),
            watchdog: Watchdog::default(),
            second_opinion: SecondOpinion::default(),
        }
    }
}

impl Settings {
    /// Repairs values that a hand-edited file could break.
    fn sanitize(mut self) -> Settings {
        self.size = self.size.clamp(MIN_SIZE, MAX_SIZE);
        if !valid_show(&self.show) {
            self.show = SHOW_WITH_CLAUDE.into();
        }
        if !STUCK_MINUTES.contains(&self.watchdog.stuck_minutes) {
            self.watchdog.stuck_minutes = DEFAULT_STUCK_MINUTES;
        }
        // A direction the user never agreed to stays off.
        let so = &mut self.second_opinion;
        if !so.codex_confirmed {
            so.codex_reviews_claude = Mode::Off;
        }
        if !so.claude_confirmed {
            so.claude_reviews_codex = Mode::Off;
        }
        self
    }
}

pub fn valid_show(s: &str) -> bool {
    s == SHOW_WITH_CLAUDE || s == SHOW_ALWAYS
}

/// Reads the `/config` body. Every field is optional, empty strings are ignored,
/// `size` may be a number or a numeric string and is clamped to the allowed range.
pub fn parse_plugin_config(v: &Value) -> PluginConfig {
    let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let size = v.get("size").and_then(|s| match s {
        Value::Number(n) => n.as_f64(),
        Value::String(s) if !s.trim().is_empty() => s.trim().parse::<f64>().ok(),
        _ => None,
    });
    PluginConfig {
        pet: text("pet"),
        size: size.filter(|f| f.is_finite()).map(|f| (f.round().max(0.0) as u32).clamp(MIN_SIZE, MAX_SIZE)),
        show: text("show").filter(|s| valid_show(s)),
    }
}

/// Applies a field only when it differs from the last plugin config, then remembers
/// the new plugin config. So a `/config` change wins once and a later menu change
/// stays until `/config` changes again. Returns true when `settings` changed.
pub fn merge_plugin_config(settings: &mut Settings, incoming: &PluginConfig) -> bool {
    let before = settings.clone();
    let last = &mut settings.last_plugin_config;
    if let Some(pet) = &incoming.pet {
        if last.pet.as_ref() != Some(pet) {
            settings.pet = pet.clone();
            last.pet = Some(pet.clone());
        }
    }
    if let Some(size) = incoming.size {
        if last.size != Some(size) {
            settings.size = size;
            last.size = Some(size);
        }
    }
    if let Some(show) = &incoming.show {
        if last.show.as_ref() != Some(show) {
            settings.show = show.clone();
            last.show = Some(show.clone());
        }
    }
    *settings != before
}

pub fn load(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Settings>(&t).ok())
        .unwrap_or_default()
        .sanitize()
}

/// Writes through a temporary file so a crash never leaves half a file.
pub fn save(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(settings)?)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_config_bodies() {
        let c = parse_plugin_config(&json!({"pet": "sprout", "size": 176, "show": "always"}));
        assert_eq!(c, PluginConfig { pet: Some("sprout".into()), size: Some(176), show: Some("always".into()) });
        let c = parse_plugin_config(&json!({"pet": "", "size": "", "show": ""}));
        assert_eq!(c, PluginConfig::default());
        let c = parse_plugin_config(&json!({"size": "90"}));
        assert_eq!(c.size, Some(90));
        assert_eq!(parse_plugin_config(&json!({"size": 1000})).size, Some(MAX_SIZE));
        assert_eq!(parse_plugin_config(&json!({"size": -5})).size, Some(MIN_SIZE));
        assert_eq!(parse_plugin_config(&json!({"size": "big"})).size, None);
        assert_eq!(parse_plugin_config(&json!({"show": "never"})).show, None);
        assert_eq!(parse_plugin_config(&json!("nope")), PluginConfig::default());
    }

    #[test]
    fn config_wins_once_then_menu_stays() {
        let mut s = Settings::default();
        let cfg = PluginConfig { pet: Some("sprout".into()), size: Some(176), show: None };
        assert!(merge_plugin_config(&mut s, &cfg));
        assert_eq!((s.pet.as_str(), s.size), ("sprout", 176));

        // The user picks something else from the menu.
        s.pet = "tama".into();
        s.size = 96;
        // The same /config arrives on the next session start: the menu choice stays.
        assert!(!merge_plugin_config(&mut s, &cfg));
        assert_eq!((s.pet.as_str(), s.size), ("tama", 96));

        // /config changes one field: only that field is applied.
        let cfg2 = PluginConfig { pet: Some("sprout".into()), size: Some(240), show: Some("always".into()) };
        assert!(merge_plugin_config(&mut s, &cfg2));
        assert_eq!((s.pet.as_str(), s.size, s.show.as_str()), ("tama", 240, "always"));
        assert_eq!(s.last_plugin_config, cfg2);

        // Missing fields do not touch anything.
        assert!(!merge_plugin_config(&mut s, &PluginConfig::default()));
        assert_eq!(s.last_plugin_config, cfg2);
    }

    #[test]
    fn load_and_save_round_trip() {
        let dir = std::env::temp_dir().join(format!("tamagent-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(load(&path), Settings::default());
        let s = Settings {
            position: Some(Position { x: 10, y: -20 }),
            launch_at_login: true,
            last_plugin_config: PluginConfig { size: Some(96), ..Default::default() },
            watchdog: Watchdog { stuck_minutes: 10, auto_continue: true, remind_waiting: false, watch_codex: true },
            second_opinion: SecondOpinion {
                codex_reviews_claude: Mode::Auto,
                claude_reviews_codex: Mode::Ask,
                effort: Effort::Max,
                codex_confirmed: true,
                claude_confirmed: true,
            },
            ..Default::default()
        };
        save(&path, &s).unwrap();
        assert_eq!(load(&path), s);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"launchAtLogin\": true") && text.contains("\"lastPluginConfig\""));
        assert!(text.contains("\"stuckMinutes\": 10") && text.contains("\"autoContinue\": true"));
        assert!(text.contains("\"remindWaiting\": false") && text.contains("\"watchCodex\": true"));
        assert!(text.contains("\"codexReviewsClaude\": \"auto\"") && text.contains("\"claudeReviewsCodex\": \"ask\""));
        assert!(text.contains("\"effort\": \"max\"") && text.contains("\"codexConfirmed\": true"));
        // Broken or out-of-range values fall back.
        std::fs::write(&path, r#"{"size": 5000, "show": "sometimes", "pet": "x", "watchdog": {"stuckMinutes": 7}}"#)
            .unwrap();
        let s = load(&path);
        assert_eq!((s.size, s.show.as_str(), s.pet.as_str()), (MAX_SIZE, "with-claude", "x"));
        assert_eq!(s.watchdog, Watchdog::default());
        // An older file without the watchdog gets the defaults: stuck 5, remind on, the rest off.
        std::fs::write(&path, r#"{"size": 96}"#).unwrap();
        assert_eq!(load(&path).watchdog, Watchdog::default());
        std::fs::write(&path, "{broken").unwrap();
        assert_eq!(load(&path), Settings::default());
        // Second opinion: a bad value falls back alone, and a direction never agreed to stays off.
        std::fs::write(
            &path,
            r#"{"size": 96, "secondOpinion": {"codexReviewsClaude": "always", "claudeReviewsCodex": "auto",
                "effort": "high", "codexConfirmed": true}}"#,
        )
        .unwrap();
        let s = load(&path);
        assert_eq!(s.size, 96);
        let so = s.second_opinion;
        assert_eq!((so.codex_reviews_claude, so.claude_reviews_codex, so.effort), (Mode::Off, Mode::Off, Effort::High));
        assert!(so.codex_confirmed && !so.claude_confirmed);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
