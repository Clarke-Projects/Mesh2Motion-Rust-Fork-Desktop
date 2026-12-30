//! Normal desktop FBX import authority. Only the Rust decoder is selected;
//! independently qualified exact source classes and the bounded generic
//! static class are recognized by bytes, not by filename or a QA variable.
use crate::{
    decode_static_fixture, decode_static_scene,
    phong_scene_transfer::{decode_known_phong, PhongSceneTransfer},
    skin_scene_transfer::{decode_known_animated, decode_known_bind, SkinSceneTransfer},
    StaticTransfer, TransferError, MAX_INPUT,
};
use m2m_fbx_scene::{node_graph::KnownGraphFixture, uv_graph::KnownUvFixture};
use serde::Serialize;

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum EditorFbxScene {
    Static(StaticTransfer),
    Phong(PhongSceneTransfer),
    Skin(SkinSceneTransfer),
    GenericStatic(crate::generic_static_scene::GenericStaticSceneTransfer),
    SkeletonAnimation(crate::ordinary_animation_source::SkeletonAnimationTransfer),
}
impl EditorFbxScene {
    pub fn geometry(&self) -> &StaticTransfer {
        match self {
            Self::Static(s) => s,
            Self::Phong(p) => &p.geometry,
            Self::Skin(p) => &p.geometry,
            Self::GenericStatic(p) => &p.geometry,
            Self::SkeletonAnimation(p) => &p.geometry,
        }
    }
}
pub use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::RetargetSkinMode;
/// Immutable provenance for a native Retarget import. Construction is private:
/// exact source bytes cannot be paired with an unrelated schema-4 transfer.
#[derive(Debug)]
pub struct AuthenticatedRetargetFbx {
    mode: RetargetSkinMode,
    source_bytes: Box<[u8]>,
    canonical_scene: m2m_scene::ValidatedScene,
    attachment: RetargetFbxAttachment,
    dependencies: Option<crate::selected_dependencies::SelectedDependencies>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct RetargetFbxAttachment {
    pub node: usize,
    pub mesh: usize,
    pub geometry_to_node: [f64; 12],
    pub mesh_bind_world: [f64; 12],
}
impl AuthenticatedRetargetFbx {
    pub fn mode(&self) -> RetargetSkinMode {
        self.mode
    }
    pub fn source_bytes(&self) -> &[u8] {
        &self.source_bytes
    }
    pub fn dependencies(&self) -> Option<&crate::selected_dependencies::SelectedDependencies> {
        self.dependencies.as_ref()
    }
    pub fn attachment(&self) -> &RetargetFbxAttachment {
        &self.attachment
    }
    /// Exact scene from the same raw-qualified acquisition as this transfer;
    /// do not reconstruct f64 influence rows or bind matrices from DTOs.
    pub fn canonical_scene(&self) -> &m2m_scene::ValidatedScene {
        &self.canonical_scene
    }
}
/// Ordinary layered source cannot roundtrip through glTF. Retain the exact
/// admitted byte slice and canonical rest scene for source-material FBX.
#[derive(Debug)]
pub struct AuthenticatedOrdinaryMaterialFbx {
    source_bytes: Box<[u8]>,
    canonical_scene: m2m_scene::ValidatedScene,
    dependencies: Option<crate::selected_dependencies::SelectedDependencies>,
    layered: bool,
}
impl AuthenticatedOrdinaryMaterialFbx {
    pub fn is_layered(&self) -> bool {
        self.layered
    }
    pub fn dependencies(&self) -> Option<&crate::selected_dependencies::SelectedDependencies> {
        self.dependencies.as_ref()
    }
    pub fn source_bytes(&self) -> &[u8] {
        &self.source_bytes
    }
    pub fn canonical_scene(&self) -> &m2m_scene::ValidatedScene {
        &self.canonical_scene
    }
}
#[derive(Debug)]
pub struct NativeRetargetFbx {
    pub scene: EditorFbxScene,
    pub nonordinary: Option<AuthenticatedRetargetFbx>,
    pub material_source: Option<AuthenticatedOrdinaryMaterialFbx>,
}
/// Explicit native source-animation profile; the ordinary retarget target
/// itself remains a static bind/geometry owner. Both use the same Rust scene
/// decoder and selected dependency graph, never a fallback engine.
pub fn decode_native_animated_source_request(
    bytes: &[u8],
) -> Result<SkinSceneTransfer, TransferError> {
    let bundle = if bytes.starts_with(b"M2FBXDEP") {
        Some(crate::selected_dependency_bundle::parse_selected_bundle(
            bytes,
        )?)
    } else {
        None
    };
    let model = bundle.as_ref().map_or(bytes, |b| b.model);
    let (dto, _) =
        crate::generic_skin_scene::decode_ordinary_animated_morph_skin_scene_with_dependencies(
            model,
            bundle.as_ref().map(|b| &b.dependencies),
        )?;
    Ok(dto)
}
/// Verify the exact encoded full-model FBX artifact by reopening it through
/// the same bounded Rust scene authority, not merely checking its magic bytes.
pub fn verify_managed_full_fbx(
    bytes: &[u8],
    expected_count: usize,
) -> Result<usize, TransferError> {
    if !bytes.starts_with(b"Kaydara FBX Binary  \0\x1a\0") || bytes.len() > MAX_INPUT {
        return Err(TransferError::Invalid(
            "bounded binary full-model FBX required",
        ));
    }
    let decoded = decode_native_retarget_request(bytes)?;
    let EditorFbxScene::Skin(scene) = decoded.scene else {
        return Err(TransferError::Invalid("managed FBX missing actual skin"));
    };
    if scene.geometry.meshes.is_empty()
        || scene.bindings.is_empty()
        || scene
            .bindings
            .iter()
            .any(|binding| binding.joints.is_empty())
        || scene.clips.len() != expected_count
        || expected_count == 0
        || scene.clips.iter().any(|clip| clip.channels.is_empty())
    {
        return Err(TransferError::Invalid(
            "managed FBX incomplete requested skins or clips",
        ));
    }
    Ok(scene.clips.len())
}

/// Explicit native Retarget target only. The normal/Tauri editor ingress
/// remains schema 3 and cannot opt into the nonordinary source decoder.
pub fn decode_native_retarget_request(bytes: &[u8]) -> Result<NativeRetargetFbx, TransferError> {
    use m2m_scene::{Affine64, BindEvidence, NodeId, SkinDeformation};
    use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw as raw;
    use sha2::{Digest, Sha256};
    let bundle = if bytes.starts_with(b"M2FBXDEP") {
        Some(crate::selected_dependency_bundle::parse_selected_bundle(
            bytes,
        )?)
    } else {
        None
    };
    let model = bundle.as_ref().map_or(bytes, |b| b.model);
    if model.is_empty() || model.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let mode = raw::classify_native_retarget_skin(model).map_err(|e| match e {
        raw::Error::Capability(why) => TransferError::Unsupported(why),
        _ => TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e)),
    })?;
    if mode == RetargetSkinMode::Ordinary {
        // A new native-only profile uses the very same raw Rust source
        // acquisition and ordinary skin projector, not a second engine.
        let scene = match decode_editor_request(bytes) {
            Ok(scene) => scene,
            Err(TransferError::Unsupported(
                "unrepresented source warnings/textures/morphs/node attributes",
            )) => {
                let (dto, _) = crate::generic_skin_scene::decode_native_constant_morph_skin(
                    model,
                    bundle.as_ref().map(|b| &b.dependencies),
                )?;
                return Ok(NativeRetargetFbx {
                    scene: EditorFbxScene::Skin(dto),
                    nonordinary: None,
                    material_source: None,
                });
            }
            Err(e) => return Err(e),
        };
        if let EditorFbxScene::Skin(s) = &scene {
            let layered = s
                .legacy_materials
                .as_ref()
                .is_some_and(|m| m.layered_resources.is_some());
            let requires_source_roles = s.legacy_materials.as_ref().is_some_and(|m| {
                m.materials.iter().any(|m| m.lambert)
                    || m.texture_views.iter().any(|v| v.slot != "map")
            });
            let has_corner_attributes = s
                .geometry
                .meshes
                .iter()
                .flat_map(|m| &m.primitives)
                .any(|p| p.colors.is_some() || p.tangents.is_some());
            let authenticated_corner_attributes = has_corner_attributes
                && s.legacy_materials
                    .as_ref()
                    .is_some_and(|m| !m.materials.is_empty());
            if layered || requires_source_roles || authenticated_corner_attributes {
                let dependencies = bundle.as_ref().map(|b| &b.dependencies);
                let (dto, canonical) =
                    crate::generic_skin_scene::decode_generic_skin_scene_with_dependencies(
                        model,
                        dependencies,
                    )?;
                if dto.geometry.source_sha256 != s.geometry.source_sha256 {
                    return Err(TransferError::Invalid(
                        "native layered source digest differs",
                    ));
                }
                return Ok(NativeRetargetFbx {
                    scene: EditorFbxScene::Skin(dto),
                    nonordinary: None,
                    material_source: Some(AuthenticatedOrdinaryMaterialFbx {
                        source_bytes: model.to_vec().into_boxed_slice(),
                        canonical_scene: canonical,
                        dependencies: bundle.map(|b| b.dependencies),
                        layered,
                    }),
                });
            }
        }
        return Ok(NativeRetargetFbx {
            scene,
            nonordinary: None,
            material_source: None,
        });
    }
    let (dto, scene) =
        crate::generic_skin_scene::decode_unassociated_nonordinary_skin_scene_with_dependencies(
            model,
            bundle.as_ref().map(|b| &b.dependencies),
        )?;
    let canonical = scene.scene();
    let [binding] = dto.bindings.as_slice() else {
        return Err(TransferError::Unsupported(
            "native Retarget nonordinary exactly one binding required",
        ));
    };
    let [source_binding] = canonical.bindings.as_slice() else {
        return Err(TransferError::Invalid(
            "native Retarget canonical binding count",
        ));
    };
    let expected = match &source_binding.deformation {
        SkinDeformation::LinearTotalOne => RetargetSkinMode::TotalOne,
        SkinDeformation::LinearAdditiveOrdered => RetargetSkinMode::AdditiveOrdered,
        SkinDeformation::DualQuaternionNormalized => RetargetSkinMode::DualQuaternion,
        SkinDeformation::BlendedLinearDualQuaternion { .. } => RetargetSkinMode::Blend,
        SkinDeformation::LinearNormalized => RetargetSkinMode::Ordinary,
    };
    let node_id =
        NodeId::new(u32::try_from(binding.node).map_err(|_| TransferError::ResourceLimit)?);
    let node = canonical
        .nodes
        .get(binding.node)
        .ok_or(TransferError::Invalid("native Retarget attachment node"))?;
    let instance = node.instance.as_ref().ok_or(TransferError::Invalid(
        "native Retarget attachment instance",
    ))?;
    let BindEvidence::ExplicitWorld {
        mesh_bind_world,
        joints,
    } = &source_binding.evidence
    else {
        return Err(TransferError::Invalid(
            "native Retarget explicit bind evidence",
        ));
    };
    let raw_node = dto
        .geometry
        .nodes
        .get(binding.node)
        .ok_or(TransferError::Invalid(
            "native Retarget transfer attachment node",
        ))?;
    let digest = Sha256::digest(model)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if dto.schema_version != 4
        || mode != expected
        || binding.deformation != mode.transfer_name()
        || dto.geometry.source_sha256 != digest
        || canonical.meshes.len() != 1
        || binding.mesh != instance.mesh.index()
        || binding.mesh != source_binding.mesh.index()
        || instance
            .binding
            .is_none_or(|id| id.index() != binding.binding)
        || raw_node.mesh != Some(binding.mesh)
        || raw_node.geometry_to_node != Some(instance.geometry_to_node.0)
        || binding.mesh_bind_world != Some(mesh_bind_world.0)
        || joints.len() != binding.joints.len()
        || binding
            .bone_bind_world
            .as_ref()
            .is_none_or(|v| v.len() != joints.len())
        || scene
            .geometry_world(node_id)
            .is_none_or(|world| world.max_abs_difference(*mesh_bind_world) > 1e-6)
        || !Affine64(instance.geometry_to_node.0).finite()
    {
        return Err(TransferError::Invalid(
            "native Retarget schema-4 source/mode/attachment mismatch",
        ));
    }
    let attachment = RetargetFbxAttachment {
        node: binding.node,
        mesh: binding.mesh,
        geometry_to_node: instance.geometry_to_node.0,
        mesh_bind_world: mesh_bind_world.0,
    };
    Ok(NativeRetargetFbx {
        scene: EditorFbxScene::Skin(dto),
        nonordinary: Some(AuthenticatedRetargetFbx {
            mode,
            source_bytes: model.to_vec().into_boxed_slice(),
            canonical_scene: scene,
            attachment,
            dependencies: bundle.map(|b| b.dependencies),
        }),
        material_source: None,
    })
}

/// Ordinary IPC payload: exact raw FBX bytes or a bounded explicitly selected
/// local model+image envelope. Filename metadata is never opened.
pub fn decode_editor_request(bytes: &[u8]) -> Result<EditorFbxScene, TransferError> {
    decode_editor_request_for(bytes, false, false)
}
/// The explicit animation-purpose ingress alone may return a bones-only
/// source. Model import and target rig selection never admit dummy skin.
pub fn decode_animation_source_request(bytes: &[u8]) -> Result<EditorFbxScene, TransferError> {
    decode_editor_request_for(bytes, true, false)
}
pub fn decode_native_static_editor_request(bytes: &[u8]) -> Result<EditorFbxScene, TransferError> {
    decode_editor_request_for(bytes, false, true)
}
fn decode_editor_request_for(
    bytes: &[u8],
    animation_source: bool,
    native_static_morph: bool,
) -> Result<EditorFbxScene, TransferError> {
    if bytes.starts_with(b"M2FBXDEP") {
        let bundle = crate::selected_dependency_bundle::parse_selected_bundle(bytes)?;
        decode_editor_fbx_with_dependencies(
            bundle.model,
            Some(&bundle.dependencies),
            animation_source,
            native_static_morph,
        )
    } else {
        decode_editor_fbx_with_dependencies(bytes, None, animation_source, native_static_morph)
    }
}
pub fn decode_editor_fbx(bytes: &[u8]) -> Result<EditorFbxScene, TransferError> {
    decode_editor_fbx_with_dependencies(bytes, None, false, false)
}
fn decode_editor_fbx_with_dependencies(
    bytes: &[u8],
    dependencies: Option<&crate::selected_dependencies::SelectedDependencies>,
    animation_source: bool,
    native_static_morph: bool,
) -> Result<EditorFbxScene, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    if dependencies.is_none() && bytes == KnownGraphFixture::Animated.bytes() {
        return decode_known_animated(bytes).map(EditorFbxScene::Skin);
    }
    if dependencies.is_none() && bytes == KnownGraphFixture::Bind.bytes() {
        return decode_known_bind(bytes).map(EditorFbxScene::Skin);
    }
    if dependencies.is_none()
        && [KnownUvFixture::Independent, KnownUvFixture::Sampling]
            .iter()
            .any(|f| bytes == f.bytes())
    {
        return decode_known_phong(bytes).map(EditorFbxScene::Phong);
    }
    if dependencies.is_none()
        && [KnownGraphFixture::Transformed, KnownGraphFixture::Instanced]
            .iter()
            .any(|f| bytes == f.bytes())
    {
        return decode_static_fixture(bytes).map(EditorFbxScene::Static);
    }
    match decode_static_scene(bytes) {
        Ok(static_scene) => {
            if dependencies.is_some() {
                return Err(TransferError::Unsupported(
                    "selected dependency bundle source has no texture resources",
                ));
            }
            Ok(EditorFbxScene::Static(static_scene))
        }
        Err(TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Unsupported(
            kinds,
        ))) if native_static_morph
            && kinds.contains(&m2m_fbx_scene::static_editor::Unsupported::MorphOrColor) =>
        {
            match crate::generic_static_scene::decode_native_static_morph_material(
                bytes,
                dependencies,
            ) {
                Ok(s) => Ok(EditorFbxScene::GenericStatic(s)),
                Err(TransferError::Source(
                    m2m_fbx_scene::static_editor::ImportError::Unsupported(kinds),
                )) if kinds == vec![m2m_fbx_scene::static_editor::Unsupported::Animation] => {
                    crate::generic_static_scene::decode_native_animated_static_morph_material(
                        bytes,
                        dependencies,
                    )
                    .map(EditorFbxScene::GenericStatic)
                }
                Err(e) => Err(e),
            }
        }
        Err(TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Unsupported(
            kinds,
        ))) if kinds
            .contains(&m2m_fbx_scene::static_editor::Unsupported::SkinAndAssociateSemantics) =>
        {
            let qualified = crate::generic_skin_scene::acquire_generic_skin_source(bytes)?;
            if animation_source
                && qualified.diagnostic.scene.meshes().is_empty()
                && qualified.diagnostic.scene.skin_deformers().is_empty()
            {
                if dependencies.is_some() {
                    return Err(TransferError::Unsupported(
                        "skeleton-only source has no texture resources",
                    ));
                }
                crate::ordinary_animation_source::decode_skeleton_animation_diagnostic(
                    &qualified.diagnostic,
                    bytes,
                )
                .map(EditorFbxScene::SkeletonAnimation)
            } else {
                crate::generic_skin_scene::project_generic_skin(qualified, bytes, dependencies)
                    .map(EditorFbxScene::Skin)
            }
        }
        Err(TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Unsupported(
            kinds,
        ))) if kinds.contains(&m2m_fbx_scene::static_editor::Unsupported::MaterialOrTexture) => {
            crate::generic_static_scene::decode_generic_static_material_with_dependencies(
                bytes,
                dependencies,
            )
            .map(EditorFbxScene::GenericStatic)
        }
        Err(error) => Err(error),
    }
}
/// Frontend-safe precise capability or validity error. Never expose a raw
/// source path, untrusted object label, or additional file I/O instruction.
pub fn editor_error(error: &TransferError) -> String {
    use m2m_fbx_scene::static_editor::ImportError;
    match error {
        TransferError::ResourceLimit => {
            "RESOURCE_LIMIT: FBX exceeds the bounded editor import size or geometry budget".into()
        }
        TransferError::Source(ImportError::Unsupported(kinds)) => {
            format!("FBX_UNSUPPORTED: {:?}", kinds)
        }
        TransferError::Source(ImportError::Acquisition(_)) => {
            "FBX_INVALID_OR_UNSUPPORTED: source structure or encoding is not qualified".into()
        }
        TransferError::Source(ImportError::Validation(_)) => {
            "FBX_INVALID: canonical scene validation failed".into()
        }
        TransferError::Source(ImportError::SourceTime(error)) => {
            format!("FBX_UNSUPPORTED: {}", error.detail())
        }
        TransferError::Source(ImportError::Evidence(_)) => {
            "FBX_UNSUPPORTED: source evidence or coordinate/resource layout not qualified".into()
        }
        TransferError::Source(ImportError::UnapprovedSource) => {
            "FBX_UNSUPPORTED: source admission not qualified".into()
        }
        TransferError::Unsupported(reason) => format!("FBX_UNSUPPORTED: {reason}"),
        TransferError::Invalid(reason) => format!("FBX_INVALID: {reason}"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_retarget_explicit_mode_only_preserves_authenticated_source() {
        for (bytes, mode) in [
            (
                include_bytes!("../tests/fixtures/generic-skin-total-one.fbx").as_slice(),
                RetargetSkinMode::TotalOne,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-additive-order.fbx"),
                RetargetSkinMode::AdditiveOrdered,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-dual-quaternion.fbx"),
                RetargetSkinMode::DualQuaternion,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-blend-dual-linear.fbx"),
                RetargetSkinMode::Blend,
            ),
        ] {
            assert!(decode_editor_request(bytes).is_err());
            assert!(decode_animation_source_request(bytes).is_err());
            let NativeRetargetFbx {
                scene: EditorFbxScene::Skin(s),
                nonordinary: Some(auth),
                material_source: None,
            } = decode_native_retarget_request(bytes).unwrap()
            else {
                panic!("native mode source")
            };
            assert_eq!(s.schema_version, 4);
            assert_eq!(auth.mode(), mode);
            assert_eq!(auth.source_bytes(), bytes);
            assert_eq!(auth.canonical_scene().scene().bindings.len(), 1);
            assert_eq!(auth.canonical_scene().scene().meshes.len(), 1);
            assert_eq!(auth.attachment().node, s.bindings[0].node);
            assert_eq!(auth.attachment().mesh, s.bindings[0].mesh);
            assert_eq!(
                auth.attachment().mesh_bind_world,
                s.bindings[0].mesh_bind_world.unwrap()
            );
            assert_eq!(
                auth.attachment().geometry_to_node,
                s.geometry.nodes[auth.attachment().node]
                    .geometry_to_node
                    .unwrap()
            );
            // Extra explicitly selected bytes must never overwrite actual
            // embedded Video pixels or change the accepted source transfer.
            let name = b"external-authored.png";
            let image = include_bytes!("../tests/fixtures/external-authored.png");
            let mut request = b"M2FBXDEP".to_vec();
            for n in [1u32, bytes.len() as u32, 1] {
                request.extend(n.to_le_bytes());
            }
            request.extend(bytes);
            for n in [name.len() as u32, image.len() as u32] {
                request.extend(n.to_le_bytes());
            }
            request.extend(name);
            request.extend(image);
            let selected = decode_native_retarget_request(&request).unwrap();
            assert!(selected
                .nonordinary
                .as_ref()
                .unwrap()
                .dependencies()
                .is_some());
            let EditorFbxScene::Skin(with_companions) = selected.scene else {
                panic!("expected skin")
            };
            assert_eq!(
                serde_json::to_value(with_companions).unwrap(),
                serde_json::to_value(&s).unwrap()
            );
        }
        for bytes in [
            include_bytes!("../tests/fixtures/generic-textured-skin.fbx").as_slice(),
            include_bytes!("../tests/fixtures/generic-textured-skin-associate.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-explicit-normalize.fbx"),
            include_bytes!("../tests/fixtures/generic-skin-explicit-rigid.fbx"),
        ] {
            let actual = decode_native_retarget_request(bytes).unwrap();
            assert!(actual.nonordinary.is_none());
            assert_eq!(
                serde_json::to_value(actual.scene).unwrap(),
                serde_json::to_value(decode_editor_request(bytes).unwrap()).unwrap()
            );
        }
        assert!(matches!(
            decode_native_retarget_request(include_bytes!(
                "../tests/fixtures/generic-skin-mixed-link-refuse.fbx"
            )),
            Err(TransferError::Unsupported(
                "native Retarget mixed or implicit nonordinary skin type/link mode"
            ))
        ));
        assert!(matches!(
            decode_native_retarget_request(include_bytes!(
                "../tests/fixtures/generic-skin-unknown-type-refuse.fbx"
            )),
            Err(TransferError::Unsupported(
                "unknown native Retarget skin type or link mode"
            ))
        ));
        // Real source fixtures derived from the exact authored TotalOne
        // geometry: one adds cluster associate matrices, one removes only
        // embedded Video Content. Always exercise both refusal boundaries.
        assert!(matches!(
            decode_native_retarget_request(include_bytes!(
                "../tests/fixtures/nonordinary-associated-refuse.fbx"
            )),
            Err(TransferError::Unsupported(
                "native Retarget nonordinary skin requires unassociated authored clusters"
            ))
        ));
        assert!(matches!(
            decode_native_retarget_request(include_bytes!(
                "../tests/fixtures/nonordinary-external-refuse.fbx"
            )),
            Err(TransferError::Unsupported(
                "external texture requires explicit local dependency selection"
            ))
        ));
    }

    #[test]
    fn exact_selected_bundle_dispatches_static_fixture_and_never_opens_paths() {
        let source = include_bytes!("../tests/fixtures/generic-static-external.fbx");
        let image = include_bytes!("../tests/fixtures/external-authored.png");
        let name = b"external-authored.png";
        let mut bundle = b"M2FBXDEP".to_vec();
        for n in [1u32, source.len() as u32, 1] {
            bundle.extend(n.to_le_bytes());
        }
        bundle.extend(source);
        for n in [name.len() as u32, image.len() as u32] {
            bundle.extend(n.to_le_bytes());
        }
        bundle.extend(name);
        bundle.extend(image);
        let EditorFbxScene::GenericStatic(t) = decode_editor_request(&bundle).unwrap() else {
            panic!("ordinary external static")
        };
        assert_eq!(
            t.legacy_materials.texture_resources.unwrap().images[0].bytes,
            image
        );
        assert!(matches!(
            decode_editor_request(source),
            Err(TransferError::Unsupported(
                "external texture requires explicit local dependency selection"
            ))
        ));
        let bad = &bundle[..bundle.len() - 1];
        assert!(matches!(
            decode_editor_request(bad),
            Err(TransferError::Invalid(
                "truncated selected dependency bundle"
            ))
        ));
    }
    #[test]
    fn actual_external_skin_and_animated_skin_dispatch_with_explicit_image_bytes() {
        let image = include_bytes!("../tests/fixtures/external-authored.png");
        let name = b"external-authored.png";
        let base = crate::generic_skin_scene::decode_generic_skin(include_bytes!(
            "../tests/fixtures/generic-textured-skin-associate.fbx"
        ))
        .unwrap();
        for (source, animated) in [
            (
                include_bytes!("../tests/fixtures/generic-skin-external.fbx").as_slice(),
                false,
            ),
            (
                include_bytes!("../tests/fixtures/generic-skin-external-animated.fbx").as_slice(),
                true,
            ),
        ] {
            let mut bundle = b"M2FBXDEP".to_vec();
            for n in [1u32, source.len() as u32, 1] {
                bundle.extend(n.to_le_bytes());
            }
            bundle.extend(source);
            for n in [name.len() as u32, image.len() as u32] {
                bundle.extend(n.to_le_bytes());
            }
            bundle.extend(name);
            bundle.extend(image);
            let EditorFbxScene::Skin(t) = decode_editor_request(&bundle).unwrap() else {
                panic!("ordinary external skin")
            };
            assert_eq!(t.bindings.len(), 1);
            assert_eq!(t.bindings[0].joints.len(), 2);
            assert_eq!(
                serde_json::to_value(&t.geometry.meshes).unwrap(),
                serde_json::to_value(&base.geometry.meshes).unwrap()
            );
            assert_eq!(
                serde_json::to_value(&t.bindings).unwrap(),
                serde_json::to_value(&base.bindings).unwrap()
            );
            let m = t.legacy_materials.as_ref().unwrap();
            let resources = m.texture_resources.as_ref().unwrap();
            assert_eq!(resources.images[0].bytes, image);
            assert_eq!(
                resources.images[0].selected_dependency.as_deref(),
                Some("external-authored.png")
            );
            assert_eq!(m.texture_views[0].uv_set, 0);
            assert_eq!(t.clips.len(), usize::from(animated));
            if animated {
                let clip = &t.clips[0];
                assert!(
                    (clip.duration - 1.).abs() < 1e-8,
                    "duration {}",
                    clip.duration
                );
                let root = t
                    .geometry
                    .nodes
                    .iter()
                    .position(|n| n.name == "Root")
                    .unwrap();
                let channel = clip
                    .channels
                    .iter()
                    .find(|c| c.node == root && c.property == "translation")
                    .unwrap();
                let a = &channel.keys.first().unwrap().value;
                let b = &channel.keys.last().unwrap().value;
                let length = a
                    .iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f64>()
                    .sqrt();
                assert!((length - 0.1).abs() < 1e-6, "root displacement {length}");
            }
            assert!(matches!(
                decode_editor_request(source),
                Err(TransferError::Unsupported(
                    "external texture requires explicit local dependency selection"
                ))
            ));
        }
    }

    #[test]
    fn actual_native_skeleton_sources_only_admitted_by_animation_purpose() {
        for (bytes, bones, mode) in [
            (
                include_bytes!("../tests/fixtures/one-bone-native-step.fbx").as_slice(),
                1,
                "step",
            ),
            (
                crate::ordinary_animation_source::owned_interchange_fixture::LINEAR,
                65,
                "linear",
            ),
            (
                crate::ordinary_animation_source::owned_interchange_fixture::STEP,
                65,
                "step",
            ),
        ] {
            assert!(matches!(
                decode_editor_request(bytes),
                Err(TransferError::Unsupported("ordinary skinned mesh required"))
            ));
            let EditorFbxScene::SkeletonAnimation(s) =
                decode_animation_source_request(bytes).unwrap()
            else {
                panic!("real skeleton source")
            };
            assert_eq!(s.authored_bone_nodes.len(), bones);
            assert!(s.geometry.meshes.is_empty());
            if bones == 1 {
                assert_eq!(s.clips[0].channels.len(), 1);
            } else {
                crate::ordinary_animation_source::owned_interchange_fixture::assert_transfer(
                    &s, mode,
                );
            }
            assert!(s.clips[0].channels.iter().all(|c| c.interpolation == mode));
        }
    }
    #[test]
    fn normal_route_dispatches_all_qualified_classes_without_a_qa_mode() {
        for f in [KnownGraphFixture::Transformed, KnownGraphFixture::Instanced] {
            assert!(matches!(
                decode_editor_fbx(f.bytes()).unwrap(),
                EditorFbxScene::Static(_)
            ));
        }
        for f in [KnownUvFixture::Independent, KnownUvFixture::Sampling] {
            assert!(matches!(
                decode_editor_fbx(f.bytes()).unwrap(),
                EditorFbxScene::Phong(_)
            ));
        }
        assert!(
            matches!(decode_editor_fbx(KnownGraphFixture::Bind.bytes()).unwrap(),EditorFbxScene::Skin(s) if s.clips.is_empty())
        );
        assert!(
            matches!(decode_editor_fbx(KnownGraphFixture::Animated.bytes()).unwrap(),EditorFbxScene::Skin(s) if !s.clips.is_empty())
        );
        for b in [
            include_bytes!("../../fbx-loader/tests/fixtures/generic-unit-axis/metre-y.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/generic-unit-axis/centimetre-y.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/generic-unit-axis/decimetre-z.fbx").as_slice()
        ]{assert!(matches!(decode_editor_fbx(b).unwrap(),EditorFbxScene::Static(_)));}
        let actual = decode_editor_fbx(KnownUvFixture::Textured.bytes()).unwrap();
        let EditorFbxScene::GenericStatic(textured) = actual else {
            panic!("qualified generic static textured path")
        };
        let r = textured
            .legacy_materials
            .texture_resources
            .as_ref()
            .unwrap();
        assert_eq!(r.images.len(), 1);
        assert_eq!(r.images[0].dimensions, [4, 4]);
        assert_eq!(textured.legacy_materials.texture_views.len(), 1);
        assert_eq!(textured.legacy_materials.texture_views[0].slot, "map");
        let error = decode_editor_fbx(b"malformed").unwrap_err();
        assert!(editor_error(&error).starts_with("FBX_"));
    }
}
