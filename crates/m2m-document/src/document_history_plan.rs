//! Shared history decisions over bounded revision metadata only. Document
//! validation, immutable snapshots, storage and actual owner insertion still
//! belong to the existing host. No document bytes or permissions cross here.
use serde::{Deserialize, Serialize};

pub const HISTORY_VISIBLE: usize = 32;
const MAX_SAFE: u64 = 9_007_199_254_740_991;

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum HistoryOp {
    Current,
    History,
    Commit { revision: u64 },
    Undo { target: Option<u64> },
    Rollback { target: Option<u64> },
}
#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum HistoryPlan {
    Current {
        index: usize,
    },
    History {
        start: usize,
    },
    Append {
        revision: u64,
        drop_front: bool,
    },
    Undo {
        index: usize,
        revision: u64,
        drop_front: bool,
    },
    RevisionMismatch {
        expected: u64,
    },
    RevisionNotFound,
    Rollback {
        pop: bool,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidHistory;
pub fn plan(revisions: &[u64], op: HistoryOp) -> Result<HistoryPlan, InvalidHistory> {
    let n = revisions.len();
    if n == 0
        || n > HISTORY_VISIBLE + 1
        || revisions.iter().any(|r| *r == 0 || *r > MAX_SAFE)
        || revisions
            .windows(2)
            .any(|p| p[0].checked_add(1) != Some(p[1]))
    {
        return Err(InvalidHistory);
    }
    let next = revisions[n - 1] + 1;
    let start = n.saturating_sub(HISTORY_VISIBLE);
    let drop_front = n == HISTORY_VISIBLE + 1;
    Ok(match op {
        HistoryOp::Current => HistoryPlan::Current { index: n - 1 },
        HistoryOp::History => HistoryPlan::History { start },
        HistoryOp::Commit { revision } => {
            if revision != next {
                HistoryPlan::RevisionMismatch { expected: next }
            } else {
                HistoryPlan::Append {
                    revision,
                    drop_front,
                }
            }
        }
        HistoryOp::Undo { target } => {
            match target.and_then(|r| revisions[start..].iter().position(|v| *v == r)) {
                Some(i) => HistoryPlan::Undo {
                    index: start + i,
                    revision: next,
                    drop_front,
                },
                None => HistoryPlan::RevisionNotFound,
            }
        }
        HistoryOp::Rollback { target } => HistoryPlan::Rollback {
            pop: n > 1 && target == revisions.last().copied(),
        },
    })
}
