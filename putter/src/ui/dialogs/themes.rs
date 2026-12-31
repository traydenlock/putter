//! The choosers of the interface theme and of the terminal's colors.
use rustconn_core::terminal_themes::{FOLLOW_SYSTEM_THEME, TerminalTheme};

use super::fail;
use super::parts::Slot;
use crate::i18n::i18n;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form, Preview, Swatch};
use crate::ui::schemes::{self, DESKTOP, Scheme};
use crate::ui::style::Palette;

const SIZE: (f32, f32) = (860., 680.);

/// Shows titled groups of previews. Gives the group and the place of the pressed one.
fn groups(f: &mut Form, all: &[(&str, Vec<Swatch>)], chosen: impl Fn(usize, usize) -> bool) -> Option<(usize, usize)> {
    let mut hit = None;
    for (g, (title, swatches)) in all.iter().enumerate() {
        if swatches.is_empty() {
            continue;
        }
        f.heading(title);
        let at = (0..swatches.len()).find(|i| chosen(g, *i));
        if let Some(i) = f.swatches(title, at, swatches) {
            hit = Some((g, i));
        }
    }
    hit
}

/// Themes for the whole window. A press uses one at once.
pub fn interface() {
    let mut groups: Vec<(&'static str, Vec<Scheme>)> =
        vec![("KDE Plasma, dark", vec![]), ("KDE Plasma, light", vec![]), ("More dark themes", vec![]), ("More light themes", vec![])];
    for s in schemes::all() {
        let at = usize::from(!s.colors.dark) + if s.from_kde { 0 } else { 2 };
        groups[at].1.push(s);
    }
    crate::ui::open(Interface { groups });
}
struct Interface {
    groups: Vec<(&'static str, Vec<Scheme>)>,
}
impl Dialog for Interface {
    fn size(&self) -> (f32, f32) {
        SIZE
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Interface Theme"));
        let now = schemes::chosen();
        let desktop = Swatch {
            title: i18n("Follow Desktop"),
            preview: Preview::Interface(Palette::new(&crate::ui::desktop_scheme().colors)),
        };
        let mut all = vec![("Desktop", vec![desktop])];
        all.extend(self.groups.iter().map(|(t, g)| {
            let one = |s: &Scheme| Swatch {
                title: s.name.clone(),
                preview: Preview::Interface(Palette::new(&s.colors)),
            };
            (*t, g.iter().map(one).collect())
        }));
        let id = |g: usize, i: usize| if g == 0 { DESKTOP } else { self.groups[g - 1].1[i].id.as_str() };
        if let Some((g, i)) = groups(f, &all, |g, i| id(g, i) == now) {
            if let Err(e) = schemes::choose(id(g, i)) {
                fail(&i18n("The theme could not be saved"), &e.to_string());
            }
            crate::ui::apply_interface_theme();
        }
        if f.footer_button("Close", Look::Default, true) {
            f.close = true;
        }
    }
}

/// Terminal themes. The pressed one goes to `done`.
pub fn terminal(now: String, done: Slot<String>) {
    let mut groups: Vec<(&'static str, Vec<TerminalTheme>)> =
        vec![("Konsole", vec![]), ("Dark", vec![]), ("Light", vec![]), ("Custom themes", vec![])];
    for t in TerminalTheme::all_themes() {
        let at = match () {
            () if t.is_custom => 3,
            () if t.is_from_konsole() => 0,
            () => 1 + usize::from(!t.is_dark()),
        };
        groups[at].1.push(t);
    }
    crate::ui::open(Terminals { now, groups, done });
}
struct Terminals {
    now: String,
    groups: Vec<(&'static str, Vec<TerminalTheme>)>,
    done: Slot<String>,
}
impl Dialog for Terminals {
    fn size(&self) -> (f32, f32) {
        SIZE
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Terminal Theme"));
        let follow = Swatch {
            title: i18n("Match interface theme"),
            preview: Preview::Terminal(schemes::terminal(FOLLOW_SYSTEM_THEME)),
        };
        let mut all = vec![("Interface", vec![follow])];
        all.extend(self.groups.iter().map(|(t, g)| {
            let one = |t: &TerminalTheme| Swatch { title: t.name.clone(), preview: Preview::Terminal(t.clone()) };
            (*t, g.iter().map(one).collect())
        }));
        let name = |g: usize, i: usize| if g == 0 { FOLLOW_SYSTEM_THEME } else { self.groups[g - 1].1[i].name.as_str() };
        if let Some((g, i)) = groups(f, &all, |g, i| name(g, i) == self.now) {
            let new = name(g, i).to_string();
            self.done.put(new.clone());
            self.now = new;
        }
        if f.footer_button("Close", Look::Default, true) {
            f.close = true;
        }
    }
}
