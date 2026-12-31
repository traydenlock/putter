//! Every keyboard shortcut there is.
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rustconn_core::config::keybindings::{KeybindingCategory, default_keybindings};

use super::read;
use crate::i18n::i18n;
use crate::ui::form::{Dialog, Form};
use crate::ui::style::{R_CONTROL, pal};

struct Entry {
    keys: Vec<String>,
    label: String,
    note: String,
}
struct Shortcuts {
    all: Vec<(String, Vec<Entry>)>,
    query: String,
}
impl Dialog for Shortcuts {
    fn size(&self) -> (f32, f32) {
        (640., 680.)
    }
    fn draw(&mut self, f: &mut Form) {
        let p = pal();
        f.title(i18n("Keyboard Shortcuts"));
        f.search("Search shortcuts…", &mut self.query);
        let q = self.query.to_lowercase();
        for (title, entries) in &self.all {
            let shown: Vec<_> = entries
                .iter()
                .filter(|e| {
                    q.is_empty()
                        || e.label.to_lowercase().contains(&q)
                        || e.keys.iter().any(|k| k.to_lowercase().contains(&q))
                })
                .collect();
            if shown.is_empty() {
                continue;
            }
            f.group(title, "", |f| {
                for e in shown {
                    let caps = e.keys.iter().map(|k| {
                        div()
                            .px(px(7.))
                            .py(px(1.))
                            .rounded(R_CONTROL)
                            .bg(p.button)
                            .border_b_2()
                            .border_color(p.line)
                            .text_size(px(12.5))
                            .child(k.clone())
                    });
                    f.add(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .px(px(14.))
                            .py(px(8.))
                            .child(div().flex().flex_col().flex_1().child(e.label.clone()).when(
                                !e.note.is_empty(),
                                |d| d.child(div().text_size(px(12.5)).text_color(p.dim).child(e.note.clone())),
                            ))
                            .child(div().flex().flex_wrap().justify_end().gap(px(6.)).children(caps)),
                    );
                }
            });
        }
    }
}
pub fn open() {
    let own = read(|s| s.settings().keybindings.clone()).unwrap_or_default();
    let all = default_keybindings();
    let keys = |accel: &str| -> Vec<String> {
        accel
            .split('|')
            .filter(|a| !a.is_empty())
            .map(|a| crate::accel::parse(a).map_or_else(|| a.to_string(), |a| a.label()))
            .collect()
    };
    let all = KeybindingCategory::all()
        .iter()
        .map(|c| {
            let mut v: Vec<Entry> = all
                .iter()
                .filter(|d| d.category == *c)
                .filter_map(|d| {
                    let accel = own.registered_accels(d).join("|");
                    let note = if d.action == "win.close-tab" && accel == d.default_accels {
                        i18n(
                            "Closes the window when no tab is open. In a terminal, Ctrl+W goes to the shell; use Ctrl+Shift+W there.",
                        )
                    } else {
                        String::new()
                    };
                    (!accel.is_empty()).then(|| Entry { keys: keys(&accel), label: i18n(&d.label), note })
                })
                .collect();
            v.extend(crate::dialogs::fixed_shortcuts(*c).into_iter().map(|e| Entry {
                keys: keys(&e.accel),
                label: e.label,
                note: String::new(),
            }));
            (c.label().to_string(), v)
        })
        .collect();
    crate::ui::open(Shortcuts { all, query: String::new() });
}
