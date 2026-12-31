//! The virtual "Trash" row at the bottom of the sidebar tree.
//!
//! Like Favorites, it is not a real group: its ID is a literal and it exists only
//! while the trash holds something. Its children carry IDs that are deliberately
//! *not* bare UUIDs, so every handler that resolves a row with
//! `Uuid::parse_str(&item.id())` skips them instead of acting on a deleted
//! connection (connect, edit, delete, drag).

use uuid::Uuid;

/// ID of the virtual "Trash" group.
pub const TRASH_GROUP_ID: &str = "__trash__";

/// Kind of item held in the trash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrashKind {
    Connection,
    Group,
}

impl TrashKind {
    /// The word `win.undo-delete` expects in its `"type:uuid"` target.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Connection => "connection",
            Self::Group => "group",
        }
    }
}

/// One trashed item as the sidebar shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashEntry {
    pub kind: TrashKind,
    pub id: Uuid,
    pub name: String,
    /// Protocol string for connections, empty for groups.
    pub protocol: String,
    pub host: String,
}

/// Row ID of a trashed item: `__trash__:<kind>:<uuid>`.
#[must_use]
pub fn trash_item_id(kind: TrashKind, id: Uuid) -> String {
    format!("{TRASH_GROUP_ID}:{}:{id}", kind.as_str())
}

/// Splits a row ID made by [`trash_item_id`]; `None` for any other ID.
#[must_use]
pub fn parse_trash_item_id(row_id: &str) -> Option<(TrashKind, Uuid)> {
    let rest = row_id.strip_prefix(TRASH_GROUP_ID)?.strip_prefix(':')?;
    let (kind, id) = rest.split_once(':')?;
    let kind = match kind {
        "connection" => TrashKind::Connection,
        "group" => TrashKind::Group,
        _ => return None,
    };
    Some((kind, Uuid::parse_str(id).ok()?))
}

/// The `win.undo-delete` target that restores a trashed row.
#[must_use]
pub fn restore_target(kind: TrashKind, id: Uuid) -> String {
    format!("{}:{id}", kind.as_str())
}

/// Splits a `"type:uuid"` action target made by [`restore_target`], which
/// `win.purge-trash-item` takes as well; `None` for anything else.
#[must_use]
pub fn parse_item_target(target: &str) -> Option<(TrashKind, Uuid)> {
    let (kind, id) = target.split_once(':')?;
    let kind = match kind {
        "connection" => TrashKind::Connection,
        "group" => TrashKind::Group,
        _ => return None,
    };
    Some((kind, Uuid::parse_str(id).ok()?))
}

/// The `win.undo-delete-many` target that restores several trashed items: the
/// [`restore_target`] of each, comma-separated.
#[must_use]
pub fn restore_many_target(items: &[(TrashKind, Uuid)]) -> String {
    items
        .iter()
        .map(|(kind, id)| restore_target(*kind, *id))
        .collect::<Vec<_>>()
        .join(",")
}

/// Splits a [`restore_many_target`], groups first so a connection restored
/// afterwards finds its group already back. Malformed parts are dropped.
#[must_use]
pub fn parse_many_targets(target: &str) -> Vec<(TrashKind, Uuid)> {
    let mut items: Vec<_> = target.split(',').filter_map(parse_item_target).collect();
    items.sort_by_key(|(kind, _)| *kind == TrashKind::Connection);
    items
}

/// Whether the Trash row is shown: only while there is something in it.
#[must_use]
pub const fn row_visible(entries: &[TrashEntry]) -> bool {
    !entries.is_empty()
}

/// Groups first, then connections, each by case-insensitive name.
pub fn sort_entries(entries: &mut [TrashEntry]) {
    entries.sort_by(|a, b| {
        let kind_rank = |k: TrashKind| u8::from(k == TrashKind::Connection);
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });
}

