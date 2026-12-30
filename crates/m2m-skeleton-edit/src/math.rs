//! f64 math kernel for the C1 skeleton-edit geometry port
//! (`IndependentBoneMovement`).
//!
//! ## Why f64 (and not f32)
//!
//! Three.js performs *all* CPU-side vector/matrix/quaternion math in IEEE-754
//! **double** precision: JavaScript's `number` type is a double (MDN), and
//! `THREE.Vector3` / `Quaternion` / `Matrix4` store plain JS numbers. The
//! single-precision (f32) limit applies only to WebGL *shaders* (the GPU), not
//! to the CPU-side scene-graph math that `IndependentBoneMovement` and its
//! committed tests exercise. This kernel therefore mirrors Three.js in **f64**,
//! so a Rust port can match the TypeScript oracle within the test's own bar.
//!
//! ## Parity standard (owner-confirmed 2026-12-26)
//!
//! The oracle (`IndependentBoneMovement.test.ts`) compares computed worlds with
//! `matrix_close` at a **1e-10** tolerance and compares stored/restored poses
//! with exact `toEqual`. This kernel targets:
//!
//! * **Computed matrices/vectors** — match the TS oracle within `1e-10`. Two
//!   independent f64 implementations of the same math diverge by a few ulps
//!   (~1e-15, from operation order / FMA / reassociation — see isocpp P3375R2
//!   and ARM's numerical-reproducibility notes), roughly five orders of
//!   magnitude inside 1e-10. Every algorithm below preserves Three.js's
//!   operation order to minimize that drift further.
//! * **Store/restore** — bit-exact, because that is copy semantics rather than
//!   recompute (the snapshot carries the exact f64 values).
//!
//! This is deliberately *not* a bit-exact port of recomputed matrices — that is
//! impossible across independent f64 implementations — but it meets the
//! oracle's actual bar. The decoder lane's integer bit-exactness standard
//! (i16, exactly reproducible) does not transfer to f64 geometry; `1e-10` does.
//!
//! ## Scope (rule-10 hybrid extraction)
//!
//! Pure geometry only. The Three.js scene-graph shell — `updateWorldMatrix`,
//! `getWorldPosition` / `getWorldQuaternion`, `matrixAutoUpdate`, parent/child
//! traversal, `_is_bone`, undo wiring — stays in TypeScript and feeds these
//! kernels plain values.

// ---------------------------------------------------------------------------
// Vec3
// ---------------------------------------------------------------------------

/// A 3-component vector in f64, mirroring `THREE.Vector3` (JS numbers are f64).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3(pub [f64; 3]);

impl Vec3 {
    pub const ZERO: Self = Self([0.0; 3]);

    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self([x, y, z])
    }

    pub const fn x(self) -> f64 {
        self.0[0]
    }
    pub const fn y(self) -> f64 {
        self.0[1]
    }
    pub const fn z(self) -> f64 {
        self.0[2]
    }

    /// Scalar multiply.
    pub fn scale(self, s: f64) -> Self {
        Self([self.0[0] * s, self.0[1] * s, self.0[2] * s])
    }

    /// `THREE.Vector3.dot`
    pub fn dot(self, o: Self) -> f64 {
        self.0[0] * o.0[0] + self.0[1] * o.0[1] + self.0[2] * o.0[2]
    }

    /// `THREE.Vector3.lengthSq`
    pub fn length_sq(self) -> f64 {
        self.dot(self)
    }

    /// `THREE.Vector3.length`
    pub fn length(self) -> f64 {
        self.length_sq().sqrt()
    }

    /// Whether every component is finite.
    pub fn finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    /// `THREE.Vector3.normalize`, made total.
    ///
    /// Three's `normalize` divides by `length() || 1` (a zero vector stays
    /// zero). Every call site in `IndependentBoneMovement.ts` guards with a
    /// `lengthSq() >= 1e-8` test first, so the degenerate branch is unreachable
    /// there; returning `Option` keeps the kernel total without changing any
    /// reachable result. For guarded inputs (length >= 1e-4) this divides by
    /// the length exactly like Three.
    pub fn normalize(self) -> Option<Self> {
        let len = self.length();
        if !len.is_finite() || len <= f64::EPSILON {
            return None;
        }
        Some(Self([self.0[0] / len, self.0[1] / len, self.0[2] / len]))
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    /// `THREE.Vector3.add` as the `+` operator.
    fn add(self, rhs: Self) -> Self::Output {
        Vec3([
            self.0[0] + rhs.0[0],
            self.0[1] + rhs.0[1],
            self.0[2] + rhs.0[2],
        ])
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    /// `THREE.Vector3.sub` as the `-` operator.
    fn sub(self, rhs: Self) -> Self::Output {
        Vec3([
            self.0[0] - rhs.0[0],
            self.0[1] - rhs.0[1],
            self.0[2] - rhs.0[2],
        ])
    }
}

// ---------------------------------------------------------------------------
// Quat
// ---------------------------------------------------------------------------

/// A quaternion `[x, y, z, w]` in f64, mirroring `THREE.Quaternion`
/// (`_x, _y, _z, _w`; JS numbers are f64).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quat(pub [f64; 4]);

impl Quat {
    pub const IDENTITY: Self = Self([0.0, 0.0, 0.0, 1.0]);

    pub const fn identity() -> Self {
        Self::IDENTITY
    }

    /// `THREE.Quaternion.setFromUnitVectors(vFrom, vTo)`, operation order
    /// preserved exactly — including the `Number.EPSILON` antiparallel guard.
    pub fn from_unit_vectors(v_from: Vec3, v_to: Vec3) -> Self {
        let mut r = v_from.dot(v_to) + 1.0;
        let (x, y, z);
        if r < f64::EPSILON {
            r = 0.0;
            if v_from.x().abs() > v_from.z().abs() {
                x = -v_from.y();
                y = v_from.x();
                z = 0.0;
            } else {
                x = 0.0;
                y = -v_from.z();
                z = v_from.y();
            }
        } else {
            x = v_from.y() * v_to.z() - v_from.z() * v_to.y();
            y = v_from.z() * v_to.x() - v_from.x() * v_to.z();
            z = v_from.x() * v_to.y() - v_from.y() * v_to.x();
        }
        Self([x, y, z, r]).normalize()
    }

    /// Hamilton product `self * other` (rotation composition), matching
    /// `THREE.Quaternion.multiplyQuaternions`.
    pub fn multiply(self, o: Self) -> Self {
        let (x, y, z, w) = (self.0[0], self.0[1], self.0[2], self.0[3]);
        let (ox, oy, oz, ow) = (o.0[0], o.0[1], o.0[2], o.0[3]);
        Self([
            w * ox + x * ow + y * oz - z * oy,
            w * oy - x * oz + y * ow + z * ox,
            w * oz + x * oy - y * ox + z * ow,
            w * ow - x * ox - y * oy - z * oz,
        ])
    }

    /// `THREE.Quaternion.invert` — the conjugate. Three negates `x, y, z` and
    /// keeps `w`, which is the exact inverse for a unit quaternion. Every call
    /// site here feeds normalized world rotations, so this matches Three.
    pub fn invert(self) -> Self {
        Self([-self.0[0], -self.0[1], -self.0[2], self.0[3]])
    }

    /// `THREE.Quaternion.normalize`. A zero-length quaternion becomes all-zero
    /// (matching Three); reachable inputs here are unit-length.
    pub fn normalize(self) -> Self {
        let len = (self.0[0] * self.0[0]
            + self.0[1] * self.0[1]
            + self.0[2] * self.0[2]
            + self.0[3] * self.0[3])
            .sqrt();
        if len == 0.0 {
            return Self([0.0, 0.0, 0.0, 0.0]);
        }
        let inv = 1.0 / len;
        Self([
            self.0[0] * inv,
            self.0[1] * inv,
            self.0[2] * inv,
            self.0[3] * inv,
        ])
    }

    /// `THREE.Quaternion.equals` — strict component equality. NaN compares
    /// unequal, matching JavaScript `===`.
    pub fn equals(self, o: Self) -> bool {
        self.0[0] == o.0[0] && self.0[1] == o.0[1] && self.0[2] == o.0[2] && self.0[3] == o.0[3]
    }
}

// ---------------------------------------------------------------------------
// Mat4
// ---------------------------------------------------------------------------

/// A 4x4 matrix in f64, **column-major**, mirroring `THREE.Matrix4.elements`
/// (the element at row `r`, column `c` is `elements[c * 4 + r]`; JS numbers are
/// f64). The last row is `[0, 0, 0, 1]` for every affine transform produced by
/// [`Mat4::from_trs`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4(pub [f64; 16]);

impl Mat4 {
    pub const IDENTITY: Self = Self([
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]);

    pub const fn identity() -> Self {
        Self::IDENTITY
    }

    /// Whether every element is finite — the TS `finite` helper (line 9).
    pub fn finite(self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }

    /// `THREE.Matrix4.compose(position, quaternion, scale)` — TRS to matrix.
    /// The operation order is preserved exactly so results track Three to the
    /// last f64 ulp.
    pub fn from_trs(translation: Vec3, rotation: Quat, scale: Vec3) -> Self {
        let x = rotation.0[0];
        let y = rotation.0[1];
        let z = rotation.0[2];
        let w = rotation.0[3];
        let x2 = x + x;
        let y2 = y + y;
        let z2 = z + z;
        let xx = x * x2;
        let xy = x * y2;
        let xz = x * z2;
        let yy = y * y2;
        let yz = y * z2;
        let zz = z * z2;
        let wx = w * x2;
        let wy = w * y2;
        let wz = w * z2;
        let sx = scale.0[0];
        let sy = scale.0[1];
        let sz = scale.0[2];
        Self([
            (1.0 - (yy + zz)) * sx,
            (xy + wz) * sx,
            (xz - wy) * sx,
            0.0,
            (xy - wz) * sy,
            (1.0 - (xx + zz)) * sy,
            (yz + wx) * sy,
            0.0,
            (xz + wy) * sz,
            (yz - wx) * sz,
            (1.0 - (xx + yy)) * sz,
            0.0,
            translation.0[0],
            translation.0[1],
            translation.0[2],
            1.0,
        ])
    }

    /// `THREE.Matrix4.multiplyMatrices(self, other)` — the product
    /// `self * other` (the right operand applies first), accumulated
    /// left-to-right exactly like Three.
    pub fn multiply(self, o: Self) -> Self {
        let a = self.0;
        let b = o.0;
        let mut t = [0.0f64; 16];
        for col in 0..4 {
            for row in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += a[k * 4 + row] * b[col * 4 + k];
                }
                t[col * 4 + row] = sum;
            }
        }
        Self(t)
    }

    /// Determinant of the 3x3 sub-matrix formed by deleting row `r0` and
    /// column `c0` from this 4x4 (column-major) matrix.
    fn det3_minor(&self, r0: usize, c0: usize) -> f64 {
        let mut s = [0.0f64; 9];
        let mut k = 0;
        for r in 0..4 {
            if r == r0 {
                continue;
            }
            for c in 0..4 {
                if c == c0 {
                    continue;
                }
                s[k] = self.0[c * 4 + r];
                k += 1;
            }
        }
        s[0] * (s[4] * s[8] - s[5] * s[7]) - s[1] * (s[3] * s[8] - s[5] * s[6])
            + s[2] * (s[3] * s[7] - s[4] * s[6])
    }

    /// Matrix determinant via cofactor expansion along the first row. Feeds
    /// the singularity guard in [`Self::inverse`]; matches
    /// `THREE.Matrix4.determinant` to within f64 reassociation (~1e-15).
    pub fn determinant(&self) -> f64 {
        self.0[0] * self.det3_minor(0, 0) - self.0[4] * self.det3_minor(0, 1)
            + self.0[8] * self.det3_minor(0, 2)
            - self.0[12] * self.det3_minor(0, 3)
    }

    /// Checked inverse — the Rust form of the TS `invert` helper (lines
    /// 10-15): `None` when the input is non-finite, the determinant is
    /// non-finite or zero, or the inverted result would be non-finite. There is
    /// **no identity fallback**: Three's raw `invert` returns a zero/identity
    /// matrix for singular input, which the TS wrapper must reject, because a
    /// zero inverse must never silently become a valid placement.
    ///
    /// Uses the adjugate (cofactor-transpose) method — the same mathematics as
    /// Three's `Matrix4.invert` — so results track Three to ~1e-15.
    pub fn inverse(&self) -> Option<Self> {
        if !self.finite() {
            return None;
        }
        let det = self.determinant();
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let inv_det = 1.0 / det;
        let mut out = [0.0f64; 16];
        for i in 0..4 {
            for j in 0..4 {
                // (M^-1)[i][j] = (-1)^(i+j) * det(minor(j, i)) / det  (adjugate)
                let sign = if (i + j) % 2 == 0 { 1.0 } else { -1.0 };
                out[j * 4 + i] = sign * self.det3_minor(j, i) * inv_det;
            }
        }
        let result = Self(out);
        if result.finite() {
            Some(result)
        } else {
            None
        }
    }

    /// `THREE.Vector3.applyMatrix4` — transform a point, including the
    /// projective divide Three performs. For affine matrices the divisor is 1.
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        let e = self.0;
        let (x, y, z) = (p.0[0], p.0[1], p.0[2]);
        let mut w = 1.0 / (e[3] * x + e[7] * y + e[11] * z + e[15]);
        // JavaScript `1 / denom || 1`: NaN or 0 fall back to 1 (Infinity is kept).
        if w.is_nan() || w == 0.0 {
            w = 1.0;
        }
        Vec3::new(
            (e[0] * x + e[4] * y + e[8] * z + e[12]) * w,
            (e[1] * x + e[5] * y + e[9] * z + e[13]) * w,
            (e[2] * x + e[6] * y + e[10] * z + e[14]) * w,
        )
    }

    /// `THREE.Vector3.setFromMatrixPosition` — extract the translation column.
    pub fn translation(&self) -> Vec3 {
        Vec3::new(self.0[12], self.0[13], self.0[14])
    }
}

// ---------------------------------------------------------------------------
// Pure kernels from IndependentBoneMovement.ts
// ---------------------------------------------------------------------------

/// TS `equal_matrix` (line 16): both matrices finite and every element within
/// the relative tolerance `1e-10 * max(1, |a|, |b|)`.
pub fn equal_matrix(a: &Mat4, b: &Mat4) -> bool {
    if !a.finite() || !b.finite() {
        return false;
    }
    a.0.iter()
        .zip(b.0.iter())
        .all(|(&v, &bv)| (v - bv).abs() <= 1e-10 * 1.0f64.max(v.abs()).max(bv.abs()))
}

/// The pure core of TS `world_target_to_local` (lines 108-116): given the
/// parent's world matrix and a world-space target, return the target in the
/// parent's local frame, or `None` when the mapping is not a valid placement.
///
/// The TS shell keeps the scene-graph guards (`bone.parent === null`,
/// `updateWorldMatrix`); this function owns the checked inverse plus the
/// world->local->world round-trip verification. Three's raw `invert` returns a
/// zero matrix for a singular parent, which must never silently become a valid
/// placement — hence the `Option`.
pub fn world_target_to_local(parent_world: Mat4, target: Vec3) -> Option<Vec3> {
    if !target.finite() {
        return None;
    }
    let inv = parent_world.inverse()?;
    let local = inv.transform_point(target);
    if !local.finite() {
        return None;
    }
    let roundtrip = parent_world.transform_point(local);
    let ok = (0..3).all(|i| {
        let v = roundtrip.0[i];
        let t = target.0[i];
        v.is_finite() && (v - t).abs() <= 1e-10 * 1.0f64.max(v.abs()).max(t.abs())
    });
    if ok {
        Some(local)
    } else {
        None
    }
}

/// The shared body of `_average_child_direction_from_rest_pose` /
/// `_from_current_pose` (lines 326-381): the normalized average of
/// `child - bone` over the bone children, skipping any child whose direction
/// length-squared is `< 1e-8`. Returns `None` when no child qualifies or the
/// average itself degenerates (`lengthSq < 1e-8`) — the TS contract that makes
/// the finalize re-aim a no-op on a degenerate fan.
///
/// The caller supplies world positions (rest-pose map or live
/// `getWorldPosition`); the scene-graph traversal stays in TypeScript.
pub fn average_child_direction(bone_position: Vec3, child_positions: &[Vec3]) -> Option<Vec3> {
    let mut averaged = Vec3::ZERO;
    let mut count = 0u32;
    for &child in child_positions {
        let direction = child - bone_position;
        if direction.length_sq() < 1e-8 {
            continue;
        }
        // Guarded above (length >= 1e-4), so normalize cannot reach its
        // degenerate branch; `unwrap_or` keeps the kernel total.
        let direction = direction.normalize().unwrap_or(Vec3::ZERO);
        averaged = averaged + direction;
        count += 1;
    }
    if count == 0 || averaged.length_sq() < 1e-8 {
        return None;
    }
    averaged.normalize()
}

// ---------------------------------------------------------------------------
// Tests — parity of the pure kernel against Three.js semantics
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const TOL: f64 = 1e-10;

    fn assert_close(a: f64, b: f64, tol: f64) {
        assert!((a - b).abs() <= tol, "expected {a} ~= {b} (tol {tol})");
    }

    fn assert_vec_close(a: Vec3, b: Vec3, tol: f64) {
        for i in 0..3 {
            assert_close(a.0[i], b.0[i], tol);
        }
    }

    fn assert_mat_close(a: &Mat4, b: &Mat4, tol: f64) {
        for i in 0..16 {
            assert_close(a.0[i], b.0[i], tol);
        }
    }

    fn unit() -> Vec3 {
        Vec3::new(1.0, 1.0, 1.0)
    }

    // -- Mat4 basics -------------------------------------------------------

    #[test]
    fn identity_multiply_is_neutral() {
        let m = Mat4::from_trs(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::identity(),
            Vec3::new(2.0, 1.0, 3.0),
        );
        assert_mat_close(&Mat4::identity().multiply(m), &m, 1e-12);
        assert_mat_close(&m.multiply(Mat4::identity()), &m, 1e-12);
    }

    #[test]
    fn from_trs_identity_rotation_is_translation() {
        let t = Vec3::new(1.0, 2.0, 3.0);
        let m = Mat4::from_trs(t, Quat::identity(), unit());
        assert_eq!(m.translation(), t);
        // Identity rotation + unit scale -> a pure translation matrix
        // (rotation part identity, last row [0, 0, 0, 1], translation column t).
        let expect = Mat4([
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, t.0[0], t.0[1], t.0[2], 1.0,
        ]);
        assert_mat_close(&m, &expect, 0.0);
    }

    #[test]
    fn from_trs_rotation_maps_source_to_target_axis() {
        // 90 deg about Z maps +X to +Y.
        let q = Quat::from_unit_vectors(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let m = Mat4::from_trs(Vec3::ZERO, q, unit());
        let p = m.transform_point(Vec3::new(1.0, 0.0, 0.0));
        assert_vec_close(p, Vec3::new(0.0, 1.0, 0.0), TOL);
    }

    #[test]
    fn multiply_matches_composed_point_transform() {
        let a = Mat4::from_trs(Vec3::new(1.0, 0.0, 0.0), Quat::identity(), unit());
        let b = Mat4::from_trs(Vec3::new(0.0, 2.0, 0.0), Quat::identity(), unit());
        let p = Vec3::new(0.5, 0.5, 0.5);
        let lhs = a.multiply(b).transform_point(p);
        let rhs = a.transform_point(b.transform_point(p));
        assert_vec_close(lhs, rhs, TOL);
    }

    #[test]
    fn determinant_cases() {
        assert_close(Mat4::identity().determinant(), 1.0, 1e-12);
        let s = Mat4::from_trs(Vec3::ZERO, Quat::identity(), Vec3::new(2.0, 3.0, 4.0));
        assert_close(s.determinant(), 24.0, 1e-10);
    }

    // -- Checked inverse ---------------------------------------------------

    #[test]
    fn inverse_roundtrip_well_conditioned() {
        // Mirrors the fixture root: non-uniform scale composed with a rotation.
        let q = Quat::from_unit_vectors(Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0));
        let m = Mat4::from_trs(Vec3::new(2.0, -1.0, 0.5), q, Vec3::new(2.0, 1.0, 3.0));
        let inv = m.inverse().expect("well-conditioned matrix must invert");
        assert_mat_close(&m.multiply(inv), &Mat4::identity(), TOL);
        assert_mat_close(&inv.multiply(m), &Mat4::identity(), TOL);
    }

    #[test]
    fn inverse_singular_is_none() {
        // scale.x = 0 -> singular; mirrors the TS test's `f.right.scale.x = 0`.
        let m = Mat4::from_trs(Vec3::ZERO, Quat::identity(), Vec3::new(0.0, 1.0, 1.0));
        assert!(m.inverse().is_none());
    }

    #[test]
    fn inverse_nonfinite_is_none() {
        let mut m = Mat4::identity();
        m.0[0] = f64::NAN;
        assert!(m.inverse().is_none());
        let mut m2 = Mat4::identity();
        m2.0[5] = f64::INFINITY;
        assert!(m2.inverse().is_none());
    }

    // -- equal_matrix ------------------------------------------------------

    #[test]
    fn equal_matrix_respects_relative_tolerance() {
        let a = Mat4::from_trs(Vec3::new(1.0, 2.0, 3.0), Quat::identity(), unit());
        assert!(equal_matrix(&a, &a));

        let mut b = a;
        b.0[12] += 1e-11; // within 1e-10 * max(1, 1, 1)
        assert!(equal_matrix(&a, &b));

        let mut c = a;
        c.0[12] += 1e-6; // beyond tolerance
        assert!(!equal_matrix(&a, &c));

        let mut d = a;
        d.0[0] = f64::NAN;
        assert!(!equal_matrix(&a, &d));
    }

    // -- world_target_to_local --------------------------------------------

    #[test]
    fn world_target_to_local_roundtrips() {
        let parent = Mat4::from_trs(
            Vec3::new(1.0, 2.0, 3.0),
            Quat::from_unit_vectors(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0)),
            Vec3::new(2.0, 1.0, 3.0),
        );
        let target = Vec3::new(4.0, 3.0, 2.0);
        let local = world_target_to_local(parent, target).expect("non-singular parent");
        let back = parent.transform_point(local);
        assert_vec_close(back, target, TOL);
    }

    #[test]
    fn world_target_to_local_rejects_singular_and_nonfinite() {
        let singular = Mat4::from_trs(Vec3::ZERO, Quat::identity(), Vec3::new(0.0, 1.0, 1.0));
        assert!(world_target_to_local(singular, Vec3::new(2.0, 3.0, 4.0)).is_none());

        let ok = Mat4::identity();
        assert!(world_target_to_local(ok, Vec3::new(f64::NAN, 0.0, 0.0)).is_none());
        assert!(world_target_to_local(ok, Vec3::new(f64::INFINITY, 0.0, 0.0)).is_none());
    }

    // -- Quat --------------------------------------------------------------

    #[test]
    fn quat_from_unit_vectors_maps_source_to_target() {
        let a = Vec3::new(1.0, 2.0, 3.0).normalize().unwrap();
        let b = Vec3::new(-1.0, 0.5, 2.0).normalize().unwrap();
        let q = Quat::from_unit_vectors(a, b);
        let rotated = Mat4::from_trs(Vec3::ZERO, q, unit()).transform_point(a);
        assert_vec_close(rotated, b, TOL);
    }

    #[test]
    fn quat_multiply_by_inverse_is_identity() {
        let q = Quat::from_unit_vectors(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let prod = q.multiply(q.invert());
        assert_close(prod.0[0], 0.0, TOL);
        assert_close(prod.0[1], 0.0, TOL);
        assert_close(prod.0[2], 0.0, TOL);
        assert_close(prod.0[3], 1.0, TOL);
    }

    #[test]
    fn quat_invert_is_conjugate() {
        let q = Quat([1.0, 2.0, 3.0, 4.0]);
        assert_eq!(q.invert(), Quat([-1.0, -2.0, -3.0, 4.0]));
    }

    // -- average_child_direction ------------------------------------------

    #[test]
    fn average_child_direction_averages_and_normalizes() {
        let bone = Vec3::ZERO;
        let children = vec![Vec3::new(2.0, 0.0, 0.0), Vec3::new(0.0, 2.0, 0.0)];
        let avg = average_child_direction(bone, &children).unwrap();
        let r = (0.5f64).sqrt(); // 1/sqrt(2), the normalized (1,1,0) average
        assert_vec_close(avg, Vec3::new(r, r, 0.0), TOL);
    }

    #[test]
    fn average_child_direction_single_child_is_its_direction() {
        let avg = average_child_direction(Vec3::ZERO, &[Vec3::new(0.0, 0.0, 5.0)]).unwrap();
        assert_vec_close(avg, Vec3::new(0.0, 0.0, 1.0), TOL);
    }

    #[test]
    fn average_child_direction_degenerate_is_none() {
        let bone = Vec3::new(1.0, 1.0, 1.0);
        // Children coincident with the bone -> zero-length directions skipped.
        assert!(average_child_direction(bone, &[bone, bone]).is_none());
        // No children at all.
        assert!(average_child_direction(bone, &[]).is_none());
    }
}
