//! "Choose a Vault Entry".
use rustconn_core::config::{SecretBackendType, SecretSettings};
use rustconn_core::secret::VaultEntrySummary;
use uuid::Uuid;

use super::parts::{Job, Slot};
use crate::i18n::i18n;
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};

/// A choice of the chooser's origin filter.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Origin {
    All,
    Personal,
    Organization(String),
}

impl Origin {
    fn label(&self) -> String {
        match self {
            Self::All => i18n("All Entries"),
            Self::Personal => i18n("Personal"),
            Self::Organization(name) => name.clone(),
        }
    }

    fn admits(&self, entry: &VaultEntrySummary) -> bool {
        match self {
            Self::All => true,
            Self::Personal => entry.organization.is_none(),
            Self::Organization(name) => entry.organization.as_deref() == Some(name),
        }
    }
}

/// The filter's choices for `entries`: all, personal (when there are personal
/// entries), then each organization by name.
fn origins(entries: &[VaultEntrySummary]) -> Vec<Origin> {
    let mut names: Vec<&str> = entries
        .iter()
        .filter_map(|e| e.organization.as_deref())
        .collect();
    names.sort_unstable_by_key(|name| name.to_lowercase());
    names.dedup();
    let personal = entries.iter().any(|e| e.organization.is_none());
    std::iter::once(Origin::All)
        .chain(personal.then_some(Origin::Personal))
        .chain(
            names
                .into_iter()
                .map(|n| Origin::Organization(n.to_owned())),
        )
        .collect()
}

/// The second line of an entry in the list: its username and host.
fn entry_subtitle(entry: &VaultEntrySummary) -> String {
    match (entry.username.as_deref(), entry.host.as_deref()) {
        (Some(user), Some(host)) => format!("{user} · {host}"),
        (Some(one), None) | (None, Some(one)) => one.to_owned(),
        (None, None) => String::new(),
    }
}

/// Whether `entry` matches what is typed in the search field.
fn matches(entry: &VaultEntrySummary, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            Some(entry.name.as_str()),
            entry.username.as_deref(),
            entry.host.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(&query))
}

/// Whether a failed read of the vault asks for the master password: only a
/// Bitwarden account RustConn holds no session for, or one whose session `bw`
/// has since locked. Any other failure is shown as it is.
fn offers_unlock(
    backend: rustconn_core::config::SecretBackendType,
    has_session: bool,
    error: &str,
) -> bool {
    backend == rustconn_core::config::SecretBackendType::Bitwarden
        && (!has_session || error.contains("is locked"))
}


struct Chooser {
    settings: SecretSettings,
    list: Job<Result<Vec<VaultEntrySummary>, String>>,
    entries: Vec<VaultEntrySummary>,
    origins: Vec<Origin>,
    origin: usize,
    query: String,
    error: Option<String>,
    unlock: Option<Unlock>,
    done: Slot<VaultEntrySummary>,
}
impl Chooser {
    fn load(&mut self) {
        self.error = None;
        self.unlock = None;
        let s = self.settings.clone();
        self.list.start(move || crate::vault_ops::list_vault_entries(&s));
    }
}
impl Dialog for Chooser {
    fn size(&self) -> (f32, f32) {
        (480., 560.)
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Choose a Vault Entry"));
        if f.wants_close() {
            f.close = true;
        }
        if let Some(r) = self.list.done() {
            match r {
                Ok(found) => {
                    self.origins = origins(&found);
                    self.entries = found;
                }
                Err(e) => {
                    let has = rustconn_core::secret::has_session_key_in(self.settings.bitwarden_data_dir.as_deref());
                    if offers_unlock(self.settings.preferred_backend, has, &e) {
                        self.unlock = Some(Unlock::new(
                            self.settings.bitwarden_data_dir.clone(),
                            i18n("Enter the master password to list its entries."),
                        ));
                    } else {
                        self.error = Some(e);
                    }
                }
            }
        }
        if let Some(u) = &mut self.unlock {
            if u.draw(f) {
                self.load();
            }
            return;
        }
        if self.list.busy {
            f.empty("key-round", "Reading the vault…", "");
            return;
        }
        if let Some(e) = &self.error {
            f.empty("triangle-alert", "Cannot Read the Vault", e);
            return;
        }
        if self.entries.is_empty() {
            f.empty("key-round", "No Login Entries", "This vault holds no login entries.");
            return;
        }
        f.search("Search by name, user or host", &mut self.query);
        if self.origins.len() > 2 {
            let names: Vec<String> = self.origins.iter().map(Origin::label).collect();
            f.group("", "", |f| {
                f.combo("Show", "", &mut self.origin, &names);
            });
        }
        let shared = self.entries.iter().any(|e| e.organization.is_some());
        let mut hit = None;
        let shown: Vec<&VaultEntrySummary> = self
            .entries
            .iter()
            .filter(|e| self.origins.get(self.origin).is_none_or(|o| o.admits(e)) && matches(e, &self.query))
            .collect();
        if shown.is_empty() {
            f.empty("search", "No Results", "");
        }
        f.group("", "", |f| {
            for e in shown.iter().take(400) {
                let mark = if shared {
                    vec![e.organization.clone().unwrap_or_else(|| i18n("Personal"))]
                } else {
                    vec![]
                };
                if f.item(&e.id, "key-round", &e.name, &entry_subtitle(e), &mark, &[], true).clicked {
                    hit = Some((*e).clone());
                }
            }
        });
        if let Some(e) = hit {
            self.done.put(e);
            f.close = true;
        }
    }
}
/// The master password form for a locked Bitwarden vault.
pub struct Unlock {
    dir: Option<std::path::PathBuf>,
    text: String,
    password: String,
    error: String,
    job: Job<Result<secrecy::SecretString, String>>,
}
impl Unlock {
    pub fn new(dir: Option<std::path::PathBuf>, text: String) -> Self {
        Unlock { dir, text, password: String::new(), error: String::new(), job: Job::default() }
    }
    /// True once the vault is open.
    pub fn draw(&mut self, f: &mut Form) -> bool {
        f.empty("lock", "The Vault Is Locked", &self.text);
        let mut go = false;
        f.group("", "", |f| go = f.password_enter("Master Password", &mut self.password));
        f.status(&self.error, true);
        go |= f.buttons(&[("Unlock", Look::Suggested, !self.password.is_empty() && !self.job.busy)]).is_some();
        if go && !self.password.is_empty() && !self.job.busy {
            let typed = secrecy::SecretString::from(std::mem::take(&mut self.password));
            self.error.clear();
            let dir = self.dir.clone();
            self.job.start(move || {
                rustconn_core::secret::unlock_vault_blocking_in(dir.as_deref(), &typed).map_err(|e| e.to_string())
            });
        }
        match self.job.done() {
            Some(Ok(session)) => {
                crate::dialogs::store_unlocked_session(self.dir.as_deref(), session);
                true
            }
            Some(Err(e)) => {
                self.error = crate::dialogs::failure_text(&e);
                false
            }
            None => false,
        }
    }
}
/// Lets the user choose an entry of the vault that `settings` name.
pub fn choose(settings: SecretSettings, done: Slot<VaultEntrySummary>) {
    let mut c = Chooser {
        settings,
        list: Job::default(),
        entries: vec![],
        origins: vec![],
        origin: 0,
        query: String::new(),
        error: None,
        unlock: None,
        done,
    };
    c.load();
    crate::ui::open(c);
}
/// "New Connection from Vault Entry": the editor with the chooser over it.
pub fn open(group: Option<Uuid>) {
    super::editor::open_from_vault(group);
}
