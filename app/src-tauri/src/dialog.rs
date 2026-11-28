//! Native message boxes. Call them from a thread of their own, never from a menu
//! handler: they wait for the answer. On macOS the alert runs on a background
//! thread, so the pet keeps moving meanwhile.

use rfd::{AsyncMessageDialog, MessageButtons, MessageDialogResult, MessageLevel};

fn show(level: MessageLevel, title: &str, text: &str, buttons: MessageButtons) -> MessageDialogResult {
    let dialog = AsyncMessageDialog::new().set_level(level).set_title(title).set_description(text).set_buttons(buttons);
    tauri::async_runtime::block_on(dialog.show())
}

/// True when the user picks `ok`. Windows shows OK and Cancel instead.
pub fn confirm(title: &str, text: &str, ok: &str, cancel: &str) -> bool {
    match show(MessageLevel::Info, title, text, MessageButtons::OkCancelCustom(ok.into(), cancel.into())) {
        MessageDialogResult::Ok => true,
        MessageDialogResult::Custom(picked) => picked == ok,
        _ => false,
    }
}

pub fn info(title: &str, text: &str) {
    show(MessageLevel::Info, title, text, MessageButtons::Ok);
}

pub fn error(title: &str, text: &str) {
    show(MessageLevel::Error, title, text, MessageButtons::Ok);
}
