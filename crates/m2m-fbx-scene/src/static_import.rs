//! Generic bounded static FBX scene importer (H1, M2M-035-HERMES-FBX-COMPLETE).
//!
//! Separately named from `static_editor::import_fixture`, which stays EXACTLY
//! as-is: that API is the private fixture-byte-gated admission (exact known
//! fixture bytes only) and its evidence is preserved untouched. This module is
//! the bounded GENERIC static importer for the smallest exact supported class —
//! ordinary static non-skinned mesh nodes, with no silent data loss.
//!
//! One authoritative raw acquisition (`editor_raw::acquire` — the same checked
//! traversal + raw<->public cross-validation the fixture path uses). The actual
//! source coordinate / units / handedness / time metadata is read from evidence
//! and validated; there are NO hardcoded per-fixture expectations and NO guessed
//! defaults:
//!   * right-handedness comes from the proven `source_space::world_map` parity
//!     kernel (the same verified computation the fixture path uses, reused not
//!     recreated). Static mirrored / left-handed sources retain their source
//!     metadata and are admitted only when the codec's actual mirror/winding
//!     evidence agrees with the authored basis; animated skin semantics remain
//!     separately qualified;
//!   * the pinned converter profile (fbx-rs default RH Y-up / metres /
//!     ModifyGeometry) is verified, and the codec-reported source unit is
//!     cross-checked against the raw `UnitScaleFactor` evidence;
//!   * units and frame rate are taken from the actual source.
//!
//! Everything outside the supported class is an explicit typed refusal:
//! skinned / animated / morph / tangent / camera-light content, and textures in
//! the geometry-only API. Singular or unrepresented geometry attachments,
//! missing or generated normals, more than four UV sets, malformed or ambiguous
//! evidence, inconsistent source coordinate handedness/winding, and
//! resource limits (enforced inside the acquisition). Capabilities that cannot
//! yet be faithfully mapped expose their precise blocker; this is NOT arbitrary
//! FBX support and must not be described as such.
//!
//! The canonical scene is built from the codec-converted public scene and
//! cross-checked (validated world / geometry vs the codec node matrices) exactly
//! as the fixture path does, so behavioural equivalence for the qualified
//! fixtures is directly testable. Independent Blender oracle qualification for
//! additional axes / units / shapes is a separate, explicitly scoped step (it
//! needs real Blender evidence, which HAL sequences).

use crate::source_space::{self, RawSourceAxes, SignedSourceAxis};
use crate::static_editor::{
    ImportError, IndexedAttribute, MaterialEvidence, MeshProvenance, NamedUvProvenance,
    NodeProvenance, StaticEditorScene, Unsupported,
};
use fbx_rs::{CoordinateAxes, LoadOptions, SpaceConversion};
use m2m_scene as scene;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Diagnostic, Scalar,
};
use sha2::{Digest, Sha256};

fn reject<T>(reason: &'static str) -> Result<T, ImportError> {
    Err(ImportError::Evidence(reason))
}
fn coord_profile<T>() -> Result<T, ImportError> {
    Err(ImportError::Unsupported(vec![
        Unsupported::SourceCoordinateProfile,
    ]))
}
fn node_id(i: usize) -> Result<scene::NodeId, ImportError> {
    i.checked_sub(1)
        .and_then(|i| u32::try_from(i).ok())
        .map(scene::NodeId::new)
        .ok_or(ImportError::Evidence("invalid public source node index"))
}
fn scalar_int(v: &Scalar) -> Option<i64> {
    match *v {
        Scalar::I32(x) => Some(i64::from(x)),
        Scalar::I64(x) => Some(x),
        _ => None,
    }
}
fn scalar_value(v: &Scalar) -> f64 {
    match *v {
        Scalar::I32(x) => f64::from(x),
        Scalar::I64(x) => x as f64,
        Scalar::F32(v) => f64::from(f32::from_bits(v)),
        Scalar::F64(v) => f64::from_bits(v),
    }
}
fn setting<'a>(d: &'a Diagnostic, name: &[u8]) -> Option<&'a Scalar> {
    d.evidence
        .settings
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| match p.values.as_slice() {
            [v] => Some(v),
            _ => None,
        })
}
fn near(a: scene::Affine64, b: scene::Affine64) -> bool {
    a.max_abs_difference(b) < 1e-7
}
/// Corner-indexed attribute -> (provenance pool, per-corner expansion), the same
/// extent/value validation the fixture path applies. Mirrored (trivial, stable)
/// rather than reached through a second authority.
/// Check raw layer inventory against the converter's exact effective UV0 association.
pub fn tangent_layer_blockers(
    m: &fbx_rs::Mesh,
    source: &mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::Object,
    unrepresented_sampling: bool,
) -> Vec<Unsupported> {
    let mut unsupported = vec![];
    if source.geometry_layers.iter().any(|(n, i)| {
        matches!(
            n.as_slice(),
            b"LayerElementTangent" | b"LayerElementBinormal"
        ) && *i != 0
    }) {
        unsupported.push(Unsupported::UnlinkedTangentFrame);
    }
    let count = |name: &[u8]| {
        source
            .geometry_layers
            .iter()
            .filter(|(n, _)| n.as_slice() == name)
            .count()
    };
    let tangents = count(b"LayerElementTangent");
    let binormals = count(b"LayerElementBinormal");
    let effective_t = m.uv_sets().iter().filter(|u| u.tangent().is_some()).count();
    let effective_b = m
        .uv_sets()
        .iter()
        .filter(|u| u.bitangent().is_some())
        .count();
    if tangents != effective_t || binormals != effective_b {
        unsupported.push(Unsupported::UnlinkedTangentFrame);
    }
    if tangents + binormals > 0 {
        let single = m
            .uv_sets()
            .first()
            .is_some_and(|u| u.tangent().is_some() && u.bitangent().is_some());
        if tangents != 1 || binormals != 1 || !single {
            unsupported.push(Unsupported::IncompleteTangentFrame);
        }
        if unrepresented_sampling {
            unsupported.push(Unsupported::UnrepresentedTangentSampling);
        }
    }
    unsupported
}
/// Requires a checked UV0 layer profile. Both authored FBX axes are used
/// to retain handedness; no derivative/frame-generation fallback.
pub fn project_source_tangent_frame(
    m: &fbx_rs::Mesh,
    normals: Option<&[[f64; 3]]>,
    count: usize,
) -> Result<Option<Vec<[f64; 4]>>, ImportError> {
    match m.uv_sets().first().map(|u| (u.tangent(), u.bitangent())) {
        Some((Some(t), Some(b))) => {
            let n = normals.ok_or(ImportError::Evidence(
                "tangent frame requires authored normals",
            ))?;
            if n.len() != count {
                return Err(ImportError::Evidence("tangent frame normal extent"));
            }
            let (_, ts) = indexed(t.values(), t.indices(), count)?;
            let (_, bs) = indexed(b.values(), b.indices(), count)?;
            Ok(Some(
                n.iter()
                    .copied()
                    .zip(ts)
                    .zip(bs)
                    .map(|((n, t), b)| {
                        mesh2motion_rust_fork_desktop_fbx::tangent_frame::authored_to_gltf(n, t, b)
                            .map_err(|_| {
                                ImportError::Unsupported(vec![
                                    Unsupported::NonorthogonalTangentFrame,
                                ])
                            })
                    })
                    .collect::<Result<Vec<_>, ImportError>>()?,
            ))
        }
        Some((None, None)) | None => Ok(None),
        _ => Err(ImportError::Unsupported(vec![
            Unsupported::IncompleteTangentFrame,
        ])),
    }
}
fn indexed<const N: usize>(
    values: &[[f64; N]],
    indices: &[u32],
    corners: usize,
) -> Result<(IndexedAttribute<N>, Vec<[f64; N]>), ImportError> {
    if indices.len() != corners || values.iter().flatten().any(|v| !v.is_finite()) {
        return reject("invalid source corner attribute extent/value");
    }
    let expanded = indices
        .iter()
        .map(|&i| {
            values.get(i as usize).copied().ok_or(ImportError::Evidence(
                "source corner attribute index outside pool",
            ))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((
        IndexedAttribute {
            values: values.to_vec(),
            corner_indices: indices.to_vec(),
        },
        expanded,
    ))
}

/// Read one authored signed source axis from evidence; missing/invalid is a
/// precise evidence refusal (the acquisition already bounds component/sign, so
/// this re-checks rather than trusting a default).
fn signed_axis(component: Option<i64>, sign: Option<i64>) -> Result<SignedSourceAxis, ImportError> {
    let c = component.ok_or(ImportError::Evidence("missing source axis component"))?;
    let s = sign.ok_or(ImportError::Evidence("missing source axis sign"))?;
    if !(0..=2).contains(&c) || !matches!(s, -1 | 1) {
        return Err(ImportError::Evidence("invalid source axis component/sign"));
    }
    Ok(SignedSourceAxis {
        component: c as u8,
        sign: s as i8,
    })
}
fn to_axis(a: &SignedSourceAxis) -> scene::Axis {
    match (a.component, a.sign) {
        (0, 1) => scene::Axis::PosX,
        (0, -1) => scene::Axis::NegX,
        (1, 1) => scene::Axis::PosY,
        (1, -1) => scene::Axis::NegY,
        (2, 1) => scene::Axis::PosZ,
        (2, -1) => scene::Axis::NegZ,
        // signed_axis already rejected every other combination.
        _ => scene::Axis::PosX,
    }
}

/// fbx-rs 0.1.4 normalizes a source unit close to a decimal power before
/// applying geometry conversion (canon_scene / scene_node::round_if_near).
/// Preserve the authored raw factor separately. Match that pinned rule,
/// not an arbitrary epsilon that would accept a different converter profile.
fn codec_effective_unit(authored: f64) -> f64 {
    const TARGETS: [f64; 19] = [
        0., 1e-8, 1e-7, 1e-6, 1e-5, 1e-4, 1e-3, 1e-2, 1e-1, 1., 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7,
        1e8, 1e9,
    ];
    const REL: f64 = 9.536_743_164_062_5e-7;
    const FLOOR: f64 = 7.523_163_845_262_64e-37;
    for target in TARGETS {
        let extent = (target * REL).max(FLOOR);
        if authored >= target - extent && authored <= target + extent {
            return target;
        }
    }
    authored
}
/// Verify the pinned converter profile and that the codec-reported source unit
/// matches the raw `UnitScaleFactor` evidence (no silent default, no second
/// transform). Mirrors the fixture path's converter check, generalized to read
/// the actual factor instead of comparing against a per-fixture constant.
fn verify_converter_profile(d: &Diagnostic, source_unit: f64) -> Result<(), ImportError> {
    let options = LoadOptions::default();
    let actual = d.scene.settings();
    if options.target_axes != CoordinateAxes::RIGHT_HANDED_Y_UP
        || actual.axes() != options.target_axes
        || options.target_unit_meters != 1.
        || options.space_conversion != SpaceConversion::ModifyGeometry
    {
        return coord_profile();
    }
    // fbx-rs canon_scene records the SOURCE meters-per-unit here; it must agree
    // with the raw evidence factor (UnitScaleFactor * 0.01), exactly as the
    // fixture witness requires.
    if actual.unit_meters() != codec_effective_unit(source_unit) || actual.unit_meters() <= 0. {
        return coord_profile();
    }
    Ok(())
}

/// Bounded generic static FBX scene admission. Returns the same canonical
/// `StaticEditorScene` type as the fixture path, built from the actual source
/// metadata, or an explicit typed refusal. See the module doc for the supported
/// class and the refusals.
pub fn import_static_scene(bytes: &[u8]) -> Result<StaticEditorScene, ImportError> {
    // One authoritative raw acquisition: checked traversal + raw<->public
    // cross-validation + resource limits (size/depth/records) inside acquire.
    let d = raw::acquire(bytes).map_err(ImportError::Acquisition)?;
    import_static_geometry(bytes, &d, false, false, false)
}

/// Geometry for material-aware transfer; the caller owns the same checked
/// diagnostic and MUST project every material/texture binding before exposure.
pub fn import_static_material_geometry(
    bytes: &[u8],
) -> Result<(Diagnostic, StaticEditorScene), ImportError> {
    let d = raw::acquire_texture_sampler_evidence(bytes).map_err(ImportError::Acquisition)?;
    let geometry = import_static_geometry(bytes, &d, true, false, false)?;
    Ok((d, geometry))
}

/// Independently qualified source geometry inspection for authored blend
/// channels. The editor admission remains separate until the actual native
/// and legacy host rendering/rigging/export paths preserve all target data.
pub fn inspect_static_morph_geometry(
    bytes: &[u8],
) -> Result<(Diagnostic, StaticEditorScene), ImportError> {
    let d = raw::acquire_texture_sampler_evidence(bytes).map_err(ImportError::Acquisition)?;
    let geometry = import_static_geometry(bytes, &d, true, true, false)?;
    Ok((d, geometry))
}
/// Native source-only static morph geometry with authored animation objects.
/// Callers must separately authenticate every animation channel and preserve
/// those channels in the resulting native transfer.
pub fn inspect_static_animated_morph_geometry(
    bytes: &[u8],
) -> Result<(Diagnostic, StaticEditorScene), ImportError> {
    let d = raw::acquire_texture_sampler_evidence(bytes).map_err(ImportError::Acquisition)?;
    let geometry = import_static_geometry(bytes, &d, true, true, true)?;
    Ok((d, geometry))
}
fn import_static_geometry(
    bytes: &[u8],
    d: &Diagnostic,
    allow_materials: bool,
    allow_morphs: bool,
    allow_animation: bool,
) -> Result<StaticEditorScene, ImportError> {
    let s = &d.scene;

    // Capability refusals are computed on the ACTUAL source and public
    // inventories — never guessed from filenames or fixture identity.
    let mut unsupported = Vec::new();
    if !s.skin_clusters().is_empty()
        || !s.skin_deformers().is_empty()
        || !s.bones().is_empty()
        || (!allow_morphs && !s.poses().is_empty())
        || !d.clusters.is_empty()
        || !d.skins.is_empty()
    {
        unsupported.push(Unsupported::SkinAndAssociateSemantics);
    }
    if allow_morphs {
        crate::morph_projection::verify_redundant_static_morph_poses(d)?;
    }
    if !allow_animation
        && (!s.animation_stacks().is_empty()
            || !s.animation_layers().is_empty()
            || !s.animation_values().is_empty()
            || !s.animation_curves().is_empty()
            || !d.tracks.is_empty())
    {
        unsupported.push(Unsupported::Animation);
    }
    if !allow_materials
        && (!s.materials().is_empty()
            || !s.textures().is_empty()
            || s.meshes().iter().any(|m| !m.materials().is_empty())
            || s.nodes().iter().any(|n| !n.materials().is_empty()))
    {
        unsupported.push(Unsupported::MaterialOrTexture);
    }
    if !s.blend_deformers().is_empty()
        || !s.blend_channels().is_empty()
        || !s.blend_shapes().is_empty()
        || s.meshes().iter().any(|m| !m.blend_deformers().is_empty())
    {
        if !allow_morphs {
            unsupported.push(Unsupported::MorphOrColor);
        } else {
            crate::morph_projection::verify_morph_inventory(d)?;
        }
    }
    // The historical FBXLoader uses one opaque RGB vertex-color set,
    // interpreted as sRGB. Other alpha, multi-set and layered interactions
    // are not silently discarded or guessed.
    if s.meshes().iter().any(|m| m.color_sets().len() > 1) {
        unsupported.push(Unsupported::MultipleVertexColorSets);
    }
    if s.meshes().iter().any(|m| {
        m.color_sets().iter().any(|c| {
            c.color()
                .values()
                .iter()
                .any(|v| !v.iter().all(|n| n.is_finite() && (0. ..=1.).contains(n)) || v[3] != 1.)
        })
    }) {
        unsupported.push(Unsupported::NonopaqueOrOutOfRangeVertexColor);
    }
    if s.meshes().iter().any(|m| !m.color_sets().is_empty())
        && s.textures().iter().any(|t| t.is_layered())
    {
        unsupported.push(Unsupported::LayeredVertexColor);
    }
    for m in s.meshes() {
        let source = d
            .evidence
            .objects
            .iter()
            .find(|o| o.kind == b"Geometry" && m.source_id() == Some(o.id.0))
            .ok_or(ImportError::Evidence(
                "missing raw mesh attribute inventory",
            ))?;
        let count = |name: &[u8]| {
            source
                .geometry_layers
                .iter()
                .filter(|(n, _)| n.as_slice() == name)
                .count()
        };
        if source
            .geometry_layers
            .iter()
            .any(|(n, i)| n.as_slice() == b"LayerElementColor" && *i != 0)
        {
            unsupported.push(Unsupported::UnlinkedVertexColor);
        }
        if count(b"LayerElementColor") != m.color_sets().len() {
            unsupported.push(Unsupported::UnlinkedVertexColor);
        }
        unsupported.extend(tangent_layer_blockers(
            m,
            source,
            s.textures().iter().any(|t| t.is_layered()),
        ));
    }
    if !s.cameras().is_empty() || !s.lights().is_empty() {
        unsupported.push(Unsupported::NodeAttribute);
    }
    if !s.warnings().is_empty() || !s.unsupported().is_empty() {
        unsupported.push(Unsupported::SourceWarning);
    }
    if !unsupported.is_empty() {
        return Err(ImportError::Unsupported(unsupported));
    }

    // This scope owns exactly Mesh Geometry and Model objects, so unmodeled
    // attributes/materials cannot silently disappear from the domain scene.
    if d.evidence.objects.iter().any(|o| {
        !matches!(
            (o.kind.as_slice(), o.subtype.as_slice()),
            (b"Geometry", b"Mesh") | (b"Model", b"Mesh" | b"Null") | (b"NodeAttribute", b"Null")
        ) && !(allow_morphs
            && matches!(
                (o.kind.as_slice(), o.subtype.as_slice()),
                (b"Geometry", b"Shape")
                    | (b"Deformer", b"BlendShape" | b"BlendShapeChannel")
                    | (b"Pose", b"BindPose")
            ))
            && !(allow_materials
                && matches!(
                    o.kind.as_slice(),
                    b"Material" | b"Texture" | b"Video" | b"LayeredTexture"
                ))
            && !(allow_animation
                && matches!(
                    o.kind.as_slice(),
                    b"AnimationStack"
                        | b"AnimationLayer"
                        | b"AnimationCurveNode"
                        | b"AnimationCurve"
                ))
    }) {
        return Err(ImportError::Unsupported(vec![
            Unsupported::UnknownSourceObject,
        ]));
    }
    if d.nodes.len() != s.nodes().len() || d.meshes.len() != s.meshes().len() {
        return reject("public/source inventory mismatch");
    }

    // ---- Actual source coordinate / units / handedness / time metadata ----
    let right = signed_axis(
        setting(d, b"CoordAxis").and_then(scalar_int),
        setting(d, b"CoordAxisSign").and_then(scalar_int),
    )?;
    let up = signed_axis(
        setting(d, b"UpAxis").and_then(scalar_int),
        setting(d, b"UpAxisSign").and_then(scalar_int),
    )?;
    let front = signed_axis(
        setting(d, b"FrontAxis").and_then(scalar_int),
        setting(d, b"FrontAxisSign").and_then(scalar_int),
    )?;
    let raw_factor = setting(d, b"UnitScaleFactor")
        .map(scalar_value)
        .ok_or(ImportError::Evidence("missing UnitScaleFactor evidence"))?;
    if !raw_factor.is_finite() || raw_factor <= 0. {
        return reject("non-finite or non-positive UnitScaleFactor");
    }
    // Source meters per unit, kept distinct from the author metadata (the
    // codec records the source unit in its settings getter).
    let source_unit = raw_factor * 0.01;
    verify_converter_profile(d, source_unit)?;

    // The pinned decoder converts the complete signed source basis to its
    // RH target and mirrors/reverses face corners on a handedness change.
    // Keep source metadata; do not reapply the coordinate map.
    let axes = RawSourceAxes { right, up, front };
    let target_unit = LoadOptions::default().target_unit_meters;
    let (_, source_mirrored) = source_space::world_map_and_handedness(
        axes,
        codec_effective_unit(source_unit) / target_unit,
    )
    .map_err(|_| ImportError::Evidence("invalid source coordinate basis"))?;

    let frame_rate =
        crate::source_time::qualified_frame_rate(d).map_err(ImportError::SourceTime)?;

    // ---- Converter synthetic root qualification (mirror the fixture path) ----
    let root = s
        .nodes()
        .first()
        .ok_or(ImportError::Evidence("missing actual converter root"))?;
    if root.source_id().is_some()
        || root.parent().is_some()
        || root.mesh().is_some()
        || root.bone().is_some()
        || root.camera().is_some()
        || root.light().is_some()
        || !root.materials().is_empty()
        || !near(
            scene::Affine64(root.node_to_parent().0),
            scene::Affine64::IDENTITY,
        )
        || !near(
            scene::Affine64(root.node_to_world().0),
            scene::Affine64::IDENTITY,
        )
        || !near(
            scene::Affine64(root.geometry_to_node().0),
            scene::Affine64::IDENTITY,
        )
    {
        return reject("unqualified converter synthetic root");
    }

    // ---- Canonical scene from the ACTUAL source metadata ----
    let mut out = scene::Scene {
        source: scene::SourceIdentity {
            format: "FBX".into(),
            version: d.evidence.version.to_string(),
            content_sha256: Some(Sha256::digest(bytes).into()),
            space: Some(scene::SourceSpace {
                right: to_axis(&right),
                up: to_axis(&up),
                forward: to_axis(&front),
                unit_meters: source_unit,
                frame_rate: Some(frame_rate),
            }),
        },
        ..scene::Scene::default()
    };

    let mut roots = Vec::new();
    let mut node_provenance = Vec::new();
    for (i, n) in s.nodes().iter().enumerate().skip(1) {
        let identity = &d.nodes[i];
        let source = identity.source.ok_or(ImportError::Unsupported(vec![
            Unsupported::GeneratedOrHiddenNode,
        ]))?;
        if !n.visible()
            || n.source_id() != Some(source.0)
            || identity.index != i
            || n.bone().is_some()
            || n.camera().is_some()
            || n.light().is_some()
        {
            return Err(ImportError::Unsupported(vec![
                Unsupported::GeneratedOrHiddenNode,
            ]));
        }
        let raw_parent = identity
            .authored_parent
            .ok_or(ImportError::Evidence("source parent absent"))?;
        let pub_parent = n
            .parent()
            .ok_or(ImportError::Evidence("effective parent absent"))?;
        let id = node_id(i)?;
        let parent = if pub_parent == 0 {
            if raw_parent != raw::SourceId(0) {
                return reject("actual source root mismatch");
            }
            roots.push(id);
            None
        } else {
            if d.nodes.get(pub_parent).and_then(|p| p.source) != Some(raw_parent) {
                return reject("actual source/effective parent identity differs");
            }
            Some(node_id(pub_parent)?)
        };
        let local = scene::Affine64(n.node_to_parent().0);
        if local.inverse().is_none() {
            return reject("nonfinite/singular local");
        }
        let actual_world = scene::Affine64(n.node_to_world().0);
        let geometry = scene::Affine64(n.geometry_to_node().0);
        // Retain the exact source attachment. Mesh-only valid invertible
        // geometry transforms are represented by the existing canonical node
        // matrix, not baked away here. Hosts flatten with inverse-transpose
        // normals and determinant-aware winding.
        if geometry.inverse().is_none()
            || (n.mesh().is_none() && !near(geometry, scene::Affine64::IDENTITY))
            || !near(
                actual_world.compose(geometry),
                scene::Affine64(n.geometry_to_world().0),
            )
        {
            return Err(ImportError::Unsupported(vec![
                Unsupported::AuthoredGeometryAttachment,
            ]));
        }
        let instance = n
            .mesh()
            .map(|mesh| {
                u32::try_from(mesh)
                    .map(|id| scene::MeshInstance {
                        mesh: scene::MeshId::new(id),
                        geometry_to_node: geometry,
                        binding: None,
                        morph_weights: None,
                    })
                    .map_err(|_| ImportError::Evidence("mesh index exceeds supported range"))
            })
            .transpose()?;
        out.nodes.push(scene::Node {
            name: n.name().to_owned(),
            source_id: Some(source.0.to_string()),
            parent,
            local,
            instance,
        });
        node_provenance.push(NodeProvenance {
            id,
            source,
            public_index: i,
            authored_parent: raw_parent,
        });
    }
    if roots.is_empty() {
        return reject("no source roots");
    }
    out.roots.push(scene::RootSet {
        name: "FBX source roots".into(),
        roots,
    });
    out.default_root_set = Some(scene::RootSetId::new(0));

    let mut mesh_provenance = Vec::new();
    let mut morph_budget = 0usize;
    for (i, m) in s.meshes().iter().enumerate() {
        if m.reversed_winding() != source_mirrored {
            return reject("source coordinate handedness differs from codec face winding evidence");
        }
        let identity = &d.meshes[i];
        if identity.index != i
            || m.source_id() != Some(identity.source.0)
            || m.instances() != identity.instances
            || m.instances().is_empty()
        {
            return reject("mesh identity or attachment mismatch");
        }
        if m.num_vertices() != m.positions().values().len()
            || m.num_corners() != m.positions().indices().len()
            || m.num_vertices() == 0
            || m.num_corners() == 0
        {
            return reject("source mesh position/corner inventory");
        }
        let count = m.num_corners();
        let mut polygon_ranges = Vec::new();
        let mut cursor = 0usize;
        for face in m.faces() {
            if face.begin as usize != cursor || face.count < 3 {
                return reject("source polygons not contiguous");
            }
            cursor = cursor
                .checked_add(face.count as usize)
                .ok_or(ImportError::Evidence("polygon count overflow"))?;
            polygon_ranges.push((face.begin, face.count));
        }
        if cursor != count || m.triangles().len() % 3 != 0 {
            return reject("source polygon/triangle extent mismatch");
        }
        let triangles = m.triangles().as_chunks::<3>().0.to_vec();
        let (normal_evidence, corner_normals) = if let Some(n) = m.normals() {
            let (provenance, values) = indexed(n.values(), n.indices(), count)?;
            (Some(provenance), Some(values))
        } else {
            (None, None)
        };
        let corner_tangents = project_source_tangent_frame(m, corner_normals.as_deref(), count)?;
        let colors = m
            .color_sets()
            .first()
            .map(|set| {
                let (_, corners) = indexed(set.color().values(), set.color().indices(), count)?;
                Ok::<_, ImportError>(scene::ColorSet {
                    set: 0,
                    name: set.name().to_owned(),
                    components: scene::ColorComponents::Rgba,
                    color_space: scene::ColorSpace::Srgb,
                    corners,
                })
            })
            .transpose()?
            .into_iter()
            .collect::<Vec<_>>();
        let mut uv_sets = Vec::new();
        let mut uv_provenance = Vec::new();
        for (u, uv) in m.uv_sets().iter().enumerate() {
            let set = u16::try_from(u)
                .map_err(|_| ImportError::Evidence("UV set index exceeds supported range"))?;
            let (provenance, corners) = indexed(uv.uv().values(), uv.uv().indices(), count)?;
            uv_sets.push(scene::UvSet {
                set,
                name: uv.name().to_owned(),
                corners,
            });
            uv_provenance.push(NamedUvProvenance {
                set,
                name: uv.name().to_owned(),
                indexed: provenance,
            });
        }
        // Smallest exact class: hard (authored, non-generated) normals and
        // zero through four UV sets. The UV set NAME is source evidence and is
        // preserved as-is (not forced to a fixture-specific literal).
        if m.normals().is_none() || m.generated_normals() {
            return reject("source requires hard authored (non-generated) normals");
        }
        if uv_sets.len() > 4 {
            return reject("source exceeds four editor UV channels");
        }
        let mesh = scene::MeshId::new(
            u32::try_from(i).map_err(|_| ImportError::Evidence("mesh index overflow"))?,
        );
        let mut grouped = std::collections::BTreeMap::<Option<usize>, Vec<[u32; 3]>>::new();
        if allow_materials && !m.materials().is_empty() {
            for instance in m.instances() {
                let node = s
                    .nodes()
                    .get(*instance)
                    .ok_or(ImportError::Evidence("material instance"))?;
                if !node.materials().is_empty() && node.materials() != m.materials() {
                    return reject("material slots vary between instances");
                }
            }
            if m.face_material().len() != m.faces().len() {
                return reject("source face material extent");
            }
            let mut face = 0usize;
            for triangle in triangles {
                while face < m.faces().len()
                    && triangle[0] >= m.faces()[face].begin + m.faces()[face].count
                {
                    face += 1
                }
                let f = m
                    .faces()
                    .get(face)
                    .ok_or(ImportError::Evidence("triangle material face"))?;
                if triangle
                    .iter()
                    .any(|i| *i < f.begin || *i >= f.begin + f.count)
                {
                    return reject("triangle crosses material face");
                }
                let slot = *m
                    .face_material()
                    .get(face)
                    .ok_or(ImportError::Evidence("polygon material slot"))?
                    as usize;
                let material = *m
                    .materials()
                    .get(slot)
                    .ok_or(ImportError::Evidence("mesh material slot"))?;
                if material >= s.materials().len() {
                    return reject("material source index");
                }
                grouped.entry(Some(material)).or_default().push(triangle);
            }
        } else {
            if allow_materials
                && m.instances()
                    .iter()
                    .any(|i| s.nodes().get(*i).is_some_and(|n| !n.materials().is_empty()))
            {
                return reject("node material missing mesh association");
            }
            grouped.insert(None, triangles);
        }
        let morphs = if allow_morphs {
            Some(crate::morph_projection::project_mesh_morphs(
                d,
                m,
                &mut morph_budget,
                grouped.len(),
            )?)
        } else {
            None
        };
        let mut primitives = Vec::new();
        let mut materials = Vec::new();
        for (mat, triangles) in grouped {
            let primitive = scene::PrimitiveId::new(
                u32::try_from(out.primitives.len())
                    .map_err(|_| ImportError::Evidence("primitive index overflow"))?,
            );
            primitives.push(primitive);
            materials.push(mat);
            out.primitives.push(scene::Primitive {
                positions: m.positions().values().to_vec(),
                corner_to_position: m.positions().indices().to_vec(),
                triangles,
                corner_normals: corner_normals.clone(),
                corner_tangents: corner_tangents.clone(),
                color_sets: colors.clone(),
                uv_sets: uv_sets.clone(),
                morph_targets: morphs.as_ref().map_or_else(Vec::new, |m| m.targets.clone()),
                material: None,
            });
        }
        let primitive = *primitives
            .first()
            .ok_or(ImportError::Evidence("empty material primitives"))?;
        out.meshes.push(scene::Mesh {
            name: m.name().to_owned(),
            primitives,
            morph_slots: morphs.as_ref().map_or_else(Vec::new, |m| m.slots.clone()),
            default_morph_weights: morphs
                .filter(|m| !m.defaults.is_empty())
                .map(|m| m.defaults),
        });
        mesh_provenance.push(MeshProvenance {
            mesh,
            primitive,
            source: identity.source,
            source_instances: m
                .instances()
                .iter()
                .copied()
                .map(node_id)
                .collect::<Result<Vec<_>, _>>()?,
            polygon_ranges,
            normals: normal_evidence,
            normals_generated: m.generated_normals(),
            uvs: uv_provenance,
            reversed_winding: m.reversed_winding(),
            material: if allow_materials {
                MaterialEvidence::SeparatedMaterialBindings(materials)
            } else {
                MaterialEvidence::NoAuthoredMaterial
            },
        });
    }

    let validated = out
        .validate(&scene::Limits::default())
        .map_err(ImportError::Validation)?;
    for p in &node_provenance {
        let n = &s.nodes()[p.public_index];
        if validated
            .world(p.id)
            .is_none_or(|w| !near(w, scene::Affine64(n.node_to_world().0)))
        {
            return reject("validated/public world transform mismatch");
        }
        if n.mesh().is_some()
            && validated
                .geometry_world(p.id)
                .is_none_or(|w| !near(w, scene::Affine64(n.geometry_to_world().0)))
        {
            return reject("validated/public geometry world mismatch");
        }
    }
    Ok(StaticEditorScene::from_parts(
        validated,
        node_provenance,
        mesh_provenance,
    ))
}

#[cfg(test)]
mod coordinate_snap_tests {
    use super::codec_effective_unit;
    #[test]
    fn exact_pinned_unit_normalization_and_non_decimal_preservation() {
        assert_eq!(codec_effective_unit(0.9999999776482582 * 0.01), 0.01);
        assert_eq!(codec_effective_unit(10.000000149011612 * 0.01), 0.1);
        assert_eq!(codec_effective_unit(100. * 0.01), 1.);
        assert_eq!(codec_effective_unit(0.012345), 0.012345);
        assert_eq!(codec_effective_unit(0.0100001), 0.0100001);
        assert_eq!(codec_effective_unit(1e-39), 0.);
    }
}
