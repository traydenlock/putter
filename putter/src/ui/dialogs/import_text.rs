//! What an import found, in words, and which saved connections it would change.
//! From the original's import dialog.
use std::collections::{HashMap, HashSet};

use rustconn_core::import::{
    DuplicateAction, FieldChange, ImportPreview, ImportResult, ImportWarning, NotUpdated,
    PreviewKind,
};
use rustconn_core::models::Connection;
use uuid::Uuid;

use crate::dialogs::ImportUpdate;
use crate::i18n::{i18n, i18n_f};

/// Update mode of the review: instead of skipping an exact duplicate, the saved
/// connection takes the settings of the import. Off until the user switches it on.
#[derive(Default)]
pub struct UpdateState {
    /// The switch is on: ticked exact duplicates update the saved connection.
    pub enabled: bool,
    /// Indices into the preview of the exact duplicates ticked for an update.
    pub ticked: HashSet<usize>,
    /// Indices of the exact duplicates whose saved connection would change.
    pub updatable: HashSet<usize>,
    /// The saved connections the preview was made against.
    pub existing: Vec<Connection>,
}

/// The sections of the page, in display order.
pub const SECTIONS: [PreviewKind; 3] = [
    PreviewKind::New,
    PreviewKind::PotentialDuplicate,
    PreviewKind::ExactDuplicate,
];

pub fn section_title(kind: PreviewKind, count: usize) -> String {
    let n = count.to_string();
    match kind {
        PreviewKind::New => i18n_f("Add ({})", &[&n]),
        PreviewKind::PotentialDuplicate => i18n_f("Potential duplicate ({})", &[&n]),
        PreviewKind::ExactDuplicate => i18n_f("Skip exact duplicate ({})", &[&n]),
    }
}

pub fn section_hint(kind: PreviewKind) -> String {
    match kind {
        PreviewKind::New => i18n("Nothing saved looks like these. They are ticked."),
        PreviewKind::PotentialDuplicate => i18n(
            "A saved connection has the same name, or the same host and port. Tick an entry to add it as a separate connection.",
        ),
        PreviewKind::ExactDuplicate => i18n(
            "Already saved with the same name, host, port, protocol and user. They are not ticked.",
        ),
    }
}

/// Number of connections the user has ticked.
pub fn selected_count(preview: &ImportPreview) -> usize {
    preview
        .connections
        .iter()
        .filter(|p| p.suggested_action == DuplicateAction::CreateDuplicate)
        .count()
}

/// Maps the id an imported entry has to the id of the saved connection it stands
/// for, for the jump hosts of an update.
pub fn jump_host_resolver(
    preview: &ImportPreview,
    existing: &[Connection],
) -> impl Fn(Uuid) -> Option<Uuid> + use<> {
    let remap: HashMap<Uuid, Uuid> = preview
        .connections
        .iter()
        .filter_map(|p| Some((p.connection.id, p.existing_id?)))
        .collect();
    let known: HashSet<Uuid> = existing.iter().map(|c| c.id).collect();
    move |id| {
        remap
            .get(&id)
            .copied()
            .or_else(|| known.contains(&id).then_some(id))
    }
}

/// What entry `index` would do to the saved connection it is an exact duplicate of.
/// An exact duplicate needs no confirmation: the CLI's `--update` does the same.
pub fn update_of(
    preview: &ImportPreview,
    index: usize,
    existing: &[Connection],
    jump_host: &impl Fn(Uuid) -> Option<Uuid>,
) -> Result<rustconn_core::import::ConnectionUpdate, NotUpdated> {
    let entry = &preview.connections[index];
    let saved = entry
        .existing_id
        .and_then(|id| existing.iter().find(|c| c.id == id))
        .ok_or(NotUpdated::NoMatch)?;
    entry.update(saved, false, jump_host)
}

pub fn plan_updates(preview: &ImportPreview, state: &UpdateState) -> Vec<ImportUpdate> {
    if !state.enabled {
        return Vec::new();
    }
    let jump_host = jump_host_resolver(preview, &state.existing);
    let mut indices: Vec<usize> = state.ticked.iter().copied().collect();
    indices.sort_unstable();
    let mut done = HashSet::new();
    let mut out = Vec::new();
    for index in indices {
        let Ok(update) = update_of(preview, index, &state.existing, &jump_host) else {
            continue;
        };
        // A file that holds the same server twice updates it once.
        if !done.insert(update.connection.id) {
            continue;
        }
        let Some(saved) = state.existing.iter().find(|c| c.id == update.connection.id) else {
            continue;
        };
        out.push(ImportUpdate {
            base_updated_at: saved.updated_at,
            connection: update.connection,
        });
    }
    out
}

/// One line per change, the way the CLI lists them. Values are shortened to stay on
/// one line; a masked one says only that it changed.
pub fn changes_text(changes: &[FieldChange]) -> String {
    const SHOWN: usize = 6;
    const WIDTH: usize = 48;
    let short = |value: &Option<String>| {
        let text = value.as_deref().unwrap_or("-");
        if text.chars().count() > WIDTH {
            let cut: String = text.chars().take(WIDTH).collect();
            format!("{cut}…")
        } else {
            text.to_owned()
        }
    };
    let mut lines: Vec<String> = changes
        .iter()
        .take(SHOWN)
        .map(|c| {
            if c.is_hidden() {
                i18n_f("{}: changed, value hidden", &[&c.field])
            } else {
                format!("{}: {} → {}", c.field, short(&c.before), short(&c.after))
            }
        })
        .collect();
    if changes.len() > SHOWN {
        lines.push(i18n_f(
            "… and {} more",
            &[&(changes.len() - SHOWN).to_string()],
        ));
    }
    lines.join("\n")
}

pub fn not_updated_text(reason: NotUpdated) -> String {
    match reason {
        NotUpdated::Unchanged => i18n("Already up to date"),
        NotUpdated::Managed => i18n("Managed by a dynamic folder or Group Sync, not updated"),
        NotUpdated::OtherProtocol => {
            i18n("The saved connection uses another protocol, not updated")
        }
        NotUpdated::NotConfirmed => i18n("Only the name or the address matches, not updated"),
        NotUpdated::NoMatch => i18n("No saved connection matches, not updated"),
        NotUpdated::Incompatible => i18n("The settings cannot be combined, not updated"),
    }
}

pub fn row_subtitle(conn: &Connection, saved_name: Option<&String>, kind: PreviewKind) -> String {
    let mut text = format!("{}:{} · {}", conn.host, conn.port, conn.protocol);
    if let Some(user) = conn.username.as_deref().filter(|u| !u.is_empty()) {
        text.push_str(" · ");
        text.push_str(user);
    }
    if kind != PreviewKind::New
        && let Some(name) = saved_name
    {
        text.push('\n');
        text.push_str(&i18n_f("Matches saved connection '{}'", &[name]));
    }
    text
}

/// The details text under the list: everything the import cannot carry over.
///
/// Skipped entries and the cluster, variable and template warnings are
/// "not imported"; the other warnings are things to check afterwards.
pub fn format_notes(
    result: &ImportResult,
    format_warning: impl Fn(&ImportWarning) -> String,
) -> String {
    use std::fmt::Write;
    let is_unsupported = |w: &ImportWarning| {
        matches!(
            w,
            ImportWarning::ClustersNotImported { .. }
                | ImportWarning::TemplatesNotImported { .. }
                | ImportWarning::VariablesNotImported { .. }
        )
    };
    let unsupported: Vec<&ImportWarning> = result
        .warnings
        .iter()
        .filter(|w| is_unsupported(w))
        .collect();
    let warnings: Vec<&ImportWarning> = result
        .warnings
        .iter()
        .filter(|w| !is_unsupported(w))
        .collect();

    let mut out = String::new();
    let count = unsupported.len() + result.skipped.len();
    if count > 0 {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Not imported ({}):", &[&count.to_string()])
        );
        for s in &result.skipped {
            let _ = writeln!(out, "  • {}: {}", s.identifier, s.reason);
        }
        for w in unsupported {
            let _ = writeln!(out, "  • {}", format_warning(w));
        }
        out.push('\n');
    }
    if !warnings.is_empty() {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Warnings ({}):", &[&warnings.len().to_string()])
        );
        for w in warnings {
            let _ = writeln!(out, "  • {}", format_warning(w));
        }
        out.push('\n');
    }
    if !result.errors.is_empty() {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Errors ({}):", &[&result.errors.len().to_string()])
        );
        for e in &result.errors {
            let _ = writeln!(out, "  • {e}");
        }
        out.push('\n');
    }
    out.push_str(&i18n(
        "Clusters, variables and templates are never part of an import and are skipped.",
    ));
    out
}

/// Formats the one-line verdict shown above the import details.
///
/// `source_name` names the group the connections land in, when known.
/// Split out of `show_results_with_source` so the wording is decided by a
/// pure function that the unit tests can reach without a display.
#[must_use]
pub fn format_summary(result: &ImportResult, source_name: Option<&str>) -> String {
    if result.connections.is_empty() && !result.errors.is_empty() {
        return i18n_f(
            "Import failed with {} error(s). No connections were imported.",
            &[&result.errors.len().to_string()],
        );
    }

    // Nothing arrived and nothing failed, so neither the success nor the
    // failure wording is true. Saying "Successfully imported 0
    // connection(s)" above a list of warnings is what made the result page
    // contradict itself.
    if result.connections.is_empty() && result.groups.is_empty() && !result.warnings.is_empty() {
        return i18n_f(
            "Nothing was imported. See the {} warning(s) below.",
            &[&result.warnings.len().to_string()],
        );
    }

    // Nothing imported at all — no connections, no groups, no errors and no
    // warnings. Reporting "Successfully imported 0 connection(s)" here is
    // exactly what made the default SSH-config import look like it worked
    // when it had found nothing (issue #368). Say so plainly instead.
    if result.connections.is_empty() && result.groups.is_empty() {
        return i18n("Nothing was imported — no connections were found in the source.");
    }

    let conn_count = result.connections.len().to_string();
    let group_count = result.groups.len().to_string();
    source_name.map_or_else(
            || {
                i18n_f(
                    "Successfully imported {} connection(s) and {} group(s).",
                    &[&conn_count, &group_count],
                )
            },
            |name| {
                i18n_f(
                    "Successfully imported {} connection(s) and {} group(s).\nConnections will be added to '{} Import' group.",
                    &[&conn_count, &group_count, name],
                )
            },
        )
}

/// Translates one warning produced by `rustconn-core` into display text.
///
/// `rustconn-core` is GUI-free and carries no i18n, so it hands the dialog
/// a typed reason and the msgid literals live here, where `xgettext` can
/// extract them. Every literal must stay byte-identical to
/// `ImportWarning::message()` in `rustconn-core`.
#[must_use]
pub fn format_warning(warning: &ImportWarning) -> String {
    match warning {
        ImportWarning::PasswordsEncrypted { source_name } => i18n_f(
            "Passwords were not imported: {} keeps them encrypted inside the document. The affected connections ask for a password on connect.",
            &[source_name],
        ),
        ImportWarning::InlineCaCertificateSaved { path } => i18n_f(
            "Inline CA certificate saved to {}",
            &[&path.display().to_string()],
        ),
        ImportWarning::ConnectionAutomation {
            connection_name,
            task_count,
            expect_rule_count,
        } => i18n_f(
            "Connection '{}' has {} automation task(s) and {} expect rule(s) — review before running",
            &[
                connection_name,
                &task_count.to_string(),
                &expect_rule_count.to_string(),
            ],
        ),
        ImportWarning::PortIgnored {
            connection_name,
            rejected_port,
            port,
        } => i18n_f(
            "Connection '{}': ignored unusable Port '{}', using port {}",
            &[connection_name, rejected_port, &port.to_string()],
        ),
        ImportWarning::CloudSyncImportMode => {
            i18n("Imported as Cloud Sync group (Import mode). Use Sync Now to keep it updated.")
        }
        ImportWarning::TemplatesNotImported { count } => i18n_f(
            "{} template(s) skipped (not supported in batch import)",
            &[&count.to_string()],
        ),
        ImportWarning::ClustersNotImported { count } => i18n_f(
            "{} cluster(s) skipped (not supported in batch import)",
            &[&count.to_string()],
        ),
        ImportWarning::VariablesNotImported { count } => i18n_f(
            "{} variable(s) skipped (not supported in batch import)",
            &[&count.to_string()],
        ),
        ImportWarning::PasswordNotDecrypted { connection_name } => i18n_f(
            "Connection '{}': its saved password could not be decrypted, so it was not imported. The connection asks for a password on connect.",
            &[connection_name],
        ),
        ImportWarning::PasswordNotInConfig { connection_name } => i18n_f(
            "Connection '{}': Ásbrú does not keep its password in its config file, so it was not imported. The connection asks for a password on connect.",
            &[connection_name],
        ),
        ImportWarning::FtpImportedAsSftp { connection_name } => i18n_f(
            "Connection '{}' was an FTP session, imported as SFTP — RustConn has no FTP client. Check the port (SFTP uses 22), the credentials and whether the server speaks SFTP before connecting.",
            &[connection_name],
        ),
        ImportWarning::RemminaKeyringUnavailable => i18n(
            "Remmina passwords were not imported: the Secret Service (GNOME Keyring, KWallet or KeePassXC) is not reachable from RustConn. Start or unlock it, or allow access to org.freedesktop.secrets in a sandbox, and import again. The connections ask for a password on connect.",
        ),
        ImportWarning::ConnectionNameEmpty { position } => i18n_f(
            "Connection {} has no name. It was imported as it is; give it a name.",
            &[&position.to_string()],
        ),
        ImportWarning::ConnectionHostEmpty { connection_name } => i18n_f(
            "Connection '{}' has no host. It was imported as it is; set a host before connecting.",
            &[connection_name],
        ),
        ImportWarning::ConnectionPortZero { connection_name } => i18n_f(
            "Connection '{}' has port 0. It was imported as it is; set a port before connecting.",
            &[connection_name],
        ),
        ImportWarning::JumpHostMissing { connection_name } => i18n_f(
            "Connection '{}' uses a jump host that is not part of this import. It was imported as it is; check its jump host before connecting.",
            &[connection_name],
        ),
        ImportWarning::SshTunnelNotImported { connection_name } => i18n_f(
            "Connection '{}' uses an SSH tunnel that could not be imported as a jump host. It was imported without it; set a jump host before connecting.",
            &[connection_name],
        ),
        ImportWarning::GroupNameEmpty { position } => i18n_f(
            "Group {} has no name. It was imported as it is; give it a name.",
            &[&position.to_string()],
        ),
        ImportWarning::SnippetIncomplete { position } => i18n_f(
            "Snippet {} has no name or no command. It was imported as it is; complete it before running.",
            &[&position.to_string()],
        ),
    }
}
