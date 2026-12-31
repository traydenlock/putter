//! Sorting and moving rows of the sidebar.
use super::*;
use crate::i18n::i18n_f;

/// Sorts connections alphabetically and updates `sort_order`
///
/// If a group is selected, only sorts connections within that group.
/// Otherwise, sorts all groups and connections globally.
pub fn sort_connections(state: &SharedAppState, sidebar: &SharedSidebar) {
    // Check if a group is selected
    let selected_group_id = sidebar.get_selected_item().and_then(|item| {
        if item.is_group() {
            Uuid::parse_str(&item.id()).ok()
        } else {
            None
        }
    });

    // Perform the appropriate sort operation
    if let Some(group_id) = selected_group_id {
        // Sort only the selected group
        if let Ok(mut state_mut) = state.try_borrow_mut()
            && let Err(e) = state_mut.sort_group(group_id)
        {
            tracing::error!(%e, "Failed to sort group");
        }
    } else {
        // Sort all groups and connections
        if let Ok(mut state_mut) = state.try_borrow_mut()
            && let Err(e) = state_mut.sort_all()
        {
            tracing::error!(%e, "Failed to sort all");
        }
    }

    super::MainWindow::reload_sidebar_preserving_state(state, sidebar);
}

/// Sorts connections by recent usage (most recently used first)
pub fn sort_recent(state: &SharedAppState, sidebar: &SharedSidebar) {
    // Sort all connections by last_connected timestamp
    if let Ok(mut state_mut) = state.try_borrow_mut()
        && let Err(e) = state_mut.sort_by_recent()
    {
        tracing::error!(%e, "Failed to sort by recent");
    }

    super::MainWindow::reload_sidebar_preserving_state(state, sidebar);
}

/// Handles drag-drop operations for reordering connections
///
/// Data format: "`item_type:item_id:target_id:target_is_group:position`"
/// where position is "before", "after", or "into"
pub fn handle_drag_drop(state: &SharedAppState, sidebar: &SharedSidebar, data: &str) {
    let parts: Vec<&str> = data.split(':').collect();
    if parts.len() != 5 {
        return;
    }

    let item_type = parts[0];
    let item_id = parts[1];
    let target_id = parts[2];
    let target_is_group = parts[3] == "true";
    let position = parts[4]; // "before", "after", or "into"

    // Parse UUIDs
    let Ok(item_uuid) = Uuid::parse_str(item_id) else {
        tracing::debug!(item_id, "Drag-drop ignored: source ID is not a UUID");
        return;
    };
    let Ok(target_uuid) = Uuid::parse_str(target_id) else {
        // Favorites is a virtual group with no UUID and nothing to move into:
        // pinning is what puts a connection there. Said out loud because the
        // drop otherwise looked accepted and did nothing.
        if target_id == crate::sidebar::PINNED_GROUP_ID {
            tracing::debug!(
                "Drag-drop into Favorites ignored: it is a virtual group — pin the \
                 connection instead"
            );
        } else {
            tracing::debug!(target_id, "Drag-drop ignored: target ID is not a UUID");
        }
        return;
    };

    // Handle based on item type
    match item_type {
        "conn" => {
            // Moving a connection
            if target_is_group {
                // Target is a group - move connection into it
                if position == "into" {
                    // Block drops INTO Import groups (sync-managed)
                    {
                        let state_ref = state.borrow();
                        if let Some(group) = state_ref.get_group(target_uuid)
                            && group.sync_mode == rustconn_core::sync::SyncMode::Import
                        {
                            tracing::warn!("Rejected drag-drop into Import group '{}'", group.name);
                            return;
                        }
                    }
                    // Drop INTO group - move to the group
                    if let Ok(mut state_mut) = state.try_borrow_mut()
                        && let Err(e) =
                            state_mut.move_connection_to_group(item_uuid, Some(target_uuid))
                    {
                        tracing::error!(%e, "Failed to move connection to group");
                        return;
                    }
                } else {
                    // Drop BEFORE/AFTER group - move to parent of that group (or root)
                    let parent_group_id = {
                        let state_ref = state.borrow();
                        state_ref.get_group(target_uuid).and_then(|g| g.parent_id)
                    };

                    if let Ok(mut state_mut) = state.try_borrow_mut()
                        && let Err(e) =
                            state_mut.move_connection_to_group(item_uuid, parent_group_id)
                    {
                        tracing::error!(%e, "Failed to move connection");
                        return;
                    }
                }
            } else {
                // Target is a connection - reorder relative to it
                // Get the target connection's group
                let target_group_id = {
                    let state_ref = state.borrow();
                    state_ref
                        .get_connection(target_uuid)
                        .and_then(|c| c.group_id)
                };

                if let Ok(mut state_mut) = state.try_borrow_mut() {
                    // First move to the same group as target
                    if let Err(e) = state_mut.move_connection_to_group(item_uuid, target_group_id) {
                        tracing::error!(%e, "Failed to move connection");
                        return;
                    }

                    // Then reorder within the group
                    if let Err(e) =
                        state_mut.reorder_connection(item_uuid, target_uuid, position == "before")
                    {
                        tracing::error!(%e, "Failed to reorder connection");
                        return;
                    }
                }
            }
        }
        "group" => {
            // Moving a group — may reparent it, reorder it, or both
            if !move_dropped_group(state, item_uuid, target_uuid, target_is_group, position) {
                return;
            }
        }
        _ => return,
    }

    // Save tree state before rebuild, with the dropped item as the selection:
    // the selection follows what was moved, at its new place, as in a file
    // manager, so a keyboard user carries on from the item they moved. Keeping
    // the old selection could leave a different row highlighted when the drag
    // started on an unselected row, and clearing it lost the keyboard position
    // (PR #459 cleared it). An item dropped
    // into a collapsed group has no row, and then nothing is selected. Expanded
    // groups and the scroll position are restored as before; the drop happened
    // in view, so the moved row stays in view.
    sidebar.select_item_by_id(item_uuid);
    super::MainWindow::reload_sidebar_preserving_state(state, sidebar);

    // An item dropped into a collapsed group has no visible row, so the drop
    // looks like it did nothing. Say where it went.
    if target_is_group && position == "into" {
        let hidden_in = {
            let state_ref = state.borrow();
            hidden_target_name(target_uuid, &sidebar.expanded.borrow(), |id| {
                state_ref
                    .get_group(id)
                    .map(|g| (g.name.clone(), g.parent_id))
            })
        };
        if let Some(name) = hidden_in {
            crate::toast::show_info_toast_on_active_window(&i18n_f(
                "Moved into the collapsed group “{}”",
                &[&name],
            ));
        }
    }
}

/// The name of `target` when a drop into it leaves the item out of sight: the
/// group, or one of its ancestors, is collapsed. `lookup` gives a group's name
/// and parent. The walk is bounded so a parent cycle in a hand-edited file ends.
fn hidden_target_name(
    target: Uuid,
    expanded: &std::collections::HashSet<Uuid>,
    lookup: impl Fn(Uuid) -> Option<(String, Option<Uuid>)>,
) -> Option<String> {
    let (name, mut parent) = lookup(target)?;
    let mut collapsed = !expanded.contains(&target);
    for _ in 0..64 {
        let Some(id) = parent else { break };
        if !expanded.contains(&id) {
            collapsed = true;
        }
        parent = lookup(id).and_then(|(_, p)| p);
    }
    collapsed.then_some(name)
}

/// Returns `true` when `group_id` is an Import folder or sits inside one.
///
/// Import folders and everything under them are recreated from the synced
/// source on the next sync run, so a manual move there would silently revert.
fn is_in_import_subtree(
    state_ref: &std::cell::Ref<crate::state::AppState>,
    group_id: Uuid,
) -> bool {
    state_ref.is_in_sync_import_subtree(group_id)
}

/// Applies a dropped folder, returning `true` when the sidebar needs a rebuild.
///
/// Dropping a folder on the middle band of another folder nests it inside that
/// folder; dropping it on a folder's top/bottom edge, or on a connection, makes
/// it a sibling at that level instead. A single drop can require both a
/// reparent and a reorder, and they must run in that order because
/// `reorder_group` only accepts folders that already share a parent.
fn move_dropped_group(
    state: &SharedAppState,
    group_id: Uuid,
    target_uuid: Uuid,
    target_is_group: bool,
    position: &str,
) -> bool {
    let nest_into_target = target_is_group && position == "into";

    let (current_parent, new_parent) = {
        // A drop arrives from a GTK callback, where another handler may still
        // hold the state — try_borrow keeps that a no-op instead of a panic.
        let Ok(state_ref) = state.try_borrow() else {
            tracing::warn!("State busy, folder drop ignored");
            return false;
        };
        let Some(dragged) = state_ref.get_group(group_id) else {
            tracing::warn!(%group_id, "Dragged folder no longer exists");
            return false;
        };
        let current_parent = dragged.parent_id;
        let dragged_name = dragged.name.clone();

        // Import folders mirror a synced source: the next sync run recreates
        // their place in the tree, so neither the folder itself nor anything
        // inside it may be reorganised by hand.
        if is_in_import_subtree(&state_ref, group_id) {
            tracing::warn!(group = %dragged_name, "Rejected move of an Import folder");
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Imported folders are managed by sync and their structure cannot be changed",
            ));
            return false;
        }

        let new_parent = if nest_into_target {
            Some(target_uuid)
        } else if target_is_group {
            state_ref.get_group(target_uuid).and_then(|g| g.parent_id)
        } else {
            // Dropped on a connection — join the folder that holds it.
            state_ref
                .get_connection(target_uuid)
                .and_then(|c| c.group_id)
        };
        // The destination must not belong to an Import tree either — a folder
        // nested there would be dropped again by the next sync run.
        if new_parent.is_some_and(|p| is_in_import_subtree(&state_ref, p)) {
            tracing::warn!(group = %dragged_name, "Rejected folder drop into an Import subtree");
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Imported folders are managed by sync and their structure cannot be changed",
            ));
            return false;
        }
        // A folder cannot land inside itself, and nesting it under one of its own
        // descendants would cut the whole subtree out of the tree.
        if new_parent == Some(group_id)
            || new_parent.is_some_and(|p| super::operations::is_descendant_of_group(&state_ref, p, group_id))
        {
            drop(state_ref);
            crate::toast::show_error_toast_on_active_window(&i18n(
                "Cannot move a folder into one of its own subfolders",
            ));
            return false;
        }
        (current_parent, new_parent)
    };

    if current_parent != new_parent {
        let Ok(mut state_mut) = state.try_borrow_mut() else {
            tracing::warn!("State busy, folder drop ignored");
            return false;
        };
        if let Err(e) = state_mut.move_group_to_parent(group_id, new_parent) {
            tracing::error!(%e, "Failed to reparent folder");
            return false;
        }
    }

    // Edge drops also carry a position among the siblings.
    if target_is_group
        && !nest_into_target
        && let Ok(mut state_mut) = state.try_borrow_mut()
        && let Err(e) = state_mut.reorder_group(group_id, target_uuid, position == "before")
    {
        // Non-fatal: the folder already sits at the requested level, only the
        // order among its siblings stays as it was.
        tracing::warn!(%e, "Failed to reorder folder after drop");
    }

    true
}
