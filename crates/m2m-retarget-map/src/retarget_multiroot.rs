//! MultiRootSkeletonResolver — pure per-mesh rebind-plan kernel (detached oracle port).
//!
//! Source: `mesh2motion-app/src/retarget/MultiRootSkeletonResolver.ts`
//! (pinned sha256 `77c058a3…` in `retarget_multiroot_oracle_frozen.json`).
//!
//! Reproduces the UUID-keyed rebind plan that TS `keep_single_root_bone` computes
//! for each KEPT mesh, AFTER the host has performed scene traversal, root
//! detection and mesh membership (those stay host-side — see "not here" below):
//!
//!   * kept skeleton = old skeleton bones filtered by `!removed_bone_uuids.has(uuid)`,
//!     order preserved (TS 101-107). The filter is UUID-keyed in TS itself, so a
//!     duplicate-uuid bone sitting under a KEPT root is ALSO dropped when that uuid
//!     belongs to a removed subtree — the conflation defect, preserved verbatim.
//!   * kept_map = uuid -> new skeleton index (TS `kept_bone_index_by_uuid`;
//!     `Map.set` overwrites, so for a uuid repeated inside the kept set the LAST
//!     insertion wins).
//!   * skin remap = old index -> uuid -> new index; removed / out-of-range /
//!     unknown -> index 0 AND weight 0 (JS `old_bone_uuids[old_index]` yields
//!     `undefined` for OOB, and `kept_map.get` yields `undefined` for removed).
//!   * weight renorm = per vertex over `skin_weight.count` (NOT index count):
//!     `total > 0 && total !== 1` (strict; NaN / <=0 / ==1 skip) -> `w / total`.
//!     Output stays f64 — Float32 typed-array rounding is a HOST step (handoff:
//!     "buffer encoding / typed-array rounding remain host observations") and is
//!     applied by the parity gate / the eventual native buffer writer.
//!
//! Hardening (HAL 2026-12-28 06:55): attribute dimensions are validated with
//! checked arithmetic BEFORE any slicing/indexing/allocation; malformed buffers
//! are refused with a typed `MultiRootError` instead of panicking or silently
//! coercing shape. Original skin-index observations are kept as f64 so the JS
//! array-lookup semantics are faithful: a non-finite (NaN/±Inf), fractional,
//! negative, or out-of-range index is `undefined` (zeroed) and is NEVER truncated
//! or cast onto a valid index.
//!
//! Supported canonical shape: flat `itemSize == 4` skinIndex (Uint8/16/32 or
//! Float32 buffer, integer or non-integer values) + skinWeight (Float32) rows,
//! with `items.len() == count*4` and `rows.len() == count`. Interleaved buffers,
//! shared/strided `ArrayBuffer`s, non-standard `itemSize`, typed-array width and
//! normalization are HOST extraction concerns: the host must de-interleave /
//! flatten / validate before building these DTOs. The kernel refuses
//! inconsistent dimensions rather than guessing a layout.
//!
//! NOT here (host-side per the handoff, pinned as oracle receipts instead):
//!   * scene traversal and root detection (`find_root_bones`: `bone.parent`
//!     object-identity walk + `includes` dedup) — a UUID DTO cannot carry the
//!     object identity that duplicate-uuid scenes need;
//!   * mesh membership (`references_kept` / `bone_is_in_chain` ancestor walk);
//!   * `bind()`, `new Skeleton()`, bone-inverse buffer encoding, `removeFromParent`,
//!     `dispose()`, `updateMatrixWorld`, typed-array rounding.
//!
//! The graph/chain/membership receipts and the removed-bone-uuid set are supplied
//! by the host (or, in the parity gate, derived from the frozen graph DTO with the
//! "chain roots are roots" disambiguation) and fed in as `removed_bone_uuids`.

use std::collections::{HashMap, HashSet};

/// Typed refusal for a malformed attribute buffer. The kernel never coerces a
/// shape; an inconsistent dimension is rejected, not guessed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiRootError {
    /// `skin_index.items.len() != skin_index.count.checked_mul(4)`
    SkinIndexDimension { expected: usize, actual: usize },
    /// `skin_weight.rows.len() != skin_weight.count`
    SkinWeightDimension { expected: usize, actual: usize },
}

/// One `skinIndex` attribute: flat `count * 4` component observations.
///
/// `items` holds the raw `getComponent` values as f64 so the kernel can apply
/// faithful JS array-lookup semantics: a fractional / non-finite / negative /
/// out-of-range observation is `undefined` (zeroed) and is never truncated onto
/// a valid index. Canonical buffers are Uint8/16/32 (integer values); a Float32
/// skinIndex carrying non-integer values is supported as "undefined -> zeroed".
#[derive(Debug, Clone, PartialEq)]
pub struct SkinIndex {
    pub count: usize,
    pub items: Vec<f64>,
}

/// One `skinWeight` attribute: `count` vertices x 4 f64 components.
/// Values are the Float32-stored weights widened to f64 (as recorded by the oracle).
#[derive(Debug, Clone, PartialEq)]
pub struct SkinWeight {
    pub count: usize,
    pub rows: Vec<[f64; 4]>,
}

/// Inputs describing one mesh's rebind, all recorded from the live THREE scene.
#[derive(Debug)]
pub struct MeshRebindInput<'a> {
    /// Skeleton bone uuids in original skeleton order (pre-rebind snapshot,
    /// TS line 96 `skinned_mesh.skeleton.bones.map(b => b.uuid)`).
    pub old_bone_uuids: &'a [String],
    /// uuid of every `Bone` in every removed root's subtree (host/traversal-derived;
    /// TS 66-74). UUID-keyed, so it naturally encodes the duplicate-uuid conflation.
    pub removed_bone_uuids: &'a HashSet<String>,
    /// geometry `skinIndex` attribute, or `None` when absent — TS
    /// `remap_skin_indices` early-returns, but the skeleton rebind still happens.
    pub skin_index: Option<&'a SkinIndex>,
    /// geometry `skinWeight` attribute, or `None` when absent.
    pub skin_weight: Option<&'a SkinWeight>,
}

/// The immutable ordered rebind plan for one mesh.
#[derive(Debug, PartialEq)]
pub struct MeshRebindPlan {
    /// kept skeleton uuids, in kept order (== the POST `skeleton_bones` receipt).
    pub kept_skeleton_uuids: Vec<String>,
    /// for each kept bone (in kept order), its position in `old_bone_uuids`;
    /// the host uses this to carry `boneInverses` across the rebind (TS 105).
    pub kept_old_indices: Vec<usize>,
    /// remapped skin indices (integer positions as f64; 0.0 for a zeroed slot);
    /// `None` iff the input `skin_index` was `None`.
    pub skin_index: Option<SkinIndex>,
    /// renormalized weights as f64 (Float32 rounding is a host/gate step);
    /// `None` iff the input `skin_weight` was `None`.
    pub skin_weight: Option<SkinWeight>,
}

impl MeshRebindPlan {
    /// uuid -> new skeleton index, mirroring TS `kept_bone_index_by_uuid.get`
    /// (last insertion wins for a uuid repeated within the kept set).
    pub fn kept_index_of(&self, uuid: &str) -> Option<usize> {
        // kept_skeleton_uuids is in kept order; a repeated uuid maps to its LAST
        // kept position (Map.set overwrite semantics).
        self.kept_skeleton_uuids.iter().rposition(|u| u == uuid)
    }
}

/// Plan one mesh's rebind. Pure, deterministic, no THREE dependency.
///
/// Returns `Err(MultiRootError)` for a malformed attribute buffer (inconsistent
/// dimension) — it never panics on input shape and never coerces a layout.
pub fn plan_mesh_rebind(input: MeshRebindInput) -> Result<MeshRebindPlan, MultiRootError> {
    let old = input.old_bone_uuids;
    let removed = input.removed_bone_uuids;

    // Validate dimensions with checked arithmetic BEFORE any slicing/indexing or
    // allocation sized off the counts (HAL hardening: no implicit shape coercion).
    if let Some(si) = input.skin_index {
        let expected = si
            .count
            .checked_mul(4)
            .ok_or(MultiRootError::SkinIndexDimension {
                expected: usize::MAX,
                actual: si.items.len(),
            })?;
        if si.items.len() != expected {
            return Err(MultiRootError::SkinIndexDimension {
                expected,
                actual: si.items.len(),
            });
        }
    }
    if let Some(sw) = input.skin_weight {
        if sw.rows.len() != sw.count {
            return Err(MultiRootError::SkinWeightDimension {
                expected: sw.count,
                actual: sw.rows.len(),
            });
        }
    }

    // Kept skeleton: UUID filter over the old skeleton order (TS 101-107).
    let mut kept_skeleton_uuids: Vec<String> = Vec::new();
    let mut kept_old_indices: Vec<usize> = Vec::new();
    for (index, uuid) in old.iter().enumerate() {
        if !removed.contains(uuid) {
            kept_skeleton_uuids.push(uuid.clone());
            kept_old_indices.push(index);
        }
    }
    // kept_map with Map.set overwrite semantics: last kept position per uuid.
    let mut kept_map: HashMap<String, usize> = HashMap::new();
    for (pos, uuid) in kept_skeleton_uuids.iter().enumerate() {
        kept_map.insert(uuid.clone(), pos);
    }

    // TS remap_skin_indices early-returns when EITHER attribute is absent; the
    // skeleton rebind above already happened regardless.
    let (out_index, out_weight) = match (input.skin_index, input.skin_weight) {
        (Some(sindex), Some(sweight)) => {
            let (rix, rw) = remap_and_renorm(sindex, sweight, old, &kept_map);
            (Some(rix), Some(rw))
        }
        _ => (None, None),
    };

    Ok(MeshRebindPlan {
        kept_skeleton_uuids,
        kept_old_indices,
        skin_index: out_index,
        skin_weight: out_weight,
    })
}

/// JS `old_bone_uuids[raw]` for one raw `getComponent` observation: a non-finite
/// (NaN/±Inf), fractional, negative, or out-of-range index misses the array's
/// integer-keyed properties and yields `undefined`. Never truncates a fractional
/// index onto a valid one (HAL: "avoid cast-to-valid").
fn js_array_lookup(raw: f64, len: usize) -> Option<usize> {
    if !raw.is_finite() {
        return None;
    }
    if raw != raw.trunc() {
        return None; // fractional -> JS property-key miss -> undefined
    }
    if raw < 0.0 {
        return None;
    }
    // raw is a finite, non-negative integer here; the cast saturates for values
    // beyond usize, and the bound check below then rejects them as out-of-range.
    let idx = raw as usize;
    if idx < len {
        Some(idx)
    } else {
        None
    }
}

/// Index remap + weight renormalization, in TS statement order. Dimensions are
/// pre-validated by `plan_mesh_rebind`, so the slices/indexing below are in-bounds.
fn remap_and_renorm(
    sindex: &SkinIndex,
    sweight: &SkinWeight,
    old: &[String],
    kept_map: &HashMap<String, usize>,
) -> (SkinIndex, SkinWeight) {
    let icount = sindex.count;
    let wcount = sweight.count;

    let mut r_items = vec![0f64; sindex.items.len()]; // == icount*4 (validated)
    let mut r_rows = vec![[0f64; 4]; wcount];
    // weights start from the PRE values (renorm reads post-zeroing values below)
    r_rows.copy_from_slice(&sweight.rows[..wcount]); // rows.len()==wcount (validated)

    // Remap pass (TS 219-233): iterate skin_index.count.
    for v in 0..icount {
        for c in 0..4 {
            let raw = sindex.items[v * 4 + c];
            let uuid = js_array_lookup(raw, old.len()).map(|idx| &old[idx]);
            match uuid.and_then(|u| kept_map.get(u).copied()) {
                Some(nv) => {
                    r_items[v * 4 + c] = nv as f64;
                }
                None => {
                    // removed / unknown / undefined influence: contribute nothing
                    r_items[v * 4 + c] = 0.0;
                    // weight zeroing is guarded by the weight row existing: a JS
                    // `setComponent` past `skin_weight.count` is an out-of-bounds
                    // typed-array write (silently ignored) — mirrored by this guard
                    // (skinIndex.count > skinWeight.count mismatch case).
                    if v < wcount {
                        r_rows[v][c] = 0.0;
                    }
                }
            }
        }
    }

    // Renorm pass (TS 236-248): iterate skin_weight.count (NOT index count).
    for row in r_rows.iter_mut() {
        let total = row[0] + row[1] + row[2] + row[3];
        if total > 0.0 && total != 1.0 {
            for w in row.iter_mut() {
                *w /= total;
            }
        }
    }

    (
        SkinIndex {
            count: icount,
            items: r_items,
        },
        SkinWeight {
            count: wcount,
            rows: r_rows,
        },
    )
}
