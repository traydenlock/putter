//! "Copy" menu actions: put one field of a connection on the clipboard.
//!
//! Every entry is addressed by connection id, never by the sidebar selection,
//! so the same action serves the sidebar, a smart folder and a session tab
//! (issue #357). Which fields a connection offers, and their text, is decided
//! in `rustconn_core::connection::copy_field`.

use rustconn_core::connection::{
    CopyField, copy_fields, copy_text, resolve_jump_chain, resolve_proxy_jump_value,
};
use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};
use secrecy::ExposeSecret;
use zeroize::Zeroizing;

use std::rc::Weak;

use super::*;
use crate::i18n::{i18n, i18n_f};

/// Seconds after which a copied secret is removed from the clipboard, if the
/// clipboard still holds it. Long enough to paste into a login form, short
/// enough that it does not linger for the next paste.
const SECRET_CLIPBOARD_TTL_SECS: u32 = 30;

// "Password copied (auto-clears in 30s)" is an existing, fully translated
// string shared with the password generator, so it names the number instead
// of taking it as a placeholder. Changing the TTL means changing that string.
const _: () = assert!(SECRET_CLIPBOARD_TTL_SECS == 30);

/// Name of the parameterised copy action, without the `win.` prefix.
pub(crate) const COPY_FIELD_ACTION: &str = "copy-connection-field";

/// Name of the no-argument action that copies the active tab's address,
/// without the `win.` prefix.
pub(crate) const COPY_ADDRESS_ACTION: &str = "copy-connection-address";

/// One entry of a "Copy" menu, ready to render.
#[derive(Debug, Clone)]
pub(crate) struct CopyMenuEntry {
    /// The translated label shown in the menu.
    pub(crate) label: String,
    /// Target of [`COPY_FIELD_ACTION`]: `"<connection id>|<field key>"`.
    pub(crate) target: String,
    /// Whether this is a custom property, so a separator can set them apart.
    pub(crate) is_property: bool,
}

/// Builds the "Copy" menu entries for `connection`.
pub(crate) fn copy_menu_entries(connection: &rustconn_core::Connection) -> Vec<CopyMenuEntry> {
    copy_fields(connection)
        .into_iter()
        .map(|field| CopyMenuEntry {
            label: copy_field_label(connection, &field),
            target: format!("{}|{}", connection.id, field.key()),
            is_property: matches!(field, CopyField::Property(_)),
        })
        .collect()
}





/// What the Connection Details popover shows for one connection (issue #521).
#[derive(Debug, Clone)]
pub(crate) struct ConnectionDetails {
    /// The connection's id, for the actions the popover runs.
    pub(crate) id: Uuid,
    /// The connection's name, the popover's heading.
    pub(crate) name: String,
    /// The protocol, translated, shown under the heading.
    pub(crate) protocol: String,
    /// One row per field the Copy menu offers, in the same order.
    pub(crate) rows: Vec<DetailRow>,
    /// The description, if the connection has one.
    pub(crate) description: Option<String>,
    /// The groups the connection sits in, `Parent/Child`, if it is in one.
    pub(crate) group_path: Option<String>,
    /// The connection's tags.
    pub(crate) tags: Vec<String>,
    /// Where the password comes from, in words. Never the secret itself.
    pub(crate) credential_source: String,
    /// The jump hosts the connection goes through, client first, or `None`
    /// for a direct connection.
    pub(crate) route: Option<String>,
    /// When the connection was last opened, as a Unix timestamp.
    pub(crate) last_connected: Option<i64>,
    /// The environment in force (own value or the nearest group's) as its
    /// display name ("Production" or the custom label), without the
    /// "Environment" caption, which the Connection Details row supplies;
    /// `None` when nothing is set anywhere.
    pub(crate) environment: Option<String>,
}

/// One row of the Connection Details popover.
#[derive(Debug, Clone)]
pub(crate) struct DetailRow {
    /// The translated field name.
    pub(crate) label: String,
    /// The value shown under the name, if it may be shown (see [`detail_value`]).
    pub(crate) value: Option<String>,
    /// Target of [`COPY_FIELD_ACTION`], as in [`CopyMenuEntry::target`].
    pub(crate) target: String,
    /// Whether this is a custom property, so the popover can set them apart.
    pub(crate) is_property: bool,
}

/// Collects the Connection Details of `conn_id`, or `None` when the
/// connection is not in the store (a local shell, a quick connection).
///
/// Reads only what is already known: the store, the credential cached at
/// connect time and the global network settings. The secret backend is not
/// asked, because opening a popover must not make a vault ask to be unlocked;
/// the copy buttons ask it, as the Copy menu does.
pub(crate) fn connection_details(
    state: &crate::state::AppState,
    conn_id: Uuid,
) -> Option<ConnectionDetails> {
    let connection = state.get_connection(conn_id)?;
    let fields = copy_fields(connection);
    let proxy_jump = if fields.contains(&CopyField::SshCommand) {
        resolve_proxy_jump_value(
            connection,
            &state.list_connections_owned(),
            &state.list_groups_owned(),
            &state.settings().network,
        )
    } else {
        None
    };
    let cached_username = state
        .get_cached_credentials(conn_id)
        .map(|creds| creds.username.clone());
    let rows = fields
        .into_iter()
        .map(|field| DetailRow {
            label: detail_label(connection, &field),
            value: detail_value(
                connection,
                &field,
                cached_username.as_deref(),
                proxy_jump.as_deref(),
            ),
            target: format!("{}|{}", connection.id, field.key()),
            is_property: matches!(field, CopyField::Property(_)),
        })
        .collect();
    let groups = state.list_groups_owned();
    Some(ConnectionDetails {
        id: connection.id,
        description: connection
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        group_path: connection
            .group_id
            .and_then(|group_id| state.get_group_path(group_id)),
        tags: connection.tags.clone(),
        credential_source: credential_source_text(connection, &groups),
        route: route_text(
            connection,
            &state.list_connections_owned(),
            &groups,
            &state.settings().network,
            super::protocols::resolve_first_hop_id(state, connection),
        ),
        last_connected: connection.last_connected.map(|t| t.timestamp()),
        environment: crate::environment_ui::display_name(
            &rustconn_core::models::effective_environment(connection, &groups),
        ),
        name: connection.name.clone(),
        // The protocol names are translated where they are words ("Serial").
        protocol: i18n(&connection.protocol.to_string()),
        rows,
    })
}

/// Where the connection's password comes from, in words. A `Script` is named
/// without its command and a variable without its name, so the text holds
/// nothing a person would not want on a screenshot. A connection that inherits
/// says which group supplies the source and what it is.
fn credential_source_text(connection: &Connection, groups: &[ConnectionGroup]) -> String {
    fn plain(source: &PasswordSource) -> String {
        match source {
            PasswordSource::None => i18n("No password stored"),
            PasswordSource::Vault => i18n("Secret vault"),
            PasswordSource::Prompt => i18n("Asked on each connection"),
            PasswordSource::Inherit => i18n("Inherited from a group"),
            PasswordSource::Variable(_) => i18n("Global variable"),
            PasswordSource::Script(_) => i18n("Script"),
        }
    }
    if connection.password_source != PasswordSource::Inherit {
        return plain(&connection.password_source);
    }
    let mut seen = std::collections::HashSet::new();
    let mut current = connection.group_id;
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Some(group) = groups.iter().find(|g| g.id == id) else {
            break;
        };
        if let Some(source) = group
            .password_source
            .as_ref()
            .filter(|s| **s != PasswordSource::Inherit)
        {
            return i18n_f("{} (from group {})", &[&plain(source), &group.name]);
        }
        current = group.parent_id;
    }
    i18n("Inherited from a group, none set")
}

/// The jump hosts of `connection`, client first, joined with an arrow, or
/// `None` when the connection goes straight to its host. Follows the same
/// resolution as a real connect (own field, group, global network settings).
fn route_text(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    network: &rustconn_core::NetworkSettings,
    first_hop: Option<Uuid>,
) -> Option<String> {
    let chain = resolve_jump_chain(connection, connections, groups, network);
    if let Some(value) = chain.proxy_jump_value() {
        return Some(value.replace(',', " → "));
    }
    // RDP, VNC and SPICE keep a jump host reference of their own.
    let id = first_hop?;
    connections
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.name.clone())
}

/// The popover's name for `field`: the menu label, except that the port is
/// plain "Port", because the popover shows its value on the row anyway.
fn detail_label(connection: &rustconn_core::Connection, field: &CopyField) -> String {
    match field {
        CopyField::Port => i18n("Port"),
        _ => copy_field_label(connection, field),
    }
}

/// The value the popover shows under `field`, or `None` to show only its name.
///
/// A secret is never shown: the password, whose value only the secret backend
/// has, and a **Protected** custom property. The user name is the one
/// resolved at connect time when there is one, as Copy copies it, otherwise
/// the stored one; a user name only the password source knows is not shown.
/// The SSH command is the one Copy builds, with `proxy_jump` resolved.
fn detail_value(
    connection: &rustconn_core::Connection,
    field: &CopyField,
    cached_username: Option<&str>,
    proxy_jump: Option<&str>,
) -> Option<String> {
    if field.is_sensitive(connection) {
        return None;
    }
    if *field == CopyField::Username
        && let Some(username) = cached_username.filter(|u| !u.trim().is_empty())
    {
        return Some(username.to_string());
    }
    copy_text(connection, field, proxy_jump)
}

/// The menu label of `field`. The port carries its value, so a list of
/// routers on different ports can be told apart without opening the editor;
/// nothing secret ever appears in a label.
fn copy_field_label(connection: &rustconn_core::Connection, field: &CopyField) -> String {
    match field {
        CopyField::Host => i18n("Host"),
        CopyField::Port => i18n_f("Port ({})", &[&connection.port.to_string()]),
        CopyField::Address => i18n("Address"),
        CopyField::Username => i18n("Username"),
        CopyField::Password => i18n("Password"),
        CopyField::SshCommand => i18n("SSH Command"),
        // A user-chosen name, shown as typed.
        CopyField::Property(name) => name.clone(),
    }
}

/// Copies `field` of the connection `conn_id` and confirms with a toast.
pub(crate) fn copy_connection_field(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
    field: &CopyField,
) {
    match field {
        CopyField::Username => return copy_username(window, state, toast, conn_id),
        CopyField::Password => return copy_password(window, state, toast, conn_id),
        _ => {}
    }

    let (text, sensitive) = {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let Some(conn) = state_ref.get_connection(conn_id) else {
            return;
        };
        let proxy_jump = if *field == CopyField::SshCommand {
            resolve_proxy_jump_value(
                conn,
                &state_ref.list_connections_owned(),
                &state_ref.list_groups_owned(),
                &state_ref.settings().network,
            )
        } else {
            None
        };
        (
            copy_text(conn, field, proxy_jump.as_deref()).map(Zeroizing::new),
            field.is_sensitive(conn),
        )
    };
    let Some(text) = text else {
        return;
    };

    if sensitive {
        copy_secret(
            window,
            toast,
            text,
            &i18n_f(
                "Copied (auto-clears in {}s)",
                &[&SECRET_CLIPBOARD_TTL_SECS.to_string()],
            ),
        );
    } else {
        crate::ui::copy_text(text.to_string());
        toast.show_success(&i18n("Copied"));
    }
}

/// Copies the user name: the one resolved at connect time when there is one,
/// otherwise the one stored on the connection, otherwise the one the secret
/// backend (vault, variable, script, parent group) supplies.
pub(crate) fn copy_username(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
) {
    {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let Some(conn) = state_ref.get_connection(conn_id) else {
            return;
        };
        let known = state_ref
            .get_cached_credentials(conn_id)
            .map(|creds| creds.username.clone())
            .filter(|u| !u.trim().is_empty())
            .or_else(|| conn.username.clone().filter(|u| !u.trim().is_empty()));
        if let Some(username) = known {
            set_username_clipboard(window, toast, &username);
            return;
        }
    }

    // Nothing cached or stored: the field was offered because the password
    // source can supply a user name too, so ask it. The borrow above is
    // released first, because the resolver re-borrows the state.
    let window_weak = window.downgrade();
    let toast = toast.clone();
    crate::state::resolve_credentials_gtk(state, conn_id, move |result| {
        use rustconn_core::sync::CredentialResolutionResult;
        let resolved = match result {
            Ok(CredentialResolutionResult::Resolved(creds)) => {
                creds.username.filter(|u| !u.trim().is_empty())
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "Failed to resolve credentials for username copy");
                None
            }
        };
        match (resolved, window_weak.upgrade()) {
            (Some(username), Some(win)) => set_username_clipboard(&win, &toast, &username),
            _ => toast.show_warning(&i18n("No username configured")),
        }
    });
}

/// Puts a user name on the clipboard and confirms with a toast.
fn set_username_clipboard(
    window: &adw::ApplicationWindow,
    toast: &SharedToastOverlay,
    username: &str,
) {
    crate::ui::copy_text(username.to_string());
    toast.show_success(&i18n("Username copied"));
}

/// Copies the password, clearing it from the clipboard after
/// [`SECRET_CLIPBOARD_TTL_SECS`]. Uses the credential cached at connect time
/// when there is one, and otherwise resolves it from the secret backend.
pub(crate) fn copy_password(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
) {
    let password_copied = i18n("Password copied (auto-clears in 30s)");
    {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        if state_ref.get_connection(conn_id).is_none() {
            return;
        }
        if let Some(creds) = state_ref.get_cached_credentials(conn_id) {
            let pw = creds.password.expose_secret();
            if pw.is_empty() {
                toast.show_warning(&i18n("Cached password is empty"));
            } else {
                copy_secret(
                    window,
                    toast,
                    Zeroizing::new(pw.to_string()),
                    &password_copied,
                );
            }
            return;
        }
    }

    // Not cached: resolve from the secret backend. The borrow above is
    // released first, because the resolver re-borrows the state.
    let window_weak = window.downgrade();
    let toast = toast.clone();
    crate::state::resolve_credentials_gtk(state, conn_id, move |result| {
        use rustconn_core::sync::CredentialResolutionResult;
        match result {
            Ok(CredentialResolutionResult::Resolved(creds)) => match creds.password {
                Some(ref password) if !password.expose_secret().is_empty() => {
                    if let Some(win) = window_weak.upgrade() {
                        copy_secret(
                            &win,
                            &toast,
                            Zeroizing::new(password.expose_secret().to_string()),
                            &password_copied,
                        );
                    }
                }
                Some(_) => toast.show_warning(&i18n("Password is empty")),
                None => toast.show_warning(&i18n("No password configured for this connection")),
            },
            Ok(_) => toast.show_warning(&i18n("No password configured for this connection")),
            Err(e) => {
                tracing::warn!(error = %e, "Failed to resolve credentials for copy");
                toast.show_warning(&i18n("Could not retrieve password from secret backend"));
            }
        }
    });
}

fn copy_secret(
    _: &adw::ApplicationWindow,
    toast: &SharedToastOverlay,
    secret: Zeroizing<String>,
    message: &str,
) {
    crate::ui::copy_text(secret.to_string());
    toast.show_success(message);
    glib::timeout_add_local_once(
        std::time::Duration::from_secs(SECRET_CLIPBOARD_TTL_SECS.into()),
        move || {
            crate::ui::read_clipboard(move |current| {
                if current.as_deref() == Some(secret.as_str()) {
                    crate::ui::copy_text(String::new());
                }
            });
        },
    );
}



/// Copies a password and takes it off the clipboard again after a while.
pub fn copy_password_text(password: &str) {
    if let Some(w) = super::main_window() {
        let text = Zeroizing::new(password.to_string());
        copy_secret(&crate::gtk4::Widget, &w.toast_overlay, text, &i18n("Password copied (auto-clears in 30s)"));
    }
}
