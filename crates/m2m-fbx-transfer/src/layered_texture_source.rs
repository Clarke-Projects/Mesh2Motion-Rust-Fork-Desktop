//! Strict source-layer graph proof, separate from any compositing claim.
//! Preserve all raw authored mode/alpha arrays and ordered child identities.
//! Use the existing exact-extent array guard before public codec loading;
//! cross-check the legacy raw scanner with the checked editor object graph
//! and typed child list. No image sampling, preflattening or UV guesses.
use crate::TransferError;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::{
    check_layered_raw_arrays,
    editor_raw::{self as raw, Diagnostic, EdgeKind, SourceId},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, TransferError>;
fn bad<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Invalid(s))
}
fn refuse<T>(s: &'static str) -> Result<T> {
    Err(TransferError::Unsupported(s))
}
#[derive(Debug, Serialize)]
pub struct LayeredSource {
    pub source_id: i64,
    pub texture: usize,
    /// Source child order, not material order or sorted IDs.
    pub layers: Vec<LayerSource>,
}
#[derive(Debug, Serialize)]
pub struct LayerSource {
    pub texture: usize,
    pub source_id: i64,
    pub mode: i32,
    pub alpha: f64,
}
/// Perform preparse raw extent checks even on sources the actual editor
/// cannot yet render. The caller must pass the same bytes and acquire result
/// to the resource projection; the resulting IDs never become paths.
pub fn acquire_layered_source(bytes: &[u8]) -> Result<(Diagnostic, Vec<LayeredSource>)> {
    if bytes.is_empty() || bytes.len() > crate::MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    check_layered_raw_arrays(bytes)
        .map_err(|_| TransferError::Invalid("malformed layered texture raw array"))?;
    let diagnostic = raw::acquire(bytes).map_err(|e| {
        TransferError::Source(m2m_fbx_scene::static_editor::ImportError::Acquisition(e))
    })?;
    let layers = layered_from_diagnostic(bytes, &diagnostic)?;
    Ok((diagnostic, layers))
}

/// The ordinary editor already acquired exact bounded diagnostic evidence
/// from these same bytes, including the numeric layer preparse gate. Reuse
/// that diagnostic rather than running the public codec twice.
pub(crate) fn layered_from_diagnostic(
    bytes: &[u8],
    diagnostic: &Diagnostic,
) -> Result<Vec<LayeredSource>> {
    if bytes.is_empty() || bytes.len() > crate::MAX_INPUT {
        return Err(TransferError::ResourceLimit);
    }
    let graph = raw::checked_layered_video_graph(bytes)
        .map_err(|_| TransferError::Invalid("malformed layered texture raw array"))?;
    let s = &diagnostic.scene;
    let objects = diagnostic
        .evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    let raw_ids = objects
        .values()
        .filter(|o| o.kind == b"LayeredTexture")
        .map(|o| o.id)
        .collect::<BTreeSet<_>>();
    let typed_ids = s
        .textures()
        .iter()
        .filter(|t| t.is_layered())
        .map(|t| {
            t.source_id()
                .map(SourceId)
                .ok_or(TransferError::Invalid("layered source ID"))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    let mut arrays = BTreeMap::new();
    for row in &graph.layered {
        if arrays.insert(SourceId(row.id), row).is_some() {
            return bad("duplicate layered raw array source ID");
        }
    }
    if raw_ids != typed_ids || raw_ids != arrays.keys().copied().collect() {
        return bad("layered source inventory mismatch");
    }
    let mut result = Vec::new();
    let mut count = 0usize;
    for (i, t) in s.textures().iter().enumerate() {
        if !t.is_layered() {
            continue;
        }
        let id = SourceId(
            t.source_id()
                .ok_or(TransferError::Invalid("layered source ID"))?,
        );
        let row = arrays
            .get(&id)
            .ok_or(TransferError::Invalid("layered raw arrays missing"))?;
        let typed = t.layers();
        if typed.is_empty() || typed.len() != row.modes.len() || typed.len() != row.alphas.len() {
            return bad("layered child array count");
        }
        count = count
            .checked_add(typed.len())
            .filter(|n| *n <= 4096)
            .ok_or(TransferError::ResourceLimit)?;
        // Unlike a direct Texture, a composite has no direct Video source.
        let children = diagnostic
            .evidence
            .edges
            .iter()
            .filter(|e| e.to == id && e.kind == EdgeKind::Object)
            .map(|e| e.from)
            .collect::<Vec<_>>();
        if children.len() != typed.len() {
            return bad("layered child OO count");
        }
        let mut layers = Vec::with_capacity(typed.len());
        for ((child, mode), alpha) in typed.iter().zip(&row.modes).zip(&row.alphas) {
            let t_child = s
                .textures()
                .get(child.texture)
                .ok_or(TransferError::Invalid("layered child index"))?;
            let child_id = SourceId(
                t_child
                    .source_id()
                    .ok_or(TransferError::Invalid("layered child source ID"))?,
            );
            if t_child.is_layered() {
                return refuse("nested layered source texture");
            }
            if objects.get(&child_id).is_none_or(|o| o.kind != b"Texture")
                || children[layers.len()] != child_id
            {
                return bad("layered child source order mismatch");
            }
            if !(0..=30).contains(mode) {
                return refuse("unsupported raw layered blend mode");
            }
            if !alpha.is_finite() {
                return bad("nonfinite layered alpha");
            }
            if (*mode != 30 && child.blend_mode != i64::from(*mode))
                || child.alpha.to_bits() != alpha.to_bits()
            {
                return bad("typed layered values differ from authored arrays");
            }
            layers.push(LayerSource {
                texture: child.texture,
                source_id: child_id.0,
                mode: *mode,
                alpha: *alpha,
            });
        }
        result.push(LayeredSource {
            source_id: id.0,
            texture: i,
            layers,
        });
    }
    Ok(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_existing_independent_layered_graphs_preserved() {
        for source in [
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-extended-texture-layered.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-ascii-layered-twin.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-combined-multi-uv.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layer-array-compressed-valid.fbx").as_slice(),
        ]{
            let (d,layers)=acquire_layered_source(source).unwrap();
            assert_eq!(layers.len(),1);
            let [a,b]=layers[0].layers.as_slice()else{panic!("actual source ordered two layers")};
            assert_eq!([a.mode,b.mode],[0,4]);
            assert_eq!([a.alpha,b.alpha],[1.,0.35]);
            assert_ne!(a.source_id,b.source_id);
            assert_eq!(d.scene.textures()[a.texture].source_id(),Some(a.source_id));
            assert_eq!(d.scene.textures()[b.texture].source_id(),Some(b.source_id));
        }
    }
    #[test]
    fn sdk_overlay_raw_mode_is_known_even_when_pinned_codec_omits_it() {
        let (_, layers) = acquire_layered_source(include_bytes!("../../fbx-loader/tests/fixtures/fixture-layer-structure-mode-30-invalid.fbx")).unwrap();
        assert_eq!(layers[0].layers[0].mode, 30);
        assert_eq!(layers[0].layers[1].mode, 4);
    }
    #[test]
    fn malformed_modes_alpha_arrays_never_coerce() {
        for source in [
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-invalid-blend-mode.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layered-nonfinite-alpha.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layer-array-compressed-trailing.fbx").as_slice(),
            include_bytes!("../../fbx-loader/tests/fixtures/fixture-layer-array-extra-child-count.fbx").as_slice(),
        ]{
            assert!(acquire_layered_source(source).is_err());
        }
    }
}
