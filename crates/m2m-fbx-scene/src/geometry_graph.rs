//! Exact seven source raw geometry/normal and converted coordinate proof.
//! No shader, material binding, tangent/morph/skin or generic scene admission.
use crate::node_graph::GraphError;
use crate::source_space::{qualify_pinned_y_up_unit, SourceSpaceWitness};
use crate::uv_graph::{project_acquired_uv, KnownUvFixture, UvProjection};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Scalar, SourceId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawGeometryProfile {
    pub name: &'static str,
    pub model: i64,
    pub geometry: i64,
    /// CoordAxis, CoordAxisSign, UpAxis, UpAxisSign, FrontAxis, FrontAxisSign.
    pub axes: [(usize, i32); 6],
    pub unit_factor: (usize, u64),
    pub time_mode: (usize, i32),
    pub custom_rate: (usize, u64),
    pub position_offset: usize,
    pub position_bits: &'static [u64],
    pub normal_record: usize,
    pub normal_mapping_offset: usize,
    pub normal_reference_offset: usize,
    pub normal_value_offset: usize,
    pub normal_index_offset: usize,
    pub normal_bits: &'static [u64],
    pub normal_indices: &'static [i32],
}
include!("geometry_fixture_data.rs");

#[derive(Debug)]
pub struct GeometryProjection {
    raw: RawGeometryProfile,
    space: SourceSpaceWitness,
    uv: UvProjection,
    positions: Vec<[f64; 3]>,
    normal_pool: Vec<[f64; 3]>,
    normal_indices: Vec<u32>,
    corner_normals: Vec<[f64; 3]>,
    node_world: Affine64,
    geometry_world: Affine64,
}
impl GeometryProjection {
    pub fn raw(&self) -> &RawGeometryProfile {
        &self.raw
    }
    pub fn source_space(&self) -> &SourceSpaceWitness {
        &self.space
    }
    pub fn uv(&self) -> &UvProjection {
        &self.uv
    }
    /// Already converted target positions. Never apply source unit twice.
    pub fn positions(&self) -> &[[f64; 3]] {
        &self.positions
    }
    pub fn normal_pool(&self) -> &[[f64; 3]] {
        &self.normal_pool
    }
    pub fn normal_indices(&self) -> &[u32] {
        &self.normal_indices
    }
    pub fn corner_normals(&self) -> &[[f64; 3]] {
        &self.corner_normals
    }
    pub fn node_world(&self) -> Affine64 {
        self.node_world
    }
    pub fn geometry_world(&self) -> Affine64 {
        self.geometry_world
    }
    pub const fn full_scene_supported(&self) -> bool {
        false
    }
}
fn evidence<T>(s: &'static str) -> Result<T, GraphError> {
    Err(GraphError::Evidence(s))
}
fn setting(d: &Diagnostic, name: &[u8], offset: usize, value: Scalar) -> bool {
    d.evidence
        .settings
        .iter()
        .filter(|p| p.name == name && p.record_offset == offset && p.values == [value.clone()])
        .count()
        == 1
}
fn near(a: Affine64, b: Affine64) -> bool {
    a.finite() && b.finite() && a.max_abs_difference(b) < 1e-10
}
pub fn project_known_geometry(
    fixture: KnownUvFixture,
    bytes: &[u8],
) -> Result<GeometryProjection, GraphError> {
    if fixture.bytes() != bytes {
        return Err(GraphError::UnapprovedBytes);
    }
    let d = raw::acquire(bytes).map_err(GraphError::Acquisition)?;
    project_acquired_geometry(fixture, bytes, &d)
}

pub(crate) fn project_acquired_geometry(
    fixture: KnownUvFixture,
    bytes: &[u8],
    d: &Diagnostic,
) -> Result<GeometryProjection, GraphError> {
    let uv = project_acquired_uv(fixture, bytes, d)?;
    let p = RAW_GEOMETRY_PROFILES
        .iter()
        .find(|p| p.name == fixture.filename())
        .ok_or(GraphError::Evidence(
            "missing exact source geometry profile",
        ))?;
    project_geometry(p, uv, d)
}
fn project_geometry(
    p: &RawGeometryProfile,
    uv: UvProjection,
    d: &Diagnostic,
) -> Result<GeometryProjection, GraphError> {
    for (name, (offset, value)) in [
        b"CoordAxis".as_slice(),
        b"CoordAxisSign",
        b"UpAxis",
        b"UpAxisSign",
        b"FrontAxis",
        b"FrontAxisSign",
    ]
    .iter()
    .zip(p.axes)
    {
        if !setting(d, name, offset, Scalar::I32(value)) {
            return evidence("source geometry axis record differs");
        }
    }
    if !setting(
        d,
        b"UnitScaleFactor",
        p.unit_factor.0,
        Scalar::F64(p.unit_factor.1),
    ) || !setting(d, b"TimeMode", p.time_mode.0, Scalar::I32(p.time_mode.1))
        || !setting(
            d,
            b"CustomFrameRate",
            p.custom_rate.0,
            Scalar::F64(p.custom_rate.1),
        )
    {
        return evidence("source geometry unit/time record differs");
    }
    let factor = f64::from_bits(p.unit_factor.1);
    let space = qualify_pinned_y_up_unit(d, factor)
        .map_err(|_| GraphError::Evidence("source geometry coordinate profile differs"))?;
    let node = &d.scene.nodes()[uv.material().effective_node_index];
    let mesh = &d.scene.meshes()[uv.material().effective_geometry_index];
    let root = &d.scene.nodes()[0];
    let model = d
        .evidence
        .objects
        .iter()
        .find(|o| o.id == SourceId(p.model) && o.kind == b"Model")
        .ok_or(GraphError::Evidence("missing geometry model source"))?;
    if model.properties.iter().any(|p| {
        matches!(
            p.name.as_slice(),
            b"GeometricTranslation" | b"GeometricRotation" | b"GeometricScaling"
        )
    }) || node.source_id() != Some(p.model)
        || mesh.source_id() != Some(p.geometry)
        || node.parent() != Some(0)
        || d.nodes[1].authored_parent != Some(SourceId(0))
        || root.source_id().is_some()
        || root.parent().is_some()
        || root.children() != [1]
        || !near(Affine64(root.node_to_world().0), Affine64::IDENTITY)
        || !near(Affine64(node.geometry_to_node().0), Affine64::IDENTITY)
        || !near(
            Affine64(node.node_to_parent().0),
            Affine64(node.node_to_world().0),
        )
        || !near(
            Affine64(node.node_to_world().0),
            Affine64(node.geometry_to_world().0),
        )
    {
        return evidence("source geometry attachment/root/local proof differs");
    }
    let node_world = Affine64(node.node_to_world().0);
    let geometry_world = Affine64(node.geometry_to_world().0);
    if node_world.inverse().is_none()
        || geometry_world.inverse().is_none()
        || !mesh.skin_deformers().is_empty()
        || !mesh.blend_deformers().is_empty()
        || !mesh.color_sets().is_empty()
        || mesh.reversed_winding()
        || mesh.generated_normals()
        || mesh
            .uv_sets()
            .iter()
            .any(|u| u.tangent().is_some() || u.bitangent().is_some())
        || !d.scene.animation_stacks().is_empty()
    {
        return Err(GraphError::Unsupported(
            "source geometry includes unqualified feature",
        ));
    }
    let positions = mesh.positions().values();
    let normals = mesh
        .normals()
        .ok_or(GraphError::Evidence("authored normals missing in codec"))?;
    qualify_positions(p, positions, space.source_meters_per_unit())?;
    let normal_indices = qualify_normals(
        p,
        normals.values(),
        normals.indices(),
        uv.corner_to_point().len(),
    )?;
    let corner_normals = normal_indices
        .iter()
        .map(|&i| normals.values()[i as usize])
        .collect();
    Ok(GeometryProjection {
        raw: *p,
        space,
        uv,
        positions: positions.to_vec(),
        normal_pool: normals.values().to_vec(),
        normal_indices,
        corner_normals,
        node_world,
        geometry_world,
    })
}
fn qualify_positions(
    p: &RawGeometryProfile,
    points: &[[f64; 3]],
    scale: f64,
) -> Result<(), GraphError> {
    // Exact known current source RHS basis and no own geometric attachment;
    // pinned codec already distributes uniform units to effective geometry.
    // Compare known raw local positions to observed target positions, never
    // transform observed target positions for the staged primitive.
    if p.position_bits.len() != points.len() * 3
        || !scale.is_finite()
        || scale <= 0.
        || points
            .iter()
            .flatten()
            .zip(p.position_bits)
            .any(|(actual, &bits)| {
                let expected = f64::from_bits(bits) * scale;
                !expected.is_finite() || actual.to_bits() != expected.to_bits()
            })
    {
        return evidence("raw/actual converted local position pool differs");
    }
    Ok(())
}
fn qualify_normals(
    p: &RawGeometryProfile,
    values: &[[f64; 3]],
    indices: &[u32],
    corners: usize,
) -> Result<Vec<u32>, GraphError> {
    if p.normal_bits.len() != values.len() * 3
        || p.normal_indices.len() != corners
        || indices.len() != corners
        || !values.iter().flatten().all(|v| v.is_finite())
        || values
            .iter()
            .flatten()
            .map(|v| v.to_bits())
            .ne(p.normal_bits.iter().copied())
    {
        return evidence("raw/actual authored normal pool or extent differs");
    }
    let wanted = p
        .normal_indices
        .iter()
        .map(|&i| {
            u32::try_from(i)
                .ok()
                .filter(|&i| (i as usize) < values.len())
                .ok_or(GraphError::Evidence("raw corner normal out of pool"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if wanted != indices {
        return evidence("actual authored corner normal index differs");
    }
    Ok(wanted)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_normal_and_double_unit_conversion_refuse() {
        let f = KnownUvFixture::Variants;
        let p = project_known_geometry(f, f.bytes()).unwrap();
        let twice = p
            .positions()
            .iter()
            .map(|v| v.map(|x| x * 0.01))
            .collect::<Vec<_>>();
        assert!(qualify_positions(p.raw(), &twice, 0.01).is_err());
        let mut bad = p.normal_indices().to_vec();
        bad[0] = 100;
        assert!(qualify_normals(p.raw(), p.normal_pool(), &bad, bad.len()).is_err());
        let mut values = p.normal_pool().to_vec();
        values[0][0] = 0.5;
        assert!(qualify_normals(p.raw(), &values, p.normal_indices(), bad.len()).is_err());
    }
}
