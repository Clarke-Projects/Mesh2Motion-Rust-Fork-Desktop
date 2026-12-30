//! Normal editor transfer for the independently qualified opaque layered
//! diffuse subset. No image flattening or incomplete material projection.
//! Keep raw named UV and exact per-fragment sampler plan, and generate the
//! host shader program in Rust from checked source mode/UV inputs.
use crate::{
    generic_texture_resources::ImageResource,
    layered_sample_plan::{sample_plan_from_diagnostic, DiffuseLayerSample, ImageCoverageProof},
    selected_dependencies::SelectedDependencies,
    TransferError,
};
use m2m_scene_render_plan::layered_glsl::{
    opaque_layer_program, OpaqueLayerInput, MAX_OPAQUE_LAYERS,
};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::Diagnostic;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct LayeredShaderTransfer {
    pub key: String,
    pub vertex_declarations: String,
    pub vertex_assignments: String,
    pub fragment_declarations: String,
    pub fragment_diffuse: String,
}
#[derive(Debug, Serialize)]
pub struct EditorLayeredDraw {
    pub material: usize,
    pub mesh: usize,
    pub composite_name: String,
    pub program: LayeredShaderTransfer,
    pub layers: Vec<DiffuseLayerSample>,
    /// True only when every coverage layer of this draw carries a proven
    /// straight-alpha attestation (re-asserted at the transfer boundary).
    pub varying_alpha_qualified: bool,
}
/// Plan-level straight-alpha coverage proofs for the bounded varying-alpha
/// source-over subset (FBX-LAYERED-ALPHA-SOURCE-ORACLE). Present only when
/// the sample plan qualified at least one varying-alpha image; the fully
/// opaque family carries None. Attestations were resolved upstream
/// (object-first/template-fallback, PremultiplyAlpha == 0 explicit,
/// AlphaSource == 2, Texture alpha == 1.0, modes {0,4}, opaque base).
#[derive(Debug, Serialize)]
pub struct VaryingAlphaTransfer {
    pub proofs: Vec<ImageCoverageProof>,
}
#[derive(Debug, Serialize)]
pub struct LayeredEditorTransfer {
    pub images: Vec<ImageResource>,
    pub draws: Vec<EditorLayeredDraw>,
    /// Bounded varying-alpha subset carrier (None for the opaque family).
    pub varying_alpha: Option<VaryingAlphaTransfer>,
    /// Source does not specify min/mag. Dedicated preview policy (linear
    /// level-zero) is explicit, never claimed as authored filter fidelity.
    pub preview_filter: &'static str,
}
pub(crate) fn project_layered_editor(
    bytes: &[u8],
    d: &Diagnostic,
    dependencies: Option<&SelectedDependencies>,
) -> Result<LayeredEditorTransfer, TransferError> {
    let mut plan = sample_plan_from_diagnostic(bytes, d, dependencies)?;
    // Initial renderer handles all bindings only if all are composites of
    // qualified diffuse layers. No direct slot is silently discarded.
    if plan.graph.material_bindings.iter().any(|b| {
        !plan
            .graph
            .composites
            .iter()
            .any(|c| c.source_id == b.texture_source_id)
    }) {
        return Err(TransferError::Unsupported(
            "mixed direct and layered texture material projection",
        ));
    }
    let mut draws = Vec::new();
    for draw in plan.diffuse_draws {
        let material = d
            .scene
            .materials()
            .iter()
            .position(|m| m.source_id() == Some(draw.material_source_id))
            .ok_or(TransferError::Invalid("layered editor material identity"))?;
        let mesh = d
            .meshes
            .iter()
            .find(|m| m.source.0 == draw.mesh_source_id)
            .ok_or(TransferError::Invalid("layered editor mesh identity"))?
            .index;
        if draw
            .layers
            .iter()
            .any(|l| l.texture_source_id.unsigned_abs() > 9_007_199_254_740_991)
        {
            return Err(TransferError::Unsupported(
                "layered texture source ID exceeds exact host number",
            ));
        }
        let inputs = draw
            .layers
            .iter()
            .map(|l| OpaqueLayerInput {
                uv_channel: l.uv_index as u8,
                source_mode: l.mode,
            })
            .collect::<Vec<_>>();
        let varying = draw.layers.iter().any(|l| l.coverage_from_texture);
        if varying && (draw.layers.is_empty() || draw.layers.len() > MAX_OPAQUE_LAYERS) {
            return Err(TransferError::Unsupported(
                "unqualified layered shader program",
            ));
        }
        // The native renderer consumes the validated layer plan directly.
        // Do not generate an opaque legacy shader for varying-alpha data:
        // the old host's exact program-key validator must refuse this route.
        let program = if varying {
            LayeredShaderTransfer {
                key: "m2m-native-wgsl-straight-alpha-v1".into(),
                vertex_declarations: String::new(),
                vertex_assignments: String::new(),
                fragment_declarations: String::new(),
                fragment_diffuse: String::new(),
            }
        } else {
            let p = opaque_layer_program(&inputs)
                .map_err(|_| TransferError::Unsupported("unqualified layered shader program"))?;
            LayeredShaderTransfer {
                key: p.key,
                vertex_declarations: p.vertex_declarations,
                vertex_assignments: p.vertex_assignments,
                fragment_declarations: p.fragment_declarations,
                fragment_diffuse: p.fragment_diffuse,
            }
        };
        let composite_name = d
            .scene
            .textures()
            .iter()
            .find(|t| t.source_id() == Some(draw.composite_source_id))
            .ok_or(TransferError::Invalid("layered composite identity"))?
            .name()
            .to_owned();
        draws.push(EditorLayeredDraw {
            material,
            mesh,
            composite_name,
            program,
            varying_alpha_qualified: varying,
            layers: draw.layers,
        });
    }
    // Bounded varying-alpha subset: carry plan-level proofs only when the
    // plan qualified them, and re-assert the subset gates at this boundary
    // (defense in depth; the sample plan already enforced them).
    let varying_alpha = if plan.coverage_images.is_empty() {
        None
    } else {
        let carrier = VaryingAlphaTransfer {
            proofs: std::mem::take(&mut plan.coverage_images),
        };
        for draw in &draws {
            if !draw.varying_alpha_qualified {
                continue;
            }
            if draw.layers.iter().any(|l| !matches!(l.mode, 0 | 4)) {
                return Err(TransferError::Unsupported(
                    "varying layered alpha requires source-over modes",
                ));
            }
            if draw.layers.first().is_some_and(|l| l.coverage_from_texture) {
                return Err(TransferError::Unsupported(
                    "varying layered base image must be opaque",
                ));
            }
            for l in draw.layers.iter().filter(|l| l.coverage_from_texture) {
                if !carrier
                    .proofs
                    .iter()
                    .any(|p| p.image == l.image && p.straight_alpha_attested)
                {
                    return Err(TransferError::Unsupported(
                        "varying layered image alpha not yet qualified",
                    ));
                }
            }
        }
        Some(carrier)
    };
    Ok(LayeredEditorTransfer {
        images: plan.graph.files.images,
        draws,
        varying_alpha,
        preview_filter: "linear-level-zero",
    })
}
#[cfg(test)]
mod tests {
    #[test]
    fn actual_normal_editor_layered_skin_transfer() {
        let bytes = include_bytes!("../tests/fixtures/generic-layered-skin.fbx");
        let actual = crate::generic_skin_scene::decode_generic_skin(bytes).unwrap();
        let m = actual.legacy_materials.unwrap();
        assert!(m.texture_resources.is_none());
        let layered = m.layered_resources.unwrap();
        assert_eq!(layered.images.len(), 1);
        assert_eq!(layered.preview_filter, "linear-level-zero");
        let [draw] = layered.draws.as_slice() else {
            panic!("one material draw")
        };
        assert_eq!((draw.material, draw.mesh), (0, 0));
        assert_eq!(draw.program.key, "m2m-opaque-over-v1:0,1,");
        let [a, b] = draw.layers.as_slice() else {
            panic!("two layers")
        };
        assert_eq!([a.uv_index, b.uv_index], [0, 1]);
        assert_eq!([a.opacity, b.opacity], [1., 0.35]);
        assert_eq!(a.image, b.image);
        // Opaque-family pins: no varying-alpha carrier, no draw qualification.
        assert!(layered.varying_alpha.is_none());
        assert!(!draw.varying_alpha_qualified);
        assert!(matches!(
            crate::editor_route::decode_editor_fbx(bytes).unwrap(),
            crate::editor_route::EditorFbxScene::Skin(_)
        ));
    }
}
