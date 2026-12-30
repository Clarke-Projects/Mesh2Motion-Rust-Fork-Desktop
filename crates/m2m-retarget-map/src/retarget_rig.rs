//! Rig kernels — faithful Rust ports of the human-retargeting `Rig.ts`.
//!
//! AUTHORITY: frozen oracle `tests/fixtures/retarget_rig_oracle_frozen.json`
//! (16 cases captured from the REAL TypeScript under vitest with REAL
//! `THREE.Bone` hierarchies + `THREE.Skeleton` + real world-matrix observation;
//! sources pinned by `source_sha256`). `tests/retarget_rig_oracle.rs` replays
//! every case bit-for-bit. An independent Python recompute (tpose FK + chains +
//! scalar + console events, 14,797 checks) verified the oracle itself before
//! freezing. Semantics derive from the oracle, never from comments.
//!
//! `Rig` is chain assembly over a [`Pose`]: the 17-key swing/twist axis table,
//! [`Rig::build_item`] (name resolution + [`RigItem`] construction reusing the
//! verified `from_joint` kernel — items read each joint's WORLD rotation from
//! FK, never the local), and the pelvis-only [`Rig::build_rig_scalar`].
//!
//! FROZEN QUIRKS (oracle-derived, all asserted by the gate):
//!   * `from_config`: an EMPTY chain array logs and SKIPS — no `chains[key]`
//!     entry at all; ALL-EMPTY names (`''`) skip SILENTLY (no log, no entry);
//!     UNKNOWN keys are silently ignored (no default arm); a KNOWN key whose
//!     names ALL miss still ASSIGNS `chains[key] = []` (an existing empty array
//!     — distinct from the skip paths); chains key order follows the cfg
//!     insertion order; reassignment of an existing key replaces the value IN
//!     PLACE (JS Record semantics — key position preserved).
//!   * `build_item`: unknown and `''` names are skipped (`getJoint(string)` →
//!     null → empty placeholder); items = `RigItem` via `from_joint` with
//!     `joint.index`, `joint.pindex` and `joint.world.rot` (FK WORLD rotation).
//!   * `build_rig_scalar` (pelvis-only): missing OR empty chain → scalar KEPT
//!     (default 1.0); else `scalar = tpose.joints[ch[0].idx].world.pos[1]`.
//!     The scalar flows through `pose_offset` (a non-identity pose offset
//!     changes root-joint FK, hence the scalar — witnessed).
//!   * Axis literals are EXACT: `0.5` / `0.866` / `-0.5` are the f64 literals
//!     from the TS source — `0.866` is NOT `sqrt(3)/2` (oracle-recorded bits).
//!
//! DISCLOSED MODELLING BOUNDARIES (not silent divergences):
//!   * The TS constructor takes a `THREE.Skeleton` and builds `tpose` via
//!     `new Pose(skel)`; THREE world-matrix extraction stays coupled per the
//!     DTO rule — the Rust [`Rig::new`] takes the already-built [`Pose`] (raw
//!     observed values go IN, never reconstructed). The `skel` field is not
//!     modelled (no pure consumer).
//!   * `console.log`/`console.warn` side effects are NOT modelled (caller-side);
//!     the oracle records them per case and the gate pins the expected events.
//!   * TS `buildRigScalar` is private; its `chains[key] === undefined` branch is
//!     unreachable via `from_config` (`build_item` always assigns first). The
//!     Rust port is private too; the reachable branches (empty → keep, non-empty
//!     → scalar) are covered through `from_config`.
//!   * `chains` is a `Vec<(String, Vec<RigItem>)>` preserving JS-Record
//!     insertion order (replace-in-place on reassignment); lookup is O(n), fine
//!     at rig sizes, and keeps the frozen key order exact.
//!   * `from_config` returns `this` in TS (chaining observable); Rust returns
//!     `()` (mutation through `&mut self`).
//!
//! CONVENTION: `Quat=[x,y,z,w]` xyzw **w LAST**; `Vec3=[x,y,z]`.

use crate::motion::Vec3;
use crate::retarget_pose::{JointRef, Pose};
use crate::retarget_rigitem::{from_joint, RigItem};

/// The 17-key swing/twist axis table (EXACT TS literals — `0.866` is the f64
/// literal, NOT `sqrt(3)/2`). `None` = unknown key (silently ignored).
pub fn config_axes(k: &str) -> Option<([f64; 3], [f64; 3])> {
    let axes = match k {
        "pelvis" => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        "spine" => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        "head" => ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        "armL" => ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        "armR" => ([-1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        "legL" | "legR" => ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
        "fingersThumbL" => ([0.5, 0.0, 0.866], [0.0, -1.0, 0.0]),
        "fingersIndexL" | "fingersMiddleL" | "fingersRingL" | "fingersPinkyL" => {
            ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0])
        }
        "fingersThumbR" => ([-0.5, 0.0, 0.866], [0.0, -1.0, 0.0]),
        "fingersIndexR" | "fingersMiddleR" | "fingersRingR" | "fingersPinkyR" => {
            ([-1.0, 0.0, 0.0], [0.0, 0.0, -1.0])
        }
        _ => return None,
    };
    Some(axes)
}

/// Chain assembly over a [`Pose`] (TS `Rig`, pure core).
#[derive(Debug, Clone, PartialEq)]
pub struct Rig {
    /// The T-pose the chains are assembled from (TS `tpose`).
    pub tpose: Pose,
    /// TS `chains: Record<string, RigItem[]>` — insertion-ordered (reassignment
    /// replaces the value IN PLACE; key position preserved).
    pub chains: Vec<(String, Vec<RigItem>)>,
    /// Pelvis-height scale (TS `scalar`, default 1.0) — `world.pos.y` of the
    /// first pelvis-chain joint after `from_config`.
    pub scalar: f64,
}

impl Rig {
    /// TS `new Rig(skel)` pure core: the THREE skeleton stays coupled; the
    /// caller passes the already-built tpose (raw observed values, DTO rule).
    pub fn new(tpose: Pose) -> Self {
        Self {
            tpose,
            chains: Vec::new(),
            scalar: 1.0,
        }
    }

    /// TS `chains[k]` read.
    pub fn chains_get(&self, k: &str) -> Option<&Vec<RigItem>> {
        self.chains
            .iter()
            .find(|(ck, _)| ck == k)
            .map(|(_, items)| items)
    }

    /// JS-Record assignment: replace IN PLACE (position kept) or append.
    fn chains_set(&mut self, k: &str, items: Vec<RigItem>) {
        for entry in &mut self.chains {
            if entry.0 == k {
                entry.1 = items;
                return;
            }
        }
        self.chains.push((k.to_string(), items));
    }

    /// TS `from_config(cfg)` — iterates cfg in ORDER; empty chain array → skip
    /// (TS logs); all-`''` → silent skip; known key → [`Rig::build_item`] with
    /// the table axes; `pelvis` additionally runs [`Rig::build_rig_scalar`];
    /// unknown keys silently ignored.
    pub fn from_config(&mut self, cfg: &[(String, Vec<String>)]) {
        for (k, chain_names) in cfg {
            if chain_names.is_empty() {
                continue; // TS: console.log + skip — NO chains[key] entry
            }
            if chain_names.iter().all(|n| n.is_empty()) {
                continue; // all values '' → SILENT skip
            }
            if let Some((swing, twist)) = config_axes(k) {
                self.build_item(k, chain_names, swing, twist);
                if k == "pelvis" {
                    self.build_rig_scalar(k);
                }
            }
        }
    }

    /// TS `buildItem(k, names, swing, twist)` — resolves each name through
    /// `tpose.get_joint(name)` (unknown AND `''` names are skipped), builds a
    /// [`RigItem`] per hit via the verified `from_joint` kernel (reads the
    /// joint's WORLD rotation from FK), and ASSIGNS `chains[k]` — even when
    /// every name missed (an existing empty array, distinct from the skip
    /// paths in [`Rig::from_config`]).
    pub fn build_item(&mut self, k: &str, names: &[String], swing: Vec3, twist: Vec3) {
        let mut items: Vec<RigItem> = Vec::new();
        for n in names {
            if let Some(j) = self.tpose.get_joint(JointRef::Name(n.as_str())) {
                items.push(from_joint(
                    RigItem::new(),
                    j.index,
                    j.pindex,
                    j.world.rot,
                    Some(swing),
                    Some(twist),
                ));
            }
        }
        self.chains_set(k, items);
    }

    /// TS `buildRigScalar(chain_key)` (private in TS; pelvis-only in practice).
    /// Missing OR empty chain → scalar KEPT (TS warns; caller-side). Else
    /// `scalar = tpose.joints[ch[0].idx].world.pos[1]` — the FIRST item's joint
    /// world-space Y. An out-of-range index throws `TypeError` in TS; Rust
    /// panics (idx always comes from `get_joint`, so unreachable in practice).
    pub fn build_rig_scalar(&mut self, chain_key: &str) {
        let first = match self.chains_get(chain_key) {
            Some(items) if !items.is_empty() => items[0].idx,
            _ => return, // TS: console.warn + keep default scalar
        };
        let j = self.tpose.joints.get(first as usize).unwrap_or_else(|| {
            panic!("Rig.buildRigScalar - joints[{first}] out of range (TS TypeError)")
        });
        self.scalar = j.world.pos[1];
    }
}
