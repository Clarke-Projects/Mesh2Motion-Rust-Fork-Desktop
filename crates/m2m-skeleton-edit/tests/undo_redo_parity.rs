//! Parity tests for the C1 skeleton-edit pure core.
//!
//! These reproduce the operation order and invariants of the committed
//! TypeScript test `mesh2motion-app/src/lib/processes/edit-skeleton/
//! UndoRedoSystem.test.ts` ("exact shared skeleton fitting history") plus the
//! stack semantics read directly off `UndoRedoSystem.ts`. The Rust core must
//! match the TypeScript behavior exactly — no relaxed tolerance.

use m2m_skeleton_edit::{BoneTransformState, UndoRedoHistory};

/// TS test 1 operation order: `set_skeleton` (clears) -> `store_current_state`
/// -> mutate -> `undo()` (true) -> `redo()` (true). States are modelled as
/// opaque tags; the stack must return the exact stored values in LIFO order
/// and track `can_*` / counts identically.
#[test]
fn matches_ts_undo_redo_sequence() {
    let mut h = UndoRedoHistory::new(50);
    // set_skeleton clears history; a fresh stack is already empty.
    h.clear();
    assert!(!h.can_undo());
    assert!(!h.can_redo());

    h.store("baseline"); // store_current_state()
    assert!(h.can_undo());
    assert!(!h.can_redo());
    assert_eq!(h.undo_count(), 1);
    assert_eq!(h.redo_count(), 0);

    // undo() with the mutated state as "current" -> returns baseline (true).
    assert_eq!(h.undo("modified"), Some("baseline"));
    assert!(!h.can_undo());
    assert!(h.can_redo());
    assert_eq!(h.undo_count(), 0);
    assert_eq!(h.redo_count(), 1);

    // redo() with baseline as "current" -> returns modified (true).
    assert_eq!(h.redo("baseline"), Some("modified"));
    assert!(h.can_undo());
    assert!(!h.can_redo());
    assert_eq!(h.undo_count(), 1);
    assert_eq!(h.redo_count(), 0);
}

/// Rolling history: TypeScript drops the oldest entry when `len > max`
/// (a single shift per store), and undo pops in LIFO order.
#[test]
fn rolling_cap_drops_oldest_on_store() {
    let mut h = UndoRedoHistory::new(2);
    h.store("A");
    h.store("B");
    h.store("C"); // len 3 > 2 -> shift drops "A"
    assert_eq!(h.undo_count(), 2);
    assert_eq!(h.undo("x"), Some("C")); // LIFO: most recent first
    assert_eq!(h.undo("y"), Some("B"));
    assert_eq!(h.undo("z"), None); // empty -> TS returns false
}

/// TypeScript `store_current_state` clears the redo stack.
#[test]
fn store_clears_redo() {
    let mut h = UndoRedoHistory::new(50);
    h.store("A");
    h.undo("B"); // redo=[B], undo=[]
    assert!(h.can_redo());
    h.store("C"); // clears redo
    assert!(!h.can_redo());
    assert_eq!(h.redo_count(), 0);
    assert_eq!(h.undo_count(), 1);
}

/// Observable invariant shared with TypeScript: because `store` clears redo
/// and `undo`/`redo` only trade entries between the stacks, the undo count
/// never exceeds the rolling cap — even though `redo` performs no cap check.
#[test]
fn undo_count_stays_bounded_by_max_history() {
    const MAX: usize = 3;
    let mut h = UndoRedoHistory::new(MAX);
    for i in 0..10 {
        h.store(format!("s{i}"));
        assert!(h.undo_count() <= MAX);
        h.undo(format!("u{i}"));
        assert!(h.undo_count() <= MAX);
        h.redo(format!("r{i}"));
        assert!(h.undo_count() <= MAX);
    }
    // A run of redos must not push the undo count past the cap.
    for i in 0..5 {
        h.redo(format!("x{i}"));
        assert!(h.undo_count() <= MAX);
    }
}

/// Empty-stack refusals return `None` (TS `false`) and mutate nothing.
#[test]
fn empty_undo_redo_refuse() {
    let mut h = UndoRedoHistory::new(50);
    assert_eq!(h.undo("x"), None);
    assert_eq!(h.redo("x"), None);
    assert!(!h.can_undo());
    assert!(!h.can_redo());
    assert_eq!(h.undo_count(), 0);
    assert_eq!(h.redo_count(), 0);
}

/// `clear_history` empties both stacks.
#[test]
fn clear_empties_both_stacks() {
    let mut h = UndoRedoHistory::new(50);
    h.store("A");
    h.store("B");
    h.undo("C");
    h.clear();
    assert!(!h.can_undo());
    assert!(!h.can_redo());
    assert_eq!(h.undo_count(), 0);
    assert_eq!(h.redo_count(), 0);
}

/// TS test 1's two asserted properties at the data level: bones that share a
/// name are distinguished by `bone_uuid`, and the quaternion is stored exactly
/// (no Euler roundtrip) so an undo restores it bit-for-bit.
#[test]
fn bone_transform_state_snapshot_is_exact_and_uuid_keyed() {
    let b1 = BoneTransformState {
        bone_uuid: "uuid-first".into(),
        name: "duplicate".into(),
        position: [0.0, 0.0, 0.0],
        quaternion: [0.0, 0.0, 0.0, 1.0],
        scale: [1.0, 1.0, 1.0],
    };
    let b2 = BoneTransformState {
        bone_uuid: "uuid-second".into(),
        name: "duplicate".into(), // same name as b1, different uuid
        position: [1.0, 2.0, 3.0],
        quaternion: [0.1, 0.2, 0.3, 0.9],
        scale: [1.0, 1.0, 1.0],
    };
    let snapshot = vec![b1.clone(), b2.clone()];

    let mut h = UndoRedoHistory::new(50);
    h.store(snapshot.clone());
    // "Mutate" the live state to something else, then undo must return the
    // exact stored snapshot (the snapshot is an independent value).
    let mutated: Vec<BoneTransformState> = Vec::new();
    let restored = h.undo(mutated);
    assert_eq!(restored, Some(snapshot.clone()));

    let r = restored.unwrap();
    assert_ne!(r[0].bone_uuid, r[1].bone_uuid); // uuid distinguishes names
    assert_eq!(r[0].name, r[1].name); // ...even though names match
    assert_eq!(r[1].quaternion, [0.1, 0.2, 0.3, 0.9]); // exact, no roundtrip
    assert_eq!(r[1].position, [1.0, 2.0, 3.0]);
}
