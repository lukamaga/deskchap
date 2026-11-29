//! The native menu shown on right-click and from the tray icon.

use crate::settings::{Effort, Mode, SecondOpinion, Watchdog, STUCK_MINUTES};
use crate::texts::Texts;
use tauri::menu::{CheckMenuItem, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Runtime};

pub const SIZES: [u32; 5] = [64, 96, 120, 176, 240];

/// Everything the menu shows. Compared between ticks to know when to rebuild the tray menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuModel {
    /// (session id, label)
    pub sessions: Vec<(String, String)>,
    /// (pet id, display name)
    pub pets: Vec<(String, String)>,
    pub pet: Option<String>,
    pub size: u32,
    pub show: String,
    pub launch_at_login: bool,
    pub hidden: bool,
    pub watchdog: Watchdog,
    pub second_opinion: SecondOpinion,
    pub reviews_today: u32,
}

/// What a menu item id means.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    OpenTop,
    OpenSession(String),
    Pet(String),
    Size(u32),
    CustomSize,
    Show(String),
    ToggleLogin,
    /// Stuck alert after this many minutes; 0 is off.
    Stuck(u32),
    ToggleAutoContinue,
    ToggleRemind,
    ToggleCodex,
    /// Codex reviews Claude.
    ReviewCodex(Mode),
    /// Claude reviews Codex.
    ReviewClaude(Mode),
    ReviewEffort(Effort),
    Hide,
    ShowPet,
    Quit,
}

pub fn parse_id(id: &str) -> Option<Action> {
    Some(match id {
        "open" => Action::OpenTop,
        "login" => Action::ToggleLogin,
        "hide" => Action::Hide,
        "show-pet" => Action::ShowPet,
        "size-custom" => Action::CustomSize,
        "auto-continue" => Action::ToggleAutoContinue,
        "remind-waiting" => Action::ToggleRemind,
        "watch-codex" => Action::ToggleCodex,
        "quit" => Action::Quit,
        _ => {
            let (kind, rest) = id.split_once(':')?;
            match kind {
                "session" => Action::OpenSession(rest.to_string()),
                "pet" => Action::Pet(rest.to_string()),
                "size" => Action::Size(rest.parse().ok()?),
                "show" => Action::Show(rest.to_string()),
                "stuck" => Action::Stuck(rest.parse().ok().filter(|n| STUCK_MINUTES.contains(n))?),
                "review-codex" => Action::ReviewCodex(parse_mode(rest)?),
                "review-claude" => Action::ReviewClaude(parse_mode(rest)?),
                "review-effort" => Action::ReviewEffort(Effort::ALL.into_iter().find(|e| effort_id(*e) == rest)?),
                _ => return None,
            }
        }
    })
}

const MODES: [(Mode, &str); 3] = [(Mode::Off, "off"), (Mode::Ask, "ask"), (Mode::Auto, "auto")];

fn parse_mode(id: &str) -> Option<Mode> {
    MODES.iter().find(|(_, s)| *s == id).map(|(m, _)| *m)
}

fn effort_id(e: Effort) -> &'static str {
    match e {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::Max => "max",
    }
}

pub fn build<R: Runtime>(app: &AppHandle<R>, m: &MenuModel, t: &Texts) -> tauri::Result<Menu<R>> {
    let none: Option<&str> = None;

    let mut session_items: Vec<MenuItem<R>> = m
        .sessions
        .iter()
        .map(|(id, label)| MenuItem::with_id(app, format!("session:{id}"), label, true, none))
        .collect::<tauri::Result<_>>()?;
    if session_items.is_empty() {
        session_items.push(MenuItem::with_id(app, "session-none", t.menu_no_sessions, false, none)?);
    }
    let refs: Vec<&dyn IsMenuItem<R>> = session_items.iter().map(|i| i as &dyn IsMenuItem<R>).collect();
    let sessions = Submenu::with_items(app, t.menu_sessions, true, &refs)?;

    let mut pet_items: Vec<CheckMenuItem<R>> = m
        .pets
        .iter()
        .map(|(id, name)| {
            let checked = m.pet.as_deref() == Some(id.as_str());
            CheckMenuItem::with_id(app, format!("pet:{id}"), name, true, checked, none)
        })
        .collect::<tauri::Result<_>>()?;
    if pet_items.is_empty() {
        pet_items.push(CheckMenuItem::with_id(app, "pet-none", t.menu_no_pets, false, false, none)?);
    }
    let refs: Vec<&dyn IsMenuItem<R>> = pet_items.iter().map(|i| i as &dyn IsMenuItem<R>).collect();
    let pets = Submenu::with_items(app, t.menu_pet, true, &refs)?;

    let names = [t.size_tiny, t.size_small, t.size_medium, t.size_large, t.size_huge];
    let size_items: Vec<CheckMenuItem<R>> = SIZES
        .iter()
        .zip(names)
        .map(|(n, name)| {
            CheckMenuItem::with_id(app, format!("size:{n}"), format!("{name} {n}"), true, m.size == *n, none)
        })
        .collect::<tauri::Result<_>>()?;
    // "Custom size..." opens the slider window. It carries the check mark and the
    // value when the current size is not one of the presets.
    let is_custom = !SIZES.contains(&m.size);
    let custom_label = if is_custom { format!("{} ({})", t.size_custom, m.size) } else { t.size_custom.to_string() };
    let custom = CheckMenuItem::with_id(app, "size-custom", custom_label, true, is_custom, none)?;
    let size_sep = PredefinedMenuItem::separator(app)?;
    let mut refs: Vec<&dyn IsMenuItem<R>> = size_items.iter().map(|i| i as &dyn IsMenuItem<R>).collect();
    refs.push(&size_sep);
    refs.push(&custom);
    let sizes = Submenu::with_items(app, t.menu_size, true, &refs)?;

    let with_claude = CheckMenuItem::with_id(
        app,
        "show:with-claude",
        t.show_with_claude,
        true,
        m.show == crate::settings::SHOW_WITH_CLAUDE,
        none,
    )?;
    let always =
        CheckMenuItem::with_id(app, "show:always", t.show_always, true, m.show == crate::settings::SHOW_ALWAYS, none)?;
    let show = Submenu::with_items(app, t.menu_show, true, &[&with_claude, &always])?;

    let watchdog = watchdog_menu(app, &m.watchdog, t)?;
    let opinion = opinion_menu(app, m, t)?;

    let open = MenuItem::with_id(app, "open", t.menu_open, true, none)?;
    let login = CheckMenuItem::with_id(app, "login", t.menu_login, true, m.launch_at_login, none)?;
    let hide = if m.hidden {
        MenuItem::with_id(app, "show-pet", t.menu_show_pet, true, none)?
    } else {
        MenuItem::with_id(app, "hide", t.menu_hide, true, none)?
    };
    let quit = MenuItem::with_id(app, "quit", t.menu_quit, true, none)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;

    Menu::with_items(
        app,
        &[&open, &sessions, &sep1, &pets, &sizes, &show, &watchdog, &opinion, &login, &sep2, &hide, &sep3, &quit],
    )
}

/// Stuck alert, auto-continue, the waiting reminder and Codex watching. Codex
/// watching uses a shell script, so it is not offered on Windows.
fn watchdog_menu<R: Runtime>(app: &AppHandle<R>, w: &Watchdog, t: &Texts) -> tauri::Result<Submenu<R>> {
    let none: Option<&str> = None;
    let stuck_items: Vec<CheckMenuItem<R>> = STUCK_MINUTES
        .iter()
        .map(|n| {
            let label = if *n == 0 { t.stuck_off.to_string() } else { format!("{n} {}", t.minutes) };
            CheckMenuItem::with_id(app, format!("stuck:{n}"), label, true, w.stuck_minutes == *n, none)
        })
        .collect::<tauri::Result<_>>()?;
    let refs: Vec<&dyn IsMenuItem<R>> = stuck_items.iter().map(|i| i as &dyn IsMenuItem<R>).collect();
    let stuck = Submenu::with_items(app, t.menu_stuck_alert, true, &refs)?;
    let auto = CheckMenuItem::with_id(app, "auto-continue", t.menu_auto_continue, true, w.auto_continue, none)?;
    let remind = CheckMenuItem::with_id(app, "remind-waiting", t.menu_remind_waiting, true, w.remind_waiting, none)?;
    let codex = CheckMenuItem::with_id(app, "watch-codex", t.menu_watch_codex, true, w.watch_codex, none)?;
    let mut items: Vec<&dyn IsMenuItem<R>> = vec![&stuck, &auto, &remind];
    if !cfg!(windows) {
        items.push(&codex);
    }
    Submenu::with_items(app, t.menu_watchdog, true, &items)
}

/// Who reviews whom, the effort and today's count. Claude reviews Codex only
/// with Watch Codex sessions, so it is not offered on Windows either.
fn opinion_menu<R: Runtime>(app: &AppHandle<R>, m: &MenuModel, t: &Texts) -> tauri::Result<Submenu<R>> {
    let none: Option<&str> = None;
    let so = &m.second_opinion;
    let names = [t.mode_off, t.mode_ask, t.mode_auto];
    let modes = |kind: &str, current: Mode, enabled: bool| -> tauri::Result<Vec<CheckMenuItem<R>>> {
        MODES
            .iter()
            .zip(names)
            .map(|((mode, id), name)| {
                CheckMenuItem::with_id(app, format!("{kind}:{id}"), name, enabled, current == *mode, none)
            })
            .collect()
    };
    let submenu = |title: &str, items: &[CheckMenuItem<R>], head: Option<&MenuItem<R>>| {
        let mut refs: Vec<&dyn IsMenuItem<R>> = head.into_iter().map(|h| h as &dyn IsMenuItem<R>).collect();
        refs.extend(items.iter().map(|i| i as &dyn IsMenuItem<R>));
        Submenu::with_items(app, title, true, &refs)
    };
    let codex_items = modes("review-codex", so.codex_reviews_claude, true)?;
    let codex = submenu(t.menu_codex_reviews, &codex_items, None)?;
    let watch = m.watchdog.watch_codex;
    let claude_items = modes("review-claude", so.claude_reviews_codex, watch)?;
    let hint = MenuItem::with_id(app, "review-needs-codex", t.menu_needs_watch_codex, false, none)?;
    let claude = submenu(t.menu_claude_reviews, &claude_items, (!watch).then_some(&hint))?;
    let effort_names = [t.effort_low, t.effort_medium, t.effort_high, t.effort_max];
    let effort_items: Vec<CheckMenuItem<R>> = Effort::ALL
        .iter()
        .zip(effort_names)
        .map(|(e, name)| {
            CheckMenuItem::with_id(app, format!("review-effort:{}", effort_id(*e)), name, true, so.effort == *e, none)
        })
        .collect::<tauri::Result<_>>()?;
    let effort = submenu(t.menu_review_effort, &effort_items, None)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let today = format!("{} {}", t.reviews_today, m.reviews_today);
    let count = MenuItem::with_id(app, "reviews-today", today, false, none)?;
    let mut items: Vec<&dyn IsMenuItem<R>> = vec![&codex];
    if !cfg!(windows) {
        items.push(&claude);
    }
    items.extend([&effort as &dyn IsMenuItem<R>, &sep, &count]);
    Submenu::with_items(app, t.menu_second_opinion, true, &items)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        assert_eq!(parse_id("open"), Some(Action::OpenTop));
        assert_eq!(parse_id("session:abc-1"), Some(Action::OpenSession("abc-1".into())));
        assert_eq!(parse_id("pet:sprout"), Some(Action::Pet("sprout".into())));
        assert_eq!(parse_id("pet:with:colon"), Some(Action::Pet("with:colon".into())));
        assert_eq!(parse_id("size:176"), Some(Action::Size(176)));
        assert_eq!(parse_id("size-custom"), Some(Action::CustomSize));
        assert_eq!(parse_id("show:always"), Some(Action::Show("always".into())));
        assert_eq!(parse_id("login"), Some(Action::ToggleLogin));
        assert_eq!(parse_id("stuck:0"), Some(Action::Stuck(0)));
        assert_eq!(parse_id("stuck:10"), Some(Action::Stuck(10)));
        assert_eq!(parse_id("stuck:7"), None);
        assert_eq!(parse_id("auto-continue"), Some(Action::ToggleAutoContinue));
        assert_eq!(parse_id("remind-waiting"), Some(Action::ToggleRemind));
        assert_eq!(parse_id("watch-codex"), Some(Action::ToggleCodex));
        assert_eq!(parse_id("review-codex:auto"), Some(Action::ReviewCodex(Mode::Auto)));
        assert_eq!(parse_id("review-claude:off"), Some(Action::ReviewClaude(Mode::Off)));
        assert_eq!(parse_id("review-claude:ask"), Some(Action::ReviewClaude(Mode::Ask)));
        assert_eq!(parse_id("review-effort:max"), Some(Action::ReviewEffort(Effort::Max)));
        assert_eq!(parse_id("review-effort:low"), Some(Action::ReviewEffort(Effort::Low)));
        assert_eq!(parse_id("review-codex:sometimes"), None);
        assert_eq!(parse_id("review-effort:xhigh"), None);
        assert_eq!(parse_id("reviews-today"), None);
        assert_eq!(parse_id("hide"), Some(Action::Hide));
        assert_eq!(parse_id("show-pet"), Some(Action::ShowPet));
        assert_eq!(parse_id("quit"), Some(Action::Quit));
        assert_eq!(parse_id("size:big"), None);
        assert_eq!(parse_id("session-none"), None);
        assert_eq!(parse_id("other"), None);
    }
}
