//! Generic ordinary FBX LBS source qualification (not a filename whitelist).
//! The raw acquisition has already matched source node/mesh/skin/cluster IDs.
//! Default absent link/type fields follow the original app's linear blend
//! convention; near-unit measured rows are normalized, exact ordinary armature associate bind matrices admitted by source proof;
//! explicit unsupported blend/additive semantics remain refused. No alternate decoder.
use crate::{
    ordinary_animation_source::{
        id, ordinary_clips, ordinary_clips_with_morphs, ordinary_node_scene,
    },
    skin_scene_transfer::{project_skin_scene_with_morphs, SkinSceneTransfer},
    TransferError,
};
use m2m_scene::*;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw as raw;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, TransferError>;
fn bad<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Invalid(s))
}
fn refuse<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(s))
}
fn xyz(v: [f64; 4]) -> [f64; 3] {
    [v[0], v[1], v[2]]
}
pub(crate) fn srgb(v: f64) -> f64 {
    if v < 0.04045 {
        v * 0.0773993808
    } else {
        (v * 0.9478672986 + 0.0521327014).powf(2.4)
    }
}
#[derive(Debug, Serialize)]
pub struct LegacySkinMaterial {
    pub name: String,
    #[serde(skip_serializing_if = "is_false")]
    pub lambert: bool,
    pub color: [f64; 3],
    pub specular: [f64; 3],
    pub opacity: f64,
    pub shininess: f64,
    pub reflectivity: f64,
    pub bump_scale: f64,
}
#[derive(Debug, Serialize)]
pub struct LegacySkinMaterials {
    pub materials: Vec<LegacySkinMaterial>,
    pub mesh_materials: Vec<Vec<Option<usize>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture_resources: Option<crate::generic_texture_resources::GenericTextureResources>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub texture_views: Vec<LegacySkinTextureView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layered_resources: Option<crate::layered_editor_transfer::LayeredEditorTransfer>,
}
#[derive(Debug, Serialize)]
pub struct LegacySkinTextureView {
    pub material: usize,
    pub slot: &'static str,
    pub texture: usize,
    pub uv_set: u16,
    pub srgb: bool,
}
fn is_false(value: &bool) -> bool {
    !*value
}
pub(crate) fn material(m: &fbx_rs::Material) -> Result<LegacySkinMaterial> {
    let lambert = m.shading_model().eq_ignore_ascii_case("lambert");
    if !lambert && !m.shading_model().eq_ignore_ascii_case("phong") {
        return refuse("FBX material requires authored Lambert or Phong shading model");
    }
    let value = |k: &str| m.fbx_map(k).map(|p| p.value);
    let scalar = |k: &str, default: f64| value(k).map_or(default, |v| v[0]);
    let color = m
        .source_property(b"Diffuse")
        .or_else(|| m.source_property(b"DiffuseColor"))
        .map(|p| xyz(p.value_real))
        .or_else(|| value("diffuse_color").map(xyz))
        .unwrap_or([1.; 3])
        .map(srgb);
    let specular = value("specular_color")
        .map(xyz)
        .unwrap_or([0.0666666667; 3])
        .map(srgb);
    let mut opacity = 1. - scalar("transparency_factor", 0.);
    if opacity == 0. || opacity == 1. {
        opacity = m
            .source_property(b"Opacity")
            .map_or(1., |p| p.value_real[0]);
    }
    let shininess = scalar("specular_exponent", 30.);
    let reflectivity = scalar("reflection_factor", 1.);
    let bump_scale = scalar("bump_factor", 1.);
    if color
        .iter()
        .chain(&specular)
        .chain([&opacity, &shininess, &reflectivity, &bump_scale])
        .any(|v| !v.is_finite())
        || !(0.0..=1.0).contains(&opacity)
        || shininess < 0.
    {
        return bad("nonfinite Phong material");
    }
    // Historical editor deliberately ignores FBX emissive contribution; this
    // policy matches the existing texture/GLB export path and is not a generic
    // claim that FBX emissive data is absent.
    Ok(LegacySkinMaterial {
        name: m.name().into(),
        lambert,
        color,
        specular,
        opacity,
        shininess,
        reflectivity,
        bump_scale,
    })
}
pub(crate) fn resolve_texture_views(
    mat: usize,
    material_id: i64,
    uv_sets: &[UvSet],
    authored_tangent: bool,
    resources: &crate::generic_texture_resources::GenericTextureResources,
    texture_views: &mut Vec<LegacySkinTextureView>,
) -> Result<()> {
    for binding in resources
        .bindings
        .iter()
        .filter(|b| b.material_source_id == material_id)
    {
        // Environment maps need a distinct projection; do not treat them as UV textures.
        if binding.slot == "envMap" {
            return refuse("environment texture projection not qualified");
        }
        let texture = resources
            .textures
            .get(binding.texture)
            .ok_or(TransferError::Invalid("texture index"))?;
        let set = if texture.uv_name.is_empty() {
            uv_sets
                .first()
                .map(|u| u.set)
                .ok_or(TransferError::Unsupported("texture has no UV set"))?
        } else {
            let mut matched = uv_sets.iter().filter(|u| u.name == texture.uv_name);
            let set = matched
                .next()
                .ok_or(TransferError::Unsupported(
                    "authored texture UV set missing",
                ))?
                .set;
            if matched.next().is_some() {
                return bad("ambiguous texture UV set");
            }
            set
        };
        // The sampled normal coordinate must be the same UV0 basis for
        // which the source supplied tangent and binormal. A transformed
        // or alternate-UV normal map needs its own qualified frame.
        if authored_tangent
            && binding.slot == "normalMap"
            && (set != 0
                || texture.offset != [0.; 2]
                || texture.repeat != [1.; 2]
                || texture.rotation != 0.)
        {
            return refuse("authored tangent normal map requires identity UV0 sampling");
        }
        if let Some(view) = texture_views
            .iter()
            .find(|v| v.material == mat && v.slot == binding.slot)
        {
            if view.uv_set != set || view.texture != binding.texture || view.srgb != binding.srgb {
                return refuse("shared material requires different UV channels");
            }
        } else {
            texture_views.push(LegacySkinTextureView {
                material: mat,
                slot: binding.slot,
                texture: binding.texture,
                uv_set: set,
                srgb: binding.srgb,
            });
        }
    }
    Ok(())
}
fn corners<const N: usize>(a: &fbx_rs::VertexAttribute<N>, count: usize) -> Result<Vec<[f64; N]>> {
    if a.indices().len() != count {
        return bad("corner attribute count");
    }
    a.indices()
        .iter()
        .map(|&i| {
            a.values()
                .get(i as usize)
                .copied()
                .ok_or(TransferError::Invalid("corner attribute reference"))
        })
        .collect()
}
pub fn decode_generic_skin(bytes: &[u8]) -> Result<SkinSceneTransfer> {
    decode_generic_skin_with_dependencies(bytes, None)
}
pub fn decode_generic_skin_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<SkinSceneTransfer> {
    let qualified = acquire_generic_skin_source(bytes)?;
    project_generic_skin(qualified, bytes, dependencies)
}
pub(crate) fn acquire_generic_skin_source(
    bytes: &[u8],
) -> Result<
    mesh2motion_rust_fork_desktop_fbx::raw_settings::ordinary_associate::QualifiedOrdinarySource,
> {
    if bytes.is_empty() || bytes.len() > crate::MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let qualified =
        mesh2motion_rust_fork_desktop_fbx::raw_settings::ordinary_associate::acquire_ordinary(
            bytes,
        )
        .map_err(|e| {
            TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e))
        })?;
    Ok(qualified)
}
/// Ordinary source scene from the same raw-qualified acquisition as its
/// editor DTO. Used by the source-authenticated layered FBX exporter.
pub fn decode_generic_skin_scene(bytes: &[u8]) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    decode_generic_skin_scene_with_dependencies(bytes, None)
}
pub fn decode_generic_skin_scene_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    project_generic_skin_impl(
        acquire_generic_skin_source(bytes)?,
        bytes,
        dependencies,
        false,
        MorphProfile::Disabled,
    )
}
pub(crate) fn project_generic_skin(
    qualified: mesh2motion_rust_fork_desktop_fbx::raw_settings::ordinary_associate::QualifiedOrdinarySource,
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<SkinSceneTransfer> {
    project_generic_skin_impl(
        qualified,
        bytes,
        dependencies,
        false,
        MorphProfile::Disabled,
    )
    .map(|(transfer, _)| transfer)
}

/// Native ordinary skin with constant authored morph defaults. Raw shape graph
/// must be authenticated and all morph semantics represented; the web DTO
/// remains refused by the existing entrypoints.
pub(crate) fn decode_native_constant_morph_skin(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    let qualified = acquire_generic_skin_source(bytes)?;
    if qualified.diagnostic.scene.blend_deformers().is_empty() {
        return refuse("no source blend shapes");
    }
    project_generic_skin_impl(
        qualified,
        bytes,
        dependencies,
        false,
        MorphProfile::Constant,
    )
}
/// Source-only exact animated morph transfer. It is not admitted by the
/// native editor until dynamic render and export consumers are qualified.
pub fn decode_ordinary_animated_morph_skin_scene(
    bytes: &[u8],
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    decode_ordinary_animated_morph_skin_scene_with_dependencies(bytes, None)
}
pub(crate) fn decode_ordinary_animated_morph_skin_scene_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    let qualified = acquire_generic_skin_source(bytes)?;
    if qualified.diagnostic.scene.blend_deformers().is_empty() {
        return refuse("no source blend shapes");
    }
    if !qualified
        .diagnostic
        .tracks
        .iter()
        .any(|t| t.property == b"DeformPercent")
    {
        return refuse("no source animated blend shapes");
    }
    project_generic_skin_impl(
        qualified,
        bytes,
        dependencies,
        false,
        MorphProfile::AnimatedSource,
    )
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum MorphProfile {
    Disabled,
    Constant,
    AnimatedSource,
}
/// Source-only explicit mode route. Never used by the normal editor until
/// independent host/deformation/export qualification. Nonordinary output
/// uses a distinct transport schema and retains source ordering/weights.
pub fn decode_unassociated_nonordinary_skin(bytes: &[u8]) -> Result<SkinSceneTransfer> {
    decode_unassociated_nonordinary_skin_scene(bytes).map(|(transfer, _)| transfer)
}

/// Retain the same actual validated scene alongside the versioned DTO for
/// independent deformation checks. No editor or GPU admission by this API.
pub fn decode_unassociated_nonordinary_skin_scene(
    bytes: &[u8],
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    decode_unassociated_nonordinary_skin_scene_with_dependencies(bytes, None)
}
pub fn decode_unassociated_nonordinary_skin_scene_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::{
        editor_raw, ordinary_associate::QualifiedOrdinarySource,
    };
    let diagnostic =
        editor_raw::acquire_unassociated_nonordinary_skin_evidence(bytes).map_err(|e| {
            TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e))
        })?;
    if diagnostic
        .blockers
        .contains(&editor_raw::Blocker::AssociateMatrixNotQualified)
    {
        return refuse("nonordinary source requires no associate matrix");
    }
    project_generic_skin_impl(
        QualifiedOrdinarySource {
            diagnostic,
            associate_proofs: vec![],
        },
        bytes,
        dependencies,
        true,
        MorphProfile::Disabled,
    )
}

fn project_generic_skin_impl(
    qualified: mesh2motion_rust_fork_desktop_fbx::raw_settings::ordinary_associate::QualifiedOrdinarySource,
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    allow_nonordinary: bool,
    morph_profile: MorphProfile,
) -> Result<(SkinSceneTransfer, ValidatedScene)> {
    let allow_morphs = morph_profile != MorphProfile::Disabled;
    let dynamic = morph_profile == MorphProfile::AnimatedSource;
    let d = qualified.diagnostic;
    let associate_proofs = qualified.associate_proofs;
    let s = &d.scene;
    if s.skin_deformers().is_empty() || s.meshes().is_empty() {
        return refuse("ordinary skinned mesh required");
    }
    if !s.warnings().is_empty()
        || !s.unsupported().is_empty()
        || (!allow_morphs && !s.blend_deformers().is_empty())
        || !s.cameras().is_empty()
        || !s.lights().is_empty()
    {
        return refuse("unrepresented source warnings/textures/morphs/node attributes");
    }
    if allow_morphs {
        if allow_nonordinary || s.meshes().len() != 1 || s.textures().iter().any(|t| t.is_layered())
        {
            return refuse("native constant skinned morph requires one ordinary unlayered source");
        }
        let mut aliases = BTreeSet::new();
        if dynamic {
            for i in 0..s.animation_stacks().len() {
                aliases.extend(
                    m2m_fbx_scene::morph_animation::redundant_geometry_morph_bindings(&d, 0, i)
                        .map_err(TransferError::Unsupported)?,
                );
            }
        }
        if d.tracks.iter().any(|t| {
            (!dynamic && t.property == b"DeformPercent")
                || (t.target_node.is_none()
                    && t.property != b"DeformPercent"
                    && !aliases.contains(&(t.target.0, t.property.clone())))
        }) {
            return refuse("animated morph weights require the dynamic native morph evaluator");
        }
        m2m_fbx_scene::morph_projection::verify_morph_inventory(&d)
            .map_err(TransferError::Source)?;
    }
    let mut morph_budget = 0;
    if d.blockers
        .contains(&raw::Blocker::AssociateMatrixNotQualified)
        && associate_proofs.is_empty()
    {
        return refuse("ordinary associate proof missing");
    }
    let mut bone_nodes = BTreeSet::new();
    for b in s.bones() {
        for &n in &b.instances {
            bone_nodes.insert(id(n)?.index());
        }
    }
    let (mut out, frame_rate) = ordinary_node_scene(&d, bytes)?;
    let mats = s
        .materials()
        .iter()
        .map(material)
        .collect::<Result<Vec<_>>>()?;
    let layered_resources = if s.textures().iter().any(|t| t.is_layered()) {
        Some(crate::layered_editor_transfer::project_layered_editor(
            bytes,
            &d,
            dependencies,
        )?)
    } else {
        None
    };
    let texture_resources = if s.textures().is_empty() || layered_resources.is_some() {
        None
    } else {
        Some(crate::generic_texture_resources::project_with_dependencies(
            &d,
            dependencies,
        )?)
    };
    let mut texture_views = Vec::<LegacySkinTextureView>::new();
    let mut mesh_materials = Vec::new();
    for (mi, m) in s.meshes().iter().enumerate() {
        let [attachment] = m.instances() else {
            return refuse("instanced skinned geometry");
        };
        let [skin_index] = m.skin_deformers() else {
            return refuse("multiple/no skin deformers");
        };
        if m.reversed_winding()
            || (!allow_morphs && !m.blend_deformers().is_empty())
            || m.triangles().len() % 3 != 0
        {
            return refuse("unrepresented geometry attribute or winding");
        }
        let raw_geometry = d
            .evidence
            .objects
            .iter()
            .find(|o| o.kind == b"Geometry" && m.source_id() == Some(o.id.0))
            .ok_or(TransferError::Invalid("raw mesh attribute inventory"))?;
        if raw_geometry
            .geometry_layers
            .iter()
            .filter(|(n, _)| n.as_slice() == b"LayerElementColor")
            .count()
            != m.color_sets().len()
        {
            return refuse("raw color layer inventory differs from effective source");
        }
        let tangent_blockers = m2m_fbx_scene::static_import::tangent_layer_blockers(
            m,
            raw_geometry,
            allow_nonordinary || layered_resources.is_some(),
        );
        if !tangent_blockers.is_empty() {
            return Err(TransferError::Source(
                m2m_fbx_scene::static_editor::ImportError::Unsupported(tangent_blockers),
            ));
        }
        if raw_geometry
            .geometry_layers
            .iter()
            .any(|(n, i)| n.as_slice() == b"LayerElementColor" && *i != 0)
        {
            return refuse("nonzero authored vertex color layer index");
        }
        let color_sets = match m.color_sets() {
            [] => vec![],
            [c] if !allow_nonordinary && layered_resources.is_none() => {
                let rows = corners(c.color(), m.num_corners())?;
                if rows.iter().any(|v| {
                    v[3] != 1. || v.iter().any(|n| !n.is_finite() || !(0. ..=1.).contains(n))
                }) {
                    return refuse("source vertex colors require bounded opaque RGBA");
                }
                vec![ColorSet {
                    set: 0,
                    name: c.name().to_owned(),
                    components: ColorComponents::Rgba,
                    color_space: ColorSpace::Srgb,
                    corners: rows,
                }]
            }
            [_] => return refuse("vertex colors with layered or nonordinary skin not qualified"),
            _ => return refuse("multiple authored vertex color sets"),
        };
        let n = &s.nodes()[*attachment];
        let skin = &s.skin_deformers()[*skin_index];
        if skin.vertices.len() != m.num_vertices() {
            return refuse("skin influence extent");
        }
        let rigid = skin.skinning_method == fbx_rs::SkinningMethod::Rigid;
        let raw_skin = d
            .skins
            .get(*skin_index)
            .and_then(|identity| d.evidence.objects.iter().find(|o| o.id == identity.source))
            .ok_or(TransferError::Invalid("raw skin identity"))?;
        let raw_modes = skin
            .clusters
            .iter()
            .map(|&ci| {
                d.clusters
                    .get(ci)
                    .and_then(|identity| {
                        d.evidence.objects.iter().find(|o| o.id == identity.source)
                    })
                    .map(|o| o.link_modes.as_slice())
                    .ok_or(TransferError::Invalid("raw cluster identity"))
            })
            .collect::<Result<Vec<_>>>()?;
        let all_mode = |mode: &[u8]| {
            !raw_modes.is_empty()
                && raw_modes
                    .iter()
                    .all(|m| m.len() == 1 && m[0].as_slice() == mode)
        };
        let explicit_normalize = all_mode(b"Normalize");
        let implicit = !raw_modes.is_empty() && raw_modes.iter().all(|m| m.is_empty());
        let explicit_type = |mode: &[u8]| {
            raw_skin.skin_types.len() == 1 && raw_skin.skin_types[0].as_slice() == mode
        };
        let mut deformation = if !allow_nonordinary {
            if !matches!(
                skin.skinning_method,
                fbx_rs::SkinningMethod::Linear | fbx_rs::SkinningMethod::Rigid
            ) || !skin.dq_vertices.is_empty()
                || !(explicit_normalize || implicit)
            {
                return refuse(
                    "nonordinary skinning method or mixed explicit/implicit cluster modes",
                );
            }
            if rigid && !explicit_normalize {
                return refuse("rigid source requires explicit normalized link semantics");
            }
            SkinDeformation::LinearNormalized
        } else {
            // No fallback, mixed/unknown/implicit mode, or inferred DQ factor.
            match skin.skinning_method {
                fbx_rs::SkinningMethod::Linear
                    if explicit_type(b"Linear")
                        && all_mode(b"TotalOne")
                        && skin.dq_vertices.is_empty() =>
                {
                    SkinDeformation::LinearTotalOne
                }
                fbx_rs::SkinningMethod::Linear
                    if explicit_type(b"Linear")
                        && all_mode(b"Additive")
                        && skin.dq_vertices.is_empty() =>
                {
                    SkinDeformation::LinearAdditiveOrdered
                }
                fbx_rs::SkinningMethod::DualQuaternion
                    if explicit_type(b"DualQuaternion")
                        && explicit_normalize
                        && skin.dq_vertices.is_empty() =>
                {
                    SkinDeformation::DualQuaternionNormalized
                }
                fbx_rs::SkinningMethod::BlendedDqLinear
                    if explicit_type(b"Blend") && explicit_normalize =>
                {
                    let unique = skin.dq_vertices.iter().copied().collect::<BTreeSet<_>>();
                    if skin.dq_vertices.len() != skin.vertices.len()
                        || skin.dq_weights.len() != skin.vertices.len()
                        || unique.len() != skin.vertices.len()
                        || skin
                            .dq_weights
                            .iter()
                            .any(|w| !w.is_finite() || !(0. ..=1.).contains(w))
                    {
                        return refuse(
                            "blend requires exact unique complete authored DQ control-point weights",
                        );
                    }
                    SkinDeformation::BlendedLinearDualQuaternion { weights: vec![] }
                }
                _ => {
                    return refuse(
                        "explicit homogeneous unassociated nonordinary skin type/mode required",
                    );
                }
            }
        };
        let geom = Affine64(n.geometry_to_node().0);
        let mesh_bind = Affine64(n.geometry_to_world().0);
        let mut joints = Vec::new();
        let mut palette = Vec::new();
        let mut unique = BTreeSet::new();
        for &ci in &skin.clusters {
            let c = &s.skin_clusters()[ci];
            let j = c.bone_node.ok_or(TransferError::Invalid("cluster joint"))?;
            let jid = id(j)?;
            if !bone_nodes.contains(&jid.index()) || !unique.insert(jid) {
                return bad("duplicate/nonbone cluster joint");
            }
            let b = Affine64(c.bind_to_world.0);
            let g = Affine64(c.geometry_to_bone.0);
            if b.compose(g).max_abs_difference(mesh_bind) > 1e-6 {
                return refuse("inconsistent authored skin bind");
            }
            // The actual source loaded pose can differ from the bind by
            // floating-point residuals; preserve actual locals and bind matrices.
            joints.push(jid);
            palette.push(JointBind {
                bone_bind_world: b,
                geometry_to_bone: g,
            });
        }
        let rows = skin
            .vertices
            .iter()
            .map(|v| {
                let end = v
                    .weight_begin
                    .checked_add(v.num_weights)
                    .ok_or(TransferError::ResourceLimit)?;
                let w = skin
                    .weights
                    .get(v.weight_begin..end)
                    .ok_or(TransferError::Invalid("influence range"))?;
                if w.iter().any(|w| {
                    !w.weight.is_finite() || w.weight < 0. || w.cluster_index >= joints.len()
                }) {
                    return bad("invalid influence");
                }
                let sum = w.iter().map(|w| w.weight).sum::<f64>();
                let mut slots = BTreeSet::new();
                if !sum.is_finite() {
                    return refuse("nonfinite skin weight sum");
                }
                // Existing ordinary explicit Normalize behavior stays exact.
                // All opt-in nonordinary weights remain authored, including zero.
                let mut row = if deformation.is_linear_normalized() {
                    if sum <= 0. || (!explicit_normalize && (sum - 1.).abs() > 1e-5) {
                        return refuse("nonunit/unweighted ordinary skin row");
                    }
                    w.iter()
                        .filter(|w| w.weight > 0.)
                        .map(|w| Influence {
                            joint_slot: w.cluster_index as u32,
                            weight: w.weight / sum,
                        })
                        .collect::<Vec<_>>()
                } else {
                    w.iter()
                        .map(|w| Influence {
                            joint_slot: w.cluster_index as u32,
                            weight: w.weight,
                        })
                        .collect::<Vec<_>>()
                };
                if row.len() > 4 || row.iter().any(|w| !slots.insert(w.joint_slot)) {
                    return refuse("more than four/duplicate influence");
                }
                // fbx-rs sorts vertex rows by descending weight. Its cluster
                // slots, already matched to raw connection order, are the
                // source application order of additive cluster transforms.
                if matches!(&deformation, SkinDeformation::LinearAdditiveOrdered) {
                    row.sort_by_key(|w| w.joint_slot);
                }
                // A rigid row with exactly one positive joint is algebraically
                // identical to ordinary LBS with weight one at any pose.
                if rigid && row.len() != 1 {
                    return refuse("rigid skin has multiple positive influences");
                }
                Ok(row)
            })
            .collect::<Result<Vec<_>>>()?;
        let normals = m
            .normals()
            .map(|v| corners(v, m.num_corners()))
            .transpose()?;
        let corner_tangents = m2m_fbx_scene::static_import::project_source_tangent_frame(
            m,
            normals.as_deref(),
            m.num_corners(),
        )
        .map_err(TransferError::Source)?;
        let uv_sets = m
            .uv_sets()
            .iter()
            .enumerate()
            .map(|(i, u)| {
                if i > 3 {
                    return refuse("UV extent");
                }
                Ok(UvSet {
                    set: i as u16,
                    name: u.name().into(),
                    corners: corners(u.uv(), m.num_corners())?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        // Each effective polygon uses its authored material slot. Triangles
        // follow polygon order; preserve every slot and primitive association.
        let mut grouped = BTreeMap::<Option<usize>, Vec<[u32; 3]>>::new();
        let mut face = 0usize;
        for tri in m.triangles().as_chunks::<3>().0 {
            while face < m.faces().len() && tri[0] >= m.faces()[face].begin + m.faces()[face].count
            {
                face += 1;
            }
            let f = m
                .faces()
                .get(face)
                .ok_or(TransferError::Invalid("triangle face"))?;
            if tri.iter().any(|i| *i < f.begin || *i >= f.begin + f.count) {
                return bad("triangle crosses face");
            }
            let selected = if m.materials().is_empty() {
                None
            } else {
                let slot = *m
                    .face_material()
                    .get(face)
                    .ok_or(TransferError::Invalid("face material"))?
                    as usize;
                let mat = *m
                    .materials()
                    .get(slot)
                    .ok_or(TransferError::Invalid("material slot"))?;
                if mat >= mats.len() {
                    return bad("material reference");
                }
                Some(mat)
            };
            grouped.entry(selected).or_default().push(*tri);
        }
        let morphs = if allow_morphs {
            Some(
                m2m_fbx_scene::morph_projection::project_mesh_morphs(
                    &d,
                    m,
                    &mut morph_budget,
                    grouped.len(),
                )
                .map_err(TransferError::Source)?,
            )
        } else {
            None
        };
        let mut primitives = Vec::new();
        let mut influences = Vec::new();
        let mut mm = Vec::new();
        for (mat, triangles) in grouped {
            let pid = PrimitiveId::new(out.primitives.len() as u32);
            primitives.push(pid);
            mm.push(mat);
            if let (Some(mat), Some(resources)) = (mat, texture_resources.as_ref()) {
                let material_id = s.materials()[mat]
                    .source_id()
                    .ok_or(TransferError::Invalid("texture material identity"))?;
                resolve_texture_views(
                    mat,
                    material_id,
                    &uv_sets,
                    corner_tangents.is_some(),
                    resources,
                    &mut texture_views,
                )?;
            }
            out.primitives.push(Primitive {
                positions: m.positions().values().to_vec(),
                corner_to_position: m.positions().indices().to_vec(),
                triangles,
                corner_normals: normals.clone(),
                corner_tangents: corner_tangents.clone(),
                color_sets: color_sets.clone(),
                uv_sets: uv_sets.clone(),
                morph_targets: morphs.as_ref().map_or_else(Vec::new, |m| m.targets.clone()),
                material: None,
            });
            influences.push(PrimitiveInfluences {
                primitive: pid,
                rows: rows.clone(),
            });
            if let SkinDeformation::BlendedLinearDualQuaternion { weights } = &mut deformation {
                weights.push(PrimitiveDualWeights {
                    primitive: pid,
                    weights: skin.vertices.iter().map(|v| v.dq_weight).collect(),
                });
            }
        }
        mesh_materials.push(mm);
        let mid = MeshId::new(mi as u32);
        let sid = SkinId::new(out.skins.len() as u32);
        let bid = BindingId::new(out.bindings.len() as u32);
        out.meshes.push(Mesh {
            name: m.name().into(),
            primitives,
            morph_slots: morphs.as_ref().map_or_else(Vec::new, |m| m.slots.clone()),
            default_morph_weights: morphs
                .filter(|m| !m.defaults.is_empty())
                .map(|m| m.defaults),
        });
        let root_joints = joints
            .iter()
            .copied()
            .filter(|j| {
                out.nodes[j.index()]
                    .parent
                    .is_none_or(|p| !unique.contains(&p))
            })
            .collect::<Vec<_>>();
        let skeleton_root = if root_joints.len() == 1 {
            Some(root_joints[0])
        } else {
            None
        };
        out.skins.push(Skin {
            name: skin.name.clone(),
            joints,
            skeleton_root,
            inverse_bind_palette: None,
        });
        out.bindings.push(SkinBinding {
            deformation,
            mesh: mid,
            skin: sid,
            evidence: BindEvidence::ExplicitWorld {
                mesh_bind_world: mesh_bind,
                joints: palette,
            },
            influences,
        });
        out.nodes[id(*attachment)?.index()].instance = Some(MeshInstance {
            mesh: mid,
            geometry_to_node: geom,
            binding: Some(bid),
            morph_weights: None,
        });
    }
    out.clips = if dynamic {
        let [attachment] = s.meshes()[0].instances() else {
            return refuse("animated morph source mesh instance");
        };
        ordinary_clips_with_morphs(&d, frame_rate, 0, id(*attachment)?)?
    } else {
        ordinary_clips(&d, frame_rate)?
    };
    let v = out
        .validate(&Limits::default())
        .map_err(|_| TransferError::Invalid("canonical ordinary skin scene validation"))?;
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        if v.world(id(i)?)
            .is_none_or(|w| w.max_abs_difference(Affine64(n.node_to_world().0)) > 1e-6)
        {
            return bad("source world hierarchy");
        }
    }
    let mut transfer = project_skin_scene_with_morphs(
        &v,
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
        allow_morphs,
        dynamic,
    )?;
    transfer.legacy_materials = Some(LegacySkinMaterials {
        materials: mats,
        mesh_materials,
        texture_resources,
        texture_views,
        layered_resources,
    });
    transfer.authored_bone_nodes = Some(bone_nodes.into_iter().collect());
    Ok((transfer, v))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_generic_textured_skin() {
        let bytes = include_bytes!("../tests/fixtures/generic-textured-skin.fbx");
        let texture = include_bytes!("../tests/fixtures/generic-textured-skin.png");
        let expected = include_bytes!("../tests/fixtures/generic-textured-skin.json");
        let original = include_bytes!("../tests/fixtures/generic-textured-skin-associate.fbx");
        let with_associate = decode_generic_skin(original).unwrap();
        let invalid =
            include_bytes!("../tests/fixtures/generic-textured-skin-associate-invalid.fbx");
        assert!(matches!(
            decode_generic_skin(invalid),
            Err(TransferError::Source(
                m2m_fbx_scene::static_editor::ImportError::Acquisition(raw::Error::Capability(
                    "associate differs from exact armature/bone bind pose"
                ))
            ))
        ));
        let transfer = decode_generic_skin(bytes).unwrap();
        // Both actual independently authored FBX variants preserve identical
        // evaluated topology, bind matrices, skin weight rows and pixels. Source
        // digest differs because the ordinary armature matrix is explicitly present.
        let mut a = serde_json::to_value(&transfer).unwrap();
        let mut b = serde_json::to_value(&with_associate).unwrap();
        a["geometry"]["source_sha256"] = serde_json::Value::Null;
        b["geometry"]["source_sha256"] = serde_json::Value::Null;
        assert_eq!(a, b);
        assert!(matches!(
            crate::editor_route::decode_editor_fbx(original).unwrap(),
            crate::editor_route::EditorFbxScene::Skin(_)
        ));
        let m = transfer.legacy_materials.as_ref().unwrap();
        let res = m.texture_resources.as_ref().unwrap();
        assert_eq!(res.images.len(), 1);
        assert_eq!(res.images[0].dimensions, [2, 2]);
        assert_eq!(res.images[0].bytes, texture);
        assert_eq!(m.texture_views.len(), 1);
        let view = &m.texture_views[0];
        assert_eq!((view.slot, view.uv_set, view.srgb), ("map", 0, true));
        assert_eq!(transfer.bindings.len(), 1);
        assert_eq!(
            serde_json::to_value(&transfer).unwrap(),
            serde_json::from_slice::<serde_json::Value>(expected).unwrap()
        );
    }
    // Actual independently authored two-mesh source. Raw source receipt:
    // 325 control points and 455 polygon corners (65 quads + 65 triangles)
    // per mesh, 195 output triangles, 65 mixed weight rows, 130 hard-edge
    // positions, 65 shared bones, two distinct Video/Texture IDs with equal
    // authored PNG content. Counts come from independent FBX inspection,
    // not the old privately retained source or generated native DTO.
    const OWNED_TEXTURED: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/owned-multijoint-textured.fbx");
    const OWNED_PNG_A: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/AuthoredPanelsAColorTest.png");
    const OWNED_PNG_B: &[u8] =
        include_bytes!("../tests/fixtures/owned-interchange/AuthoredPanelsBColorTest.png");

    #[test]
    fn actual_owned_multijoint_ordinary_skinned_material_animation() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/owned-interchange/owned-fixtures-source-manifest.json"
        ))
        .unwrap();
        let sha = Sha256::digest(OWNED_TEXTURED)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        assert_eq!(
            manifest["files"]["owned-multijoint-textured.fbx"]["sha256"].as_str(),
            Some(sha.as_str())
        );
        let bones = manifest["bone_names"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_str().unwrap().replace(':', ""))
            .collect::<Vec<_>>();
        assert_eq!(bones.len(), 65);
        let (s, canonical) = decode_generic_skin_scene(OWNED_TEXTURED).unwrap();
        assert_eq!(s.geometry.source_sha256, sha);
        assert_eq!(s.geometry.meshes.len(), 2);
        assert_eq!(s.bindings.len(), 2);
        let authored = s.authored_bone_nodes.as_ref().unwrap();
        assert_eq!(authored.len(), 65);
        assert_eq!(
            authored
                .iter()
                .map(|&i| s.geometry.nodes[i].name.as_str())
                .collect::<BTreeSet<_>>(),
            bones.iter().map(String::as_str).collect::<BTreeSet<_>>()
        );
        assert_eq!(
            s.geometry
                .meshes
                .iter()
                .map(|m| m.name.as_str())
                .collect::<BTreeSet<_>>(),
            BTreeSet::from(["AuthoredPanelsA", "AuthoredPanelsB"])
        );
        for binding in &s.bindings {
            assert!(binding.deformation.is_none());
            assert_eq!(binding.joints.len(), 65);
            assert_eq!(
                binding.joints.iter().copied().collect::<BTreeSet<_>>(),
                authored.iter().copied().collect::<BTreeSet<_>>()
            );
            let mesh_bind = Affine64(binding.mesh_bind_world.unwrap());
            let world = binding.bone_bind_world.as_ref().unwrap();
            assert_eq!(world.len(), 65);
            assert_eq!(binding.inverse_bind.len(), 65);
            for (bone, inverse) in world.iter().zip(&binding.inverse_bind) {
                let b = Affine64(*bone);
                let g = Affine64(*inverse);
                assert!(b.inverse().is_some() && g.inverse().is_some());
                assert!(b.compose(g).max_abs_difference(mesh_bind) < 1e-6);
            }
            let mesh = &s.geometry.meshes[binding.mesh];
            assert_eq!(mesh.primitives.len(), 1);
            assert_eq!(binding.primitives.len(), 1);
            let primitive = &mesh.primitives[0];
            let skin = &binding.primitives[0];
            assert_eq!(primitive.positions.len(), 585);
            assert_eq!(skin.control_points.len(), 585);
            assert_eq!(skin.skin_indices.len(), 585);
            assert_eq!(skin.skin_weights.len(), 585);
            assert_eq!(
                skin.control_points.iter().copied().collect::<BTreeSet<_>>(),
                (0u32..325).collect()
            );
            let canonical_primitive = &canonical.scene().primitives[skin.primitive];
            assert_eq!(canonical_primitive.positions.len(), 325);
            assert_eq!(canonical_primitive.corner_to_position.len(), 455);
            assert_eq!(canonical_primitive.triangles.len(), 195);
            let normal = primitive.normals.as_ref().unwrap();
            assert_eq!(normal.len(), 585);
            assert_eq!(primitive.uvs.len(), 1);
            let uv = &primitive.uvs[0];
            assert_eq!(
                (uv.set, uv.name.as_str(), uv.values.len()),
                (0, "AuthoredUV", 585)
            );
            let mut first_normals = BTreeMap::<u32, [f64; 3]>::new();
            let mut hard_edges = BTreeSet::new();
            let mut mixed = BTreeSet::new();
            let mut observed_uv = BTreeSet::new();
            for (i, &cp) in skin.control_points.iter().enumerate() {
                let n = normal[i];
                assert!(n.iter().all(|x| x.is_finite()));
                assert!((n.iter().map(|x| x * x).sum::<f64>() - 1.0).abs() < 2e-5);
                let first = first_normals.entry(cp).or_insert(n);
                if n.iter()
                    .zip(first.iter())
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f64>()
                    > 1e-6
                {
                    hard_edges.insert(cp);
                }
                assert!(primitive.positions[i].iter().all(|v| v.is_finite()));
                let u = uv.values[i];
                let x = if (u[0] - 0.1).abs() < 1e-6 {
                    0
                } else {
                    assert!((u[0] - 0.85).abs() < 1e-6);
                    1
                };
                let y = if (u[1] - 0.1).abs() < 1e-6 {
                    0
                } else {
                    assert!((u[1] - 0.8).abs() < 1e-6);
                    1
                };
                observed_uv.insert((x, y));
                // Independently matched every raw cluster/control-point
                // association, not merely sums or count. The raw synthetic
                // mesh's exact five-row grouping is preserved at every
                // expanded triangle corner, including hard edges.
                let current = cp as usize / 5;
                let mut expected = BTreeMap::new();
                if cp % 5 == 4 {
                    expected.insert(bones[current].as_str(), 0.75);
                    expected.insert(bones[(current + 1) % 65].as_str(), 0.25);
                    mixed.insert(cp);
                } else {
                    expected.insert(bones[current].as_str(), 1.0);
                }
                let mut actual = BTreeMap::new();
                for (&joint, &weight) in skin.skin_indices[i].iter().zip(&skin.skin_weights[i]) {
                    assert!(weight.is_finite() && weight >= 0.0);
                    assert!((joint as usize) < binding.joints.len());
                    if weight > 0.0 {
                        let name = s.geometry.nodes[binding.joints[joint as usize]]
                            .name
                            .as_str();
                        assert!(actual.insert(name, weight).is_none());
                    }
                }
                assert_eq!(actual, expected);
            }
            assert_eq!(hard_edges.len(), 130);
            assert_eq!(mixed.len(), 65);
            assert_eq!(
                observed_uv,
                BTreeSet::from([(0, 0), (0, 1), (1, 0), (1, 1)])
            );
        }

        let materials = s.legacy_materials.as_ref().unwrap();
        assert_eq!(materials.materials.len(), 2);
        assert_eq!(materials.mesh_materials.len(), 2);
        assert_eq!(materials.texture_views.len(), 2);
        let resources = materials.texture_resources.as_ref().unwrap();
        assert_eq!(resources.images.len(), 2);
        assert_eq!(resources.textures.len(), 2);
        assert_eq!(resources.bindings.len(), 2);
        let expected = [
            (
                "AuthoredPanelsA",
                "AuthoredPanelsAColor",
                273341380,
                546554715,
                970495133,
                OWNED_PNG_A,
            ),
            (
                "AuthoredPanelsB",
                "AuthoredPanelsBColor",
                718199680,
                211857660,
                930489894,
                OWNED_PNG_B,
            ),
        ];
        for (mesh_name, material_name, material_id, texture_id, video_id, png) in expected {
            let mi = s
                .geometry
                .meshes
                .iter()
                .position(|m| m.name == mesh_name)
                .unwrap();
            let [Some(mat_i)] = materials.mesh_materials[mi].as_slice() else {
                panic!("exact material owner")
            };
            let material = &materials.materials[*mat_i];
            assert_eq!(material.name, material_name);
            assert!(!material.lambert);
            // Both raw authored DiffuseColor and SpecularColor are 0.8000000119.
            // Independent sRGB decoding gives about 0.60382736; raw
            // ShininessExponent=25, ReflectionFactor=0, BumpFactor=0.
            for x in material.color.iter().chain(&material.specular) {
                assert!((x - 0.60382736).abs() < 2e-6);
            }
            assert_eq!(
                (
                    material.opacity,
                    material.shininess,
                    material.reflectivity,
                    material.bump_scale
                ),
                (1., 25., 0., 0.)
            );
            let view = materials
                .texture_views
                .iter()
                .find(|v| v.material == *mat_i)
                .unwrap();
            assert_eq!((view.slot, view.uv_set, view.srgb), ("map", 0, true));
            let t = &resources.textures[view.texture];
            assert_eq!(t.source_id, texture_id);
            let image = &resources.images[t.image];
            assert_eq!(
                (image.video_source_id, image.mime, image.dimensions),
                (video_id, "image/png", [2, 2])
            );
            assert_eq!(image.bytes, png);
            assert!(image.selected_dependency.is_none());
            assert!(resources
                .bindings
                .iter()
                .any(|b| b.material_source_id == material_id
                    && b.texture == view.texture
                    && b.slot == "map"
                    && b.srgb));
        }
        // Two independent source Video identities deliberately have identical
        // pixels; identity must not disappear behind byte deduplication.
        assert_ne!(
            resources.images[0].video_source_id,
            resources.images[1].video_source_id
        );
        assert_eq!(resources.images[0].bytes, resources.images[1].bytes);
        assert_eq!(s.clips.len(), 1);
        assert!((s.clips[0].duration - 2.0).abs() < 2e-5);
        assert_eq!(s.clips[0].channels.len(), 198);
        assert!(s.clips[0]
            .channels
            .iter()
            .all(|c| c.interpolation == "linear"));
        assert!(matches!(
            &s.clips[0].provenance,
            crate::animation::Provenance::Baked {
                sample_rate: Some([30, 1]),
                ..
            }
        ));
        assert!(matches!(
            crate::editor_route::decode_editor_fbx(OWNED_TEXTURED).unwrap(),
            crate::editor_route::EditorFbxScene::Skin(_)
        ));

        // The per-source-material named exporter currently admits a single
        // source mesh only. This is a genuine boundary, not a successful
        // two-mesh source-material roundtrip or a default-material fallback.
        // Legacy multi-mesh ordinary codec has a separate roundtrip below.
        assert!(matches!(
            crate::skin_export::encode_ordinary_direct_skin_source_with_dependencies(
                OWNED_TEXTURED,
                None,
                None,
                crate::flat_export::CanonicalFbxPreset::MetresYUp24DefaultMaterial
            ),
            Err(crate::skin_export::SourceMaterialExportError::Unsupported(
                "one layered source mesh required"
            ))
        ));
        if let Some(dir) = std::env::var_os("M2M_FBX_GENERIC_SKIN_ORACLE") {
            std::fs::write(
                std::path::PathBuf::from(dir).join("owned-transfer.json"),
                serde_json::to_vec(&s).unwrap(),
            )
            .unwrap();
        }
    }

    #[test]
    fn actual_owned_multijoint_legacy_codec_exports_both_meshes() {
        use mesh2motion_rust_fork_desktop_fbx as fbx;
        let original = fbx::load(OWNED_TEXTURED).unwrap();
        let plan = fbx::export::from_loader_scene(&original).unwrap();
        assert_eq!(plan.meshes.len(), 2);
        assert_eq!(plan.bones.len(), 65);
        assert_eq!(plan.materials.len(), 2);
        assert_eq!(plan.textures.len(), 2);
        let encoded = fbx::export::export(&plan).unwrap();
        assert_eq!(&encoded[..23], b"Kaydara FBX Binary  \x00\x1a\x00");
        let reloaded = fbx::load(&encoded).unwrap();
        assert_eq!(reloaded.meshes.len(), 2);
        assert_eq!(reloaded.bones.len(), 65);
        assert_eq!(reloaded.materials.len(), 2);
        assert_eq!(reloaded.textures.len(), 2);
        for mesh in &reloaded.meshes {
            assert_eq!(mesh.vertices.len(), 585);
            assert_eq!(mesh.triangles.len(), 195);
            assert_eq!(mesh.corner_normals.len(), 585);
            assert_eq!(mesh.uvs.len(), 585);
            assert_eq!(mesh.uv_name, "AuthoredUV");
            assert_eq!(mesh.skin.as_ref().unwrap().clusters.len(), 65);
        }
        assert!(reloaded
            .textures
            .iter()
            .all(|t| t.content == OWNED_PNG_A && t.video_edge_count == 1));
        assert_ne!(reloaded.textures[0].video_id, reloaded.textures[1].video_id);
        assert_eq!(reloaded.clips.len(), 1);
        assert!((reloaded.clips[0].duration_s - 2.0).abs() < 2e-5);
    }
}

#[cfg(test)]
mod explicit_skin_mode_tests {
    use super::*;
    #[test]
    fn actual_explicit_normalized_and_rigid_rows_and_negative_modes() {
        let normal = include_bytes!("../tests/fixtures/generic-skin-explicit-normalize.fbx");
        let rigid = include_bytes!("../tests/fixtures/generic-skin-explicit-rigid.fbx");
        let a = decode_generic_skin(normal).unwrap();
        let b = decode_generic_skin(rigid).unwrap();
        let normal = &a.bindings[0].primitives[0];
        let rigid = &b.bindings[0].primitives[0];
        assert_eq!(normal.control_points, rigid.control_points);
        for (i, cp) in normal.control_points.iter().enumerate() {
            let mut active = normal.skin_weights[i]
                .iter()
                .copied()
                .filter(|w| *w > 0.)
                .collect::<Vec<_>>();
            active.sort_by(|x, y| x.total_cmp(y));
            if *cp == 2 {
                assert_eq!(active, vec![1. / 3., 2. / 3.]);
            } else {
                assert_eq!(active, vec![1.]);
            }
            assert_eq!(
                rigid.skin_weights[i]
                    .iter()
                    .copied()
                    .filter(|w| *w > 0.)
                    .collect::<Vec<_>>(),
                vec![1.]
            );
        }
        for bytes in [
            include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-mixed-link-refuse.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-unknown-type-refuse.fbx").as_slice(),
        ] {
            assert!(decode_generic_skin(bytes).is_err());
        }
    }
}

#[cfg(test)]
mod nonordinary_mode_source_transport_tests {
    use super::*;
    #[test]
    fn actual_source_mode_pose_matches_independent_closed_form() {
        let cases = [
            (
                include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
                0,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx").as_slice(),
                1,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx").as_slice(),
                2,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx").as_slice(),
                3,
            ),
        ];
        for (bytes, mode) in cases {
            let (transfer, validated) = decode_unassociated_nonordinary_skin_scene(bytes).unwrap();
            let scene = validated.scene();
            let binding = &scene.bindings[0];
            let skin = &scene.skins[binding.skin.index()];
            let primitive = binding.influences[0].primitive;
            let source = &scene.primitives[primitive.index()];
            assert_eq!(source.positions[2], [1., 1., 0.]);
            let owner = transfer.bindings[0].node;
            let mut pose = (0..scene.nodes.len())
                .map(|i| validated.world(NodeId::new(i as u32)).unwrap())
                .collect::<Vec<_>>();
            let model = pose[owner].compose(
                scene.nodes[owner]
                    .instance
                    .as_ref()
                    .unwrap()
                    .geometry_to_node,
            );
            let BindEvidence::ExplicitWorld { joints, .. } = &binding.evidence else {
                panic!("missing explicit source bind")
            };
            // Actual source geometry-to-joint matrices are used to construct
            // controlled effective geometry-space transforms. No assumed bind
            // identity or sorted cluster rows. Closed forms below are independent.
            let rotation = Affine64([0., 1., 0., -1., 0., 0., 0., 0., 1., 0., 0., 0.]);
            let at_child_pivot = Affine64::translation([0., 1., 0.])
                .compose(rotation)
                .compose(Affine64::translation([0., -1., 0.]));
            let (root, child, expected) = match mode {
                0 => (
                    Affine64::IDENTITY,
                    Affine64::translation([0.1, 0., 0.]),
                    [1.05, 1., 0.],
                ),
                1 => (rotation, Affine64::translation([2., 0., 0.]), [1.5, 1., 0.]),
                2 => {
                    let r = 0.5_f64.sqrt();
                    (Affine64::IDENTITY, at_child_pivot, [r, 1. + r, 0.])
                }
                3 => {
                    let r = 0.5_f64.sqrt();
                    (
                        Affine64::IDENTITY,
                        at_child_pivot,
                        [(0.5 + r) * 0.5, (2.5 + r) * 0.5, 0.],
                    )
                }
                _ => unreachable!(),
            };
            for (slot, effective) in [root, child].into_iter().enumerate() {
                pose[skin.joints[slot].index()] = model
                    .compose(effective)
                    .compose(joints[slot].geometry_to_bone.inverse().unwrap());
            }
            let expected = model.transform_point(expected);
            let actual = validated
                .deform_point(BindingId::new(0), primitive, 2, &pose)
                .unwrap();
            for i in 0..3 {
                assert!(
                    (actual[i] - expected[i]).abs() < 1e-8,
                    "mode {mode} axis {i}: actual {actual:?} expected {expected:?}"
                );
            }
            let plan = m2m_scene_render_plan::plan(
                &validated,
                scene.default_root_set.unwrap(),
                &m2m_scene_render_plan::Capabilities::default(),
                &m2m_scene_render_plan::Limits::default(),
            )
            .unwrap();
            let (batch_index, batch) = plan
                .batches()
                .iter()
                .enumerate()
                .find(|(_, b)| b.binding == Some(BindingId::new(0)) && b.primitive == primitive)
                .unwrap();
            let vertex = batch.vertices.iter().position(|v| v.point == 2).unwrap();
            let rendered = plan.position(batch_index, vertex, &pose, None).unwrap();
            for i in 0..3 {
                assert!(
                    (rendered[i] - expected[i]).abs() < 1e-5,
                    "draw plan mode {mode}: {rendered:?} expected {expected:?}"
                );
            }
        }
    }

    #[test]
    fn exact_unassociated_mode_rows_and_order() {
        let cases = [
            (
                include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
                "total-one",
                [0.25, 0.5],
                [0.25, 0.5],
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx").as_slice(),
                "additive-ordered",
                [2., 0.5],
                [0.5, 0.75],
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx").as_slice(),
                "dual-quaternion",
                [1., 1.],
                [0.5, 0.5],
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx").as_slice(),
                "blended-dual-linear",
                [1., 1.],
                [0.5, 0.5],
            ),
        ];
        for (bytes, mode, single, mixed) in cases {
            assert!(
                decode_generic_skin(bytes).is_err(),
                "ordinary route must stay closed"
            );
            let result = decode_unassociated_nonordinary_skin(bytes).unwrap();
            assert_eq!(result.schema_version, 4);
            let bind = &result.bindings[0];
            assert_eq!(bind.deformation, Some(mode));
            assert_eq!(
                bind.joints
                    .iter()
                    .map(|&j| result.geometry.nodes[j].name.as_str())
                    .collect::<Vec<_>>(),
                ["Root", "Child"],
                "source cluster identities/order must match raw FBX connections",
            );
            for primitive in &bind.primitives {
                for (i, &cp) in primitive.control_points.iter().enumerate() {
                    let pairs = primitive.skin_indices[i]
                        .iter()
                        .copied()
                        .zip(primitive.skin_weights[i])
                        .filter(|(_, w)| *w > 0.)
                        .collect::<Vec<_>>();
                    match cp {
                        0 => assert_eq!(pairs, vec![(0, single[0])]),
                        1 => assert_eq!(pairs, vec![(1, single[1])]),
                        2 => {
                            if mode == "additive-ordered" {
                                assert_eq!(pairs, vec![(0, mixed[0]), (1, mixed[1])]);
                            } else {
                                let mut sorted = pairs;
                                sorted.sort_by_key(|(slot, _)| *slot);
                                assert_eq!(sorted, vec![(0, mixed[0]), (1, mixed[1])]);
                            }
                        }
                        _ => panic!("unexpected source control point"),
                    }
                    if mode == "blended-dual-linear" {
                        assert_eq!(
                            primitive.dq_weights.as_ref().unwrap()[i],
                            [0., 1., 0.5][cp as usize]
                        );
                    } else {
                        assert!(primitive.dq_weights.is_none());
                    }
                }
            }
        }
        for bytes in [
            include_bytes!("../tests/fixtures/generic-skin-mixed-link-refuse.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-unknown-type-refuse.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-textured-skin-associate.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-explicit-normalize.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-skin-explicit-rigid.fbx").as_slice(),
        ] {
            assert!(decode_unassociated_nonordinary_skin(bytes).is_err());
        }
    }
}

#[cfg(test)]
mod animated_morph_tests {
    use super::*;
    #[test]
    fn actual_skinned_animated_morph_source_canonical_geometry() {
        let bytes = include_bytes!("../tests/fixtures/skinned-animated-morph.fbx");
        let (dto, v) = decode_ordinary_animated_morph_skin_scene(bytes).unwrap();
        assert_eq!(dto.schema_version, 6);
        assert_eq!(dto.clips.len(), 1);
        assert!(dto.clips[0]
            .channels
            .iter()
            .any(|c| c.property == "morph_weights" && c.width == 2));
        // Source-only profile must not quietly activate an unqualified host.
        assert!(crate::editor_route::decode_native_retarget_request(bytes).is_err());
        let d = raw::acquire(bytes).unwrap();
        let clip = &v.scene().clips[0];
        let morph = clip
            .channels
            .iter()
            .find(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
            .unwrap();
        let ins = v.scene().nodes[morph.node.index()]
            .instance
            .as_ref()
            .unwrap();
        let mesh = &v.scene().meshes[ins.mesh.index()];
        let order = ["BendCorner", "WidenEdge"].map(|name| {
            mesh.morph_slots
                .iter()
                .position(|v| v.name.as_deref() == Some(name))
                .unwrap()
        });
        let binding = ins.binding.unwrap();
        for frame in 0..=24 {
            let time = frame as f64 / 24.;
            let begin = d.scene.animation_stacks()[0].time_begin;
            let source = d.scene.evaluate(Some(0), time + begin).unwrap();
            let worlds = source
                .nodes
                .iter()
                .skip(1)
                .map(|p| m2m_scene::Affine64(p.node_to_world.0))
                .collect::<Vec<_>>();
            let weights = v
                .sample_morph_weights(m2m_scene::ClipId::new(0), morph.node, time)
                .unwrap();
            let bend = 0.25 + 0.5 * (1. - (2. * time - 1.).abs());
            let widen = 1. - bend;
            assert!((weights[order[0]] - bend).abs() < 1e-6);
            assert!((weights[order[1]] - widen).abs() < 1e-6);
            let mut rows = Vec::new();
            for &p in &mesh.primitives {
                for i in 0..v.scene().primitives[p.index()].positions.len() {
                    rows.push(
                        v.deform_point_at(m2m_scene::ClipId::new(0), binding, p, i, time, &worlds)
                            .unwrap(),
                    );
                }
            }
            let expected = [
                [0., 0., 0.],
                [1. + 0.125 * widen, 0., 0.],
                // Independent Blender Z-up geometry converted into the
                // authored FBX Y-up world: (x,y,z) -> (x,z,-y).
                [1. + 0.125 * widen, 0.25 * bend, -1.],
                [0., 0.125 * bend, -1.],
            ];
            assert!(
                rows.iter().all(|p| expected
                    .iter()
                    .any(|q| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-6))),
                "frame {frame}: {rows:?}"
            );
            assert!(expected.iter().all(|p| rows
                .iter()
                .any(|q| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-6))));
        }
    }
}
#[cfg(test)]
mod combined_morph_source_tests {
    use super::*;
    #[test]
    fn actual_combined_fbx_morph_and_skeletal_source_match_blender() {
        let bytes = include_bytes!("../tests/fixtures/skinned-combined-morph.fbx");
        let (dto, v) = decode_ordinary_animated_morph_skin_scene(bytes).unwrap();
        assert_eq!(dto.schema_version, 6);
        let oracle: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../tests/fixtures/skinned-combined-morph-oracle.json"
        ))
        .unwrap();
        let d = raw::acquire(bytes).unwrap();
        let clip = &v.scene().clips[0];
        let morph = clip
            .channels
            .iter()
            .find(|c| matches!(c.values, m2m_scene::ChannelValue::MorphWeights(_)))
            .unwrap();
        let ins = v.scene().nodes[morph.node.index()]
            .instance
            .as_ref()
            .unwrap();
        let mesh = &v.scene().meshes[ins.mesh.index()];
        let order = ["BendCorner", "WidenEdge"].map(|name| {
            mesh.morph_slots
                .iter()
                .position(|v| v.name.as_deref() == Some(name))
                .unwrap()
        });
        for sample in oracle["samples"].as_array().unwrap() {
            let time = sample["seconds"].as_f64().unwrap();
            let begin = d.scene.animation_stacks()[0].time_begin;
            let source = d.scene.evaluate(Some(0), time + begin).unwrap();
            let worlds = source
                .nodes
                .iter()
                .skip(1)
                .map(|p| m2m_scene::Affine64(p.node_to_world.0))
                .collect::<Vec<_>>();
            let weights = v
                .sample_morph_weights(m2m_scene::ClipId::new(0), morph.node, time)
                .unwrap();
            assert!(order.iter().enumerate().all(|(i, &slot)| (weights[slot]
                - sample["weights"][i].as_f64().unwrap())
            .abs()
                < 2e-6));
            let mut rows = Vec::new();
            for &p in &mesh.primitives {
                for i in 0..v.scene().primitives[p.index()].positions.len() {
                    rows.push(
                        v.deform_point_at(
                            m2m_scene::ClipId::new(0),
                            ins.binding.unwrap(),
                            p,
                            i,
                            time,
                            &worlds,
                        )
                        .unwrap(),
                    );
                }
            }
            let expected = sample["positions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    [
                        p[0].as_f64().unwrap(),
                        p[2].as_f64().unwrap(),
                        -p[1].as_f64().unwrap(),
                    ]
                })
                .collect::<Vec<_>>();
            let near =
                |p: &[f64; 3], q: &[f64; 3]| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-5);
            assert!(
                rows.iter().all(|p| expected.iter().any(|q| near(p, q))),
                "time {time}: {rows:?}, {expected:?}"
            );
            assert!(expected.iter().all(|p| rows.iter().any(|q| near(p, q))));
        }
    }
}
