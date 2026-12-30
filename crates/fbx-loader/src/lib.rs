//! FBX import for Mesh2Motion (Rust Fork Desktop).
//!
//! Replaces the TypeScript FBX stack (`mesh2motion-app/src/lib/io/`, a vendored
//! MIT Three.js FBXLoader port) with [`fbx-rs`] as the parser. Adopted after the
//! M2M-035/R1 spike (2026-12-25): see
//! `coordination/reports/M2M-035-r1-fbx/R1-FBX-SPIKE-REPORT.md`.
//!
//! Design decisions carried over from the spike:
//!
//! * **Shared bone set** — fbx-rs exposes each bone once; the app's TS loader
//!   duplicated bones per mesh (129 traversal entries for 65 unique bones on the
//!   Mixamo golden fixture). This module always emits the shared set.
//! * **Name normalization** — [`normalize_fbx_name`] strips FBX namespace
//!   separators (`mixamorig:Head` -> `mixamorigHead`). Rule verified by exact
//!   set equality against the app loader's golden output
//!   (historical held spike evidence; the public owned-fixture readback is
//!   `tools/spikes/r1-fbx/owned-fbx-three-readback.json`).
//! * **Explicit stack iteration** — `bake_animation(None, ..)` / stack 0 returned
//!   EMPTY channels on the golden Mixamo file while stack 1 carried all 52 nodes
//!   (spike finding). This module bakes every stack explicitly and skips empty
//!   takes ("Take 001" pattern).
//! * **Indexed geometry** — vertices are emitted once (indexed) with a flat
//!   triangle list, not de-indexed like the TS loader (~6x inflation on golden).
//! * **Skin clusters** — per-mesh skin is assembled through `SkinDeformer` ->
//!   `SkinCluster` (bone node + sparse vertex indices + weights), the FBX-native
//!   form.
//!
//! The TS parser stack stays in-tree as the behavioral reference until the
//! Phase-1 characterization harness (M2M-035) retires it.

use serde::Serialize;

/// Binary FBX 7400 export (see [`export`] module docs).
pub mod export;
pub mod tangent_frame;

/// Raw-binary `GlobalSettings` reader (source axis system + frame rate).
pub mod raw_settings;

pub use raw_settings::SourceMetadata;

/// App-compatible FBX name normalization: strip namespace separators.
///
/// Verified against the app FBXLoader golden corpus: the golden bone-name set
/// equals `strip_colon(fbx-rs raw names)` exactly (spike 2026-12-25). The app's
/// retarget/generator code matches on these normalized names.
pub fn normalize_fbx_name(name: &str) -> String {
    name.chars().filter(|&c| c != ':').collect()
}

/// FBX import failure (parser-level; the underlying crate reports rich detail).
#[derive(Debug)]
pub enum FbxError {
    /// `fbx-rs` could not parse the file.
    Load(String),
    /// The file parsed but its geometry/animation data is internally
    /// inconsistent (out-of-range indices, length mismatches). Surfacing
    /// these as typed errors — not panics or silently fabricated data —
    /// keeps partial/malformed files from masquerading as full output.
    Malformed(String),
    /// Associate-model/link-mode semantics that the pinned decoder cannot
    /// faithfully project. Source identity is retained in the refusal.
    UnsupportedClusterAssociation { cluster: i64, reason: &'static str },
}

impl std::fmt::Display for FbxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FbxError::Load(e) => write!(f, "fbx load failed: {e}"),
            FbxError::Malformed(e) => write!(f, "fbx malformed: {e}"),
            FbxError::UnsupportedClusterAssociation { cluster, reason } => {
                write!(f, "fbx unsupported cluster {cluster}: {reason}")
            }
        }
    }
}

impl std::error::Error for FbxError {}

/// One bone of the shared skeleton (fbx-rs `Bone`).
#[derive(Debug, Clone, Serialize)]
pub struct Bone {
    /// Raw FBX object name (namespace preserved, e.g. `mixamorig:Head`).
    pub name: String,
    /// App-compatible normalized name (`mixamorigHead`).
    pub normalized_name: String,
    /// FBX source object id, absent for generated objects.
    pub source_id: Option<i64>,
    /// Scene node indices this bone instances (fbx-rs `Bone::instances`).
    pub node_indices: Vec<usize>,
    /// Parent scene-node index, if any (hierarchy reconstruction for export).
    pub parent_node: Option<usize>,
}

/// Bind-pose entry for one bone node. Matrices use fbx-rs's column-major
/// affine layout (`[f64; 12]`, translation in column 3 = elements 9..11).
#[derive(Debug, Clone, serde::Serialize)]
pub struct PoseBoneOut {
    /// Index into the scene's node list.
    pub bone_node: usize,
    /// Rest transform relative to the parent node.
    pub to_parent: [f64; 12],
    /// Rest transform in world space (bind pose).
    pub to_world: [f64; 12],
}

/// Raw authored FBX associate matrix, in file order and original axis/unit
/// domain. Do not treat this as the converted geometry/bind transform.
#[derive(Debug, Clone, Serialize)]
pub struct RawAssociateModel {
    pub values: [f64; 16],
    pub source_axes: [i32; 6],
    pub source_unit_scale_factor: f64,
}

impl RawAssociateModel {
    pub(crate) fn axes(metadata: &SourceMetadata) -> [i32; 6] {
        [
            metadata.up_axis,
            metadata.up_axis_sign,
            metadata.front_axis,
            metadata.front_axis_sign,
            metadata.coord_axis,
            metadata.coord_axis_sign,
        ]
    }
}

/// One skin cluster: a bone plus its sparse vertex weights.
#[derive(Debug, Clone, Serialize)]
pub struct SkinClusterOut {
    /// Actual FBX object identity, never inferred from a normalized name.
    pub source_id: Option<i64>,
    /// Explicit absent/present raw matrix evidence. No implicit identity.
    pub transform_associate_model: Option<RawAssociateModel>,
    /// Raw bone node name.
    pub bone_name: String,
    /// Normalized bone name.
    pub normalized_bone_name: String,
    /// Authored sparse control-point indices (source order).
    pub vertices: Vec<u32>,
    /// Sparse weights, parallel to `vertices`.
    pub weights: Vec<f64>,
    /// Geometry-to-bone bind matrix — the file's cluster `Transform`
    /// (`B_bind^-1 * M_bind`). fbx-rs column-major affine `[f64; 12]`;
    /// translations live in fbx-rs's unit-scaled domain (same as
    /// [`Mesh::node_transform`]).
    pub geometry_to_bone: [f64; 12],
    /// Bone bind matrix in world space — the file's cluster `TransformLink`
    /// (`B_bind`). Same layout and domain as [`Self::geometry_to_bone`].
    pub bind_to_world: [f64; 12],
}

/// Per-mesh skinning (cluster form, FBX-native).
#[derive(Debug, Clone, Serialize)]
pub struct Skin {
    pub clusters: Vec<SkinClusterOut>,
}

/// One indexed mesh with optional skinning.
#[derive(Debug, Clone, Serialize)]
pub struct Mesh {
    pub name: String,
    /// Control points (indexed form — emitted once each).
    pub vertices: Vec<[f32; 3]>,
    /// Corner -> control-point remap, one entry per polygon corner (as in the
    /// file). `triangles` are already in control-point space; expanding
    /// `triangles` through `vertices` reproduces the triangulated de-indexed
    /// form the TS loader emitted — on the golden fixture, exactly 84,816
    /// positions (56,716 polygon corners -> 28,272 triangles).
    pub corner_to_vertex: Vec<u32>,
    /// Normals **per de-indexed triangle corner** (parallel to the de-indexed
    /// corner sequence the exporter writes; empty when the mesh has no
    /// normals). Computed through fbx-rs's normal-attribute indices
    /// (corner -> normal pool), so hard-edge meshes with shared positions but
    /// differing per-corner normals are preserved exactly — indexing by
    /// control point would silently return the wrong normals.
    pub corner_normals: Vec<[f32; 3]>,
    /// Whether normals were generated by the loader rather than authored.
    pub normals_generated: bool,
    /// UV coordinates of the first UV set, **per de-indexed triangle corner**
    /// (parallel to `corner_normals`; empty when the mesh has no UV set —
    /// absence is preserved, never fabricated as zeros).
    pub uvs: Vec<[f32; 2]>,
    /// Name of the first UV set (authored; e.g. `map1`), empty when unnamed.
    pub uv_name: String,
    /// ALL UV sets (M2M-035-R1 multi-UV support), per-triangle-corner UVs in
    /// source layer order — the first entry equals [`Mesh::uvs`]/
    /// [`Mesh::uv_name`]. Exporters write one LayerElementUV per set and
    /// bind a texture's `uv_set` to the matching layer.
    pub uv_sets: Vec<UvSetOut>,
    /// Local transform of the mesh's scene node (fbx-rs column-major affine
    /// `[f64; 12]`); `None` when fbx-rs exposes no node for the mesh.
    /// Consumers must not assume identity when this is `None`.
    pub node_transform: Option<[f64; 12]>,
    /// How many mesh-type scene nodes reference this geometry. `> 1` means
    /// instanced/shared geometry: the loader exposes the geometry ONCE (the
    /// first node's transform), so exporters must preserve every instance or
    /// refuse the input explicitly — never silently dedup (M2M-035-R1-
    /// INDEPENDENT-BIND: silent instance loss is forbidden).
    pub instance_count: usize,
    /// One entry per triangle, indices in control-point space.
    /// Corners with a missing remap entry are skipped defensively.
    pub triangles: Vec<[u32; 3]>,
    /// Material slot indices (into [`Scene::materials`]) referenced by this
    /// mesh, in file order (M2M-035-R1-MATERIAL-INTEGRATION). Empty when the
    /// mesh carries no material. More than one slot = multi-material mesh:
    /// every slot must be preserved (exporter emits one material object per
    /// source material and the per-face assignment via `face_material`) —
    /// silent reduction to the first slot is forbidden.
    pub material_slots: Vec<usize>,
    /// Per-triangle material slot (index into [`Mesh::material_slots`],
    /// parallel to `triangles`), expanded from the file's per-polygon
    /// assignment (M2M-035-R1-MATERIAL-INTEGRATION). Empty when the mesh has
    /// no material or the file exposes no per-face data.
    pub face_material: Vec<u32>,
    /// Skin clusters, when the mesh is skinned.
    pub skin: Option<Skin>,
}

/// Animated transform channel kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackProperty {
    Quaternion,
    Position,
    Scale,
}

impl TrackProperty {
    /// Component count per key.
    pub fn dim(self) -> usize {
        match self {
            TrackProperty::Quaternion => 4,
            TrackProperty::Position | TrackProperty::Scale => 3,
        }
    }
}

/// One animation track: a per-node transform channel with baked keys.
#[derive(Debug, Clone, Serialize)]
pub struct Track {
    /// Raw node name.
    pub node: String,
    /// Normalized node name (app convention).
    pub normalized_node: String,
    pub property: TrackProperty,
    /// Key times in seconds (ascending).
    pub times: Vec<f64>,
    /// Flattened key values (len == times.len() * property.dim()).
    pub values: Vec<f64>,
}

/// One animation clip, baked from one FBX animation stack (take).
#[derive(Debug, Clone, Serialize)]
pub struct Clip {
    /// Take name from the FBX stack (e.g. `mixamo.com`).
    pub name: String,
    /// Index of the source stack in the file.
    pub stack_index: usize,
    /// Playback duration in seconds.
    pub duration_s: f64,
    pub tracks: Vec<Track>,
}

/// Non-bone ancestor nodes between bones and their nearest bone/root
/// ancestor (M2M-035-R1-INDEPENDENT-BIND): armature objects, Nulls and other
/// wrapper nodes whose world transforms must survive export. The exporter
/// emits them as `Null` models so bones keep their source-parent-relative
/// local transforms AND animation curves untouched — no transform is ever
/// re-expressed in a different parent space.
#[derive(Debug, Clone, Serialize)]
pub struct AncestorOut {
    /// This node's scene-node index (for exporter parent resolution).
    pub node: usize,
    /// Raw node name.
    pub name: String,
    /// Parent scene-node index of this node (`None` = scene root).
    pub parent_node: Option<usize>,
    /// Node-local transform (fbx-rs column-major affine `[f64; 12]`;
    /// translations in fbx-rs's unit-scaled domain — same as
    /// [`Mesh::node_transform`]).
    pub local: [f64; 12],
}

/// One material map value/texture slot (fbx-rs `MaterialMap` projection,
/// M2M-035-R1-MATERIAL-INTEGRATION). `name` is the ufbx map name
/// (`diffuse_color`, `specular_exponent`, ...); `texture` indexes
/// [`Scene::textures`].
#[derive(Debug, Clone, Serialize)]
pub struct MaterialMapOut {
    pub name: String,
    /// Value components (`value_components` of the four are meaningful).
    pub value: [f64; 4],
    pub value_int: i64,
    pub value_components: u8,
    /// True when the file sets a value.
    pub has_value: bool,
    /// Texture index (into [`Scene::textures`]) when the map is textured.
    pub texture: Option<usize>,
    /// False when the file disables the texture.
    pub texture_enabled: bool,
}

/// One material→texture attachment (byte-exact property names from the
/// source; the exporter reproduces them as OP connections).
#[derive(Debug, Clone, Serialize)]
pub struct MaterialTextureOut {
    pub material_prop: String,
    pub shader_prop: String,
    /// Texture index (into [`Scene::textures`]).
    pub texture: usize,
}

/// One source material (M2M-035-R1-MATERIAL-INTEGRATION): the fidelity gate
/// forbids silent material/texture loss, so the loader projects the source
/// material graph and the exporter reproduces it.
#[derive(Debug, Clone, Serialize)]
pub struct MaterialOut {
    pub name: String,
    /// Shading model as written (e.g. "Phong", "phong").
    pub shading_model: String,
    /// FBX maps in ufbx order (values + texture links).
    pub maps: Vec<MaterialMapOut>,
    /// Texture attachments (material→texture OP edges).
    pub textures: Vec<MaterialTextureOut>,
}

/// Texture sampler Mapping facts (M2M-035-R1 extended texture scene).
/// fbx-rs does not expose the Texture node's P70 sampler entries
/// (`Translation`/`Rotation`/`Scaling`), so the loader recovers them from
/// the raw bytes; exporters write the source's raw values back verbatim
/// (Blender's negated-rotation/reciprocal-scaling is an IMPORT convention —
/// the raw FBX values are authoritative).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MappingOut {
    pub translation: Option<[f64; 3]>,
    pub rotation: Option<[f64; 3]>,
    pub scaling: Option<[f64; 3]>,
}

/// One source texture (M2M-035-R1-MATERIAL-INTEGRATION). `content` holds the
/// embedded image bytes (empty when the image is external — the file
/// references then survive as-is, never fabricated).
#[derive(Debug, Clone, Serialize)]
pub struct TextureOut {
    pub name: String,
    /// File reference as written (may be absolute).
    pub filename: String,
    /// Relative reference as written.
    pub relative_filename: String,
    /// Embedded image bytes (Video `Content`); empty = external/absent.
    pub content: Vec<u8>,
    /// UV set name sampled (empty = default set).
    pub uv_set: String,
    /// Wrap modes U/V (0 repeat, 1 clamp).
    pub wrap: [i64; 2],
    /// The source Video node's name (M2M-035-R1-MATERIAL-INTEGRATION),
    /// recovered from the raw bytes via the OO(video→texture) edge + object
    /// id — Blender names the Video node after the image DATABLOCK, which
    /// may differ from the file reference. `None` = no exact name found
    /// (exporters fall back to the filename-derived name).
    pub video_name: Option<String>,
    /// The source Video OBJECT id this texture is linked to via the OO
    /// (video→texture) edge (M2M-035-R1 extended texture scene + HAL
    /// identity gate 3cb1596): the source object id is the stable Video
    /// identity — exporters group by it, never by (name, reference, payload)
    /// heuristics (distinct source Videos with identical tuples are distinct
    /// objects). `None` = no OO video edge (exporters refuse before
    /// emission — no arbitrary merging).
    pub video_id: Option<i64>,
    /// Number of OO (video→texture) edges naming this texture: 1 = clean
    /// link; 0 = missing; >1 = ambiguous (exporters refuse 0 and >1).
    pub video_edge_count: u32,
    /// The linked Video node's OWN Filename metadata (raw scan; `None` =
    /// the source Video carries none). Distinct from the Texture's own
    /// [`TextureOut::filename`] alias (HAL video-link gate).
    pub video_filename: Option<String>,
    /// The linked Video node's OWN RelativeFilename metadata (raw scan;
    /// `None` = the source Video carries none). Distinct from the Texture's
    /// own [`TextureOut::relative_filename`] alias.
    pub video_relative_filename: Option<String>,
    /// Sampler Mapping (raw FBX values as written; M2M-035-R1 extended
    /// texture scene). `None` = the source carries no Mapping values.
    pub mapping: Option<MappingOut>,
    /// True when the source texture is a LayeredTexture (ordered layer
    /// children + BlendModes/Alphas; fbx-rs exposes `layers`). The exporter
    /// preserves the composite exactly (M2M-035-R1 layered preservation).
    pub layered: bool,
    /// LayeredTexture child layers in source child order (M2M-035-R1
    /// layered preservation): underlying texture index, blend mode, alpha.
    /// Empty for file textures.
    pub layered_layers: Vec<LayeredLayerOut>,
    /// Authoritative raw BlendModes array (loader raw scan; `None` = the
    /// source carries none). fbx-rs/ufbx coerce unknown blend modes (e.g.
    /// 999 -> 0), so the raw bytes are the exact source for the emitted
    /// arrays and validation (HAL UV-layered validation gate).
    pub layered_raw_modes: Option<Vec<i32>>,
    /// Authoritative raw Alphas array (loader raw scan; `None` = none).
    pub layered_raw_alphas: Option<Vec<f64>>,
}

/// One child layer of a LayeredTexture (M2M-035-R1 layered preservation).
#[derive(Debug, Clone, Serialize)]
pub struct LayeredLayerOut {
    /// Index into [`Scene::textures`] (fbx-rs layer texture index).
    pub texture: usize,
    /// ufbx blend mode discriminant (written back as the FBX int32 array).
    pub blend_mode: i64,
    /// Layer alpha (f64, verbatim).
    pub alpha: f64,
}

/// One UV set (M2M-035-R1 multi-UV support): name as authored + per-triangle-
/// corner UVs (parallel to [`Mesh::triangles`] corners), in source layer
/// order. The first set also feeds the legacy [`Mesh::uvs`]/[`Mesh::uv_name`].
#[derive(Debug, Clone, Serialize)]
pub struct UvSetOut {
    pub name: String,
    pub uvs: Vec<[f32; 2]>,
}

/// Parsed FBX scene, app-compatible.
#[derive(Debug, Clone, Serialize)]
pub struct Scene {
    /// Shared bone set (each bone exactly once).
    pub bones: Vec<Bone>,
    /// Meshes with indexed geometry and cluster skinning.
    pub meshes: Vec<Mesh>,
    /// Non-empty animation clips (one per non-empty stack).
    pub clips: Vec<Clip>,
    /// Bind-pose transforms (from the file's bind pose), one per bone node.
    pub bind_poses: Vec<PoseBoneOut>,
    /// Bones whose bind pose the FILE omits and this loader derived from
    /// parent-bind × node-local (e.g. Mixamo tip bones like `HeadTop_End`).
    /// Empty = every bone's bind pose came straight from the file.
    /// Consumers may surface it (`fbx-export` prints it) — derivations are
    /// never silent.
    pub derived_bind_poses: Vec<String>,
    /// Non-bone ancestor nodes (armature Nulls, object wrappers) collected
    /// from bone parent chains. The exporter emits them as `Null` models so
    /// bone locals and animation curves stay parent-relative exactly as in
    /// the source. Empty when every bone's parent is a bone or the root.
    pub ancestor_nodes: Vec<AncestorOut>,
    /// Source materials in file order (M2M-035-R1-MATERIAL-INTEGRATION).
    /// Meshes reference them via [`Mesh::material_slots`]; the exporter
    /// reproduces material→texture→video graphs exactly (names, map values,
    /// attachments, embedded image bytes).
    pub materials: Vec<MaterialOut>,
    /// Source textures in file order (M2M-035-R1-MATERIAL-INTEGRATION),
    /// including embedded image content when the file carries it.
    pub textures: Vec<TextureOut>,
    /// Bones referenced by skin clusters whose bind pose neither the file
    /// nor the loader's parent-chain derivation could determine
    /// (M2M-035-R1-MATERIAL-INTEGRATION). Empty = every skinned bone has a
    /// determined bind pose. Exporting an identity bind pose for a gap would
    /// silently deform the mesh — the exporter refuses instead of guessing.
    pub pose_gaps: Vec<String>,
    /// Per-stack bake failures with the exact error message. A file whose
    /// stacks all bake cleanly has this empty; consumers must surface it
    /// rather than pretending full output (M2M-035-R1-FIXES item 5).
    pub stack_errors: Vec<String>,
    /// Source-file `GlobalSettings` metadata (axis system + frame rate) read
    /// from the raw bytes; `None` when unreadable — exporters then fall back
    /// to [`SourceMetadata::reference_defaults`] and must report the
    /// fallback (never silently wrong metadata).
    pub source_metadata: Option<SourceMetadata>,
    /// Parser warnings (count).
    pub warnings: usize,
    /// Unsupported-feature reports (count).
    pub unsupported: usize,
}

fn to_f32_triples(values: &[[f64; 3]]) -> Vec<[f32; 3]> {
    values
        .iter()
        .map(|v| [v[0] as f32, v[1] as f32, v[2] as f32])
        .collect()
}

fn to_f32_pairs(values: &[[f64; 2]]) -> Vec<[f32; 2]> {
    values.iter().map(|v| [v[0] as f32, v[1] as f32]).collect()
}

/// Push one baked transform channel as a track, skipping constant/empty channels.
fn push_channel<const N: usize>(
    tracks: &mut Vec<Track>,
    raw: &str,
    normalized: &str,
    property: TrackProperty,
    constant: bool,
    keys: &[fbx_rs::BakedKey<N>],
) {
    if constant || keys.is_empty() {
        return;
    }
    let dim = property.dim();
    let times: Vec<f64> = keys.iter().map(|k| k.time).collect();
    let mut values = Vec::with_capacity(keys.len() * dim);
    for k in keys {
        values.extend_from_slice(&k.value[..dim]);
    }
    tracks.push(Track {
        node: raw.to_string(),
        normalized_node: normalized.to_string(),
        property,
        times,
        values,
    });
}

/// Map an associate-acquisition refusal to the public typed error. Shared by
/// the binary and ASCII acquisition paths so both refuse identically.
fn map_associate_scan_error(e: raw_settings::associate_model::ScanError) -> FbxError {
    match e {
        raw_settings::associate_model::ScanError::Malformed(message) => {
            FbxError::Malformed(message)
        }
        raw_settings::associate_model::ScanError::Unsupported { cluster, reason } => {
            FbxError::UnsupportedClusterAssociation { cluster, reason }
        }
    }
}

/// Parse FBX bytes into an app-compatible [`Scene`].
///
/// Handles the two spike gotchas: explicit per-stack baking (the default stack
/// selection can return empty channels) and namespace-normalized names.
pub fn load(bytes: &[u8]) -> Result<Scene, FbxError> {
    // HAL raw-array safety gate (PRE-PARSE): the authoritative raw
    // LayeredTexture BlendModes/Alphas arrays are checked with the bounded
    // exact-extent decoder BEFORE fbx-rs/ufbx parse the file — malformed
    // declared counts, length overruns and zlib extent mismatches must
    // never reach third-party decoding (no unbounded allocation, no hang,
    // no OOM). Semantic validation stays in the exporter.
    // ASCII acquisition (M2M-035-R1 Route 1): for ASCII FBX the authoritative
    // raw associate facts + source metadata are acquired from the SAME bounded
    // syntax::parse layer the crate pins — lossless, exact authored values —
    // instead of the binary-only walkers returning empty/None (which silently
    // lost associate evidence on ASCII). The binary path is unchanged.
    let is_binary = bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00");
    // Parse the bounded syntax Document ONCE for ASCII, shared by the
    // admission gate + associate/metadata acquisition below AND the
    // layered/video acquisition (`read_video_graph_ascii` pre-computed with
    // the admission). The binary path is unchanged.
    let ascii_doc = if is_binary {
        None
    } else {
        // Only genuinely parseable ASCII FBX gets acquisition; if the input is
        // not parseable ASCII FBX at all, defer to the effective converter
        // below (fbx_rs::load) so malformed/garbage input keeps producing the
        // canonical graceful load error instead of a fabricated acquisition
        // error. Valid ASCII FBX always parses here.
        fbx_rs::syntax::parse(bytes, &fbx_rs::syntax::Limits::default()).ok()
    };
    // FBX-ASCII-LAYERED-BOUNDARY (HAL seq2449): ASCII layered raw-array
    // admission BEFORE the converter — parity with the binary
    // check_layered_raw_arrays pre-parse gate. Structurally invalid layered
    // arrays (duplicate nodes, property counts, decode/count-cap failures)
    // must never reach fbx_rs::load. Reuses the SAME bounded syntax Document
    // and the SAME read_video_graph_ascii validator (no second scanner, no
    // second converter); the graph is computed once here and reused by the
    // video-graph acquisition below. Unparseable ASCII keeps the designed
    // deferral to the converter (canonical graceful load error).
    let ascii_video_graph: Option<raw_settings::VideoGraph> = match &ascii_doc {
        Some(doc) => Some(raw_settings::read_video_graph_ascii(doc).map_err(FbxError::Malformed)?),
        None => None,
    };
    let (associates, source_metadata) = if is_binary {
        let a = raw_settings::associate_model::scan(bytes).map_err(map_associate_scan_error)?;
        let m = raw_settings::read_global_settings(bytes);
        (a, m)
    } else {
        match &ascii_doc {
            Some(doc) => {
                let a = raw_settings::associate_model::scan_ascii(doc)
                    .map_err(map_associate_scan_error)?;
                let m = raw_settings::read_global_settings_ascii(doc);
                (a, m)
            }
            None => (std::collections::BTreeMap::new(), None),
        }
    };
    let scene = fbx_rs::load(bytes, &fbx_rs::LoadOptions::default())
        .map_err(|e| FbxError::Load(format!("{e:?}")))?;
    let mut raw_associates = std::collections::BTreeMap::new();
    for (source_id, fact) in associates {
        let metadata = source_metadata
            .as_ref()
            .ok_or(FbxError::UnsupportedClusterAssociation {
                cluster: source_id,
                reason: "associate matrix source axis/unit metadata unavailable",
            })?;
        let mut matching = scene
            .skin_clusters()
            .iter()
            .filter(|c| c.source_id == Some(source_id));
        let matched = matching
            .next()
            .ok_or(FbxError::UnsupportedClusterAssociation {
                cluster: source_id,
                reason: "associate matrix cluster omitted by converter",
            })?;
        if matching.next().is_some()
            || matched
                .bone_node
                .and_then(|i| scene.nodes().get(i))
                .and_then(|n| n.source_id())
                != Some(fact.target_source_id)
        {
            return Err(FbxError::UnsupportedClusterAssociation {
                cluster: source_id,
                reason: "associate matrix cluster source identity/target mismatch",
            });
        }
        raw_associates.insert(
            source_id,
            RawAssociateModel {
                values: fact.matrix,
                source_axes: RawAssociateModel::axes(metadata),
                source_unit_scale_factor: metadata.unit_scale_factor,
            },
        );
    }

    // Shared bone set — each bone exactly once (fixes the TS loader's
    // per-mesh duplication).
    let bones: Vec<Bone> = scene
        .bones()
        .iter()
        .map(|b| {
            let node_indices = b.instances.clone();
            let parent_node = node_indices
                .first()
                .and_then(|&ni| scene.nodes().get(ni))
                .and_then(|n| n.parent());
            Bone {
                name: b.name.clone(),
                normalized_name: normalize_fbx_name(&b.name),
                source_id: b.source_id,
                node_indices,
                parent_node,
            }
        })
        .collect();

    // Bind poses (rest transforms for export): the file's bind pose, one
    // entry per bone node.
    let mut bind_poses: Vec<PoseBoneOut> = scene
        .poses()
        .iter()
        .find(|p| p.is_bind_pose)
        .map(|p| {
            p.bone_poses
                .iter()
                .map(|bp| PoseBoneOut {
                    bone_node: bp.bone_node,
                    to_parent: bp.bone_to_parent.0,
                    to_world: bp.bone_to_world.0,
                })
                .collect()
        })
        .unwrap_or_default();

    // Synthesize bind poses for bones the file's bind pose OMITS. Observed:
    // Mixamo tip bones (golden: `mixamorig:HeadTop_End`) — the file's
    // BindPose covers root + skinned bones but not leaf tips, so those bones
    // exported with an identity rest transform (app/Blender placed them at
    // the parent origin instead of the bone tip). Derivation (standard rig
    // composition, same scaled domain as fbx-rs bind poses):
    //   to_parent = the bone node's local transform
    //   to_world  = parent bone's bind to_world × to_parent
    // Every derivation is reported via `Scene::derived_bind_poses` — never
    // silent. Bones with no ancestor bind-pose evidence keep the gap.
    let mut derived_bind_poses: Vec<String> = Vec::new();
    {
        use std::collections::HashMap;
        // node index -> bone index (first instance wins; matches the exporter).
        let mut node_to_bone: HashMap<usize, usize> = HashMap::new();
        for (bi, bone) in bones.iter().enumerate() {
            for &ni in &bone.node_indices {
                node_to_bone.entry(ni).or_insert(bi);
            }
        }
        let find_bind = |node: usize, poses: &[PoseBoneOut]| -> Option<usize> {
            poses.iter().position(|p| p.bone_node == node)
        };
        for bone in bones.iter() {
            let covered = bone
                .node_indices
                .iter()
                .any(|ni| find_bind(*ni, &bind_poses).is_some());
            if covered {
                continue;
            }
            let node_idx = match bone.node_indices.first() {
                Some(&ni) => ni,
                None => continue,
            };
            // Walk up the parent chain until a bone with a bind pose entry.
            let mut parent_to_world: Option<[f64; 12]> = None;
            let mut cur_parent = bone.parent_node;
            let mut hops = 0;
            while let Some(pn) = cur_parent {
                if hops >= bones.len() {
                    break; // cycle guard
                }
                hops += 1;
                if let Some(&pbi) = node_to_bone.get(&pn) {
                    if let Some(pi) = bones[pbi]
                        .node_indices
                        .iter()
                        .find_map(|ni| find_bind(*ni, &bind_poses))
                    {
                        parent_to_world = Some(bind_poses[pi].to_world);
                        break;
                    }
                }
                cur_parent = scene.nodes().get(pn).and_then(|n| n.parent());
            }
            let Some(pw) = parent_to_world else {
                continue; // no ancestor evidence — gap stays (as before)
            };
            let Some(node) = scene.nodes().get(node_idx) else {
                continue;
            };
            let local = node.node_to_parent().0;
            derived_bind_poses.push(bone.name.clone());
            bind_poses.push(PoseBoneOut {
                bone_node: node_idx,
                to_parent: local,
                to_world: compose_affine_colmajor(&pw, &local),
            });
        }
    }

    // Non-bone ancestor nodes (M2M-035-R1-INDEPENDENT-BIND): walk every
    // bone's parent chain and collect each node that is NOT a bone node
    // (armature objects, Nulls, wrappers). The exporter emits these as
    // `Null` models so bones keep their source-parent-relative locals AND
    // animation curves — the independent bind oracle caught exactly the loss
    // of these ancestors' world transforms (armature at (3,2,1) exported as
    // origin). Never silent: consumers see every collected ancestor.
    let ancestor_nodes: Vec<AncestorOut> = {
        use std::collections::HashMap;
        let mut bone_nodes: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for bone in &bones {
            for &ni in &bone.node_indices {
                bone_nodes.insert(ni);
            }
        }
        let mut seen: HashMap<usize, usize> = HashMap::new();
        let mut out: Vec<AncestorOut> = Vec::new();
        for bone in &bones {
            let mut cur = bone.parent_node;
            let mut hops = 0;
            while let Some(ni) = cur {
                hops += 1;
                if hops > scene.nodes().len() || bone_nodes.contains(&ni) {
                    break; // cycle guard, or a bone node — chain resolved there
                }
                let Some(node) = scene.nodes().get(ni) else {
                    break;
                };
                use std::collections::hash_map::Entry;
                match seen.entry(ni) {
                    Entry::Occupied(_) => {}
                    Entry::Vacant(v) => {
                        v.insert(out.len());
                        out.push(AncestorOut {
                            node: ni,
                            name: node.name().to_string(),
                            parent_node: node.parent(),
                            local: node.node_to_parent().0,
                        });
                    }
                }
                cur = node.parent();
            }
        }
        out
    };

    // Meshes: indexed geometry + cluster skin via SkinDeformer -> SkinCluster.
    let meshes: Vec<Mesh> = scene
        .meshes()
        .iter()
        .enumerate()
        .map(|(mesh_index, m)| {
            let skin_clusters: Vec<SkinClusterOut> = m
                .skin_deformers()
                .iter()
                .flat_map(|&deformer_idx| {
                    scene
                        .skin_deformers()
                        .get(deformer_idx)
                        .map(|d| d.clusters.clone())
                        .unwrap_or_default()
                })
                .filter_map(|cluster_idx| {
                    let cluster = scene.skin_clusters().get(cluster_idx)?;
                    let bone_name = cluster
                        .bone_node
                        .and_then(|ni| scene.nodes().get(ni))
                        .map(|n| n.name().to_string())?;
                    Some(SkinClusterOut {
                        source_id: cluster.source_id,
                        transform_associate_model: cluster
                            .source_id
                            .and_then(|id| raw_associates.get(&id))
                            .cloned(),
                        bone_name: bone_name.clone(),
                        normalized_bone_name: normalize_fbx_name(&bone_name),
                        vertices: cluster.vertices.clone(),
                        weights: cluster.weights.clone(),
                        geometry_to_bone: cluster.geometry_to_bone.0,
                        bind_to_world: cluster.bind_to_world.0,
                    })
                })
                .collect();
            // fbx-rs geometry is per-corner: `values()` holds control points,
            // `indices()` maps each polygon corner to a control point, and
            // `triangles()` carries polygon-corner indices. Remap triangles
            // into control-point space and expose the remap.
            let corner_to_vertex: Vec<u32> = m.positions().indices().to_vec();
            let n_poly_corners = corner_to_vertex.len();
            // UV sets (M2M-035-R1 multi-UV support): EVERY set — values plus
            // independent indices (corner -> uv pool), in source layer order.
            // Absence is preserved (empty vec), never fabricated;
            // present-but-inconsistent data is a hard error rather than
            // silent zero-fill (review blocker 2). The first set also feeds
            // the legacy `uvs`/`uv_name` fields below.
            let mut uv_sets_poly: Vec<(String, Vec<[f32; 2]>)> = Vec::new();
            for set in m.uv_sets() {
                let uv = set.uv();
                let vals = to_f32_pairs(uv.values());
                let idx = uv.indices();
                let poly: Vec<[f32; 2]> = if idx.is_empty() {
                    vals
                } else {
                    idx.iter()
                        .map(|&i| {
                            vals.get(i as usize).copied().ok_or_else(|| {
                                FbxError::Malformed(format!(
                                    "mesh {:?}: UV index {} out of range (pool {})",
                                    m.name(),
                                    i,
                                    vals.len()
                                ))
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?
                };
                if poly.len() != n_poly_corners {
                    return Err(FbxError::Malformed(format!(
                        "mesh {:?}: UV entries {} != polygon corners {}",
                        m.name(),
                        poly.len(),
                        n_poly_corners
                    )));
                }
                uv_sets_poly.push((set.name().to_string(), poly));
            }
            let uv_name = uv_sets_poly
                .first()
                .map(|(name, _)| name.clone())
                .unwrap_or_default();
            // Normals: values plus independent indices (corner -> normal
            // pool). The golden's Beta_Joints carries hard edges here
            // (non-identity indices: corner 2 -> normal 21), so the pool
            // indirection must be preserved — indexing by control point
            // would silently return the wrong normals (review blocker 1).
            let normals_poly: Vec<[f32; 3]> = match m.normals() {
                Some(n) => {
                    let vals = to_f32_triples(n.values());
                    let idx = n.indices();
                    let poly: Vec<[f32; 3]> = if idx.is_empty() {
                        vals
                    } else {
                        idx.iter()
                            .map(|&i| {
                                vals.get(i as usize).copied().ok_or_else(|| {
                                    FbxError::Malformed(format!(
                                        "mesh {:?}: normal index {} out of range (pool {})",
                                        m.name(),
                                        i,
                                        vals.len()
                                    ))
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?
                    };
                    if poly.len() != n_poly_corners {
                        return Err(FbxError::Malformed(format!(
                            "mesh {:?}: normal entries {} != polygon corners {}",
                            m.name(),
                            poly.len(),
                            n_poly_corners
                        )));
                    }
                    poly
                }
                None => Vec::new(),
            };
            let has_normals = !normals_poly.is_empty();
            // Triangles (control-point space) with per-triangle-corner
            // normals/UVs, computed in lockstep so the parallel arrays stay
            // aligned even when a corner remap entry is missing. The
            // exporter's corner space is the de-indexed triangle-corner
            // sequence (84,816 on golden), so per-corner data is mapped from
            // polygon-corner space through the raw triangle indices fbx-rs
            // exposes.
            let raw_tris = m.triangles();
            let mut triangles: Vec<[u32; 3]> = Vec::with_capacity(raw_tris.len() / 3);
            let mut uvs_all: Vec<Vec<[f32; 2]>> = uv_sets_poly
                .iter()
                .map(|_| Vec::with_capacity(raw_tris.len()))
                .collect();
            let has_uvs_all: Vec<bool> = uv_sets_poly.iter().map(|(_, p)| !p.is_empty()).collect();
            let mut corner_normals: Vec<[f32; 3]> = Vec::with_capacity(raw_tris.len());
            for c in raw_tris.chunks(3) {
                let (Some(ia), Some(ib), Some(ic)) = (
                    c.first()
                        .and_then(|&i| corner_to_vertex.get(i as usize).copied()),
                    c.get(1)
                        .and_then(|&i| corner_to_vertex.get(i as usize).copied()),
                    c.get(2)
                        .and_then(|&i| corner_to_vertex.get(i as usize).copied()),
                ) else {
                    continue;
                };
                triangles.push([ia, ib, ic]);
                for pc in [c[0], c[1], c[2]] {
                    for (si, (_, sp)) in uv_sets_poly.iter().enumerate() {
                        if has_uvs_all[si] {
                            uvs_all[si].push(sp.get(pc as usize).copied().ok_or_else(|| {
                                FbxError::Malformed(format!(
                                    "mesh {:?}: triangle corner {} out of UV range (set {})",
                                    m.name(),
                                    pc,
                                    si
                                ))
                            })?);
                        }
                    }
                    if has_normals {
                        corner_normals.push(normals_poly.get(pc as usize).copied().ok_or_else(
                            || {
                                FbxError::Malformed(format!(
                                    "mesh {:?}: triangle corner {} out of normal range",
                                    m.name(),
                                    pc
                                ))
                            },
                        )?);
                    }
                }
            }
            let uvs: Vec<[f32; 2]> = uvs_all.first().cloned().unwrap_or_default();
            let uv_sets_out: Vec<UvSetOut> = uv_sets_poly
                .iter()
                .zip(uvs_all)
                .map(|((name, _), uvs)| UvSetOut {
                    name: name.clone(),
                    uvs,
                })
                .collect();
            // The mesh's scene-node local transform (None => no evidence;
            // exporters must not silently assume identity — blocker 3).
            let node_transform = scene
                .nodes()
                .iter()
                .find(|n| n.mesh() == Some(mesh_index))
                .map(|n| n.node_to_parent().0);
            // Instanced/shared geometry: count mesh-type nodes referencing
            // this geometry. The loader exposes the geometry once (first
            // node's transform) — exporters must preserve or refuse, never
            // silently dedup (M2M-035-R1-INDEPENDENT-BIND).
            let instance_count = scene
                .nodes()
                .iter()
                .filter(|n| n.mesh() == Some(mesh_index))
                .count();
            Ok(Mesh {
                name: m.name().to_string(),
                vertices: to_f32_triples(m.positions().values()),
                corner_to_vertex,
                corner_normals,
                normals_generated: m.generated_normals(),
                uvs,
                uv_name,
                uv_sets: uv_sets_out,
                node_transform,
                instance_count,
                triangles,
                // Material slots + per-face assignment (M2M-035-R1-
                // MATERIAL-INTEGRATION): slot indices into scene.materials(),
                // file order; face values index into the slot list.
                material_slots: m.materials().to_vec(),
                // Per-triangle material assignment (M2M-035-R1-MATERIAL-
                // INTEGRATION): the file assigns per POLYGON; the exported
                // de-indexed geometry is per TRIANGLE. fbx-rs triangulates
                // each face into (count-2) consecutive triangles (face
                // order), so face i's slot covers exactly those triangles.
                // On any length mismatch (fbx-rs internals change), keep the
                // raw per-face values — the exporter's validation then
                // REFUSES with a typed length error instead of silently
                // mis-assigning.
                face_material: {
                    let mut tri_mat: Vec<u32> = Vec::with_capacity(raw_tris.len() / 3);
                    for (fi, face) in m.faces().iter().enumerate() {
                        let slot = m.face_material().get(fi).copied().unwrap_or(0);
                        let n = (face.count as usize).saturating_sub(2);
                        tri_mat.extend(std::iter::repeat_n(slot, n));
                    }
                    if tri_mat.len() == raw_tris.len() / 3 {
                        tri_mat
                    } else {
                        m.face_material().to_vec()
                    }
                },
                skin: if skin_clusters.is_empty() {
                    None
                } else {
                    Some(Skin {
                        clusters: skin_clusters,
                    })
                },
            })
        })
        .collect::<Result<Vec<_>, FbxError>>()?;

    // A matrix must not be silently lost by the existing per-mesh filter
    // (missing bone/skin association), or repeated ambiguously across meshes.
    for &source_id in raw_associates.keys() {
        let count = meshes
            .iter()
            .filter_map(|m| m.skin.as_ref())
            .flat_map(|s| &s.clusters)
            .filter(|c| c.source_id == Some(source_id))
            .count();
        if count != 1 {
            return Err(FbxError::UnsupportedClusterAssociation {
                cluster: source_id,
                reason: "associate matrix cluster missing or duplicated in projected mesh skin",
            });
        }
    }

    // Clips: bake EVERY stack explicitly (spike gotcha: default/None selection
    // returned empty channels on the Mixamo golden while stack 1 carried all
    // nodes). Skip empty takes ("Take 001" pattern). Bake failures are
    // reported per-stack with the exact error — never swallowed silently
    // (review blocker 5).
    let mut clips = Vec::new();
    let mut stack_errors = Vec::new();
    for (stack_index, stack) in scene.animation_stacks().iter().enumerate() {
        let baked = match scene.bake_animation(Some(stack_index), &fbx_rs::BakeOptions::default()) {
            Ok(b) => b,
            Err(e) => {
                stack_errors.push(format!(
                    "stack {stack_index} {:?}: bake failed: {e:?}",
                    stack.name
                ));
                continue;
            }
        };
        if baked.nodes.is_empty() {
            continue;
        }
        let mut tracks = Vec::new();
        for baked_node in &baked.nodes {
            let node = match scene.nodes().get(baked_node.node) {
                Some(n) => n,
                None => continue,
            };
            let raw = node.name().to_string();
            let normalized = normalize_fbx_name(&raw);
            push_channel(
                &mut tracks,
                &raw,
                &normalized,
                TrackProperty::Position,
                baked_node.constant_translation,
                &baked_node.translation_keys,
            );
            push_channel(
                &mut tracks,
                &raw,
                &normalized,
                TrackProperty::Quaternion,
                baked_node.constant_rotation,
                &baked_node.rotation_keys,
            );
            push_channel(
                &mut tracks,
                &raw,
                &normalized,
                TrackProperty::Scale,
                baked_node.constant_scale,
                &baked_node.scale_keys,
            );
        }
        clips.push(Clip {
            name: stack.name.clone(),
            stack_index,
            duration_s: baked.playback_duration,
            tracks,
        });
    }

    // Preserve Hermes's bounded ASCII pre-converter admission and reuse its graph.
    let video_graph = ascii_video_graph.unwrap_or_else(|| raw_settings::read_video_graph(bytes));
    let (materials, textures) = project_material_resources(&scene, &video_graph);

    // Pose coverage (M2M-035-R1-MATERIAL-INTEGRATION): a bone referenced by
    // a skin cluster whose bind pose neither the file nor the loader's
    // parent-chain derivation determined. The exporter refuses these instead
    // of writing a silent identity bind pose.
    let covered_bones: std::collections::HashSet<usize> = bind_poses
        .iter()
        .filter_map(|p| {
            bones
                .iter()
                .position(|b| b.node_indices.contains(&p.bone_node))
        })
        .collect();
    let mut pose_gaps: Vec<String> = Vec::new();
    for mesh in &meshes {
        if let Some(skin) = &mesh.skin {
            for cluster in &skin.clusters {
                let covered = bones.iter().enumerate().any(|(bi, b)| {
                    b.normalized_name == cluster.normalized_bone_name && covered_bones.contains(&bi)
                });
                if !covered && !pose_gaps.contains(&cluster.normalized_bone_name) {
                    pose_gaps.push(cluster.normalized_bone_name.clone());
                }
            }
        }
    }

    Ok(Scene {
        bones,
        meshes,
        clips,
        bind_poses,
        derived_bind_poses,
        ancestor_nodes,
        materials,
        textures,
        pose_gaps,
        stack_errors,
        source_metadata,
        warnings: scene.warnings().len(),
        unsupported: scene.unsupported().len(),
    })
}

/// Shared material/texture-only projection, independent of geometry, skin and
/// animation admission. Both callers supply a source-authenticated scene/graph.
pub(crate) fn project_material_resources(
    scene: &fbx_rs::Scene,
    video_graph: &raw_settings::VideoGraph,
) -> (Vec<MaterialOut>, Vec<TextureOut>) {
    // Materials + textures (M2M-035-R1-MATERIAL-INTEGRATION): project the
    // source material/texture graph — names, shading model, map values,
    // map→texture links, attachments and embedded image bytes — so the
    // exporter can reproduce it exactly. The fidelity gate forbids silent
    // material/texture loss; anything the exporter cannot reproduce must
    // refuse explicitly (typed errors), never drop data quietly.
    let materials: Vec<MaterialOut> = scene
        .materials()
        .iter()
        .map(|m| MaterialOut {
            name: m.name().to_string(),
            shading_model: m.shading_model().to_string(),
            maps: m
                .fbx_maps()
                .map(|(name, map)| MaterialMapOut {
                    name: name.to_string(),
                    value: map.value,
                    value_int: map.value_int,
                    value_components: u8::try_from(map.value_components).unwrap_or(u8::MAX),
                    has_value: map.has_value,
                    texture: map.texture,
                    texture_enabled: map.texture_enabled,
                })
                .collect(),
            textures: m
                .textures()
                .iter()
                .map(|t| MaterialTextureOut {
                    material_prop: String::from_utf8_lossy(&t.material_prop).into_owned(),
                    shader_prop: String::from_utf8_lossy(&t.shader_prop).into_owned(),
                    texture: t.texture,
                })
                .collect(),
        })
        .collect();
    let textures: Vec<TextureOut> = {
        // Video-node names via the raw graph scan (M2M-035-R1-MATERIAL-
        // INTEGRATION): pair each texture with its source Video node through
        // the OO(video→texture) edge + the texture's object id. The name
        // property carries the class suffix ("name\x00\x01Video"). None =
        // no exact name found (exporter falls back to the filename-derived
        // name — surfaced via corpus/oracle evidence, never silently
        // "corrected").
        let videos_by_id: std::collections::HashMap<i64, &str> = video_graph
            .videos
            .iter()
            .map(|(id, n)| (*id, n.as_str()))
            .collect();
        // Sampler Mapping (M2M-035-R1 extended texture scene): fbx-rs does
        // not expose the Texture node's P70 Translation/Rotation/Scaling —
        // pair the raw-scan facts with each texture via its object id.
        let tex_raw_by_id: std::collections::HashMap<i64, &raw_settings::TextureRawOut> =
            video_graph.textures.iter().map(|t| (t.id, t)).collect();
        // Authoritative raw LayeredTexture arrays by node id (HAL
        // UV-layered validation gate): fbx-rs coerces unknown blend modes,
        // so the raw BlendModes/Alphas are paired via `source_id`.
        let layered_raw_by_id: std::collections::HashMap<i64, &raw_settings::LayeredRawOut> =
            video_graph.layered.iter().map(|l| (l.id, l)).collect();
        // Video link facts per texture (M2M-035-R1 identity gate): the
        // source Video OBJECT id is the stable identity. Only OO edges whose
        // SOURCE is a known Video object count (a LayeredTexture's children
        // are file textures, not Videos — their incoming OO edges must not
        // fabricate video links). 1 clean, 0 missing, >1 ambiguous. The name
        // property carries the class suffix ("name\x00\x01Video").
        let texture_video_links: Vec<(Option<i64>, u32, Option<String>)> = scene
            .textures()
            .iter()
            .map(|t| {
                let edges: Vec<i64> = match t.source_id() {
                    Some(tid) => video_graph
                        .oo_edges
                        .iter()
                        .filter(|(v, d)| *d == tid && videos_by_id.contains_key(v))
                        .map(|(v, _)| *v)
                        .collect(),
                    None => Vec::new(),
                };
                let video_id = edges.first().copied();
                let name = video_id
                    .and_then(|vid| videos_by_id.get(&vid))
                    .map(|n| n.split('\x00').next().unwrap_or(n).to_string());
                (video_id, edges.len() as u32, name)
            })
            .collect();
        scene
            .textures()
            .iter()
            .enumerate()
            .map(|(ti, t)| TextureOut {
                name: t.name().to_string(),
                filename: t.filename().to_string(),
                relative_filename: t.relative_filename().to_string(),
                content: t.content().to_vec(),
                uv_set: t.uv_set().to_string(),
                wrap: t.wrap(),
                video_name: texture_video_links[ti].2.clone(),
                video_id: texture_video_links[ti].0,
                video_edge_count: texture_video_links[ti].1,
                video_filename: texture_video_links[ti]
                    .0
                    .and_then(|vid| video_graph.video_meta.get(&vid))
                    .and_then(|m| m.filename.clone()),
                video_relative_filename: texture_video_links[ti]
                    .0
                    .and_then(|vid| video_graph.video_meta.get(&vid))
                    .and_then(|m| m.relative_filename.clone()),
                mapping: t
                    .source_id()
                    .and_then(|id| tex_raw_by_id.get(&id))
                    .map(|raw| MappingOut {
                        translation: raw.translation,
                        rotation: raw.rotation,
                        scaling: raw.scaling,
                    })
                    .filter(|m| {
                        m.translation.is_some() || m.rotation.is_some() || m.scaling.is_some()
                    }),
                layered: !t.layers().is_empty(),
                layered_raw_modes: if t.is_layered() {
                    t.source_id()
                        .and_then(|id| layered_raw_by_id.get(&id))
                        .map(|r| r.modes.clone())
                } else {
                    None
                },
                layered_raw_alphas: if t.is_layered() {
                    t.source_id()
                        .and_then(|id| layered_raw_by_id.get(&id))
                        .map(|r| r.alphas.clone())
                } else {
                    None
                },
                layered_layers: {
                    // Autodesk defines Overlay as value 30. The pinned codec
                    // omits that known value; recover it only from an exact,
                    // source-ID-bound raw array and matching child OO order.
                    // Unknown larger modes still fail the export validator.
                    let exact_raw = t.source_id().and_then(|id| {
                        let raw = layered_raw_by_id.get(&id)?;
                        let children = video_graph
                            .oo_edges
                            .iter()
                            .filter(|(_, dst)| *dst == id)
                            .map(|(src, _)| Some(*src))
                            .collect::<Vec<_>>();
                        let typed_children = t
                            .layers()
                            .iter()
                            .map(|l| {
                                scene
                                    .textures()
                                    .get(l.texture)
                                    .and_then(|child| child.source_id())
                            })
                            .collect::<Vec<_>>();
                        (children == typed_children
                            && children.iter().all(Option::is_some)
                            && raw.modes.len() == typed_children.len()
                            && raw.alphas.len() == typed_children.len())
                        .then_some(*raw)
                    });
                    t.layers()
                        .iter()
                        .enumerate()
                        .map(|(i, l)| LayeredLayerOut {
                            texture: l.texture,
                            blend_mode: if exact_raw.is_some_and(|raw| raw.modes[i] == 30) {
                                30
                            } else {
                                l.blend_mode
                            },
                            alpha: l.alpha,
                        })
                        .collect()
                },
            })
            .collect()
    };

    (materials, textures)
}

/// Compose two fbx-rs column-major affine matrices `[f64; 12]` (basis in
/// columns 0..2, translation in column 3 = elements 9..11):
/// `result = parent * local` (column-vector convention: `local` applies
/// first, then `parent`). Used to derive bind poses for bones the source
/// file's bind pose omits (Mixamo tip bones) and by the exporter for the
/// cluster bind-matrix invariant check (`B_bind * G`).
///
/// Column-major storage: element (row r, column c) lives at `[c*3 + r]`.
///   C(r,c) = sum_k P(r,k)·L(k,c)  =>  out[c*3+r] = sum_k parent[k*3+r]·local[c*3+k]
///   t(r)   = sum_c P(r,c)·lt(c) + tP(r)  =>  out[9+r] = sum_c parent[c*3+r]·local[9+c] + parent[9+r]
pub fn compose_affine_colmajor(parent: &[f64; 12], local: &[f64; 12]) -> [f64; 12] {
    let mut out = [0.0f64; 12];
    for c in 0..3 {
        for r in 0..3 {
            out[c * 3 + r] = (0..3).map(|k| parent[k * 3 + r] * local[c * 3 + k]).sum();
        }
    }
    for r in 0..3 {
        out[9 + r] = (0..3)
            .map(|c| parent[c * 3 + r] * local[9 + c])
            .sum::<f64>()
            + parent[9 + r];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_namespace_separator() {
        assert_eq!(normalize_fbx_name("mixamorig:Head"), "mixamorigHead");
        assert_eq!(normalize_fbx_name("mixamorig:Hips"), "mixamorigHips");
    }

    #[test]
    fn normalize_passes_through_without_separator() {
        assert_eq!(normalize_fbx_name("Take 001"), "Take 001");
        assert_eq!(normalize_fbx_name(""), "");
    }

    #[test]
    fn normalize_handles_multiple_separators() {
        assert_eq!(normalize_fbx_name("a:b:c"), "abc");
        assert_eq!(normalize_fbx_name("::"), "");
    }

    #[test]
    fn track_property_dims() {
        assert_eq!(TrackProperty::Quaternion.dim(), 4);
        assert_eq!(TrackProperty::Position.dim(), 3);
        assert_eq!(TrackProperty::Scale.dim(), 3);
    }

    #[test]
    fn push_channel_skips_empty() {
        let mut tracks = Vec::new();
        let keys: [fbx_rs::BakedKey<3>; 0] = [];
        push_channel(&mut tracks, "n", "n", TrackProperty::Position, false, &keys);
        assert!(tracks.is_empty(), "empty keys must not produce a track");
        // Constant-channel skipping is exercised on the real fixture in
        // tests/golden.rs (BakedKey is non-exhaustive — cannot construct here).
    }

    #[test]
    fn compose_affine_identity_and_translation() {
        let id: [f64; 12] = [
            1.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, //
            0.0, 0.0, 1.0, //
            0.0, 0.0, 0.0,
        ];
        // Identity * identity = identity.
        assert_eq!(compose_affine_colmajor(&id, &id), id);
        // Translation-only composition: (0,1,0) * (1,2,3) = (1,3,3).
        let mut parent = id;
        parent[9] = 0.0;
        parent[10] = 1.0;
        parent[11] = 0.0;
        let mut local = id;
        local[9] = 1.0;
        local[10] = 2.0;
        local[11] = 3.0;
        let out = compose_affine_colmajor(&parent, &local);
        assert!(
            (out[9] - 1.0).abs() < 1e-12
                && (out[10] - 3.0).abs() < 1e-12
                && (out[11] - 3.0).abs() < 1e-12,
            "translation composition: {:?}",
            &out[9..12]
        );
    }

    #[test]
    fn compose_affine_rotation_carries_translation() {
        // Parent = Rz(90°) (column-major: col0=(0,1,0), col1=(-1,0,0),
        // col2=(0,0,1), translation zero); local = translation (1,0,0).
        // World translation = Rz90 * (1,0,0) + 0 = (0,1,0).
        // NOTE: [f64; 12] is a 3x4 affine — elements 9..11 are the
        // translation; there is no w component.
        let mut parent = [0.0f64; 12];
        parent[0] = 0.0;
        parent[1] = 1.0;
        parent[2] = 0.0; // col0
        parent[3] = -1.0;
        parent[4] = 0.0;
        parent[5] = 0.0; // col1
        parent[6] = 0.0;
        parent[7] = 0.0;
        parent[8] = 1.0; // col2
        let mut local = [0.0f64; 12];
        local[0] = 1.0;
        local[4] = 1.0;
        local[8] = 1.0; // identity basis
        local[9] = 1.0; // t=(1,0,0)
        let out = compose_affine_colmajor(&parent, &local);
        assert!(
            (out[9] - 0.0).abs() < 1e-12
                && (out[10] - 1.0).abs() < 1e-12
                && (out[11] - 0.0).abs() < 1e-12,
            "rotation must carry the child translation: {:?}",
            &out[9..12]
        );
    }
}
