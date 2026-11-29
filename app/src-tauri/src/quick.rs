//! Quick commands: "open <app>" and "open <site>" run on this machine at once,
//! with no model and no tokens. Anything else, or a command the pet is not sure
//! about, goes to Claude as usual.
//!
//! The words are matched after the text is lowercased, Cyrillic is written in
//! Latin letters and accents are dropped, so "otkroy telegram" typed in Cyrillic
//! (Russian), "atidaryk Telegrama" with its Lithuanian accent and "open Telegram"
//! read the same. The tables below are therefore in Latin letters.

use std::path::PathBuf;

/// "open" in English, Russian (written in Latin letters) and Lithuanian.
const VERBS: &[&str] = &[
    "open",
    "launch",
    "start",
    "run", // English
    "otkroy",
    "otkroi",
    "otkryt",
    "otkroyte",
    "zapusti",
    "zapustit",
    "vklyuchi",
    "vklyuchit", // Russian
    "atidaryk",
    "atidaryti",
    "atverk",
    "paleisk",
    "paleisti",
    "ijunk",
    "ijungti", // Lithuanian
];

/// Words between the verb and the name that carry no meaning here.
const FILLERS: &[&str] =
    &["me", "please", "pls", "the", "app", "mne", "pozhaluysta", "prilozhenie", "man", "prasau", "programa"];

/// Common nicknames and local names, mapped to an app name.
const ALIASES: &[(&str, &str)] = &[
    ("telega", "telegram"),
    ("tg", "telegram"),
    ("telegramm", "telegram"),
    ("spotik", "spotify"),
    ("spotifay", "spotify"),
    ("spotifai", "spotify"),
    ("hrom", "google chrome"),
    ("khrom", "google chrome"),
    ("chrome", "google chrome"),
    ("safari", "safari"),
    ("vord", "microsoft word"),
    ("word", "microsoft word"),
    ("eksel", "microsoft excel"),
    ("excel", "microsoft excel"),
    ("vskod", "visual studio code"),
    ("vscode", "visual studio code"),
    ("vs kod", "visual studio code"),
    ("vs code", "visual studio code"),
    ("diskord", "discord"),
    ("zametki", "notes"),
    ("kalkulyator", "calculator"),
    ("pochta", "mail"),
    ("pastas", "mail"),
    ("nastroyki", "system settings"),
    ("nustatymai", "system settings"),
    ("kalendar", "calendar"),
    ("kalendorius", "calendar"),
    ("muzyka", "music"),
    ("muzika", "music"),
    ("foto", "photos"),
    ("terminal", "terminal"),
    ("kursor", "cursor"),
];

/// Longest name after the verb, in words; longer text is a task for Claude.
const MAX_NAME_WORDS: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// An app name as typed, normalised.
    App(String),
    /// An https URL.
    Site(String),
}

/// Runs `text` when it is a quick command the pet is sure about, and returns
/// what it opened. `None` means the text should go to Claude.
pub fn run(text: &str) -> Option<String> {
    match parse(text)? {
        Request::Site(url) => {
            let shown = url.trim_start_matches("https://").to_string();
            tauri_plugin_opener::open_url(&url, None::<&str>).ok().map(|()| shown)
        }
        Request::App(query) => {
            let apps = installed_apps();
            let names: Vec<String> = apps.iter().map(|(n, _)| n.clone()).collect();
            let i = best_match(&query, &names)?;
            let (name, path) = &apps[i];
            tauri_plugin_opener::open_path(path, None::<&str>).ok().map(|()| name.clone())
        }
    }
}

/// Reads "verb [fillers] name" in any of the languages above.
pub fn parse(text: &str) -> Option<Request> {
    let norm = normalize(text);
    let mut words = norm.split_whitespace();
    if !VERBS.contains(&words.next()?) {
        return None;
    }
    let rest: Vec<&str> = words.skip_while(|w| FILLERS.contains(w)).collect();
    if rest.is_empty() || rest.len() > MAX_NAME_WORDS {
        return None;
    }
    if rest.len() == 1 {
        if let Some(url) = site(rest[0]) {
            return Some(Request::Site(url));
        }
    }
    Some(Request::App(rest.join(" ")))
}

/// `github.com` or `https://github.com/x` as an https URL; `None` otherwise.
fn site(word: &str) -> Option<String> {
    let host = word.trim_start_matches("https://").trim_start_matches("http://");
    let domain = host.split('/').next()?;
    let tld = domain.rsplit('.').next()?;
    let ok = domain.contains('.')
        && !word.contains('@')
        && (2..=24).contains(&tld.len())
        && tld.chars().all(|c| c.is_ascii_lowercase())
        && domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    ok.then(|| format!("https://{host}"))
}

/// The index of the one app `query` clearly names, or `None` when no app or
/// more than one app fits equally well.
pub fn best_match(query: &str, names: &[String]) -> Option<usize> {
    let wanted = alias(query).unwrap_or_else(|| query.to_string());
    let mut scored: Vec<(u32, usize)> =
        names.iter().enumerate().map(|(i, n)| (score(&wanted, &normalize(n)), i)).filter(|(s, _)| *s >= 80).collect();
    scored.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    let (top, i) = *scored.first()?;
    // Two different apps with the same best score: ask Claude rather than guess.
    let tie = scored.iter().skip(1).any(|(s, j)| *s == top && normalize(&names[*j]) != normalize(&names[i]));
    (!tie).then_some(i)
}

fn score(q: &str, name: &str) -> u32 {
    let compact = |s: &str| s.replace([' ', '-', '.'], "");
    if name == q || stem(name) == stem(q) {
        100
    } else if compact(name) == compact(q) {
        95
    } else if name.split(' ').any(|w| w == q || (w.len() >= 4 && stem(w) == stem(q))) {
        85
    } else if q.len() >= 4 && (name.starts_with(q) || (name.len() >= 4 && q.starts_with(name))) {
        80
    } else {
        0
    }
}

/// The app name a nickname stands for, compared without word endings.
fn alias(q: &str) -> Option<String> {
    ALIASES.iter().find(|(k, _)| *k == q || stem(k) == stem(q)).map(|(_, v)| v.to_string())
}

/// Drops up to two trailing vowels, so case endings compare equal:
/// "telegrama" and "telegram", "muzyku" and "muzyka".
fn stem(w: &str) -> &str {
    let mut s = w;
    for _ in 0..2 {
        if s.len() > 3 && s.ends_with(['a', 'e', 'i', 'o', 'u', 'y']) {
            s = &s[..s.len() - 1];
        }
    }
    s
}

/// Lowercase, Cyrillic in Latin letters, accents dropped, punctuation as spaces
/// (dots, slashes and colons kept for sites).
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.to_lowercase().chars() {
        match latin(c) {
            Some(s) => out.push_str(s),
            None if c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | ':' | '-' | '@') => out.push(c),
            None => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Latin letters for one lowercase Cyrillic or accented letter.
fn latin(c: char) -> Option<&'static str> {
    Some(match c {
        // Cyrillic
        '\u{0430}' => "a",
        '\u{0431}' => "b",
        '\u{0432}' => "v",
        '\u{0433}' => "g",
        '\u{0434}' => "d",
        '\u{0435}' | '\u{0451}' | '\u{044d}' => "e",
        '\u{0436}' => "zh",
        '\u{0437}' => "z",
        '\u{0438}' | '\u{0456}' => "i",
        '\u{0439}' | '\u{044b}' => "y",
        '\u{043a}' => "k",
        '\u{043b}' => "l",
        '\u{043c}' => "m",
        '\u{043d}' => "n",
        '\u{043e}' => "o",
        '\u{043f}' => "p",
        '\u{0440}' => "r",
        '\u{0441}' => "s",
        '\u{0442}' => "t",
        '\u{0443}' => "u",
        '\u{0444}' => "f",
        '\u{0445}' => "h",
        '\u{0446}' => "ts",
        '\u{0447}' => "ch",
        '\u{0448}' => "sh",
        '\u{0449}' => "sch",
        '\u{044a}' | '\u{044c}' => "",
        '\u{044e}' => "yu",
        '\u{044f}' => "ya",
        '\u{0454}' => "ye",
        '\u{0457}' => "yi",
        // Lithuanian and other accented Latin letters
        '\u{0105}' | '\u{00e0}' | '\u{00e1}' | '\u{00e2}' | '\u{00e4}' => "a",
        '\u{010d}' | '\u{00e7}' => "c",
        '\u{0119}' | '\u{0117}' | '\u{00e8}' | '\u{00e9}' | '\u{00ea}' | '\u{00eb}' => "e",
        '\u{012f}' | '\u{00ed}' | '\u{00ee}' => "i",
        '\u{0161}' => "s",
        '\u{0173}' | '\u{016b}' | '\u{00fa}' | '\u{00fc}' => "u",
        '\u{017e}' => "z",
        '\u{00f3}' | '\u{00f6}' | '\u{00f4}' => "o",
        '\u{00f1}' => "n",
        _ => return None,
    })
}

/// Installed apps as (name, path to open), from the usual folders.
#[allow(unused_mut)]
fn installed_apps() -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let dirs = [
            PathBuf::from("/Applications"),
            PathBuf::from("/Applications/Utilities"),
            PathBuf::from("/System/Applications"),
            PathBuf::from("/System/Applications/Utilities"),
            home.join("Applications"),
        ];
        for dir in dirs {
            collect(&dir, "app", 0, &mut found);
        }
    }
    #[cfg(windows)]
    {
        let start = PathBuf::from("Microsoft\\Windows\\Start Menu\\Programs");
        for root in ["ProgramData", "APPDATA"] {
            if let Some(base) = std::env::var_os(root) {
                collect(&PathBuf::from(base).join(&start), "lnk", 0, &mut found);
            }
        }
    }
    found
}

/// Files or bundles with extension `ext` in `dir`, two folder levels deep.
#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn collect(dir: &std::path::Path, ext: &str, depth: u8, found: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        match path.extension().and_then(|x| x.to_str()) {
            Some(x) if x.eq_ignore_ascii_case(ext) => {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    found.push((stem.to_string(), path.clone()));
                }
            }
            _ if depth < 2 && path.is_dir() && ext == "lnk" => collect(&path, ext, depth + 1, found),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps() -> Vec<String> {
        [
            "Telegram",
            "Spotify",
            "Google Chrome",
            "Safari",
            "Microsoft Word",
            "Visual Studio Code",
            "Music",
            "Notes",
            "Mail",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    fn opens(text: &str) -> Option<String> {
        match parse(text)? {
            Request::App(q) => best_match(&q, &apps()).map(|i| apps()[i].clone()),
            Request::Site(u) => Some(u),
        }
    }

    #[test]
    fn many_languages_and_nicknames() {
        // "Otkroy telegram" (Russian)
        let ru_telegram = "\u{041e}\u{0442}\u{043a}\u{0440}\u{043e}\u{0439} \u{0442}\u{0435}\u{043b}\u{0435}\u{0433}\u{0440}\u{0430}\u{043c}";
        // "otkroy spotik" (Russian nickname)
        let ru_spotik =
            "\u{043e}\u{0442}\u{043a}\u{0440}\u{043e}\u{0439} \u{0441}\u{043f}\u{043e}\u{0442}\u{0438}\u{043a}";
        // "Zapusti hrom" (Russian, Chrome)
        let ru_chrome = "\u{0417}\u{0430}\u{043f}\u{0443}\u{0441}\u{0442}\u{0438} \u{0445}\u{0440}\u{043e}\u{043c}";
        // "Vklyuchi muzyku" (Russian, case ending)
        let ru_music =
            "\u{0412}\u{043a}\u{043b}\u{044e}\u{0447}\u{0438} \u{043c}\u{0443}\u{0437}\u{044b}\u{043a}\u{0443}";
        assert_eq!(opens(ru_telegram).as_deref(), Some("Telegram"));
        assert_eq!(opens(ru_spotik).as_deref(), Some("Spotify"));
        assert_eq!(opens(ru_chrome).as_deref(), Some("Google Chrome"));
        assert_eq!(opens(ru_music).as_deref(), Some("Music"));
        assert_eq!(opens("Atidaryk Telegram\u{0105}").as_deref(), Some("Telegram"));
        assert_eq!(opens("open Spotify").as_deref(), Some("Spotify"));
        assert_eq!(opens("please open vs code"), None, "the verb comes first");
        assert_eq!(opens("open vs code").as_deref(), Some("Visual Studio Code"));
        assert_eq!(opens("launch word").as_deref(), Some("Microsoft Word"));
    }

    #[test]
    fn sites() {
        // "otkroy mne github.com"
        let ru = "\u{043e}\u{0442}\u{043a}\u{0440}\u{043e}\u{0439} \u{043c}\u{043d}\u{0435} github.com";
        assert_eq!(parse(ru), Some(Request::Site("https://github.com".into())));
        assert_eq!(parse("open https://example.org/a"), Some(Request::Site("https://example.org/a".into())));
        assert_eq!(parse("open me@example.com"), Some(Request::App("me@example.com".into())));
    }

    #[test]
    fn tasks_go_to_claude() {
        // "Otkroy posledniy otchyot i otprav Ivanu": a task, not a quick command.
        let task = "\u{041e}\u{0442}\u{043a}\u{0440}\u{043e}\u{0439} \u{043f}\u{043e}\u{0441}\u{043b}\u{0435}\u{0434}\u{043d}\u{0438}\u{0439} \u{043e}\u{0442}\u{0447}\u{0451}\u{0442} \u{0438} \u{043e}\u{0442}\u{043f}\u{0440}\u{0430}\u{0432}\u{044c} \u{0418}\u{0432}\u{0430}\u{043d}\u{0443}";
        assert_eq!(parse(task), None);
        assert_eq!(opens("send the report to Ivan"), None);
        assert_eq!(opens("open the quarterly report"), None, "no such app");
        assert_eq!(opens("open"), None);
        assert_eq!(opens("open zz"), None);
    }

    #[test]
    fn unsure_means_no() {
        let names: Vec<String> = ["Notes", "Notes Pro"].iter().map(|s| s.to_string()).collect();
        assert_eq!(best_match("notes", &names), Some(0), "the exact name wins");
        let names: Vec<String> = ["Telegram", "Telegram Lite"].iter().map(|s| s.to_string()).collect();
        assert_eq!(best_match("telegram", &names), Some(0));
        let names: Vec<String> = ["Code Runner", "Code Viewer"].iter().map(|s| s.to_string()).collect();
        assert_eq!(best_match("code", &names), None, "two apps fit equally");
    }
}
