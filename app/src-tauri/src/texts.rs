//! User-facing strings. Russian when the system language starts with `ru`, English otherwise.

use std::sync::OnceLock;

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
    pub size_small: &'static str,
    pub size_medium: &'static str,
    pub size_large: &'static str,
    pub size_huge: &'static str,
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
    size_small: "Small",
    size_medium: "Medium",
    size_large: "Large",
    size_huge: "Huge",
    menu_show: "Show",
    show_with_claude: "With Claude",
    show_always: "Always",
    menu_login: "Launch at login",
    menu_hide: "Hide for now",
    menu_show_pet: "Show pet",
    menu_quit: "Quit Tamagent",
};

pub const RU: Texts = Texts {
    needs_you: "Ждёт тебя",
    failed: "Ошибка",
    done: "Готово",
    status_busy: "Работает",
    status_idle: "Ждёт",
    menu_open: "Открыть сессию",
    menu_sessions: "Сессии",
    menu_no_sessions: "Нет сессий",
    menu_pet: "Питомец",
    menu_no_pets: "Питомцы не найдены",
    menu_size: "Размер",
    size_small: "Маленький",
    size_medium: "Средний",
    size_large: "Большой",
    size_huge: "Огромный",
    menu_show: "Показывать",
    show_with_claude: "Вместе с Claude",
    show_always: "Всегда",
    menu_login: "Запускать при входе",
    menu_hide: "Скрыть пока",
    menu_show_pet: "Показать питомца",
    menu_quit: "Выйти из Tamagent",
};

/// `ru`, `ru-RU`, `ru_RU.UTF-8` and so on.
pub fn is_russian(locale: &str) -> bool {
    locale.to_ascii_lowercase().starts_with("ru")
}

/// Texts for the current system locale, decided once per run.
pub fn get() -> &'static Texts {
    static PICK: OnceLock<bool> = OnceLock::new();
    let ru = *PICK.get_or_init(|| sys_locale::get_locale().map(|l| is_russian(&l)).unwrap_or(false));
    if ru {
        &RU
    } else {
        &EN
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn russian_detection() {
        assert!(is_russian("ru"));
        assert!(is_russian("ru-RU"));
        assert!(is_russian("RU_ru.UTF-8"));
        assert!(!is_russian("en-US"));
        assert!(!is_russian("uk-UA"));
        assert!(!is_russian(""));
    }
}
