//! The panes of a tab.
use std::rc::Rc;

use uuid::Uuid;

use crate::gtk4::Widget;
use crate::terminal::TerminalSession;

pub type PaneId = u64;

/// Panes of one tab, as a binary tree.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf { id: PaneId, session: Option<Uuid> },
    Split { id: PaneId, columns: bool, ratio: f32, a: Box<Node>, b: Box<Node> },
}

impl Node {
    pub fn leaves(&self) -> Vec<(PaneId, Option<Uuid>)> {
        match self {
            Self::Leaf { id, session } => vec![(*id, *session)],
            Self::Split { a, b, .. } => {
                let mut v = a.leaves();
                v.extend(b.leaves());
                v
            }
        }
    }
    pub fn is_split(&self) -> bool {
        matches!(self, Self::Split { .. })
    }
    /// For every split, first to last, whether its panes are on top of each other.
    pub fn directions(&self) -> Vec<bool> {
        match self {
            Self::Leaf { .. } => vec![],
            Self::Split { columns, a, b, .. } => {
                let mut v = vec![!columns];
                v.extend(a.directions());
                v.extend(b.directions());
                v
            }
        }
    }
    /// Splits a pane; `columns` puts the new pane to the right, else below.
    pub fn split(&mut self, pane: PaneId, columns: bool, new_split: PaneId, new_leaf: PaneId) -> bool {
        match self {
            Self::Leaf { id, .. } if *id == pane => {
                let old = self.clone();
                *self = Self::Split {
                    id: new_split,
                    columns,
                    ratio: 0.5,
                    a: Box::new(old),
                    b: Box::new(Self::Leaf { id: new_leaf, session: None }),
                };
                true
            }
            Self::Leaf { .. } => false,
            Self::Split { a, b, .. } => {
                a.split(pane, columns, new_split, new_leaf) || b.split(pane, columns, new_split, new_leaf)
            }
        }
    }
    /// Removes a pane and gives its room to its neighbour. The last pane stays.
    pub fn remove(&mut self, pane: PaneId) -> bool {
        let Self::Split { a, b, .. } = self else { return false };
        let is = |n: &Self| matches!(n, Self::Leaf { id, .. } if *id == pane);
        if is(a) {
            *self = (**b).clone();
            return true;
        }
        if is(b) {
            *self = (**a).clone();
            return true;
        }
        a.remove(pane) || b.remove(pane)
    }
    pub fn set_session(&mut self, pane: PaneId, value: Option<Uuid>) -> bool {
        match self {
            Self::Leaf { id, session } if *id == pane => {
                *session = value;
                true
            }
            Self::Leaf { .. } => false,
            Self::Split { a, b, .. } => a.set_session(pane, value) || b.set_session(pane, value),
        }
    }
    pub fn set_ratio(&mut self, split: PaneId, value: f32) {
        if let Self::Split { id, ratio, a, b, .. } = self {
            if *id == split {
                *ratio = value.clamp(0.1, 0.9);
            } else {
                a.set_ratio(split, value);
                b.set_ratio(split, value);
            }
        }
    }
    pub fn pane_of(&self, session: Uuid) -> Option<PaneId> {
        self.leaves().into_iter().find(|l| l.1 == Some(session)).map(|l| l.0)
    }
}

/// What the session logic asks of the split view. The notebook owns the panes,
/// so there is nothing to register.
#[derive(Default)]
pub struct SplitViewBridge;
impl SplitViewBridge {
    pub fn shared() -> Rc<Self> {
        Rc::new(Self)
    }
    pub fn add_session(&self, _: TerminalSession) {}
    pub const fn widget(&self) -> Widget {
        Widget
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn leaf(id: u64) -> Node {
        Node::Leaf { id, session: Some(Uuid::from_u128(id.into())) }
    }
    #[test]
    fn splitting_twice_and_removing_keeps_the_others() {
        let mut n = leaf(1);
        assert!(n.split(1, true, 10, 2));
        assert!(n.split(2, false, 11, 3));
        assert_eq!(n.leaves().iter().map(|l| l.0).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(n.remove(1));
        assert_eq!(n.leaves().iter().map(|l| l.0).collect::<Vec<_>>(), [2, 3]);
        assert!(n.remove(3));
        assert!(!n.is_split());
        assert!(!n.remove(2), "the last pane stays");
    }
    #[test]
    fn sessions_are_found_by_pane() {
        let mut n = leaf(1);
        n.split(1, true, 10, 2);
        let s = Uuid::from_u128(7);
        assert!(n.set_session(2, Some(s)));
        assert_eq!(n.pane_of(s), Some(2));
        assert!(!n.set_session(9, None));
    }
}
