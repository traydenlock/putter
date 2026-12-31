//! Global variables.
use std::collections::HashSet;

use rustconn_core::config::SecretBackendType as Backend;
use rustconn_core::variables::Variable;
use secrecy::SecretString;

use super::parts::{Job, some_text};
use super::{fail, read, write};
use crate::i18n::{i18n, i18n_f};
use crate::ui::Look;
use crate::ui::form::{Dialog, Form};
use crate::vault_ops;

type Loaded = Result<Option<zeroize::Zeroizing<String>>, String>;

struct Entry {
    key: usize,
    v: Variable,
    description: String,
    keepass: String,
    vault: String,
    open: bool,
    load: Job<Loaded>,
}
impl Entry {
    fn new(key: usize, v: Variable) -> Self {
        Self {
            key,
            description: v.description.clone().unwrap_or_default(),
            keepass: v.kdbx_entry_path.clone().unwrap_or_default(),
            vault: v.vault_entry_name.clone().unwrap_or_default(),
            open: false,
            load: Job::default(),
            v,
        }
    }
}
struct Variables {
    /// As they were when the dialog opened: a variable that a sync added since
    /// is not one that was deleted here.
    before: Vec<Variable>,
    rows: Vec<Entry>,
    next: usize,
    keepass: bool,
    named: bool,
}
impl Variables {
    fn duplicates(&self) -> HashSet<String> {
        let mut seen = HashSet::new();
        self.rows
            .iter()
            .map(|r| r.v.name.trim().to_lowercase())
            .filter(|n| !n.is_empty() && !seen.insert(n.clone()))
            .collect()
    }
    fn collect(&self) -> Vec<Variable> {
        self.rows
            .iter()
            .filter(|r| !r.v.name.trim().is_empty())
            .map(|r| {
                let mut v = r.v.clone();
                v.name = v.name.trim().to_string();
                v.description = some_text(&r.description);
                v.kdbx_entry_path = some_text(&r.keepass);
                v.vault_entry_name = some_text(&r.vault);
                v
            })
            .collect()
    }
}
impl Dialog for Variables {
    fn size(&self) -> (f32, f32) {
        (600., 560.)
    }
    fn guarded(&self) -> bool {
        true
    }
    fn draw(&mut self, f: &mut Form) {
        f.title(i18n("Global Variables"));
        if f.header_end_icon("plus", "Add Variable") {
            self.rows.iter_mut().for_each(|r| r.open = false);
            self.next += 1;
            self.rows.push(Entry { open: true, ..Entry::new(self.next, Variable::new("", "")) });
            f.focus_again();
            f.changed = true;
        }
        let mut gone = None;
        let duplicates = self.duplicates();
        let (keepass, named) = (self.keepass, self.named);
        if self.rows.is_empty() {
            f.text(i18n("Define variables that can be used in connections with ${variable_name} syntax"));
        }
        f.group(
            "Variables",
            "Define variables that can be used in connections with ${variable_name} syntax",
            |f| {
                for (i, r) in self.rows.iter_mut().enumerate() {
                    f.scope(("variable", r.key), |f| {
                        if draw_row(f, r, &duplicates, keepass, named) {
                            gone = Some(i);
                        }
                    });
                }
            },
        );
        if let Some(i) = gone {
            self.rows.remove(i);
            f.changed = true;
        }
        if f.footer_button("Save", Look::Suggested, true) {
            if duplicates.is_empty() {
                save(&self.before, self.collect());
                f.close = true;
            } else {
                for r in &mut self.rows {
                    r.open |= duplicates.contains(&r.v.name.trim().to_lowercase());
                }
            }
        }
    }
}
/// True when its delete button was pressed.
fn draw_row(f: &mut Form, r: &mut Entry, duplicates: &HashSet<String>, keepass: bool, named: bool) -> bool {
    match r.load.done() {
        Some(Ok(Some(p))) => r.v.value = p.to_string(),
        Some(Ok(None)) => tracing::info!("no secret found in the vault for the variable"),
        Some(Err(e)) => {
            tracing::error!("Failed to load secret from vault: {e}");
            fail("Could not load secret", &i18n("Failed to load secret. Check secret backend in Settings."));
        }
        None => {}
    }
    let name = r.v.name.trim().to_string();
    let title = if name.is_empty() { i18n("New variable") } else { name.clone() };
    let shown = match () {
        () if r.v.is_secret => "= ••••••".to_string(),
        () if r.v.value.is_empty() => String::new(),
        () => format!("= {}", r.v.value),
    };
    let arrow = if r.open { "chevron-down" } else { "chevron-right" };
    let hit = f.item("head", arrow, &title, &shown, &[], &[("trash", "Delete variable")], true);
    if hit.clicked {
        r.open = !r.open;
    }
    if r.open {
        f.entry("Name", &mut r.v.name);
        if duplicates.contains(&name.to_lowercase()) {
            f.status(&i18n("Another variable has this name"), true);
        }
        if r.v.is_secret {
            let title = if r.vault.trim().is_empty() { "Value" } else { "Fetched from vault at connect time" };
            f.password(title, &mut r.v.value);
            let label = if r.load.busy { "Loading…" } else { "Load" };
            if f.row_button("Load password from vault", "", label) && !r.load.busy && !name.is_empty() {
                let secrets = read(|s| s.settings().secrets.clone()).unwrap_or_default();
                let (path, entry) = (some_text(&r.keepass), some_text(&r.vault));
                r.load.start(move || {
                    crate::state::load_variable_from_vault_with_path(&secrets, &name, path.as_deref(), entry.as_deref())
                });
            }
        } else {
            f.entry("Value", &mut r.v.value);
        }
        f.switch("Secret (mask value)", "", &mut r.v.is_secret);
        f.entry("Description (optional)", &mut r.description);
        if r.v.is_secret && keepass {
            f.entry_hint("KeePass entry", "Custom KeePass entry path. If set, the password is read from this existing entry instead of the default RustConn/rustconn/var/ path.", &mut r.keepass, "");
        }
        if r.v.is_secret && named {
            f.entry_hint("Vault entry", "Existing vault entry name. If set, the password is fetched from this entry at connection time — no need to enter a password above. Nothing is written back to the vault.", &mut r.vault, "");
        }
    }
    hit.button.is_some()
}

pub fn manage() {
    let Some((all, secrets)) = read(|s| (s.settings().global_variables.clone(), s.settings().secrets.clone())) else {
        return;
    };
    let kind = secrets.preferred_backend;
    let before = all.clone();
    let rows: Vec<Entry> = all
        .into_iter()
        .enumerate()
        .map(|(key, v)| Entry::new(key, v))
        .collect();
    crate::ui::open(Variables {
        before,
        next: rows.len(),
        rows,
        keepass: secrets.kdbx_enabled && matches!(kind, Backend::KeePassXc | Backend::KdbxFile),
        named: matches!(
            kind,
            Backend::Bitwarden | Backend::OnePassword | Backend::Passbolt | Backend::Pass | Backend::ProtonPass
        ),
    });
}

/// Secrets go to the vault, everything else to the settings.
fn save(before: &[Variable], mut new: Vec<Variable>) {
    let Some(secrets) = read(|s| s.settings().secrets.clone()) else { return };
    let to_vault: Vec<(String, SecretString)> = new
        .iter()
        .filter(|v| v.is_secret && !v.value.is_empty())
        .filter(|v| v.kdbx_entry_path.is_none() && v.vault_entry_name.is_none())
        .map(|v| (v.name.clone(), SecretString::from(v.value.as_str())))
        .collect();
    crate::utils::spawn_blocking_with_callback(
        move || {
            to_vault
                .into_iter()
                .filter_map(|(name, value)| {
                    let e = crate::state::save_variable_to_vault(&secrets, &name, &value).err()?;
                    tracing::error!("Failed to save a secret variable to the vault: {e}");
                    Some(name)
                })
                .collect::<Vec<_>>()
        },
        |failed: Vec<String>| {
            vault_ops::invalidate_global_secret_cache();
            for name in failed {
                fail(
                    "Secret Not Saved",
                    &i18n_f("The secret for variable “{}” could not be saved to the vault and was not stored. Re-enter it and check your secret backend in Settings.", &[&name]),
                );
            }
        },
    );
    for v in new.iter_mut().filter(|v| v.is_secret) {
        v.value.clear();
    }
    let saved = write(|s| {
        rustconn_core::sync::stamp_edited_variables(before, &mut new);
        let changed = s.settings().global_variables != new;
        s.settings_mut().global_variables.clone_from(&new);
        vault_ops::invalidate_global_secret_cache();
        s.config_manager().save_variables(&new).map_err(|e| e.to_string())?;
        if changed {
            s.mark_simple_sync_dirty();
        }
        s.record_variable_tombstones(before, &new);
        Ok::<_, String>(())
    });
    if let Some(Err(e)) = saved {
        fail(
            "Variables Not Saved",
            &i18n_f("Your changes could not be written to disk and will be lost when RustConn closes: {}", &[&e]),
        );
    }
}
