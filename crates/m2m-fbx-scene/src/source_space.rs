//! Exact known-fixture source-coordinate witness, not a generic FBX
//! conversion, editor scene, or operation to apply a second transform.
//! The pinned public converter has already baked its target space into
//! geometry and node transforms. Its unit getter records the source unit,
//! despite the getter documentation; retain that field distinctly.

use crate::node_graph::KnownGraphFixture;
use fbx_rs::{CoordinateAxes, LoadOptions, SpaceConversion};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Scalar,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignedSourceAxis {
    /// Authored FBX axis index: 0=X, 1=Y, 2=Z.
    pub component: u8,
    /// Authored sign, exactly +1/-1.
    pub sign: i8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawSourceAxes {
    pub right: SignedSourceAxis,
    pub up: SignedSourceAxis,
    /// Original FBX FrontAxis/FrontAxisSign, not an inferred camera direction.
    pub front: SignedSourceAxis,
}
const fn axis(component: u8, sign: i8) -> SignedSourceAxis {
    SignedSourceAxis { component, sign }
}
const Y_UP: RawSourceAxes = RawSourceAxes {
    right: axis(0, 1),
    up: axis(1, 1),
    front: axis(2, 1),
};

#[derive(Debug)]
pub enum SpaceError {
    UnapprovedBytes,
    Acquisition(raw::Error),
    InvalidRawMetadata,
    UnsupportedProfile,
    ConverterProfileMismatch,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SourceSpaceWitness {
    source_axes: RawSourceAxes,
    raw_unit_scale_factor: f64,
    source_meters_per_unit: f64,
    /// Current source unit returned by the pinned codec settings getter.
    codec_reported_source_meters_per_unit: f64,
    target_axes: CoordinateAxes,
    target_meters_per_unit: f64,
    /// Source-world point -> effective target-world point. This is a witness
    /// for the total coordinate map, NOT per-node local/bind conversion and
    /// NOT to be reapplied to already converted codec matrices or geometry.
    source_world_to_target_world: Affine64,
}
impl SourceSpaceWitness {
    pub const fn source_axes(&self) -> RawSourceAxes {
        self.source_axes
    }
    pub const fn raw_unit_scale_factor(&self) -> f64 {
        self.raw_unit_scale_factor
    }
    pub const fn source_meters_per_unit(&self) -> f64 {
        self.source_meters_per_unit
    }
    pub const fn codec_reported_source_meters_per_unit(&self) -> f64 {
        self.codec_reported_source_meters_per_unit
    }
    pub const fn target_axes(&self) -> CoordinateAxes {
        self.target_axes
    }
    pub const fn target_meters_per_unit(&self) -> f64 {
        self.target_meters_per_unit
    }
    pub const fn source_world_to_target_world(&self) -> Affine64 {
        self.source_world_to_target_world
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
}
fn setting<'a>(d: &'a Diagnostic, name: &[u8]) -> Result<&'a Scalar, SpaceError> {
    // The checked acquisition rejects duplicate raw property records.
    let p = d
        .evidence
        .settings
        .iter()
        .find(|p| p.name == name)
        .ok_or(SpaceError::InvalidRawMetadata)?;
    match p.values.as_slice() {
        [value] => Ok(value),
        _ => Err(SpaceError::InvalidRawMetadata),
    }
}
fn integer(v: &Scalar) -> Result<i64, SpaceError> {
    match v {
        Scalar::I32(v) => Ok(i64::from(*v)),
        Scalar::I64(v) => Ok(*v),
        _ => Err(SpaceError::InvalidRawMetadata),
    }
}
fn numeric(v: &Scalar) -> f64 {
    match v {
        Scalar::I32(v) => f64::from(*v),
        Scalar::I64(v) => *v as f64,
        Scalar::F32(v) => f64::from(f32::from_bits(*v)),
        Scalar::F64(v) => f64::from_bits(*v),
    }
}
fn read_axis(
    d: &Diagnostic,
    name: &[u8],
    sign_name: &[u8],
) -> Result<SignedSourceAxis, SpaceError> {
    let component = integer(setting(d, name)?)?;
    let sign = integer(setting(d, sign_name)?)?;
    if !(0..=2).contains(&component) || !matches!(sign, -1 | 1) {
        return Err(SpaceError::InvalidRawMetadata);
    }
    Ok(axis(component as u8, sign as i8))
}
/// Crate-internal reuse for the separate generic static importer (H1): the
/// same verified source→target point map / right-handedness parity kernel the
/// fixture path uses. Visibility only — the computation is unchanged, so this
/// is not a second numerical authority.
pub(crate) fn world_map(axes: RawSourceAxes, scale: f64) -> Result<Affine64, SpaceError> {
    let (map, mirrored) = world_map_and_handedness(axes, scale)?;
    // Historical exact-fixture witness retains its right-handed-only contract.
    if mirrored {
        return Err(SpaceError::UnsupportedProfile);
    }
    Ok(map)
}
/// Validated complete signed source basis, including reflected sources. This
/// total source-world map is evidence only; never apply it a second time to
/// converter-transformed nodes or geometry.
pub(crate) fn world_map_and_handedness(
    axes: RawSourceAxes,
    scale: f64,
) -> Result<(Affine64, bool), SpaceError> {
    let v = [axes.right, axes.up, axes.front];
    let components = v.map(|a| a.component);
    if !v
        .iter()
        .all(|a| a.component < 3 && matches!(a.sign, -1 | 1))
        || components[0] == components[1]
        || components[0] == components[2]
        || components[1] == components[2]
        || !scale.is_finite()
        || scale <= 0.
    {
        return Err(SpaceError::InvalidRawMetadata);
    }
    // A coordinate point is expressed by dot products with the three
    // authored signed source basis vectors. Report handedness separately so
    // the static admission can check codec geometry/winding correspondence.
    let inversions = (components[0] > components[1]) as u8
        + (components[0] > components[2]) as u8
        + (components[1] > components[2]) as u8;
    let parity = if inversions.is_multiple_of(2) { 1 } else { -1 };
    let mirrored = parity * v[0].sign * v[1].sign * v[2].sign != 1;
    let mut m = [0.; 12];
    for (row, a) in v.iter().enumerate() {
        m[usize::from(a.component) * 3 + row] = f64::from(a.sign) * scale;
    }
    let affine = Affine64(m);
    if affine.inverse().is_none() {
        return Err(SpaceError::InvalidRawMetadata);
    }
    Ok((affine, mirrored))
}
/// Private expected profile comes from known fixture authorization, never
/// from a caller's assertion. Non-default profiles are exercised only by
/// isolated synthetic contrast tests, not admitted by the public API.
fn qualify_expected(
    d: &Diagnostic,
    expected_axes: RawSourceAxes,
    expected_factor: f64,
) -> Result<SourceSpaceWitness, SpaceError> {
    let source_axes = RawSourceAxes {
        right: read_axis(d, b"CoordAxis", b"CoordAxisSign")?,
        up: read_axis(d, b"UpAxis", b"UpAxisSign")?,
        front: read_axis(d, b"FrontAxis", b"FrontAxisSign")?,
    };
    let raw_factor = numeric(setting(d, b"UnitScaleFactor")?);
    if !raw_factor.is_finite() || raw_factor <= 0. {
        return Err(SpaceError::InvalidRawMetadata);
    }
    if source_axes != expected_axes
        || raw_factor != expected_factor
        || (expected_factor != 1. && expected_factor != 100.)
    {
        return Err(SpaceError::UnsupportedProfile);
    }
    // Audited exact fbx-rs 0.1.4 default load profile used by editor_raw:
    // target RH +X/+Y/+Z, metres, MODIFY_GEOMETRY. Source raw factor is
    // centimetres per unit, kept distinct from original author metadata.
    let options = LoadOptions::default();
    let actual = d.scene.settings();
    if options.target_axes != CoordinateAxes::RIGHT_HANDED_Y_UP
        || actual.axes() != options.target_axes
        || options.target_unit_meters != 1.
        || options.space_conversion != SpaceConversion::ModifyGeometry
    {
        return Err(SpaceError::ConverterProfileMismatch);
    }
    let source_unit = raw_factor * 0.01;
    let reported = actual.unit_meters();
    // fbx-rs canon_scene.rs records the SOURCE here, not target meters.
    if reported != source_unit {
        return Err(SpaceError::ConverterProfileMismatch);
    }
    let point_map = world_map(source_axes, source_unit / options.target_unit_meters)?;
    Ok(SourceSpaceWitness {
        source_axes,
        raw_unit_scale_factor: raw_factor,
        source_meters_per_unit: source_unit,
        codec_reported_source_meters_per_unit: reported,
        target_axes: options.target_axes,
        target_meters_per_unit: options.target_unit_meters,
        source_world_to_target_world: point_map,
    })
}
pub(crate) fn qualify_known_space(d: &Diagnostic) -> Result<SourceSpaceWitness, SpaceError> {
    qualify_expected(d, Y_UP, 100.)
}

/// Internal expected factor is supplied only by independently pinned fixture
/// profiles; no additional public source-space admission.
pub(crate) fn qualify_pinned_y_up_unit(
    d: &Diagnostic,
    expected_factor: f64,
) -> Result<SourceSpaceWitness, SpaceError> {
    qualify_expected(d, Y_UP, expected_factor)
}
pub fn project_known_space(
    fixture: KnownGraphFixture,
    bytes: &[u8],
) -> Result<SourceSpaceWitness, SpaceError> {
    if bytes != fixture.bytes() {
        return Err(SpaceError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(SpaceError::Acquisition)?;
    qualify_known_space(&d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    const FIXTURE: KnownGraphFixture = KnownGraphFixture::Transformed;
    const Z_UP: RawSourceAxes = RawSourceAxes {
        right: axis(0, 1),
        up: axis(2, 1),
        front: axis(1, -1),
    };
    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    // Independent source-graph Python oracle identified precise absolute
    // raw property-value offsets (not heuristic pattern substitution).
    fn contrast(z_up: bool, cm: bool) -> Vec<u8> {
        let mut bytes = FIXTURE.bytes().to_vec();
        for (at, old, new) in [(2228, 1i32, 2i32), (2345, 2i32, 1i32), (2407, 1i32, -1i32)] {
            assert_eq!(bytes[at..at + 4], old.to_le_bytes());
            if z_up {
                bytes[at..at + 4].copy_from_slice(&new.to_le_bytes());
            }
        }
        assert_eq!(bytes[2723..2731], 100f64.to_le_bytes());
        if cm {
            bytes[2723..2731].copy_from_slice(&1f64.to_le_bytes());
        }
        bytes
    }
    // Existing independent Blender import of exact transformed fixture;
    // baseline world points in Blender Z-up (x,-z,y), rounded 1e-6.
    const BLENDER_POINTS: [[f64; 3]; 8] = [
        [1.146534, -0.987411, -0.094926],
        [1.200792, -1.405366, 1.028626],
        [1.674813, -1.541698, -0.32663],
        [1.729072, -1.959654, 0.796922],
        [2.270928, -0.040346, 0.203078],
        [2.325187, -0.458302, 1.32663],
        [2.799208, -0.594634, -0.028626],
        [2.853466, -1.012589, 1.094926],
    ];
    fn expected_points(z_up: bool, cm: bool) -> Vec<[f64; 3]> {
        BLENDER_POINTS
            .into_iter()
            .map(|[x, y, z]| {
                // Independent analytic coordinate inversion from Blender
                // baseline followed by explicit contrast basis, not witness
                // matrix reused as its own test.
                let p = [x, z, -y];
                let transformed = if z_up { [p[0], p[2], -p[1]] } else { p };
                transformed.map(|v| if cm { v * 0.01 } else { v })
            })
            .collect()
    }
    fn check_points(actual: Vec<[f64; 3]>, expected: Vec<[f64; 3]>, tol: f64) {
        assert_eq!(actual.len(), expected.len());
        let mut remaining = expected;
        for v in actual {
            let i = remaining
                .iter()
                .position(|p| (0..3).all(|c| (p[c] - v[c]).abs() <= tol))
                .unwrap_or_else(|| {
                    panic!("actual point {v:?} has no independent reference in {remaining:?}")
                });
            remaining.swap_remove(i);
        }
        assert!(remaining.is_empty());
    }
    #[test]
    fn exact_known_four_default_profile_distinguishes_source_target_and_refuses_modified_bytes() {
        for fixture in [
            KnownGraphFixture::Transformed,
            KnownGraphFixture::Instanced,
            KnownGraphFixture::Bind,
            KnownGraphFixture::Animated,
        ] {
            let r = project_known_space(fixture, fixture.bytes()).unwrap();
            assert!(!r.full_scene_supported());
            assert_eq!(r.source_axes(), Y_UP);
            assert_eq!(r.source_meters_per_unit(), 1.);
            assert_eq!(r.codec_reported_source_meters_per_unit(), 1.);
            assert_eq!(r.target_meters_per_unit(), 1.);
            assert_eq!(r.target_axes(), CoordinateAxes::RIGHT_HANDED_Y_UP);
            assert_eq!(r.source_world_to_target_world(), Affine64::IDENTITY);
            let graph = crate::node_graph::project_known_graph(fixture, fixture.bytes()).unwrap();
            assert_eq!(graph.source_profile().source_space, r);
            assert_eq!(graph.source_profile().codec_reported_source_unit_meters, 1.);
            assert!(!graph.full_scene_supported());
        }
        assert!(matches!(
            project_known_space(FIXTURE, &contrast(true, false)),
            Err(SpaceError::UnapprovedBytes)
        ));
    }
    #[test]
    fn source_only_nondefault_axis_and_unit_contrasts_match_actual_codec_world_geometry() {
        for (z_up, cm, expected_sha) in [
            (
                true,
                false,
                "bc930048a337ce0e31f27ab814a19121ed394a23b8dd0d7126d7c87b9d0ed823",
            ),
            (
                false,
                true,
                "d02a43e386f267c35bd4efcb0848c8361982e67df1c01adb890436ec58530a97",
            ),
            (
                true,
                true,
                "30183191ba91e9d33cda71febc76ad031af7c3d70a235b9ca393ab30fb49a18f",
            ),
        ] {
            let bytes = contrast(z_up, cm);
            assert_eq!(hex(&Sha256::digest(&bytes)), expected_sha);
            let d = raw::acquire(&bytes).unwrap();
            let receipt = qualify_expected(
                &d,
                if z_up { Z_UP } else { Y_UP },
                if cm { 1. } else { 100. },
            )
            .unwrap();
            assert_eq!(receipt.source_meters_per_unit(), if cm { 0.01 } else { 1. });
            assert_eq!(
                receipt.codec_reported_source_meters_per_unit(),
                if cm { 0.01 } else { 1. }
            );
            // Original author unit deliberately untouched in the contrast.
            // Its getter is not the current source unit nor effective target.
            assert_eq!(d.scene.settings().original_unit_meters(), 1.);
            assert_eq!(receipt.target_meters_per_unit(), 1.);
            let p = [2., 3., 5.];
            let expected = if z_up { [2., 5., -3.] } else { p };
            assert_eq!(
                receipt.source_world_to_target_world().transform_point(p),
                expected.map(|v| if cm { v * 0.01 } else { v })
            );
            let mesh = &d.scene.meshes()[0];
            assert_eq!(mesh.source_id(), Some(878918880));
            let node = &d.scene.nodes()[d.meshes[0].instances[0]];
            assert_eq!(node.source_id(), Some(596316756));
            let matrix = Affine64(node.geometry_to_world().0);
            let actual = mesh
                .positions()
                .values()
                .iter()
                .map(|&v| matrix.transform_point(v))
                .collect::<Vec<_>>();
            check_points(
                actual,
                expected_points(z_up, cm),
                if cm { 3e-8 } else { 3e-6 },
            );
            assert!(!receipt.full_scene_supported());
        }
    }
    #[test]
    fn invalid_and_mirrored_basis_refuse_without_assuming_defaults() {
        let duplicate = RawSourceAxes {
            right: axis(0, 1),
            up: axis(0, 1),
            front: axis(2, 1),
        };
        let mirrored = RawSourceAxes {
            right: axis(0, 1),
            up: axis(1, 1),
            front: axis(2, -1),
        };
        assert!(matches!(
            world_map(duplicate, 1.),
            Err(SpaceError::InvalidRawMetadata)
        ));
        assert!(matches!(
            world_map(mirrored, 1.),
            Err(SpaceError::UnsupportedProfile)
        ));
        for scale in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(matches!(
                world_map(Y_UP, scale),
                Err(SpaceError::InvalidRawMetadata)
            ));
        }
    }
}
