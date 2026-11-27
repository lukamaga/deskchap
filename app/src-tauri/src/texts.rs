//! User-facing strings. The app is in English.

pub struct Texts {
    pub needs_you: &'static str,
    pub failed: &'static str,
    pub done: &'static str,
    pub status_busy: &'static str,
    pub status_idle: &'static str,
    pub menu_open: &'static str,
    pub menu_sessions: &'static str,
    pub menu_no_sessions: &'static str,
    pub menu_pet: &'static str,
    pub menu_no_pets: &'static str,
    pub menu_size: &'static str,
    pub size_tiny: &'static str,
    pub size_small: &'static str,
    pub size_medium: &'static str,
    pub size_large: &'static str,
    pub size_huge: &'static str,
    pub size_custom: &'static str,
    pub menu_show: &'static str,
    pub show_with_claude: &'static str,
    pub show_always: &'static str,
    pub menu_login: &'static str,
    pub menu_hide: &'static str,
    pub menu_show_pet: &'static str,
    pub menu_quit: &'static str,
}

pub const EN: Texts = Texts {
    needs_you: "Needs you",
    failed: "Failed",
    done: "Done",
    status_busy: "Working",
    status_idle: "Idle",
    menu_open: "Open session",
    menu_sessions: "Sessions",
    menu_no_sessions: "No sessions",
    menu_pet: "Pet",
    menu_no_pets: "No pets found",
    menu_size: "Size",
    size_tiny: "Tiny",
    size_small: "Small",
    size_medium: "Medium",
    size_large: "Large",
    size_huge: "Huge",
    size_custom: "Custom size...",
    menu_show: "Show",
    show_with_claude: "With Claude",
    show_always: "Always",
    menu_login: "Launch at login",
    menu_hide: "Hide for now",
    menu_show_pet: "Show pet",
    menu_quit: "Quit Tamagent",
};

/// The texts the app shows.
pub fn get() -> &'static Texts {
    &EN
}
