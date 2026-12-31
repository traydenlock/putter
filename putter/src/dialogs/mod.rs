//! Dialogs. The ones that only ask something are in `prompts`; the windows with
//! forms and lists are drawn by `crate::ui`.
pub mod diagnostics_text;
pub mod prompts;
pub mod script_examples;
pub mod settings;
pub use prompts::*;

use crate::i18n::i18n;
use rustconn_core::config::keybindings::KeybindingCategory;
use rustconn_core::models::Connection;

/// A saved connection the user chose to update from an import (update mode of the
/// review step).
#[derive(Debug, Clone)]
pub struct ImportUpdate {
    /// The saved connection with the settings of the import.
    pub connection: Connection,
    /// `updated_at` of the saved connection the review compared against. If the saved
    /// one changed since, the update is not applied.
    pub base_updated_at: chrono::DateTime<chrono::Utc>,
}

pub mod key_unlock {
    pub use super::prompts::{KeyUnlockOutcome, show_key_unlock_dialog};
}
pub mod backend_profiles {
    use crate::i18n::i18n;
    use rustconn_core::config::SecretSettings;
/// The name shown for the default backend when the user has not named it.
#[must_use]
pub fn default_backend_label(secrets: &SecretSettings) -> String {
    secrets
        .default_profile_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| i18n("Default"))
}
}

/// A shortcut that can't be remapped.
pub struct HelpEntry {
    pub accel: String,
    pub label: String,
}
fn entry(accel: &str, label: String) -> HelpEntry {
    HelpEntry { accel: accel.to_string(), label }
}

/// Shortcuts the application implements but does not offer for rebinding.
///
/// The keybinding registry exists to drive the *Settings ▸ Keybindings* page, so
/// it only holds actions the user can remap. These are handled by widget
/// key controllers — sidebar row activation, VTE font zoom, the primary menu —
/// and never reach `set_accels_for_action`, so a dialog built purely from the
/// registry silently stopped documenting them. `F10` is one the project's own
/// GNOME HIG notes list as mandatory.
///
/// The labels are wrapped here rather than stored as bare `&'static str` on
/// purpose: `xgettext` only sees a string when it is an argument to `i18n()` at
/// the call site, and this file is in `POTFILES.in` while
/// `rustconn-core/src/config/keybindings.rs` is not.
pub(crate) fn fixed_shortcuts(category: KeybindingCategory) -> Vec<HelpEntry> {
    let entry = |accel: &str, label: String| HelpEntry {
        accel: accel.to_owned(),
        label,
    };
    match category {
        KeybindingCategory::Connections => vec![
            entry("<Control>e", i18n("Edit selected connection (sidebar)")),
            entry(
                "Delete",
                i18n("Delete selected connection or group (sidebar)"),
            ),
            entry("F2", i18n("Rename selected item")),
            entry("<Control>d", i18n("Duplicate connection (sidebar)")),
            entry("<Control>c", i18n("Copy Connection")),
            entry("<Control>v", i18n("Paste Connection")),
            entry("Return", i18n("Connect to selected")),
            entry("Right", i18n("Expand selected group (sidebar)")),
            entry("Left", i18n("Collapse group, or go to parent (sidebar)")),
        ],
        KeybindingCategory::Terminal => vec![
            // The terminal's own keys, not window accelerators: as accelerators
            // they would also be taken from RDP, VNC and Web sessions, where the
            // remote side needs them.
            entry("<Control>Insert", i18n("Copy")),
            entry("<Shift>Insert", i18n("Paste")),
            entry("<Control>plus", i18n("Zoom In (font size)")),
            entry("<Control>minus", i18n("Zoom Out (font size)")),
            entry("<Control>0", i18n("Reset Zoom")),
            entry("<Control>asterisk", i18n("Reset Zoom")),
        ],
        KeybindingCategory::Application => {
            vec![entry("F10", i18n("Open Primary Menu"))]
        }
        KeybindingCategory::Navigation
        | KeybindingCategory::SplitView
        | KeybindingCategory::View => Vec::new(),
    }
}

/// Every fixed shortcut, in category order, as `(accelerator, translated label)`.
///
/// The conflict checker on the *Settings ▸ Keybindings* page needs exactly the
/// list this dialog shows: a combination a widget key controller already owns is
/// a conflict even though it is absent from the rebindable registry (issue
/// #295). It reads the list from here rather than keeping its own, because the
/// copy it started with held seven of the eleven — `Delete`, `F2`, `Return` and
/// `F10` were missing — with nothing but a comment to keep the two in step.
pub(crate) fn fixed_shortcut_accels() -> Vec<(String, String)> {
    KeybindingCategory::all()
        .iter()
        .copied()
        .flat_map(fixed_shortcuts)
        .map(|entry| (entry.accel, entry.label))
        .collect()
}
