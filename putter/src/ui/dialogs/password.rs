//! The password generator.
use gpui_kit::*;
use rustconn_core::password_generator::{
    PasswordGenerator, PasswordGeneratorConfig, PasswordStrength, estimate_crack_time,
};

use crate::i18n::{i18n, i18n_f};
use crate::ui::form::{Dialog, Form};
use crate::ui::style::{fade, pal};

struct Generator {
    password: String,
    error: String,
    length: usize,
    /// Lowercase, uppercase, digits, special, extended.
    sets: [bool; 5],
    clear: bool,
}
impl Generator {
    fn make(&mut self) {
        let [lower, upper, digits, special, extended] = self.sets;
        let config = PasswordGeneratorConfig::new()
            .with_length(self.length)
            .with_lowercase(lower)
            .with_uppercase(upper)
            .with_digits(digits)
            .with_special(special)
            .with_extended_special(extended)
            .with_exclude_ambiguous(self.clear);
        let mut g = PasswordGenerator::with_defaults();
        g.set_config(config);
        match g.generate() {
            Ok(p) => {
                self.password = p.to_string();
                self.error.clear();
            }
            Err(e) => {
                self.password.clear();
                self.error = e.to_string();
            }
        }
    }
}
impl Dialog for Generator {
    fn size(&self) -> (f32, f32) {
        (560., 640.)
    }
    fn draw(&mut self, f: &mut Form) {
        let p = pal();
        f.title(i18n("Password Generator"));
        if f.header_end_icon("copy", "Copy to Clipboard") && !self.password.is_empty() {
            crate::window::copy_field_actions::copy_password_text(&self.password);
        }
        let shown = self.password.clone();
        let mut again = f.group_with("Generated Password", "", Some(("refresh-cw", "Generate new password")), |f| {
            f.add(
                div()
                    .px(px(14.))
                    .py(px(14.))
                    .font_family(crate::ui::mono())
                    .text_size(px(16.))
                    .text_center()
                    .child(shown),
            );
        });
        let g = PasswordGenerator::with_defaults();
        let entropy = g.calculate_entropy(&self.password);
        let strength = g.evaluate_strength(&self.password);
        f.group("Strength Analysis", "", |f| {
            let (n, c) = match strength {
                _ if self.password.is_empty() => (0, p.error),
                PasswordStrength::VeryWeak => (1, p.error),
                PasswordStrength::Weak => (2, p.error),
                PasswordStrength::Fair => (3, p.warn),
                PasswordStrength::Strong => (4, p.ok),
                PasswordStrength::VeryStrong => (5, p.ok),
            };
            let label =
                if self.password.is_empty() { self.error.clone() } else { i18n(strength.description()) };
            f.add(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(50.))
                    .px(px(14.))
                    .child(div().flex_1().child(i18n("Strength")))
                    .child(div().flex().gap(px(3.)).children((0..5).map(|i| {
                        div().w(px(30.)).h(px(8.)).rounded_full().bg(if i < n { c } else { fade(p.fg, 0.12) })
                    })))
                    .child(div().text_color(p.dim).child(label)),
            );
            let none = self.password.is_empty();
            let bits = if none { "0".to_string() } else { format!("{entropy:.0}") };
            f.info("Entropy", &i18n_f("{} bits", &[&bits]));
            let time = if none { i18n("N/A") } else { i18n(&estimate_crack_time(entropy, 10_000_000_000.)) };
            f.item("crack", "", &i18n("Crack time"), &i18n("At 10 billion guesses/sec"), &[time], &[], false);
        });
        f.group("Length", "", |f| {
            again |= f.number("Characters", "Recommended: 16+ for important accounts", &mut self.length, (4, 128), 1);
        });
        f.group("Character Sets", "Select which characters to include", |f| {
            let texts = [
                ("Lowercase", "a-z"),
                ("Uppercase", "A-Z"),
                ("Digits", "0-9"),
                ("Special", "!@#$%^&*"),
                ("Extended", "()[]{}|;:,.<>?/"),
            ];
            for ((t, s), on) in texts.iter().zip(&mut self.sets) {
                again |= f.switch(t, s, on);
            }
        });
        f.group("Options", "", |f| {
            again |= f.switch("Exclude ambiguous", "Avoid 0O, 1lI to prevent confusion", &mut self.clear);
        });
        f.group("Security Tips", "", |f| {
            for (t, s) in [
                ("Use 16+ characters", "For critical accounts like banking, email"),
                ("Never reuse passwords", "Each service should have unique password"),
                ("Use password manager", "Don't store in plain text files"),
                ("Enable 2FA", "Add extra layer of security when available"),
            ] {
                f.item(t, "check", &i18n(t), &i18n(s), &[], &[], false);
            }
        });
        if again {
            self.make();
            crate::ui::refresh();
        }
    }
}
pub fn open() {
    let mut g = Generator {
        password: String::new(),
        error: String::new(),
        length: 16,
        sets: [true, true, true, true, false],
        clear: false,
    };
    g.make();
    crate::ui::open(g);
}
