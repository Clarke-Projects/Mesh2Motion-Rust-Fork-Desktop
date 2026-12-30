//! First edited canonical static FBX export scope. No source-file replay:
//! input is the immutable validated current editor scene. The existing codec
//! represents flat root meshes only; no hierarchy/instance/attachment loss.
//! Explicit preset canonical RH Y-up/metres, default material opt-in.
use m2m_scene::{Affine64, ValidatedScene};
use mesh2motion_rust_fork_desktop_fbx::{
    export::{self, ExportColorSet, ExportMesh, ExportScene, ExportTangentFrame, ExportUvSet},
    SourceMetadata,
};
const MAX_CORNERS: usize = 250_000;
const MAX_MESHES: usize = 4096;
#[derive(Debug)]
pub enum FlatExportError {
    Unsupported(&'static str),
    ResourceLimit,
    UnrepresentableTransform,
    Float32Overflow,
    Codec(export::ExportError),
}
#[derive(Debug, Clone, Copy)]
pub enum CanonicalFbxPreset {
    /// Explicit new export, not source metadata replay. The codec emits an
    /// ordinary default material object for unmaterialed geometry.
    MetresYUp24DefaultMaterial,
}
pub(crate) fn f32_values<const N: usize>(v: [f64; N]) -> Result<[f32; N], FlatExportError> {
    let out = v.map(|x| x as f32);
    if out.iter().any(|v| !v.is_finite()) {
        return Err(FlatExportError::Float32Overflow);
    }
    Ok(out)
}
/// New FBX color export must round-trip through the same historic sRGB
/// decode, rather than relabel a glTF/Three linear color as encoded sRGB.
pub(crate) fn linear_color_to_srgb(v: [f64; 4]) -> Result<[f64; 4], FlatExportError> {
    if v[3] != 1. || v.iter().any(|n| !n.is_finite() || !(0. ..=1.).contains(n)) {
        return Err(FlatExportError::Unsupported(
            "vertex colors require opaque bounded RGBA",
        ));
    }
    let mut out = v;
    for c in &mut out[..3] {
        *c = if *c < 0.0031308 {
            *c / 0.0773993808
        } else {
            (c.powf(1. / 2.4) - 0.0521327014) / 0.9478672986
        };
        *c = c.clamp(0., 1.);
    }
    Ok(out)
}
pub(crate) fn color_set_layout(
    p: &m2m_scene::Primitive,
) -> Result<Option<&m2m_scene::ColorSet>, FlatExportError> {
    match p.color_sets.as_slice() {
        [] => Ok(None),
        [c] if c.set == 0
            && c.corners.iter().all(|v| {
                v[3] == 1. && v.iter().all(|n| n.is_finite() && (0. ..=1.).contains(n))
            }) =>
        {
            Ok(Some(c))
        }
        _ => Err(FlatExportError::Unsupported(
            "vertex colors require a single opaque bounded set",
        )),
    }
}
pub(crate) fn new_export_color_set(
    p: &m2m_scene::Primitive,
) -> Result<Option<ExportColorSet>, FlatExportError> {
    Ok(color_set_layout(p)?.map(|c| ExportColorSet {
        name: c.name.clone(),
        colors: vec![],
    }))
}
pub(crate) fn push_export_color(
    dst: &mut Option<ExportColorSet>,
    source: Option<&m2m_scene::ColorSet>,
    corner: usize,
) -> Result<(), FlatExportError> {
    match (dst, source) {
        (None, None) => Ok(()),
        (Some(d), Some(s)) if d.name == s.name => {
            let v = s.corners[corner];
            d.colors.push(match s.color_space {
                m2m_scene::ColorSpace::Srgb => v,
                m2m_scene::ColorSpace::Linear => linear_color_to_srgb(v)?,
            });
            Ok(())
        }
        _ => Err(FlatExportError::Unsupported(
            "inconsistent vertex color layout",
        )),
    }
}
fn recompose(t: [f64; 3], r: [f64; 3], s: [f64; 3]) -> Affine64 {
    let [rx, ry, rz] = r.map(f64::to_radians);
    let (a, b) = rx.sin_cos();
    let (c, d) = ry.sin_cos();
    let (e, f) = rz.sin_cos();
    Affine64([
        f * d * s[0],
        e * d * s[0],
        -c * s[0],
        (f * c * a - e * b) * s[1],
        (e * c * a + f * b) * s[1],
        d * a * s[1],
        (f * c * b + e * a) * s[2],
        (e * c * b - f * a) * s[2],
        d * b * s[2],
        t[0],
        t[1],
        t[2],
    ])
}
pub(crate) fn checked_transform(a: Affine64) -> Result<[f64; 16], FlatExportError> {
    let m = export::fbxrs_matrix_to_fbx(&a.0);
    let (t, r, s) = export::decompose_fbx_matrix(&m);
    // Writer's positive scale and Euler convention cannot encode arbitrary
    // shear/reflection or unqualified gimbal solutions. Check actual writer
    // decomposition, not an optimistic alternative decomposition.
    if s.iter().any(|v| !v.is_finite() || *v <= 0.)
        || !a
            .0
            .iter()
            .zip(recompose(t, r, s).0)
            .all(|(x, y)| (x - y).abs() <= 1e-8 * x.abs().max(y.abs()).max(1.))
    {
        return Err(FlatExportError::UnrepresentableTransform);
    }
    Ok(m)
}
/// Shared canonical vertex frame projection for new FBX transport.
pub(crate) fn new_export_tangent_frame(
    p: &m2m_scene::Primitive,
) -> Result<Option<ExportTangentFrame>, FlatExportError> {
    if p.corner_tangents.is_none() {
        return Ok(None);
    }
    let uv = p
        .uv_sets
        .first()
        .filter(|u| u.set == 0 && !u.name.is_empty())
        .ok_or(FlatExportError::Unsupported("missing tangent UV0"))?;
    if p.corner_normals.is_none() {
        return Err(FlatExportError::Unsupported(
            "tangent frame requires authored normals",
        ));
    }
    Ok(Some(ExportTangentFrame {
        uv_name: uv.name.clone(),
        tangents: vec![],
        binormals: vec![],
    }))
}
pub(crate) fn push_export_tangent(
    frame: &mut Option<ExportTangentFrame>,
    p: &m2m_scene::Primitive,
    c: usize,
) -> Result<(), FlatExportError> {
    match (frame, p.corner_tangents.as_ref()) {
        (None, None) => Ok(()),
        (Some(f), Some(t)) => {
            if p.uv_sets
                .first()
                .is_none_or(|u| u.set != 0 || u.name != f.uv_name)
            {
                return Err(FlatExportError::Unsupported(
                    "tangent UV0 association differs",
                ));
            }
            let n = p
                .corner_normals
                .as_ref()
                .and_then(|v| v.get(c))
                .copied()
                .ok_or(FlatExportError::Unsupported("missing tangent normal row"))?;
            let t = *t
                .get(c)
                .ok_or(FlatExportError::Unsupported("missing tangent row"))?;
            let (t, b) = mesh2motion_rust_fork_desktop_fbx::tangent_frame::gltf_to_authored(n, t)
                .map_err(FlatExportError::Unsupported)?;
            f.tangents.push(t);
            f.binormals.push(b);
            Ok(())
        }
        _ => Err(FlatExportError::Unsupported(
            "mixed primitive tangent layouts",
        )),
    }
}
pub fn plan_flat_static(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<ExportScene, FlatExportError> {
    let s = scene.scene();
    if s.nodes.len() > MAX_MESHES || s.meshes.len() > MAX_MESHES {
        return Err(FlatExportError::ResourceLimit);
    }
    if s.roots.len() != 1
        || !s.skins.is_empty()
        || !s.bindings.is_empty()
        || !s.clips.is_empty()
        || !s.materials.is_empty()
        || !s.textures.is_empty()
        || !s.images.is_empty()
        || !s.samplers.is_empty()
    {
        return Err(FlatExportError::Unsupported(
            "flat static unmaterialed scene only",
        ));
    }
    let mut budget = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    let mut meshes = Vec::new();
    for n in &s.nodes {
        let i = n
            .instance
            .as_ref()
            .ok_or(FlatExportError::Unsupported("non-mesh node"))?;
        if n.parent.is_some()
            || i.geometry_to_node != Affine64::IDENTITY
            || i.binding.is_some()
            || i.morph_weights.is_some()
            || !seen.insert(i.mesh)
        {
            return Err(FlatExportError::Unsupported(
                "hierarchy/attachment/shared instance",
            ));
        }
        let m = &s.meshes[i.mesh.index()];
        let [id] = m.primitives.as_slice() else {
            return Err(FlatExportError::Unsupported("mesh primitive partition"));
        };
        let p = &s.primitives[id.index()];
        if m.default_morph_weights.is_some()
            || !m.morph_slots.is_empty()
            || !p.morph_targets.is_empty()
            || p.material.is_some()
        {
            return Err(FlatExportError::Unsupported(
                "unrepresented authored mesh attributes",
            ));
        }
        let count = p
            .triangles
            .len()
            .checked_mul(3)
            .ok_or(FlatExportError::ResourceLimit)?;
        budget = budget
            .checked_add(count)
            .filter(|n| *n <= MAX_CORNERS)
            .ok_or(FlatExportError::ResourceLimit)?;
        let mut corners = Vec::with_capacity(count);
        let mut normals = Vec::with_capacity(if p.corner_normals.is_some() { count } else { 0 });
        let mut uv_sets = p
            .uv_sets
            .iter()
            .map(|u| ExportUvSet {
                name: u.name.clone(),
                uvs: Vec::with_capacity(count),
            })
            .collect::<Vec<_>>();
        let mut uv_names = std::collections::BTreeSet::new();
        if p.uv_sets
            .iter()
            .enumerate()
            .any(|(i, u)| i != usize::from(u.set) || u.name.is_empty() || !uv_names.insert(&u.name))
        {
            return Err(FlatExportError::Unsupported(
                "UV set order or ambiguous name",
            ));
        }
        let mut color_set = new_export_color_set(p)?;
        let mut tangent_frame = new_export_tangent_frame(p)?;
        let source_colors = color_set_layout(p)?;
        for tri in &p.triangles {
            for &corner in tri {
                let c = corner as usize;
                push_export_color(&mut color_set, source_colors, c)?;
                push_export_tangent(&mut tangent_frame, p, c)?;
                corners.push(f32_values(p.positions[p.corner_to_position[c] as usize])?);
                if let Some(src) = &p.corner_normals {
                    normals.push(f32_values(src[c])?);
                }
                for (u, src) in uv_sets.iter_mut().zip(&p.uv_sets) {
                    u.uvs.push(f32_values(src.corners[c])?);
                }
            }
        }
        meshes.push(ExportMesh {
            parent: None,
            name: n.name.clone(),
            corners,
            corner_normals: normals,
            color_set,
            tangent_frame,
            uv_sets,
            clusters: vec![],
            node_transform: checked_transform(n.local)?,
            materials: vec![],
            face_material: vec![],
        });
    }
    if seen.len() != s.meshes.len() || meshes.is_empty() {
        return Err(FlatExportError::Unsupported("unattached or absent meshes"));
    }
    let source_metadata = match preset {
        CanonicalFbxPreset::MetresYUp24DefaultMaterial => SourceMetadata {
            unit_scale_factor: 100.,
            ..SourceMetadata::reference_defaults()
        },
    };
    Ok(ExportScene {
        bones: vec![],
        ancestors: vec![],
        meshes,
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        clips: vec![],
        source_metadata: Some(source_metadata),
    })
}
pub fn encode_flat_static(
    scene: &ValidatedScene,
    preset: CanonicalFbxPreset,
) -> Result<Vec<u8>, FlatExportError> {
    export::export(&plan_flat_static(scene, preset)?).map_err(FlatExportError::Codec)
}
#[cfg(test)]
mod tests {
    use super::*;
    use m2m_fbx_scene::static_editor::import_fixture;
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
    const SOURCE: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx");
    const INSTANCE: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx");
    const PRESET: CanonicalFbxPreset = CanonicalFbxPreset::MetresYUp24DefaultMaterial;
    #[test]
    fn actual_edited_source_flat_export_reimport() {
        let original = import_fixture(SOURCE).unwrap();
        let mut scene = original.validated().scene().clone();
        // Actual edit, not source replay: move the mesh on X and edit point 0.
        scene.nodes[0].local.0[9] += 2.;
        scene.primitives[0].positions[0][1] += 0.125;
        let v = scene.validate(&m2m_scene::Limits::default()).unwrap();
        let plan = plan_flat_static(&v, PRESET).unwrap();
        let bytes = encode_flat_static(&v, PRESET).unwrap();
        assert_ne!(bytes, SOURCE);
        let d = editor_raw::acquire(&bytes).unwrap();
        let parsed = &d.scene;
        let n = parsed
            .nodes()
            .iter()
            .find(|n| n.name() == v.scene().nodes[0].name)
            .unwrap();
        assert!(Affine64(n.node_to_parent().0).max_abs_difference(v.scene().nodes[0].local) < 1e-6);
        let m = &parsed.meshes()[n.mesh().unwrap()];
        let actual = m
            .triangles()
            .iter()
            .map(|&c| m.positions().values()[m.positions().indices()[c as usize] as usize])
            .collect::<Vec<_>>();
        assert_eq!(actual.len(), plan.meshes[0].corners.len());
        // Match exact corner order and f32 writer precision.
        for (got, want) in actual.iter().zip(&plan.meshes[0].corners) {
            assert!(got
                .iter()
                .zip(want)
                .all(|(x, y)| (*x - f64::from(*y)).abs() < 1e-7));
        }
    }
    #[test]
    fn refuses_shared_instances_reflection_and_shear() {
        let i = import_fixture(INSTANCE).unwrap();
        assert!(matches!(
            plan_flat_static(i.validated(), PRESET),
            Err(FlatExportError::Unsupported(_))
        ));
        let t = import_fixture(SOURCE).unwrap();
        let mut s = t.validated().scene().clone();
        s.nodes[0].local.0[0] *= -1.;
        s.nodes[0].local.0[1] *= -1.;
        s.nodes[0].local.0[2] *= -1.;
        let v = s.validate(&m2m_scene::Limits::default()).unwrap();
        assert!(matches!(
            plan_flat_static(&v, PRESET),
            Err(FlatExportError::UnrepresentableTransform)
        ));
        let mut s = t.validated().scene().clone();
        s.nodes[0].local.0[3] += 0.25;
        let v = s.validate(&m2m_scene::Limits::default()).unwrap();
        assert!(matches!(
            plan_flat_static(&v, PRESET),
            Err(FlatExportError::UnrepresentableTransform)
        ));
    }
}
