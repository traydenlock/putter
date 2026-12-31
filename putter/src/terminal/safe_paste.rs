//! Pasting into a terminal, with a question before text that runs commands.
use std::cell::Cell;

use crate::adw::{self, AlertDialog};
use crate::i18n::i18n;
use crate::vte4::Terminal;

thread_local! {
    static CONFIRM: Cell<bool> = const { Cell::new(true) };
}
pub fn set_confirm_multiline_paste(on: bool) {
    CONFIRM.with(|c| c.set(on));
}

/// More than one line would run at once unless the shell brackets the paste.
fn needs_question(text: &str) -> bool {
    text.trim_end_matches(['\r', '\n']).contains(['\r', '\n'])
}

pub fn paste_into_terminal(t: &Terminal) {
    let t = t.clone();
    crate::ui::read_clipboard(move |text| {
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            paste(&t, text);
        }
    });
}

pub fn paste(t: &Terminal, text: String) {
    if !CONFIRM.with(Cell::get) || !needs_question(&text) {
        t.paste_text(&text);
        return;
    }
    let d = AlertDialog::new(
        Some(&i18n("Paste Multiple Lines?")),
        Some(&i18n("The clipboard holds more than one line. Each line may run as a command.")),
    );
    d.set_preview(preview(&text));
    d.add_response("cancel", &i18n("Cancel"));
    d.add_response("paste", &i18n("Paste"));
    d.set_response_appearance("paste", adw::ResponseAppearance::Suggested);
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    let t = t.clone();
    d.connect_response(Some("paste"), move |_, _| t.paste_text(&text));
    d.present(None::<&()>);
}

/// Control characters are shown, not hidden, so nothing is pasted unseen.
fn preview(text: &str) -> String {
    text.chars()
        .take(4000)
        .map(|c| match c {
            '\n' | '\t' => c,
            c if c.is_control() => char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}'),
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_inner_line_breaks_ask() {
        assert!(!needs_question("ls\n"));
        assert!(needs_question("ls\nrm x"));
        assert!(needs_question("a\rb"));
    }
    #[test]
    fn preview_shows_escapes() {
        assert_eq!(preview("a\x1b[1m\n"), "a\u{241b}[1m\n");
    }
}
