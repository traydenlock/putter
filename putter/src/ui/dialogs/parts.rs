//! Pieces that several dialogs share.
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use rustconn_core::config::{SecretBackendType, SecretSettings};
use rustconn_core::models::{
    Connection, ConnectionGroup, ConnectionThemeOverride, Environment, VaultEntryRef,
};
use uuid::Uuid;

use super::read;
use crate::dialogs::backend_profiles::default_backend_label;
use crate::i18n::{i18n, i18n_f};
use crate::ui::form::Form;

/// A place where something that takes time leaves its result for a dialog.
pub struct Slot<T>(Rc<RefCell<Option<T>>>);
impl<T> Clone for Slot<T> {
    fn clone(&self) -> Self {
        Slot(self.0.clone())
    }
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot(Rc::default())
    }
}
impl<T: 'static> Slot<T> {
    pub fn put(&self, v: T) {
        *self.0.borrow_mut() = Some(v);
        crate::ui::refresh();
    }
    pub fn take(&self) -> Option<T> {
        self.0.borrow_mut().take()
    }
    pub fn setter(&self) -> impl Fn(T) + 'static {
        let s = self.clone();
        move |v| s.put(v)
    }
}
/// Work on another thread for a dialog.
pub struct Job<T> {
    slot: Slot<T>,
    pub busy: bool,
}
impl<T> Default for Job<T> {
    fn default() -> Self {
        Job { slot: Slot::default(), busy: false }
    }
}
impl<T: Send + 'static> Job<T> {
    pub fn start(&mut self, work: impl FnOnce() -> T + Send + 'static) {
        self.busy = true;
        // A result of earlier work must not be taken for this one.
        self.slot = Slot::default();
        crate::utils::spawn_blocking_with_callback(work, self.slot.setter());
    }
    pub fn done(&mut self) -> Option<T> {
        let r = self.slot.take();
        self.busy &= r.is_none();
        r
    }
}

/// The values of an enum with their translated names, for `Form::pick`.
pub fn named<T: Copy>(all: &[T], name: impl Fn(T) -> &'static str) -> Vec<(T, String)> {
    all.iter().map(|v| (*v, i18n(name(*v)))).collect()
}
/// `~` at the start of a path stands for the home directory.
pub fn expand(p: &str) -> PathBuf {
    let p = p.trim();
    match (p.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(p),
    }
}
pub fn trimmed(v: &mut Option<String>) {
    *v = v.take().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
}
pub fn some_text(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

/// The rows of a Group dropdown: "(Root)" first, then every group in sidebar
/// order, its depth shown by indentation.
///
/// Shared by the connection editor and the New Connection wizard, so both
/// offer the same destinations. Groups are placed as in the sidebar, so a group
/// whose parent is gone, or that is in a cycle of parents, has an entry too.
#[must_use]
pub fn group_choices(
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Vec<(Option<uuid::Uuid>, String)> {
    let mut choices = vec![(None, i18n("(Root)"))];
    let groups: Vec<&rustconn_core::models::ConnectionGroup> = groups.iter().collect();
    for (group, depth) in crate::window::tree_order::groups_by_depth(&groups) {
        let indent = "  ".repeat(depth);
        choices.push((Some(group.id), format!("{}{}", indent, group.name)));
    }
    choices
}
const JUMP_HOST_LABEL_MAX_CHARS: usize = 60;
/// The rows of a Jump Host dropdown: `(None)` first, then every connection that
/// can serve as a gateway, each labelled with its group (issue #465).
///
/// Every Jump Host picker builds its rows here, so they offer the same
/// connections in the same order with the same labels. The first element of a
/// pair is the id to store, `None` for the "(None)" row; the dropdown position
/// indexes this list. `keep` names gateways to show even if they opted out, for
/// whatever the picker edits already uses (see
/// [`rustconn_core::connection::jump_host_candidates`]).
#[must_use]
pub fn jump_host_choices(
    connections: &[rustconn_core::models::Connection],
    groups: &[rustconn_core::models::ConnectionGroup],
    keep: &[uuid::Uuid],
) -> Vec<(Option<uuid::Uuid>, String)> {
    let mut choices = vec![(None, i18n("(None)"))];
    choices.extend(
        rustconn_core::connection::jump_host_candidates(connections, groups, keep)
            .into_iter()
            .map(|c| (Some(c.id), c.label(JUMP_HOST_LABEL_MAX_CHARS))),
    );
    choices
}

pub struct BackendChoice {
    pub label: String,
    pub description: String,
    pub backend: SecretBackendType,
}
/// The backend selector's rows, in model order.
///
/// One table instead of the four hand-written index matches this page used to
/// carry: the labels, the [`SecretBackendType`] each position maps to, and now
/// the explanations, were written out separately in the page builder, the
/// visibility handler, [`load_secret_settings`] and [`collect_secret_settings`],
/// so reordering the list silently changed what a saved configuration meant.
pub fn backend_choices() -> Vec<BackendChoice> {
    /// Shorthand so the table below reads as a table.
    fn choice(label: &str, description: String, backend: SecretBackendType) -> BackendChoice {
        BackendChoice {
            label: label.to_owned(),
            description,
            backend,
        }
    }

    // Labels come from `SecretBackendType::display_name()` rather than being
    // written out again here. They were duplicated until a message elsewhere
    // needed the same names and had nothing to call, so the banner printed Rust
    // variant names (`MacOsKeychain`) instead. One source, two consumers: this
    // table for the selector, `display_name()` for prose.
    //
    // Product names are not translated, which is why `display_name()` returns
    // English and only the three descriptive labels are wrapped in `i18n()`.
    // Index 1 is the platform system keyring: libsecret on Linux/BSD, the native
    // Keychain on macOS (libsecret does not exist there).
    #[cfg(target_os = "macos")]
    let keyring = choice(
        SecretBackendType::MacOsKeychain.display_name(),
        i18n("This Mac's login keychain, unlocked with your session"),
        SecretBackendType::MacOsKeychain,
    );
    #[cfg(not(target_os = "macos"))]
    let keyring = choice(
        SecretBackendType::LibSecret.display_name(),
        i18n("This computer's login keyring, unlocked with your session"),
        SecretBackendType::LibSecret,
    );

    vec![
        choice(
            SecretBackendType::KeePassXc.display_name(),
            i18n("A KeePass database, through the KeePassXC application"),
            SecretBackendType::KeePassXc,
        ),
        keyring,
        choice(
            SecretBackendType::Bitwarden.display_name(),
            i18n("Your Bitwarden vault, through the bw command line tool"),
            SecretBackendType::Bitwarden,
        ),
        choice(
            SecretBackendType::OnePassword.display_name(),
            i18n("Your 1Password vault, through the op command line tool"),
            SecretBackendType::OnePassword,
        ),
        choice(
            SecretBackendType::Passbolt.display_name(),
            i18n("Your Passbolt server, through the passbolt command line tool"),
            SecretBackendType::Passbolt,
        ),
        choice(
            SecretBackendType::Pass.display_name(),
            i18n("The pass password store, encrypted with your GPG key"),
            SecretBackendType::Pass,
        ),
        // The two file backends differ only in where the key comes from, so each
        // description names that and nothing else. Descriptive rather than
        // product names, so these two are translated — sentence case per GNOME HIG.
        //
        // These two labels stay *literal* inside `i18n()` instead of calling
        // `display_name()` like the rows above. `po/update-pot.sh` runs xgettext,
        // which extracts by matching `i18n("…")` on a string literal: pass it an
        // expression and the string is silently dropped from the catalogue and
        // ships untranslated in every locale. The strings are asserted equal to
        // `display_name()` in this module's tests so the two cannot drift.
        choice(
            &i18n("Encrypted file"),
            i18n("A file on this computer, encrypted with a key tied to this machine"),
            SecretBackendType::EncryptedFile,
        ),
        choice(
            &i18n("Portable encrypted file"),
            i18n(
                "A file encrypted with a passphrase you choose, so it opens on your other computers",
            ),
            SecretBackendType::PortableEncryptedFile,
        ),
        choice(
            SecretBackendType::ProtonPass.display_name(),
            i18n("Your Proton Pass vault, through the pass-cli command line tool"),
            SecretBackendType::ProtonPass,
        ),
    ]
}
/// Maps a selector position to the backend it selects.
///
/// An index outside the table falls back to the configuration default, which is
/// what a config written by a newer version would produce.
pub fn index_to_backend(index: u32) -> SecretBackendType {
    backend_choices()
        .get(index as usize)
        .map_or_else(SecretBackendType::default, |choice| choice.backend)
}
/// Maps a backend to its selector position.
///
/// Several variants share a row: the KDBX file backend is reached through the
/// `KeePassXC` entry, and the two system-keyring variants share the one entry
/// whose identity depends on the platform. That folding is why this is a match
/// rather than a table lookup.
pub const fn backend_to_index(backend: SecretBackendType) -> u32 {
    match backend {
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => BACKEND_KEEPASSXC_INDEX,
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain => {
            BACKEND_SYSTEM_KEYRING_INDEX
        }
        SecretBackendType::Bitwarden => BACKEND_BITWARDEN_INDEX,
        SecretBackendType::OnePassword => BACKEND_ONEPASSWORD_INDEX,
        SecretBackendType::Passbolt => BACKEND_PASSBOLT_INDEX,
        SecretBackendType::Pass => BACKEND_PASS_INDEX,
        SecretBackendType::EncryptedFile => BACKEND_ENCRYPTED_FILE_INDEX,
        SecretBackendType::PortableEncryptedFile => BACKEND_PORTABLE_INDEX,
        SecretBackendType::ProtonPass => BACKEND_PROTON_PASS_INDEX,
    }
}
const BACKEND_KEEPASSXC_INDEX: u32 = 0;
const BACKEND_SYSTEM_KEYRING_INDEX: u32 = 1;
const BACKEND_BITWARDEN_INDEX: u32 = 2;
const BACKEND_ONEPASSWORD_INDEX: u32 = 3;
const BACKEND_PASSBOLT_INDEX: u32 = 4;
const BACKEND_PASS_INDEX: u32 = 5;
const BACKEND_ENCRYPTED_FILE_INDEX: u32 = 6;
const BACKEND_PORTABLE_INDEX: u32 = 7;
const BACKEND_PROTON_PASS_INDEX: u32 = 8;
/// The backend type's name, as the Secrets page lists it.
pub fn type_label(settings: &SecretSettings) -> String {
    let choices = backend_choices();
    let index = backend_to_index(settings.preferred_backend) as usize;
    choices
        .get(index)
        .map_or_else(String::new, |choice| choice.label.clone())
}
/// Where a backend keeps its passwords, when its settings name a place a
/// user can tell apart: a KeePass database file, a Bitwarden server.
pub fn storage_detail(settings: &SecretSettings) -> Option<String> {
    match settings.preferred_backend {
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile => settings
            .kdbx_path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned()),
        SecretBackendType::Bitwarden => settings
            .bitwarden_server_url
            .as_deref()
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .map(|url| i18n_f("Server: {}", &[url])),
        _ => None,
    }
}
/// The KeePass database the backend in use reads, when it is a KeePass one.
///
/// `selected` is the profile in use (from the choice or from a group), `None`
/// for the default backend. A profile has its own database. The default
/// backend reads the connection's own choice, else the nearest group's, else
/// the one in Settings.
pub fn in_use_database(
    secrets: &SecretSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    parent_group: Option<Uuid>,
    profile: Option<Uuid>,
    own: Option<&std::path::Path>,
) -> Option<std::path::PathBuf> {
    if !is_keepass(secrets.for_profile(profile)) {
        return None;
    }
    let group = rustconn_core::secret::resolve_group_kdbx_path_override(parent_group, groups);
    secrets
        .database_for(profile, own.or(group.as_deref()))
        .map(std::path::Path::to_owned)
}
/// Whether the settings keep their passwords in a KeePass database.
pub fn is_keepass(settings: &SecretSettings) -> bool {
    matches!(
        settings.preferred_backend,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    )
}
/// `text` cut to at most `max` characters with an ellipsis in the middle,
/// keeping more of the end: the file name is what tells databases apart.
pub fn ellipsize_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max || max < 3 {
        return text.to_string();
    }
    let keep = max - 1;
    let head = keep / 3;
    let tail = keep - head;
    let start: String = text.chars().take(head).collect();
    let end: String = text.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}
const PATH_SHOWN: usize = 44;

/// "Use a different backend" with the choice below it.
#[derive(Clone, Default)]
pub struct BackendPicker {
    on: bool,
    wanted: Option<Uuid>,
    database: Option<PathBuf>,
    made: Slot<Uuid>,
}
impl BackendPicker {
    pub fn new(id: Option<Uuid>, off: bool, database: Option<PathBuf>) -> Self {
        let on = (id.is_some() && !off) || database.is_some();
        BackendPicker { on, wanted: id, database, made: Slot::default() }
    }
    /// What to store: the profile and whether it is switched off.
    pub fn choice(&self) -> (Option<Uuid>, bool) {
        (self.wanted, self.wanted.is_some() && !self.on)
    }
    pub fn selected(&self) -> Option<Uuid> {
        self.wanted.filter(|_| self.on)
    }
    fn inherited(&self, groups: &[ConnectionGroup], parent: Option<Uuid>) -> Option<(Uuid, String)> {
        let mut current = parent;
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = current {
            if !seen.insert(id) {
                break;
            }
            let group = groups.iter().find(|g| g.id == id)?;
            if let Some(profile) = group.secret_backend.filter(|_| !group.secret_backend_off) {
                return Some((profile, group.name.clone()));
            }
            current = group.parent_id;
        }
        None
    }
    fn in_use(&self, groups: &[ConnectionGroup], parent: Option<Uuid>) -> Option<Uuid> {
        self.selected().or_else(|| self.inherited(groups, parent).map(|(p, _)| p))
    }
    pub fn database(&self, groups: &[ConnectionGroup], parent: Option<Uuid>) -> Option<PathBuf> {
        self.database.clone().filter(|_| self.on && self.in_use(groups, parent).is_none())
    }
    /// The settings of the backend that is used, with the database in them.
    pub fn effective(&self, all: &SecretSettings, groups: &[ConnectionGroup], parent: Option<Uuid>) -> SecretSettings {
        let profile =
            self.selected().or_else(|| rustconn_core::secret::resolve_group_secret_backend(parent, groups));
        if let Some(found) = profile.and_then(|id| all.backend_profiles.iter().find(|p| p.id == id)) {
            return found.settings.clone();
        }
        let mut s = all.clone();
        if let Some(p) = self
            .database(groups, parent)
            .or_else(|| rustconn_core::secret::resolve_group_kdbx_path_override(parent, groups))
        {
            s.kdbx_path = Some(p);
        }
        s
    }
    fn in_use_text(&self, secrets: &SecretSettings, groups: &[ConnectionGroup], parent: Option<Uuid>) -> String {
        let name_of =
            |id: Uuid| secrets.backend_profiles.iter().find(|p| p.id == id).map(|p| p.name.clone());
        let text = if let Some(id) = self.selected() {
            name_of(id).map_or_else(
                || i18n("Using: a backend not set up on this computer"),
                |name| i18n_f("Using: {}", &[&name]),
            )
        } else if let Some((profile, group)) = self.inherited(groups, parent) {
            name_of(profile).map_or_else(
                || i18n_f("Using: a backend not set up on this computer, from group {}", &[&group]),
                |name| i18n_f("Using: {}, from group {}", &[&name, &group]),
            )
        } else {
            i18n_f("Using: {} ({})", &[&default_backend_label(secrets), &type_label(secrets)])
        };
        let db = in_use_database(
            secrets,
            groups,
            parent,
            self.in_use(groups, parent),
            self.database(groups, parent).as_deref(),
        );
        match db {
            Some(path) => format!("{text} · {}", ellipsize_middle(&path.display().to_string(), PATH_SHOWN)),
            None => text,
        }
    }
    /// Draws the rows; true when the choice changed.
    pub fn draw(&mut self, f: &mut Form, groups: &[ConnectionGroup], parent: Option<Uuid>) -> bool {
        let Some(secrets) = read(|s| s.settings().secrets.clone()) else {
            return false;
        };
        let mut hit = false;
        if let Some(id) = self.made.take() {
            self.wanted = Some(id);
            self.database = None;
            hit = true;
        }
        let using = self.in_use_text(&secrets, groups, parent);
        hit |= f.switch("Use a different backend", &using, &mut self.on);
        if !self.on {
            return hit;
        }
        let mut labels = vec![format!("{} ({})", default_backend_label(&secrets), type_label(&secrets))];
        let mut ids = vec![None];
        if let Some(id) = self.wanted.filter(|id| !secrets.has_profile(Some(*id))) {
            labels.push(i18n("Not Set Up on This Computer"));
            ids.push(Some(id));
        }
        for p in &secrets.backend_profiles {
            labels.push(format!("{}: {}", p.name, type_label(&p.settings)));
            ids.push(Some(p.id));
        }
        labels.push(i18n("New Backend…"));
        let mut at = ids.iter().position(|i| *i == self.wanted).unwrap_or(0);
        let missing = self.selected().is_some_and(|id| !secrets.has_profile(Some(id)));
        let detail = if missing {
            i18n("This backend is not set up on this computer. The default backend is used instead.")
        } else {
            self.selected()
                .and_then(|id| secrets.backend_profiles.iter().find(|p| p.id == id))
                .and_then(|p| storage_detail(&p.settings))
                .unwrap_or_default()
        };
        if f.combo("Backend", &detail, &mut at, &labels) {
            match ids.get(at) {
                Some(id) => {
                    self.wanted = *id;
                    if id.is_some() {
                        self.database = None;
                    }
                    hit = true;
                }
                None => super::settings::new_backend(self.made.clone()),
            }
        }
        if self.in_use(groups, parent).is_none() && secrets.kdbx_enabled && is_keepass(&secrets) {
            let mut text = self.database.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            if f.path("Choose Another Database…", "", &mut text, false) {
                self.database = some_text(&text).map(PathBuf::from);
                hit = true;
            }
        }
        hit
    }
}

/// "Use an existing vault entry" with the entry below it.
#[derive(Clone, Default)]
pub struct VaultRow {
    pub on: bool,
    pub entry: Option<VaultEntryRef>,
    picked: Slot<rustconn_core::secret::VaultEntrySummary>,
}
impl VaultRow {
    pub fn new(entry: Option<VaultEntryRef>, off: bool) -> Self {
        VaultRow { on: entry.is_some() && !off, entry, picked: Slot::default() }
    }
    pub fn choice(&self) -> (Option<VaultEntryRef>, bool) {
        (self.entry.clone(), self.entry.is_some() && !self.on)
    }
    /// Draws the rows when the backend lists its entries. Returns an entry that
    /// was just chosen.
    pub fn draw(&mut self, f: &mut Form, settings: &SecretSettings) -> Option<rustconn_core::secret::VaultEntrySummary> {
        if !crate::vault_ops::lists_vault_entries(settings) {
            self.on = false;
            return None;
        }
        f.switch(
            "Use an existing vault entry",
            "Read the password from an entry you keep in the vault",
            &mut self.on,
        );
        if self.on {
            let name = self.entry.as_ref().map_or_else(|| i18n("None chosen yet"), |e| e.name.clone());
            if f.row_button("Entry", &name, "Choose…") {
                super::vault_entry::choose(settings.clone(), self.picked.clone());
            }
        }
        let p = self.picked.take()?;
        self.entry = Some(VaultEntryRef { id: p.id.clone(), name: p.name.clone() });
        f.changed = true;
        Some(p)
    }
}

pub fn environment(f: &mut Form, subtitle: &str, v: &mut Environment) {
    let mut at = match v {
        Environment::Inherit => 0,
        Environment::Production => 1,
        Environment::Staging => 2,
        Environment::Development => 3,
        Environment::Other(_) => 4,
    };
    let names = ["Inherit", "Production", "Staging", "Development", "Other"].map(i18n);
    if f.combo("Environment", subtitle, &mut at, &names) {
        *v = match at {
            0 => Environment::Inherit,
            1 => Environment::Production,
            2 => Environment::Staging,
            3 => Environment::Development,
            _ => Environment::Other(String::new()),
        };
    }
    if let Environment::Other(label) = v {
        let warn = if crate::environment_ui::looks_like_production_label(label) {
            i18n("Only Production turns the guardrails on")
        } else {
            String::new()
        };
        f.entry_hint("Environment Label", &warn, label, "");
    }
}

/// The colours of the presets: background, foreground, cursor.
const PRESETS: [(&str, &str, &str); 5] = [
    ("#1a2b1a", "#d0e8d0", "#50c050"),
    ("#1a1a2b", "#d0d0e8", "#5080e0"),
    ("#2b2b1a", "#e8e8d0", "#e0c050"),
    ("#2b1a1a", "#e8d0d0", "#e05050"),
    ("#2b1a2b", "#e8d0e8", "#c050c0"),
];
const NO_THEME: ConnectionThemeOverride =
    ConnectionThemeOverride { background: None, foreground: None, cursor: None };
/// The rows for own terminal colours.
pub fn theme(f: &mut Form, v: &mut Option<ConnectionThemeOverride>) {
    let mut t = v.clone().unwrap_or(NO_THEME);
    let mut at = PRESETS
        .iter()
        .position(|p| {
            t.background.as_deref() == Some(p.0)
                && t.foreground.as_deref() == Some(p.1)
                && t.cursor.as_deref() == Some(p.2)
        })
        .map_or(0, |i| i + 1);
    let names = ["Custom", "DEV", "QA", "STAGE", "PROD", "DEMO"].map(i18n);
    if f.combo("Preset", "Quick color presets for environment identification", &mut at, &names)
        && let Some(p) = at.checked_sub(1).and_then(|i| PRESETS.get(i))
    {
        t.background = Some(p.0.into());
        t.foreground = Some(p.1.into());
        t.cursor = Some(p.2.into());
    }
    f.color("Background", &mut t.background);
    f.color("Foreground", &mut t.foreground);
    f.color("Cursor Color", &mut t.cursor);
    if !f.filter.is_empty() {
        *v = Some(t).filter(|t| !t.is_empty());
        return;
    }
    theme_preview(f, &t);
    if f.row_button("Reset", "Clear color overrides", "Reset Theme") {
        t = NO_THEME;
        f.changed = true;
    }
    *v = Some(t).filter(|t| !t.is_empty());
}
fn theme_preview(f: &mut Form, t: &ConnectionThemeOverride) {
    use gpui_kit::*;
    let c = |v: &Option<String>, d: u32| {
        v.as_deref()
            .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
            .map_or(rgb(d), rgb)
    };
    let (bg, fg, cur) = (c(&t.background, 0), c(&t.foreground, 0xffffff), c(&t.cursor, 0xffffff));
    f.add(
        div()
            .flex()
            .items_center()
            .px(px(14.))
            .py(px(8.))
            .child(div().flex_1().child(i18n("Preview")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(3.))
                    .px(px(12.))
                    .py(px(5.))
                    .rounded(crate::ui::style::R_CONTROL)
                    .bg(bg)
                    .text_color(fg)
                    .font_family("DejaVu Sans Mono")
                    .child("abc")
                    .child(div().w(px(8.)).h(px(16.)).bg(cur)),
            ),
    );
}

/// The connections that can be a jump host, "(None)" first.
pub fn jump_hosts(own: Option<Uuid>, keep: &[Uuid]) -> Vec<(Option<Uuid>, String)> {
    read(|s| {
        let c: Vec<Connection> =
            s.list_connections().into_iter().filter(|c| Some(c.id) != own).cloned().collect();
        jump_host_choices(&c, &s.list_groups_owned(), keep)
    })
    .unwrap_or_default()
}
/// Jump hosts to try when the first one is down.
pub fn fallbacks(f: &mut Form, own: Option<Uuid>, ids: &mut Vec<Uuid>, add_jump: &mut usize) {
    let hosts = jump_hosts(own, ids);
    f.expander("Fallback Jump Hosts", "Tried in order when the Jump Host is unreachable", |f| {
        let mut act = None;
        for (i, id) in ids.iter().enumerate() {
            let label = hosts
                .iter()
                .find(|h| h.0 == Some(*id))
                .map_or_else(|| i18n("(unknown connection)"), |h| h.1.clone());
            let b = [("arrow-up", "Move Up"), ("arrow-down", "Move Down"), ("minus", "Remove")];
            if let Some(b) = f.item(id, "", &label, "", &[], &b, false).button {
                act = Some((i, b));
            }
        }
        match act {
            Some((i, 0)) if i > 0 => ids.swap(i, i - 1),
            Some((i, 1)) if i + 1 < ids.len() => ids.swap(i, i + 1),
            Some((i, 2)) => {
                ids.remove(i);
            }
            _ => {}
        }
        let free: Vec<_> = hosts.iter().filter(|h| h.0.is_some_and(|id| !ids.contains(&id))).collect();
        *add_jump = (*add_jump).min(free.len().saturating_sub(1));
        f.enabled(!free.is_empty(), |f| {
            let names: Vec<&str> = free.iter().map(|h| h.1.as_str()).collect();
            f.combo("Fallback Jump Host to Add", "", add_jump, &names);
            if f.row_button("Add Fallback Jump Host", "", "Add")
                && let Some(id) = free.get(*add_jump).and_then(|h| h.0)
            {
                ids.push(id);
                f.changed = true;
            }
        });
    });
}
