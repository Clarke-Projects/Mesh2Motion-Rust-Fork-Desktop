//! `m2m-skeleton-edit` — C1 skeleton-edit shared core.
//!
//! Rule-10 hybrid extraction: only the *pure* kernel crosses into Rust. The
//! Three.js / DOM shells (bone capture & restore via `Utility`, world-matrix
//! updates, `EventTarget`/`CustomEvent` dispatch, null-skeleton guards) stay
//! in TypeScript and call into this crate.
//!
//! First increment ports the two self-contained pure pieces of the
//! skeleton-editing subsystem:
//!
//! * [`UndoRedoHistory`] — the bounded undo/redo stack state machine, from
//!   `mesh2motion-app/src/lib/processes/edit-skeleton/UndoRedoSystem.ts`.
//! * [`BoneTransformState`] — the in-memory per-bone transform snapshot, from
//!   `mesh2motion-app/src/lib/interfaces/BoneTransformState.ts`.
//!
//! Parity is enforced by `tests/undo_redo_parity.rs`, which reproduces the
//! operation order and invariants of the committed TypeScript test
//! `UndoRedoSystem.test.ts` plus the stack semantics read off the source.
//! No tolerance is relaxed: returned states must be bit-equal.

pub mod history_plan;
/// f64 geometry kernel (Vec3 / Mat4 / Quat + the checked `equal_matrix`,
/// `world_target_to_local` and `average_child_direction` cores) for the
/// `IndependentBoneMovement` port. See the module docs for the Three.js f64
/// rationale and the owner-confirmed 1e-10 parity standard.
pub mod math;

/// In-memory undo state for a single bone: exact live bone identity and
/// transform, with **no Euler roundtrip** (the source stores the live
/// quaternion verbatim, so undo never introduces gimbal drift).
///
/// Mirrors `BoneTransformState.ts`. The TypeScript fields are Three
/// `Vector3`/`Quaternion` numeric containers; here they are plain arrays so a
/// snapshot is a copied value, matching the clone-on-store semantics the
/// TypeScript test relies on (mutating the live bone after `store` must not
/// change the stored snapshot).
#[derive(Debug, Clone, PartialEq)]
pub struct BoneTransformState {
    /// Stable live-bone identity; distinguishes bones that share a name.
    pub bone_uuid: String,
    /// Human-readable bone name (may be duplicated across bones).
    pub name: String,
    /// Local position, `[x, y, z]`.
    pub position: [f32; 3],
    /// Local rotation as an exact quaternion `[x, y, z, w]` (no Euler).
    pub quaternion: [f32; 4],
    /// Local scale, `[x, y, z]`.
    pub scale: [f32; 3],
}

/// Bounded undo/redo history — the pure stack core of `UndoRedoSystem`.
///
/// The semantics mirror the TypeScript class *exactly*, including its
/// asymmetries, so the TS shell can swap its internal stacks for this core
/// without any behavior change:
///
/// * [`Self::store`] pushes the captured current state, enforces the rolling
///   cap by dropping the oldest entry when `len > max_history_size` (a single
///   `shift`-equivalent per call), and **clears the redo stack**.
/// * [`Self::undo`] refuses (`None`) when the undo stack is empty; otherwise
///   it pushes `current` onto the redo stack and pops + returns the previous
///   state.
/// * [`Self::redo`] refuses (`None`) when the redo stack is empty; otherwise
///   it pushes `current` onto the undo stack **without** a cap check (the
///   TypeScript `redo` does not cap) and pops + returns the next state.
///
/// Note on the cap: because `store` clears redo and `undo`/`redo` merely
/// trade one entry between the two stacks, `undo.len() + redo.len()` never
/// exceeds `max_history_size`; therefore `undo_count()` stays `<=
/// max_history_size` even though `redo` itself performs no cap check. This
/// matches the observable TypeScript behavior.
///
/// The state type `T` is opaque here (the TypeScript stacks hold
/// `BoneTransformState[][]`; capture/restore is external and Three-coupled,
/// so it stays in the TS shell).
#[derive(Debug, Clone)]
pub struct UndoRedoHistory<T> {
    undo: Vec<T>,
    redo: Vec<T>,
    max_history_size: usize,
}

impl<T> UndoRedoHistory<T> {
    /// Create an empty history with the given rolling cap. The TypeScript
    /// default is `50`.
    pub fn new(max_history_size: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            max_history_size,
        }
    }

    /// Stack effect of TypeScript `store_current_state`: push `current`,
    /// drop the oldest entry when over the cap, then clear redo.
    pub fn store(&mut self, current: T) {
        self.undo.push(current);
        if self.undo.len() > self.max_history_size {
            // TypeScript `undo_stack.shift()` — remove the oldest state.
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Stack effect of TypeScript `undo`: `None` when nothing to undo (the
    /// TS method returns `false` and mutates nothing); otherwise push
    /// `current` onto redo and pop + return the previous state.
    pub fn undo(&mut self, current: T) -> Option<T> {
        if self.undo.is_empty() {
            return None;
        }
        self.redo.push(current);
        self.undo.pop()
    }

    /// Stack effect of TypeScript `redo`: `None` when nothing to redo;
    /// otherwise push `current` onto undo (no cap check — matches TS) and
    /// pop + return the next state.
    pub fn redo(&mut self, current: T) -> Option<T> {
        if self.redo.is_empty() {
            return None;
        }
        self.undo.push(current);
        self.redo.pop()
    }

    /// Whether an undo step is available.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether a redo step is available.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Number of stored undo states.
    pub fn undo_count(&self) -> usize {
        self.undo.len()
    }

    /// Number of stored redo states.
    pub fn redo_count(&self) -> usize {
        self.redo.len()
    }

    /// The configured rolling cap.
    pub fn max_history_size(&self) -> usize {
        self.max_history_size
    }

    /// Stack effect of TypeScript `clear_history` (also invoked by
    /// `set_skeleton`): empty both stacks.
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
