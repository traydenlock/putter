//! Custom terminal themes: making and editing one.
use rustconn_core::terminal_themes::{Color, TerminalTheme};

use super::super::parts::Slot;
use super::ask_text;
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

const PALETTE: [&str; 16] = [
    "Black", "Red", "Green", "Yellow", "Blue", "Magenta", "Cyan", "White", "Bright Black", "Bright Red",
    "Bright Green", "Bright Yellow", "Bright Blue", "Bright Magenta", "Bright Cyan", "Bright White",
];

/// Asks for a name, then opens the editor. The saved theme's name goes to `done`.
pub fn create(done: Slot<String>) {
    let check = |n: &str| {
        let n = n.trim();
        let taken = TerminalTheme::theme_names().iter().any(|t| t == n);
        if n.is_empty() || taken { Err(String::new()) } else { Ok(()) }
    };
    ask_text(i18n("New Custom Theme"), i18n("Enter a name for the new theme"), i18n("Create"), "", check, move |n| {
        edit(TerminalTheme::new_custom(n.trim()), done);
    });
}
pub fn edit(theme: TerminalTheme, done: Slot<String>) {
    crate::ui::open(Editor { theme, done });
}
struct Editor {
    theme: TerminalTheme,
    done: Slot<String>,
}
fn row(f: &mut Form, title: &str, c: &mut Color) {
    let mut v = Some(c.to_hex());
    if f.color(title, &mut v)
        && let Some(v) = v.filter(|v| v.len() == 7)
    {
        *c = Color::from_hex(&v);
    }
}
impl Dialog for Editor {
    fn size(&self) -> (f32, f32) {
        (460., 620.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n_f("{} — Theme Editor", &[&self.theme.name]));
        f.group("Colors", "", |f| {
            row(f, "Background", &mut self.theme.background);
            row(f, "Foreground", &mut self.theme.foreground);
            row(f, "Cursor", &mut self.theme.cursor);
        });
        f.group("Palette", "", |f| {
            for (n, c) in PALETTE.iter().zip(self.theme.palette.iter_mut()) {
                row(f, n, c);
            }
        });
        f.cancel_button();
        if f.footer_button("Save", Look::Suggested, true) {
            TerminalTheme::save_custom_theme(self.theme.clone());
            self.done.put(self.theme.name.clone());
            f.close = true;
        }
    }
}
