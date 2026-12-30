use m2m_document::document_history_plan::{plan, HistoryOp, HistoryPlan};
use serde_json::Value;

#[test]
fn actual_legacy_document_history_decisions() {
    let fixture: Value = serde_json::from_str(include_str!(
        "fixtures/document-history-actual-original.json"
    ))
    .unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 54);
    for c in cases {
        let before: Vec<u64> = serde_json::from_value(c["before"]["internal"].clone()).unwrap();
        let after: Vec<u64> = serde_json::from_value(c["after"]["internal"].clone()).unwrap();
        let target = c["value"]
            .as_u64()
            .filter(|v| *v > 0 && *v <= 9_007_199_254_740_991);
        let op = c["op"].as_str().unwrap();
        let mut predicted = before.clone();
        let expected = before.last().unwrap() + 1;
        if op == "invalid_commit" {
            // Existing actual validation is the caller's authority and happens first.
            assert_eq!(before, after);
            continue;
        }
        let query = match op {
            "commit" => HistoryOp::Commit {
                revision: target.unwrap(),
            },
            "undo" | "undo_invalid_target" | "undo_overflow" => HistoryOp::Undo { target },
            "rollback" => HistoryOp::Rollback { target },
            _ => panic!("unmapped original case"),
        };
        match plan(&before, query).unwrap() {
            HistoryPlan::Append {
                revision,
                drop_front,
            } => {
                assert!(c["error"].is_null());
                assert_eq!(expected, revision);
                predicted.push(revision);
                if drop_front {
                    predicted.remove(0);
                }
            }
            HistoryPlan::Undo {
                index,
                revision,
                drop_front,
            } => {
                assert_eq!(before[index], target.unwrap());
                assert_eq!(expected, revision);
                if op == "undo_overflow" {
                    assert_eq!(revision, 9_007_199_254_740_992);
                    assert_eq!(c["error"]["name"], "InvalidDocumentCommitError");
                } else {
                    assert!(c["error"].is_null());
                    predicted.push(revision);
                    if drop_front {
                        predicted.remove(0);
                    }
                }
            }
            HistoryPlan::RevisionMismatch { expected: r } => {
                assert_eq!(expected, r);
                assert_eq!(c["error"]["name"], "RevisionMismatchError");
            }
            HistoryPlan::RevisionNotFound => {
                assert_eq!(c["error"]["name"], "RevisionNotFoundError")
            }
            HistoryPlan::Rollback { pop } => {
                if pop {
                    predicted.pop();
                }
            }
            _ => panic!("unexpected receipt"),
        }
        assert_eq!(predicted, after, "{op}");
        let HistoryPlan::History { start } = plan(&after, HistoryOp::History).unwrap() else {
            panic!("history")
        };
        let observed: Vec<_> = c["after"]["visible"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["revision"].as_u64().unwrap())
            .collect();
        assert_eq!(observed, &after[start..]);
    }
}
#[test]
fn malformed_revision_history_refuses() {
    for values in [
        vec![],
        vec![0],
        vec![1, 1],
        vec![2, 1],
        vec![1, 3],
        vec![9_007_199_254_740_992],
        (1..=34).collect(),
    ] {
        assert!(plan(&values, HistoryOp::History).is_err());
    }
}
