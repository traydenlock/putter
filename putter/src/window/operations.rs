//! What the menu entries of the sidebar do with connections and groups.
use std::rc::Rc;

use rustconn_core::connection::group_copy::{plan_group_copy, unique_copy_name};
use rustconn_core::connection::host_range::{self, HostRangeError};
use uuid::Uuid;

use super::MainWindow;
use crate::alert;
use crate::i18n::{i18n, i18n_f};
use crate::sidebar::ConnectionSidebar;
use crate::sidebar::trash::{TrashKind, restore_many_target};
use crate::state::SharedAppState;

pub type SharedSidebar = Rc<ConnectionSidebar>;

pub fn delete_selected_connection(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    // Get selected item using sidebar's method (works in both single and multi-selection modes)
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };
    confirm_and_delete(
        window,
        state,
        sidebar,
        id,
        conn_item.name(),
        conn_item.is_group(),
    );
}

/// Deletes the connection with `id` after confirmation, whatever is selected
/// in the sidebar. Does nothing when no connection has that id.
pub fn delete_connection_by_id(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    id: Uuid,
) {
    let Some(name) = state
        .try_borrow()
        .ok()
        .and_then(|s| s.get_connection(id).map(|c| c.name.clone()))
    else {
        return;
    };
    confirm_and_delete(window, state, sidebar, id, name, false);
}

/// Asks for confirmation, then deletes the connection or group `id`.
fn confirm_and_delete(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    id: Uuid,
    name: String,
    is_group: bool,
) {
    // Show confirmation dialog with connection count for groups
    let item_type = if is_group {
        i18n("group")
    } else {
        i18n("connection")
    };
    let connection_count = if is_group {
        state
            .try_borrow()
            .map(|s| s.count_connections_in_group(id))
            .unwrap_or(0)
    } else {
        0
    };
    let detail = if is_group {
        if connection_count > 0 {
            i18n_f(
                "This group contains {} connection(s).",
                &[&connection_count.to_string()],
            )
        } else {
            i18n_f(
                "Are you sure you want to delete the empty group '{}'?",
                &[&name],
            )
        }
    } else {
        i18n_f(
            "Are you sure you want to delete the connection '{}'?",
            &[&name],
        )
    };

    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let window_clone = window.clone();

    if is_group && connection_count > 0 {
        // Group with connections: offer choice between move-to-root and cascade delete
        let dialog =
            crate::adw::AlertDialog::new(Some(&i18n_f("Delete group '{}'?", &[&name])), Some(&detail));
        dialog.add_response("cancel", &i18n("Cancel"));
        dialog.add_response("move", &i18n("Keep Connections"));
        dialog.add_response("delete", &i18n("Delete All"));
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.set_response_appearance("delete", crate::adw::ResponseAppearance::Destructive);
        dialog.set_response_appearance("move", crate::adw::ResponseAppearance::Suggested);

        let name_clone = name.clone();
        dialog.connect_response(None, move |_, response| {
            let cascade = match response {
                "delete" => true,
                "move" => false,
                _ => return,
            };

            if let Ok(mut state_mut) = state_clone.try_borrow_mut() {
                let delete_result = if cascade {
                    state_mut.delete_group_cascade(id)
                } else {
                    state_mut.delete_group(id)
                };

                match delete_result {
                    Ok(()) => {
                        drop(state_mut);
                        let state = state_clone.clone();
                        let sidebar = sidebar_clone.clone();
                        let window = window_clone.clone();
                        let name = name_clone.clone();

                        crate::glib::idle_add_local_once(move || {
                            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                            let action_target = format!("group:{id}");
                            crate::toast::show_undo_toast_on_window(
                                &window,
                                &i18n_f("Deleted '{}'", &[&name]),
                                &action_target,
                            );
                        });
                    }
                    Err(e) => {
                        alert::show_error(&window_clone, &i18n("Error Deleting"), &e);
                    }
                }
            }
        });

        dialog.present(Some(window));
    } else {
        // Simple confirmation for connections or empty groups
        alert::show_confirm(
            window,
            &i18n_f("Delete {}?", &[&item_type]),
            &detail,
            &i18n("Delete"),
            true,
            move |confirmed| {
                if confirmed && let Ok(mut state_mut) = state_clone.try_borrow_mut() {
                    let delete_result = if is_group {
                        state_mut.delete_group_cascade(id)
                    } else {
                        state_mut.delete_connection(id)
                    };

                    match delete_result {
                        Ok(()) => {
                            drop(state_mut);
                            let state = state_clone.clone();
                            let sidebar = sidebar_clone.clone();
                            let window = window_clone.clone();
                            let name = name.clone();

                            crate::glib::idle_add_local_once(move || {
                                MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                                let action_target = format!(
                                    "{}:{}",
                                    if is_group { "group" } else { "connection" },
                                    id
                                );
                                crate::toast::show_undo_toast_on_window(
                                    &window,
                                    &i18n_f("Deleted '{}'", &[&name]),
                                    &action_target,
                                );
                            });
                        }
                        Err(e) => {
                            alert::show_error(&window_clone, &i18n("Error Deleting"), &e);
                        }
                    }
                }
            },
        );
    }
}

/// Duplicates the selected connection
pub fn duplicate_selected_connection(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    // Get selected item using sidebar's method (works in both single and multi-selection modes)
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    // Can only duplicate connections, not groups
    if conn_item.is_group() {
        return;
    }

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };

    let (conn, new_name, settings, groups) = if let Ok(state_ref) = state.try_borrow() {
        let Some(conn) = state_ref.get_connection(id).cloned() else {
            return;
        };
        // Generate unique name for duplicate
        let new_name = state_ref
            .generate_unique_connection_name(&format!("{} (copy)", conn.name), conn.protocol);
        // Needed to copy the vault credential once the duplicate exists; read
        // here so the borrow is released before `create_connection_from`.
        (
            conn,
            new_name,
            state_ref.settings().clone(),
            state_ref.list_groups_owned(),
        )
    } else {
        return;
    };

    // The source connection, kept whole: the vault entry is keyed by name and
    // UUID, so copying the credential needs both sides of the pair.
    let original = conn.clone();

    // New id and name; a duplicate of a favorite is not a favorite itself
    // (see `Connection::duplicate_as`).
    let duplicate = conn.duplicate_as(new_name);

    let duplicate_for_vault = duplicate.clone();

    if let Ok(mut state_mut) = state.try_borrow_mut() {
        match state_mut
            .connection_manager()
            .create_connection_from(duplicate)
        {
            Ok(_) => {
                drop(state_mut);
                // The SPA keys live in their own vault entries under the id.
                crate::vault_ops::schedule_spa_key_copy(
                    state,
                    vec![(original.clone(), duplicate_for_vault.clone())],
                );
                // Defer sidebar reload to prevent UI freeze
                let state = state.clone();
                let sidebar = sidebar.clone();
                let window = window.clone();
                crate::glib::idle_add_local_once(move || {
                    MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
                    crate::toast::show_toast_on_window(
                        &window,
                        &i18n("Connection duplicated"),
                        crate::toast::ToastType::Success,
                    );
                });

                // Carry the secret over. A duplicate that keeps
                // `password_source = Vault` without an entry of its own looks
                // configured but has none: connecting prompts for a password or
                // fails outright. Paste, rename and move-to-group all migrate
                // the credential — duplicate was the only name-changing path
                // that did not.
                if duplicate_for_vault.password_source
                    == rustconn_core::models::PasswordSource::Vault
                {
                    crate::utils::spawn_blocking_with_callback(
                        move || {
                            crate::vault_ops::copy_vault_credential(
                                &settings,
                                &groups,
                                &original,
                                &duplicate_for_vault,
                            )
                        },
                        |result| {
                            if let Err(e) = result {
                                tracing::warn!(
                                    error = %e,
                                    "Failed to copy vault credential on duplicate"
                                );
                                crate::toast::show_warning_toast_on_active_window(&i18n(
                                    "The saved password was not copied to the duplicate",
                                ));
                            }
                        },
                    );
                }
            }
            Err(e) => {
                tracing::error!("Failed to duplicate connection: {e}");
                crate::toast::show_toast_on_window(
                    window,
                    &i18n("Failed to duplicate connection"),
                    crate::toast::ToastType::Error,
                );
            }
        }
    }
}

/// Duplicates the selected group with its subgroups and connections.
///
/// The copy lands beside the original as "name (copy)". What is carried over
/// and what is not is decided by [`plan_group_copy`]; this applies the plan,
/// then copies the vault credentials of the connections that keep one.
pub fn duplicate_selected_group(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    let Some(item) = sidebar.get_selected_item() else {
        return;
    };
    if !item.is_group() {
        return;
    }
    let Ok(group_id) = Uuid::parse_str(&item.id()) else {
        return;
    };

    let plan = {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let groups = state_ref.list_groups_owned();
        let connections = state_ref.list_connections_owned();
        let Some(original) = groups.iter().find(|g| g.id == group_id) else {
            return;
        };
        let sibling_names: Vec<&str> = groups
            .iter()
            .filter(|g| g.parent_id == original.parent_id)
            .map(|g| g.name.as_str())
            .collect();
        let root_name = unique_copy_name(&original.name, |candidate| {
            sibling_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        });
        plan_group_copy(&groups, &connections, group_id, &root_name, |conn| {
            state_ref
                .generate_unique_connection_name(&format!("{} (copy)", conn.name), conn.protocol)
        })
    };
    let Some(plan) = plan else {
        crate::toast::show_toast_on_window(
            window,
            &i18n("Failed to duplicate group"),
            crate::toast::ToastType::Error,
        );
        return;
    };
    let new_root_id = plan.groups.first().map(|g| g.id);

    // Parents before children, then the connections. A failure stops the rest;
    // what was made stays, as the sidebar shows it.
    let created = {
        let Ok(mut state_mut) = state.try_borrow_mut() else {
            return;
        };
        let mut outcome = Ok(());
        for group in &plan.groups {
            if let Err(e) = state_mut
                .connection_manager()
                .create_group_from(group.clone())
            {
                outcome = Err(e.to_string());
                break;
            }
        }
        if outcome.is_ok() {
            for pair in &plan.connections {
                if let Err(e) = state_mut
                    .connection_manager()
                    .create_connection_from(pair.copy.clone())
                {
                    outcome = Err(e.to_string());
                    break;
                }
            }
        }
        outcome
    };

    if let Err(e) = created {
        tracing::error!(error = %e, "Failed to duplicate group");
        crate::toast::show_toast_on_window(
            window,
            &i18n("Failed to duplicate group"),
            crate::toast::ToastType::Error,
        );
    } else {
        crate::toast::show_toast_on_window(
            window,
            &i18n("Group duplicated"),
            crate::toast::ToastType::Success,
        );
    }

    // Carry the vault credentials over, as a single duplicate does: a copy that
    // keeps `password_source = Vault` without an entry of its own would prompt.
    // The group list is read after the copy, so the new paths exist.
    crate::vault_ops::schedule_spa_key_copy(
        state,
        plan.connections
            .iter()
            .map(|pair| (pair.original.clone(), pair.copy.clone()))
            .collect(),
    );
    let vault_pairs: Vec<_> = plan
        .connections
        .iter()
        .filter(|pair| pair.copy.password_source == rustconn_core::models::PasswordSource::Vault)
        .cloned()
        .collect();
    if !vault_pairs.is_empty()
        && let Ok(state_ref) = state.try_borrow()
    {
        let settings = state_ref.settings().clone();
        let groups = state_ref.list_groups_owned();
        drop(state_ref);
        crate::utils::spawn_blocking_with_callback(
            move || {
                vault_pairs
                    .iter()
                    .filter_map(|pair| {
                        crate::vault_ops::copy_vault_credential(
                            &settings,
                            &groups,
                            &pair.original,
                            &pair.copy,
                        )
                        .err()
                    })
                    .collect::<Vec<_>>()
            },
            |errors| {
                for error in &errors {
                    tracing::warn!(%error, "Failed to copy vault credential on group duplicate");
                }
                if !errors.is_empty() {
                    crate::toast::show_warning_toast_on_active_window(&i18n_f(
                        "The saved password was not copied to {} of the new connections",
                        &[&errors.len().to_string()],
                    ));
                }
            },
        );
    }

    let state = state.clone();
    let sidebar = sidebar.clone();
    crate::glib::idle_add_local_once(move || {
        MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
        if let Some(id) = new_root_id {
            sidebar.select_item_by_id(id);
        }
    });
}

/// Plans a range duplicate of `source` against the current connection list.
pub fn plan_range(
    state: &SharedAppState,
    source: &rustconn_core::Connection,
    name_pattern: &str,
    host_pattern: &str,
) -> Result<host_range::RangePlan, HostRangeError> {
    let state_ref = state.borrow();
    host_range::plan_range_duplicates(source, name_pattern, host_pattern, |name| {
        state_ref.connection_exists_by_name(name)
    })
}

/// Describes a range error for the dialog; core's text is untranslated.
pub fn range_error_text(error: &HostRangeError) -> String {
    match error {
        HostRangeError::InvalidPattern => i18n("Use one number range, such as host[02-10]"),
        HostRangeError::Reversed { .. } => i18n("The range must run from low to high"),
        HostRangeError::TooLarge { max } => i18n_f(
            "A range can create at most this many connections: {}",
            &[&max.to_string()],
        ),
        HostRangeError::SizeMismatch { .. } => {
            i18n("The name and host ranges must be the same size")
        }
        HostRangeError::InvalidConnection { name, .. } => {
            i18n_f("‘{}’ would not be a valid connection", &[name])
        }
    }
}

/// Which of the range dialog's rows to mark invalid, as `(name, host)`.
///
/// The error does not say which pattern it came from: a name pattern that does
/// not parse is the name's fault, and anything else (a host pattern that does
/// not parse, ranges of different sizes, an invalid host) is shown on the host.
pub fn create_range_duplicates(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    source: &rustconn_core::Connection,
    name_pattern: &str,
    host_pattern: &str,
) {
    let plan = match plan_range(state, source, name_pattern, host_pattern) {
        Ok(plan) => plan,
        Err(error) => {
            crate::toast::show_toast_on_window(
                window,
                &range_error_text(&error),
                crate::toast::ToastType::Error,
            );
            return;
        }
    };

    let Ok(mut state_mut) = state.try_borrow_mut() else {
        return;
    };
    let mut created = Vec::with_capacity(plan.created.len());
    let mut failed = Vec::new();
    for copy in plan.created {
        match state_mut
            .connection_manager()
            .create_connection_from(copy.clone())
        {
            Ok(_) => created.push(copy),
            Err(e) => {
                tracing::error!(name = %copy.name, "Failed to create range duplicate: {e}");
                failed.push(copy.name);
            }
        }
    }
    let settings = state_mut.settings().clone();
    let groups = state_mut.list_groups_owned();
    drop(state_mut);

    let message = range_result_text(created.len(), &failed, plan.skipped.len());
    {
        let state = state.clone();
        let sidebar = sidebar.clone();
        let window = window.clone();
        crate::glib::idle_add_local_once(move || {
            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
            // A copy that was never stored is an unfinished action the user
            // has to redo, so it gets a dialog rather than a passing toast.
            if failed.is_empty() {
                crate::toast::show_toast_on_window(
                    &window,
                    &message,
                    crate::toast::ToastType::Success,
                );
            } else {
                alert::show_error(
                    &window,
                    &i18n("Some Connections Were Not Created"),
                    &message,
                );
            }
        });
    }

    crate::vault_ops::schedule_spa_key_copy(
        state,
        created
            .iter()
            .map(|copy| (source.clone(), copy.clone()))
            .collect(),
    );

    // The same credential copy a single duplicate makes, one thread for all.
    if source.password_source == rustconn_core::models::PasswordSource::Vault {
        let source = source.clone();
        let window = window.clone();
        crate::utils::spawn_blocking_with_callback(
            move || {
                created
                    .iter()
                    .filter_map(|copy| {
                        crate::vault_ops::copy_vault_credential(&settings, &groups, &source, copy)
                            .err()
                    })
                    .collect::<Vec<String>>()
            },
            move |errors| {
                for error in &errors {
                    tracing::warn!(%error, "Failed to copy vault credential on range duplicate");
                }
                if !errors.is_empty() {
                    crate::toast::show_toast_on_window(
                        &window,
                        &i18n_f(
                            "The saved password was not copied to {} of the new connections",
                            &[&errors.len().to_string()],
                        ),
                        crate::toast::ToastType::Warning,
                    );
                }
            },
        );
    }
}

/// Describes what a range duplicate stored, skipped and failed to store.
fn range_result_text(created: usize, failed: &[String], skipped: usize) -> String {
    let created = created.to_string();
    if failed.is_empty() {
        return if skipped == 0 {
            i18n_f("Connections created: {}", &[&created])
        } else {
            i18n_f(
                "Connections created: {}, already existed: {}",
                &[&created, &skipped.to_string()],
            )
        };
    }
    let counts = if skipped == 0 {
        i18n_f(
            "Connections created: {}, failed: {}",
            &[&created, &failed.len().to_string()],
        )
    } else {
        i18n_f(
            "Connections created: {}, failed: {}, already existed: {}",
            &[&created, &failed.len().to_string(), &skipped.to_string()],
        )
    };
    let names = i18n_f("Not created: {}", &[&failed.join(", ")]);
    format!("{counts}\n{names}")
}

/// Toggles pin state of the selected connection
pub fn toggle_pin_selected(state: &SharedAppState, sidebar: &SharedSidebar) {
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    if conn_item.is_group() {
        return;
    }

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };

    if let Ok(mut state_mut) = state.try_borrow_mut() {
        if let Err(e) = state_mut.toggle_pin(id) {
            tracing::error!(%e, "Failed to update pin state");
            return;
        }
        // Log the persisted state, read back after the write, so the log
        // reflects reality rather than a clone that was never stored.
        let is_pinned = state_mut.get_connection(id).is_some_and(|c| c.is_pinned);
        tracing::info!(
            connection_id = %id,
            is_pinned,
            "Connection pin state toggled"
        );
    }

    // Rebuild sidebar to reflect pin changes
    let state = state.clone();
    let sidebar = sidebar.clone();
    crate::glib::idle_add_local_once(move || {
        MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
    });
}

/// Copies the selected connection to the internal clipboard
pub fn copy_selected_connection(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    // Get selected item using sidebar's method
    let Some(conn_item) = sidebar.get_selected_item() else {
        return;
    };

    // Can only copy connections, not groups
    if conn_item.is_group() {
        return;
    }

    let id_str = conn_item.id();
    let Ok(id) = Uuid::parse_str(&id_str) else {
        return;
    };

    if let Ok(mut state_mut) = state.try_borrow_mut() {
        match state_mut.copy_connection(id) {
            Ok(()) => {
                crate::toast::show_toast_on_window(
                    window,
                    &i18n("Connection copied to clipboard"),
                    crate::toast::ToastType::Success,
                );
            }
            Err(e) => {
                tracing::error!("Failed to copy connection: {e}");
                crate::toast::show_toast_on_window(
                    window,
                    &i18n("Failed to copy connection"),
                    crate::toast::ToastType::Error,
                );
            }
        }
    }
}

/// Pastes a connection from the internal clipboard
pub fn paste_connection(window: &crate::gtk4::Window, state: &SharedAppState, sidebar: &SharedSidebar) {
    let snapshot = state.borrow();
    let Some((original, pasted)) = snapshot
        .clipboard_original_connection()
        .zip(snapshot.planned_paste())
    else {
        crate::toast::show_toast_on_window(
            window,
            &i18n("Nothing to paste - copy a connection first"),
            crate::toast::ToastType::Warning,
        );
        return;
    };
    let settings = snapshot.settings().clone();
    let groups = snapshot.list_groups_owned();
    drop(snapshot);
    let state = state.clone();
    let sidebar = sidebar.clone();
    let window = window.clone();
    crate::utils::spawn_blocking_with_callback(
        move || {
            if original.password_source == rustconn_core::models::PasswordSource::Vault {
                crate::vault_ops::copy_vault_credential(&settings, &groups, &original, &pasted)?;
            }
            Ok((original, pasted))
        },
        move |result: Result<_, String>| {
            let (from, to) = match result {
                Ok(pair) => pair,
                Err(message) => {
                    alert::show_error(&window, &i18n("Failed to paste connection"), &message);
                    return;
                }
            };
            if let Err(error) = state
                .borrow_mut()
                .connection_manager()
                .create_connection_from(to.clone())
            {
                alert::show_error(
                    &window,
                    &i18n("Failed to paste connection"),
                    &error.to_string(),
                );
                return;
            }
            crate::vault_ops::schedule_spa_key_copy(&state, vec![(from, to)]);
            MainWindow::reload_sidebar_preserving_state(&state, &sidebar);
            crate::toast::show_toast_on_window(
                &window,
                &i18n("Connection pasted"),
                crate::toast::ToastType::Success,
            );
        },
    );
}

/// Builds a list of items to delete with their display names
fn build_delete_item_list(
    state: &SharedAppState,
    selected_ids: &[Uuid],
) -> Option<(Vec<String>, usize, usize)> {
    let state_ref = state.try_borrow().ok()?;
    let mut names: Vec<String> = Vec::new();
    let mut conn_count = 0;
    let mut grp_count = 0;

    for id in selected_ids {
        if let Some(conn) = state_ref.get_connection(*id) {
            names.push(i18n_f("• {} (connection)", &[&conn.name]));
            conn_count += 1;
        } else if let Some(group) = state_ref.get_group(*id) {
            names.push(i18n_f("• {} (group)", &[&group.name]));
            grp_count += 1;
        }
    }
    Some((names, conn_count, grp_count))
}

/// Creates the bulk delete confirmation dialog UI
fn create_bulk_delete_dialog(
    window: &crate::gtk4::Window,
    item_names: &[String],
    summary: &str,
    on_confirm: impl Fn() + 'static,
) {
    let body = format!(
        "{}\n\n{}\n\n{}",
        i18n_f("Are you sure you want to delete {}?", &[summary]),
        item_names.join("\n"),
        i18n("Connections in deleted groups will become ungrouped.")
    );

    let dialog = crate::adw::AlertDialog::new(Some(&i18n("Delete Selected Items?")), Some(&body));
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("delete", &i18n("Delete All"));
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.set_response_appearance("delete", crate::adw::ResponseAppearance::Destructive);

    dialog.connect_response(None, move |_, response| {
        if response == "delete" {
            on_confirm();
        }
    });

    dialog.present(Some(window));
}

/// The toast after a bulk delete. Undo restores the items that went to Trash.
fn show_bulk_delete_toast(window: &crate::gtk4::Window, count: usize, trashed: &[(TrashKind, Uuid)]) {
    let message = i18n_f("Moved {} item(s) to Trash", &[&count.to_string()]);
    if trashed.is_empty() {
        crate::toast::show_toast_on_window(window, &message, crate::toast::ToastType::Success);
    } else {
        crate::toast::show_undo_many_toast_on_window(
            window,
            &message,
            &restore_many_target(trashed),
        );
    }
}

/// Performs bulk deletion and shows results
fn perform_bulk_delete(
    state: &SharedAppState,
    sidebar: &SharedSidebar,
    window: &crate::gtk4::Window,
    selected_ids: Vec<Uuid>,
) {
    let mut success_count = 0;
    let mut failures: Vec<String> = Vec::new();
    let mut trashed: Vec<(TrashKind, Uuid)> = Vec::new();

    if let Ok(mut state_mut) = state.try_borrow_mut() {
        for id in &selected_ids {
            // Name first: once deleted, the id no longer resolves, and a UUID
            // in the error list tells the user nothing.
            let name = state_mut
                .get_connection(*id)
                .map(|c| c.name.clone())
                .or_else(|| state_mut.get_group(*id).map(|g| g.name.clone()))
                .unwrap_or_else(|| id.to_string());
            // Try to delete as connection first, then as group
            let kind = if state_mut.get_connection(*id).is_some() {
                TrashKind::Connection
            } else {
                TrashKind::Group
            };
            let delete_result = state_mut
                .delete_connection(*id)
                .or_else(|_| state_mut.delete_group(*id));

            match delete_result {
                Ok(()) => {
                    success_count += 1;
                    trashed.push((kind, *id));
                    // The items wait in the trash, with their vault credentials,
                    // until Empty Trash; the Trash row restores them.
                }
                Err(e) => failures.push(format!("{name}: {e}")),
            }
        }
    }

    // Defer sidebar reload to prevent UI freeze
    let state = state.clone();
    let sidebar = sidebar.clone();
    let window = window.clone();
    crate::glib::idle_add_local_once(move || {
        MainWindow::reload_sidebar_preserving_state(&state, &sidebar);

        // Non-blocking feedback with Undo (GNOME HIG: a toast, not a dialog),
        // also when some items failed: the ones that went are still undoable.
        if success_count > 0 {
            show_bulk_delete_toast(&window, success_count, &trashed);
        }
        if !failures.is_empty() {
            alert::show_error(
                &window,
                &i18n("Deletion Partially Complete"),
                &format!(
                    "{}\n\n{}\n{}",
                    i18n_f("Deleted {} item(s).", &[&success_count.to_string()]),
                    i18n_f(
                        "Failed to delete {} item(s):",
                        &[&failures.len().to_string()]
                    ),
                    failures.join("\n")
                ),
            );
        }
    });
}

/// Deletes all selected connections (bulk delete for group operations mode)
pub fn delete_selected_connections(
    window: &crate::gtk4::Window,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    let selected_ids = sidebar.get_selected_ids();

    if selected_ids.is_empty() {
        alert::show_alert(
            window,
            &i18n("No Selection"),
            &i18n("Select one or more items to delete."),
        );
        return;
    }

    // Build list of items to delete for confirmation
    let Some((item_names, connection_count, group_count)) =
        build_delete_item_list(state, &selected_ids)
    else {
        return;
    };
    let summary = match (connection_count, group_count) {
        (c, 0) => i18n_f("{} connection(s)", &[&c.to_string()]),
        (0, g) => i18n_f("{} group(s)", &[&g.to_string()]),
        (c, g) => i18n_f(
            "{} connection(s) and {} group(s)",
            &[&c.to_string(), &g.to_string()],
        ),
    };

    // Create dialog
    let state_clone = state.clone();
    let sidebar_clone = sidebar.clone();
    let window_clone = window.clone();
    create_bulk_delete_dialog(window, &item_names, &summary, move || {
        perform_bulk_delete(
            &state_clone,
            &sidebar_clone,
            &window_clone,
            selected_ids.clone(),
        );
    });
}

/// Shows dialog to move selected items to a group (supports both connections and groups)
/// Checks if a group is a descendant of another group
pub fn is_descendant_of_group(
    state: &crate::state::AppState,
    group_id: Uuid,
    potential_ancestor: Uuid,
) -> bool {
    let mut current_id = state.get_group(group_id).and_then(|g| g.parent_id);
    // A cycle of parents, which the sidebar shows (see `tree_order`), ends the
    // walk instead of looping on the GTK thread.
    let mut seen = std::collections::HashSet::new();
    while let Some(parent_id) = current_id {
        if parent_id == potential_ancestor {
            return true;
        }
        if !seen.insert(parent_id) {
            return false;
        }
        current_id = state.get_group(parent_id).and_then(|g| g.parent_id);
    }
    false
}