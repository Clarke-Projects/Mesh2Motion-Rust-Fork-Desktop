//! Bounded, stateless history transitions over opaque live snapshot IDs.
//! The Three host retains the actual copied f64 transform objects, not a second stack.
use super::UndoRedoHistory;
use std::collections::BTreeSet;

pub const MAX_HISTORY: usize = 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Store,
    Undo,
    Redo,
    Clear,
}
#[derive(Debug, PartialEq, Eq)]
pub struct HistoryPlan {
    pub undo: Vec<u32>,
    pub redo: Vec<u32>,
    pub current: Option<u32>,
    pub restore: Option<u32>,
}
#[derive(Debug, PartialEq, Eq)]
pub struct InvalidHistory;

pub fn plan(
    cap: usize,
    undo: Vec<u32>,
    redo: Vec<u32>,
    action: Action,
) -> Result<HistoryPlan, InvalidHistory> {
    if cap > MAX_HISTORY || undo.len().saturating_add(redo.len()) > cap {
        return Err(InvalidHistory);
    }
    let used: BTreeSet<_> = undo.iter().chain(&redo).copied().collect();
    if used.len() != undo.len() + redo.len()
        || used.iter().any(|&id| id == 0 || id as usize > cap + 1)
    {
        return Err(InvalidHistory);
    }
    let mut history = UndoRedoHistory {
        undo,
        redo,
        max_history_size: cap,
    };
    let id = (1..=cap as u32 + 1)
        .find(|id| !used.contains(id))
        .ok_or(InvalidHistory)?;
    let (current, restore) = match action {
        Action::Store => {
            history.store(id);
            (Some(id), None)
        }
        Action::Undo => {
            let previous = history.undo(id);
            (previous.map(|_| id), previous)
        }
        Action::Redo => {
            let next = history.redo(id);
            (next.map(|_| id), next)
        }
        Action::Clear => {
            history.clear();
            (None, None)
        }
    };
    Ok(HistoryPlan {
        undo: history.undo,
        redo: history.redo,
        current,
        restore,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plan_reuses_only_unoccupied_ids_and_turns_over() {
        let first = plan(2, vec![], vec![], Action::Store).unwrap();
        assert_eq!(first.undo, [1]);
        let second = plan(2, first.undo, first.redo, Action::Store).unwrap();
        assert_eq!(second.undo, [1, 2]);
        let third = plan(2, second.undo, second.redo, Action::Store).unwrap();
        assert_eq!(third.undo, [2, 3]);
        let undone = plan(2, third.undo, third.redo, Action::Undo).unwrap();
        assert_eq!(undone.current, Some(1));
        assert_eq!(undone.restore, Some(3));
        assert_eq!(undone.redo, [1]);
        let redone = plan(2, undone.undo, undone.redo, Action::Redo).unwrap();
        assert_eq!(redone.restore, Some(1));
        assert_eq!(redone.undo, [2, 3]);
    }
    #[test]
    fn malformed_receipts_fail_closed_and_zero_cap_is_valid() {
        assert!(plan(1, vec![1], vec![1], Action::Undo).is_err());
        assert!(plan(2, vec![0], vec![], Action::Store).is_err());
        assert!(plan(2, vec![4], vec![], Action::Store).is_err());
        assert!(plan(MAX_HISTORY + 1, vec![], vec![], Action::Store).is_err());
        assert_eq!(plan(0, vec![], vec![], Action::Store).unwrap().undo, []);
        assert_eq!(plan(0, vec![], vec![], Action::Undo).unwrap().current, None);
        let cleared = plan(2, vec![1], vec![2], Action::Clear).unwrap();
        assert!(cleared.undo.is_empty() && cleared.redo.is_empty());
    }
}
