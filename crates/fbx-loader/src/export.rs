//! Binary FBX 7.4 (7400) export for Mesh2Motion.
//!
//! Replaces the TypeScript exporter (`@comfyorg/fbx-exporter-three`) with a
//! hand-written Rust writer. Byte-level layout was reverse-engineered from the
//! reference output of the TS exporter (`tools/fbx-export-ref/`) and proven
//! readable by all three readers in the ecosystem: the app's `BinaryParser`,
//! `fbx-rs`, and Blender 5.3.
//!
//! * Header: `"Kaydara FBX Binary  \x00\x1a\x00"` + u32 version (7400), LE.
//! * Node record: `[endOffset u32][numProperties u32][propertyListLen u32]
//!   [nameLen u8][name][properties][child nodes]` — NO null terminator;
//!   `endOffset` is the exact record end (absolute).
//! * Node style (mirrors the TS exporter, proven with all three readers):
//!   object nodes carry the direct trio `[L id][S name][S attrType]`;
//!   every scalar/array field is a *single-property child node* (the app
//!   parser hoists those as named fields); Properties70 entries live in a
//!   `Properties70` child node as `P` sub-nodes with
//!   `[S name][S type][S type2][S flag][value...]` (vector = three `D`).
//!   Connections are the exception: `C` child nodes carry direct properties
//!   (OO: `[S "OO"][L from][L to]`; OP: `[S "OP"][L src][L dst][S property]`).
//! * Scalar properties: `I` i32, `L` i64, `F` f32, `D` f64, `C` bool(u8),
//!   `S` string (`[u32 len][bytes]`).
//! * Arrays: `[type][len u32][encoding u32][encoding==1 ? clen u32 + zlib : raw]`.
//! * FBX matrices: `a[16]` row-major, translation at elements 12..14.
//! * KTime: seconds × 46 186 158 000 (i64) for FBX < 8000.
//! * Geometry is emitted de-indexed (one vertex per polygon corner, as the TS
//!   exporter does); `PolygonVertexIndex` uses the `~i` (=-i-1) convention for
//!   the last vertex of each triangle.
//! * Rotation: FBX RotationOrder 0 ≡ three.js `ZYX` (XYZ extrinsic,
//!   R = Rz·Ry·Rx) per the app's `getEulerOrder`; Euler values in degrees.
//!
//! v1 scope: rig + de-indexed geometry (normals/UVs/material layers) +
//! indexed skin + bind pose + animation clips + source material/texture/
//! video graphs (names, map values, attachments, embedded image bytes —
//! M2M-035-R1-MATERIAL-INTEGRATION). Unsupported shapes refuse explicitly
//! (instanced geometry, multi-material meshes, incomplete bind-pose
//! coverage, non-bone animation); no morph targets, props/cameras/lights.

use crate::{compose_affine_colmajor, LayeredLayerOut, Scene, TrackProperty};
use std::io::Write;

// ---------------------------------------------------------------------------
// Writer core
// ---------------------------------------------------------------------------

/// FBX KTime ticks per second for FBX versions < 8000 (TS exporter's
/// FBX_KTIME_V7 constant).
pub const KTIME_PER_SECOND: f64 = 46_186_158_000.0;

/// FBX binary magic (23 bytes); the u32 version follows.
const FBX_MAGIC: &[u8] = b"Kaydara FBX Binary  \x00\x1a\x00";
pub const FBX_VERSION_7400: u32 = 7400;

#[derive(Debug)]
pub enum ExportError {
    /// An animation track referenced a bone index outside the scene.
    UnknownBone(usize),
    /// Two distinct raw bone names normalize to the same app name — track
    /// and cluster identity is ambiguous, so the export is refused rather
    /// than silently resolved first-wins (M2M-035-R1-FIXES item 4).
    AmbiguousBoneName(String),
    /// An animation track referenced a node outside the shared bone set.
    UnknownTrackNode(String),
    /// A skin cluster referenced a bone outside the shared bone set.
    UnknownClusterBone(String),
    /// Explicit unassociated source skin rows cannot be encoded exactly.
    UnsupportedNonordinarySkin {
        mesh: usize,
        reason: &'static str,
    },
    UnsupportedVertexColor {
        mesh: usize,
        corner: usize,
    },
    UnsupportedTangentFrame {
        mesh: usize,
        reason: &'static str,
    },
    /// Raw associate-model provenance cannot be preserved exactly.
    UnsupportedAssociateModel {
        mesh: usize,
        cluster: usize,
        reason: &'static str,
    },
    /// A mesh has no scene-node transform evidence — silently writing an
    /// identity transform would place the mesh wrong; refused instead.
    MissingMeshTransform(usize),
    /// An index addressed outside its array (bone / vertex / corner / slot).
    IndexOutOfRange(String),
    /// A parallel array's length disagrees with its partner (normals vs
    /// corners, indices vs weights, values vs times×dim).
    LengthMismatch(String),
    /// A non-finite (NaN/Inf) value in a transform, corner, weight or key.
    NonFinite(String),
    /// The bone parent graph contains a cycle.
    ParentCycle(usize),
    /// Instanced/shared geometry: several mesh nodes reference one geometry.
    /// The loader exposes the geometry once, so v1 refuses rather than
    /// silently dropping instances (M2M-035-R1-INDEPENDENT-BIND: explicit
    /// refusal beats silent data loss).
    MeshInstanceUnsupported {
        mesh: usize,
        instances: usize,
    },
    /// A mesh's cluster bind matrices are inconsistent: `B_bind_i * G_i`
    /// differs across clusters, so the mesh bind pose is ambiguous. Refused
    /// rather than picking one (M2M-035-R1-INDEPENDENT-BIND).
    InconsistentClusterBind {
        mesh: usize,
        deviation: f64,
    },
    /// A skin cluster references a bone whose bind pose could not be
    /// determined (neither from the file nor by parent-chain derivation).
    /// Writing an identity bind pose would silently deform the mesh, so the
    /// export is refused (M2M-035-R1-MATERIAL-INTEGRATION pose coverage).
    PoseCoverageIncomplete {
        bone: String,
    },
    /// A LayeredTexture's layer structure is malformed (no layers, or a
    /// layer references a missing texture) — nothing exact to preserve.
    LayeredTextureMalformed {
        texture: usize,
        reason: &'static str,
    },
    /// A LayeredTexture layer references another LayeredTexture — nesting
    /// is not qualified for export; refuse rather than guess semantics.
    LayeredTextureNestedUnsupported {
        texture: usize,
    },
    /// A LayeredTexture carries no authoritative raw BlendModes/Alphas
    /// arrays — nothing exact to preserve or validate against (HAL
    /// UV-layered validation gate).
    LayeredTextureRawMissing {
        texture: usize,
    },
    /// Raw BlendModes/Alphas array lengths disagree with each other or with
    /// the child link count (HAL UV-layered validation gate).
    LayeredRawArrayMismatch {
        texture: usize,
        modes: usize,
        alphas: usize,
        layers: usize,
    },
    /// A raw blend mode is outside the authored FBX SDK mode range [0, 30]
    /// (HAL raw-array gate: BLEND_OVERLAY=30 exclusive — the pinned parser
    /// normalizes it). Unknown/unsupported semantics are refused, never
    /// silently coerced (source mode 999 must not become 0).
    LayeredBlendModeUnsupported {
        texture: usize,
        layer: usize,
        mode: i32,
    },
    /// A layer alpha (raw) is not finite (HAL UV-layered validation gate).
    LayeredAlphaNonFinite {
        texture: usize,
        layer: usize,
    },
    /// Typed layer data disagrees with the authoritative raw arrays — no
    /// single record to preserve (HAL UV-layered validation gate).
    LayeredRawTypedMismatch {
        texture: usize,
        layer: usize,
    },
    /// A texture has no source OO (video→texture) edge. The source Video
    /// object id is the stable identity (HAL identity gate 3cb1596); without
    /// a link there is no identity to preserve, and merging by content/name
    /// heuristics would conflate or fabricate objects — refused before
    /// emission instead of arbitrary merging.
    TextureVideoLinkMissing {
        texture: usize,
    },
    /// A texture is named by more than one source OO (video→texture) edge —
    /// the Video identity is ambiguous; refused before emission (no guessing).
    TextureVideoLinkAmbiguous {
        texture: usize,
        links: u32,
    },
    /// Textures sharing one source Video id carry inconsistent Video
    /// metadata/payload (hand-constructed or corrupted scene) — no single
    /// authoritative Video record can be derived; refused before emission.
    VideoGroupMetadataInconsistent {
        texture: usize,
    },
    /// A named texture UV set does not uniquely identify an exported mesh UV layer.
    TextureUvSetUnsupported {
        mesh: usize,
        texture: usize,
        requested: String,
        available: String,
    },
    /// Only the two FBX wrap enum values verified here are supported.
    TextureWrapModeUnsupported {
        texture: usize,
        wrap: [i64; 2],
    },
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::UnknownBone(i) => write!(f, "track references unknown bone index {i}"),
            ExportError::AmbiguousBoneName(n) => {
                write!(
                    f,
                    "bone names normalize ambiguously to '{n}' — refusing to guess"
                )
            }
            ExportError::UnknownTrackNode(n) => {
                write!(f, "animation track references unknown node '{n}'")
            }
            ExportError::UnknownClusterBone(n) => {
                write!(f, "skin cluster references unknown bone '{n}'")
            }
            ExportError::UnsupportedNonordinarySkin { mesh, reason } => write!(
                f, "mesh {mesh}: nonordinary skin unsupported ({reason})"
            ),
            ExportError::UnsupportedAssociateModel { mesh, cluster, reason } => write!(f,"mesh {mesh} cluster {cluster}: raw associate model unsupported ({reason})"),
            ExportError::MissingMeshTransform(mi) => {
                write!(f, "mesh {mi} has no scene-node transform evidence")
            }
            ExportError::IndexOutOfRange(d) => write!(f, "index out of range: {d}"),
            ExportError::UnsupportedTangentFrame {mesh,reason} => write!(f,"unsupported tangent frame in mesh {mesh}: {reason}"),
            ExportError::UnsupportedVertexColor { mesh, corner } => write!(f,"unsupported vertex color: mesh {mesh} corner {corner} is not bounded opaque RGBA"),
            ExportError::LengthMismatch(d) => write!(f, "length mismatch: {d}"),
            ExportError::NonFinite(d) => write!(f, "non-finite value: {d}"),
            ExportError::ParentCycle(i) => write!(f, "bone {i} parent graph contains a cycle"),
            ExportError::MeshInstanceUnsupported { mesh, instances } => write!(
                f,
                "mesh {mesh} is instanced ({instances} nodes share one geometry) — \
                 preserving instances is not supported yet; refusing rather than \
                 silently dropping instances"
            ),
            ExportError::InconsistentClusterBind { mesh, deviation } => write!(
                f,
                "mesh {mesh} cluster bind matrices inconsistent: B_bind*G differs \
                 by {deviation:.3e} across clusters — mesh bind pose ambiguous"
            ),
            ExportError::PoseCoverageIncomplete { bone } => write!(
                f,
                "skin cluster bone '{bone}' has no determined bind pose — refusing \
                 to export a silent identity bind pose"
            ),
            ExportError::LayeredTextureMalformed { texture, reason } => write!(
                f,
                "texture {texture} is a malformed LayeredTexture ({reason}) — \
                 refusing rather than emitting an unverifiable layer graph"
            ),
            ExportError::LayeredTextureNestedUnsupported { texture } => write!(
                f,
                "texture {texture} is a LayeredTexture whose layer references \
                 another LayeredTexture — nesting is not qualified for export"
            ),
            ExportError::LayeredTextureRawMissing { texture } => write!(
                f,
                "texture {texture} is a LayeredTexture without authoritative \
                 raw BlendModes/Alphas arrays — nothing exact to preserve"
            ),
            ExportError::LayeredRawArrayMismatch { texture, modes, alphas, layers } => write!(
                f,
                "texture {texture} raw layered arrays disagree: {modes} modes, \
                 {alphas} alphas, {layers} child links — refusing rather than \
                 guessing the authoritative record"
            ),
            ExportError::LayeredBlendModeUnsupported { texture, layer, mode } => write!(
                f,
                "texture {texture} layer {layer} raw blend mode {mode} is outside \
                 the authored FBX SDK mode range [0, 30] — refusing rather \
                 than silently coercing"
            ),
            ExportError::LayeredAlphaNonFinite { texture, layer } => write!(
                f,
                "texture {texture} layer {layer} raw alpha is not finite — \
                 refusing rather than emitting nonfinite data"
            ),
            ExportError::LayeredRawTypedMismatch { texture, layer } => write!(
                f,
                "texture {texture} layer {layer} typed data disagrees with the \
                 authoritative raw arrays — refusing rather than guessing"
            ),
            ExportError::TextureVideoLinkMissing { texture } => write!(
                f,
                "texture {texture} has no source OO (video→texture) edge — no Video \
                 identity to preserve; refusing rather than fabricating or merging \
                 by content heuristics"
            ),
            ExportError::TextureVideoLinkAmbiguous { texture, links } => write!(
                f,
                "texture {texture} is named by {links} source OO (video→texture) \
                 edges — ambiguous Video identity; refusing rather than guessing"
            ),
            ExportError::VideoGroupMetadataInconsistent { texture } => write!(
                f,
                "texture {texture} shares a source Video id with another group \
                 member but carries inconsistent Video metadata/payload — no \
                 authoritative Video record; refusing rather than guessing"
            ),
            ExportError::TextureUvSetUnsupported { mesh, texture, requested, available } => write!(f, "mesh {mesh} texture {texture} samples UV set {requested:?}, but cannot uniquely resolve it in {available:?} — refusing wrong sampling"),
            ExportError::TextureWrapModeUnsupported { texture, wrap } => write!(f, "texture {texture} wrap modes {wrap:?} unsupported; expected repeat (0) or clamp (1)"),
        }
    }
}

impl std::error::Error for ExportError {}

/// Low-level binary FBX writer.
pub struct FbxWriter {
    buf: Vec<u8>,
}

impl FbxWriter {
    pub fn new() -> Self {
        let mut buf = Vec::with_capacity(1 << 20);
        buf.extend_from_slice(FBX_MAGIC);
        buf.extend_from_slice(&FBX_VERSION_7400.to_le_bytes());
        Self { buf }
    }

    fn put_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    fn put_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_i32(&mut self, v: i32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_i64(&mut self, v: i64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_f32(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_f64(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn put_str(&mut self, s: &str) {
        self.put_u32(s.len() as u32);
        self.buf.extend_from_slice(s.as_bytes());
    }

    /// Write a node record; `body` fills the property/child section.
    ///
    /// Nodes that gained child records are closed with a null-terminator
    /// record (13 zero bytes) INSIDE their extent — the node's `endOffset`
    /// points after that null (fbx-rs's flat scan and the FBX SDK both rely
    /// on this; proven against the reference exporter's output).
    pub fn node<F: FnOnce(&mut NodeWriter)>(&mut self, name: &str, body: F) {
        let start = self.buf.len();
        // Placeholder header: endOffset, numProperties, propertyListLen, nameLen.
        self.put_u32(0);
        self.put_u32(0);
        self.put_u32(0);
        self.put_u8(name.len() as u8);
        self.buf.extend_from_slice(name.as_bytes());
        let mut nw = NodeWriter {
            w: self,
            num_props: 0,
            prop_len: 0u64,
            children: 0,
        };
        body(&mut nw);
        let has_children = nw.children > 0;
        let num_props = nw.num_props;
        let prop_len = nw.prop_len;
        if has_children {
            self.put_u32(0);
            self.put_u32(0);
            self.put_u32(0);
            self.put_u8(0);
        }
        let end = self.buf.len();
        self.buf[start..start + 4].copy_from_slice(&(end as u32).to_le_bytes());
        self.buf[start + 4..start + 8].copy_from_slice(&num_props.to_le_bytes());
        self.buf[start + 8..start + 12].copy_from_slice(&(prop_len as u32).to_le_bytes());
    }

    /// Write the top-level null terminator (closes the root child list).
    pub fn finish_null(&mut self) {
        self.put_u32(0);
        self.put_u32(0);
        self.put_u32(0);
        self.put_u8(0);
    }

    /// Consume and return the file bytes.
    pub fn finish(mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

impl Default for FbxWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// Property/child writer for one node record.
pub struct NodeWriter<'a> {
    w: &'a mut FbxWriter,
    num_props: u32,
    prop_len: u64,
    children: u32,
}

impl<'a> NodeWriter<'a> {
    fn add(&mut self, len: u64) {
        self.num_props += 1;
        self.prop_len += len;
    }

    pub fn i32(&mut self, v: i32) {
        self.w.put_u8(b'I');
        self.w.put_i32(v);
        self.add(5);
    }

    pub fn i64(&mut self, v: i64) {
        self.w.put_u8(b'L');
        self.w.put_i64(v);
        self.add(9);
    }

    pub fn f32(&mut self, v: f32) {
        self.w.put_u8(b'F');
        self.w.put_f32(v);
        self.add(5);
    }

    pub fn f64(&mut self, v: f64) {
        self.w.put_u8(b'D');
        self.w.put_f64(v);
        self.add(9);
    }

    pub fn boolean(&mut self, v: bool) {
        self.w.put_u8(b'C');
        self.w.put_u8(v as u8);
        self.add(2);
    }

    pub fn str(&mut self, v: &str) {
        self.w.put_u8(b'S');
        self.w.put_str(v);
        self.add(5 + v.len() as u64);
    }

    fn array_prop(&mut self, type_char: u8, bytes: &[u8], len: usize) {
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).expect("zlib write");
        let compressed = encoder.finish().expect("zlib finish");
        self.w.put_u8(type_char);
        self.w.put_u32(len as u32);
        self.w.put_u32(1); // encoding: 1 = zlib (mirrors the reference)
        self.w.put_u32(compressed.len() as u32);
        self.w.buf.extend_from_slice(&compressed);
        self.add(1 + 4 + 4 + 4 + compressed.len() as u64);
    }

    pub fn arr_i32(&mut self, v: &[i32]) {
        let mut bytes = Vec::with_capacity(v.len() * 4);
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        self.array_prop(b'i', &bytes, v.len());
    }

    pub fn arr_i64(&mut self, v: &[i64]) {
        let mut bytes = Vec::with_capacity(v.len() * 8);
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        self.array_prop(b'l', &bytes, v.len());
    }

    pub fn arr_f32(&mut self, v: &[f32]) {
        let mut bytes = Vec::with_capacity(v.len() * 4);
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        self.array_prop(b'f', &bytes, v.len());
    }

    pub fn arr_f64(&mut self, v: &[f64]) {
        let mut bytes = Vec::with_capacity(v.len() * 8);
        for x in v {
            bytes.extend_from_slice(&x.to_le_bytes());
        }
        self.array_prop(b'd', &bytes, v.len());
    }

    /// Child node (recursive). Child nodes live inside the parent's section
    /// but are NOT counted in this node's numProperties/propertyListLen.
    pub fn node<F: FnOnce(&mut NodeWriter)>(&mut self, name: &str, body: F) {
        self.children += 1;
        self.w.node(name, body);
    }

    // -- single-property child nodes (hoisted by the app parser as fields) --

    pub fn single_i32(&mut self, name: &str, v: i32) {
        self.node(name, |n| n.i32(v));
    }

    pub fn single_i64(&mut self, name: &str, v: i64) {
        self.node(name, |n| n.i64(v));
    }

    pub fn single_f64(&mut self, name: &str, v: f64) {
        self.node(name, |n| n.f64(v));
    }

    pub fn single_bool(&mut self, name: &str, v: bool) {
        self.node(name, |n| n.boolean(v));
    }

    pub fn single_str(&mut self, name: &str, v: &str) {
        self.node(name, |n| n.str(v));
    }

    pub fn single_arr_i32(&mut self, name: &str, v: &[i32]) {
        self.node(name, |n| n.arr_i32(v));
    }

    pub fn single_arr_i64(&mut self, name: &str, v: &[i64]) {
        self.node(name, |n| n.arr_i64(v));
    }

    pub fn single_arr_f32(&mut self, name: &str, v: &[f32]) {
        self.node(name, |n| n.arr_f32(v));
    }

    pub fn single_arr_f64(&mut self, name: &str, v: &[f64]) {
        self.node(name, |n| n.arr_f64(v));
    }

    /// Raw-bytes property (`'R'` type: `[u8 'R'][u32 len][bytes]`, no
    /// compression) — the FBX binary form of embedded image data (Video
    /// `Content`). Mirrors what Blender writes for `embed_textures` exports
    /// and what the app's BinaryParser reads back (`case 'R'`).
    pub fn raw(&mut self, bytes: &[u8]) {
        self.w.put_u8(b'R');
        self.w.put_u32(bytes.len() as u32);
        self.w.buf.extend_from_slice(bytes);
        self.add(1 + 4 + bytes.len() as u64);
    }

    /// Single-property child node carrying raw bytes (e.g. `Content`).
    pub fn single_raw(&mut self, name: &str, bytes: &[u8]) {
        self.node(name, |n| n.raw(bytes));
    }

    /// A `Properties70` child node collecting `P` entries.
    pub fn properties70<F: FnOnce(&mut P70Writer)>(&mut self, body: F) {
        self.node("Properties70", |p70| {
            let mut pw = P70Writer { w: p70 };
            body(&mut pw);
        });
    }
}

/// Writer for `P` entries inside a `Properties70` node.
pub struct P70Writer<'a, 'b> {
    w: &'a mut NodeWriter<'b>,
}

impl<'a, 'b> P70Writer<'a, 'b> {
    /// One P70 entry: child node `P` with
    /// `[S name][S type][S type2][S flag][value...]`.
    pub fn entry(&mut self, name: &str, type_: &str, type2: &str, flag: &str, value: P70Value) {
        self.w.node("P", |p| {
            p.str(name);
            p.str(type_);
            p.str(type2);
            p.str(flag);
            match value {
                P70Value::I32(v) => p.i32(v),
                P70Value::I64(v) => p.i64(v),
                P70Value::F64(v) => p.f64(v),
                P70Value::Str(s) => p.str(&s),
                P70Value::Vec3(v) => {
                    p.f64(v[0]);
                    p.f64(v[1]);
                    p.f64(v[2]);
                }
            }
        });
    }
}

/// Properties70 value shapes used by this writer.
pub enum P70Value {
    I32(i32),
    I64(i64),
    F64(f64),
    Str(String),
    Vec3([f64; 3]),
}

// ---------------------------------------------------------------------------
// Export scene model
// ---------------------------------------------------------------------------

/// Where an emitted bone/ancestor connects in the hierarchy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportParent {
    /// Another emitted bone (index into `ExportScene::bones`).
    Bone(usize),
    /// An emitted non-bone ancestor node (index into `ExportScene::ancestors`)
    /// — armature objects / Nulls whose world transform must survive.
    Ancestor(usize),
    /// The scene root (FBX object id 0).
    Root,
}

/// One non-bone ancestor node (armature Null, object wrapper), emitted as a
/// `Null` model. Bones parented under it keep their source-parent-relative
/// local transform AND animation curves — nothing is re-expressed in a
/// different parent space (M2M-035-R1-INDEPENDENT-BIND: the armature's world
/// transform must survive the round-trip).
#[derive(Debug)]
pub struct ExportAncestor {
    pub name: String,
    /// Node-local transform (FBX a[16] row-major layout, translation unit-
    /// restored exactly once — same domain as bone `to_parent`).
    pub local: [f64; 16],
    /// Emitted parent (None = scene root).
    pub parent: Option<ExportParent>,
}

/// One bone: name, hierarchy, and rest transforms (FBX row-major matrices).
#[derive(Debug)]
pub struct ExportBone {
    pub name: String,
    /// Emitted parent (None = scene root).
    pub parent: Option<ExportParent>,
    /// Rest transform relative to parent (FBX a[16] row-major layout).
    pub to_parent: [f64; 16],
    /// Bind-pose transform in world space (FBX a[16] row-major layout).
    pub to_world: [f64; 16],
}

/// One skin cluster: bone index + sparse control-point weights + the bind-
/// space matrices the FBX readers need (M2M-035-R1-INDEPENDENT-BIND).
#[derive(Debug)]
pub struct ExportCluster {
    pub source_id: Option<i64>,
    pub transform_associate_model: Option<crate::RawAssociateModel>,
    /// Explicit new edited scene armature bind in world space. This is a
    /// separate new-output Blender compatibility field, never raw replay.
    pub edited_armature_bind: Option<[f64; 16]>,
    pub bone: usize,
    pub indices: Vec<u32>,
    pub weights: Vec<f32>,
    /// Cluster `Transform` — geometry-to-bone bind matrix (`B_bind^-1 *
    /// M_bind`), FBX a[16] row-major, translation unit-restored exactly once.
    pub transform: [f64; 16],
    /// Cluster `TransformLink` — the bone bind matrix in world space
    /// (`B_bind`), same layout/domain. The app parser REQUIRES it; ufbx/
    /// Blender read it as the cluster link matrix.
    pub transform_link: [f64; 16],
}

/// One material map value (loader `MaterialMapOut` projection).
#[derive(Debug, Clone)]
pub struct ExportMap {
    /// ufbx map name (`diffuse_color`, `specular_exponent`, ...).
    pub name: String,
    pub value: [f64; 4],
    pub value_int: i64,
    pub components: u8,
    pub has_value: bool,
    /// Texture index (into `ExportScene::textures`) when textured.
    pub texture: Option<usize>,
    pub texture_enabled: bool,
}

/// One material→texture attachment (OP connection property name + texture).
#[derive(Debug, Clone)]
pub struct ExportMapTexture {
    /// Byte-exact material property name from the source (e.g.
    /// "DiffuseColor") — reproduced verbatim as the OP connection property.
    pub material_prop: String,
    /// Texture index (into `ExportScene::textures`).
    pub texture: usize,
}

/// One source material (M2M-035-R1-MATERIAL-INTEGRATION): reproduced exactly
/// — name, shading model, map values and the texture attachment graph.
#[derive(Debug, Clone)]
pub struct ExportMaterial {
    pub name: String,
    /// Shading model as written by the source (empty falls back to "Phong").
    pub shading_model: String,
    pub maps: Vec<ExportMap>,
    pub textures: Vec<ExportMapTexture>,
}

/// One source texture (M2M-035-R1-MATERIAL-INTEGRATION). `content` holds the
/// embedded image bytes (Video `Content`, 'R' raw property); empty = the
/// source reference was external/absent and survives as-is.
#[derive(Debug, Clone)]
pub struct ExportTexture {
    pub name: String,
    /// File reference as written (may be absolute).
    pub filename: String,
    /// Relative reference as written.
    pub relative_filename: String,
    /// Embedded image bytes (empty = external/absent).
    pub content: Vec<u8>,
    /// Explicit source UV set and U/V sampler wrap mode (0 repeat, 1 clamp).
    pub uv_set: String,
    pub wrap: [i64; 2],
    /// The source Video node's name (loader raw-graph scan); `None` = fall
    /// back to [`derive_video_name`] (filename-derived).
    pub video_name: Option<String>,
    /// The source Video OBJECT id (loader OO-edge scan) — the stable Video
    /// identity: textures sharing one source Video share ONE emitted Video
    /// node; distinct source Videos stay distinct even with identical
    /// name/reference/payload (HAL identity gate 3cb1596). `None` = no
    /// source link (refused by [`validate_scene`]).
    pub video_id: Option<i64>,
    /// Number of source OO (video→texture) edges (0/1 clean-or-missing, >1
    /// ambiguous — [`validate_scene`] refuses 0 and >1).
    pub video_edge_count: u32,
    /// The linked Video node's OWN Filename metadata (loader raw scan;
    /// `None` = source carries none — the exporter then falls back to the
    /// texture's own reference, documented at the emission site). Distinct
    /// from the per-Texture alias (HAL video-link gate).
    pub video_filename: Option<String>,
    /// The linked Video node's OWN RelativeFilename metadata (loader raw
    /// scan; `None` = source carries none). Distinct from the per-Texture
    /// alias.
    pub video_relative_filename: Option<String>,
    /// Sampler Mapping (raw FBX values as written; M2M-035-R1 extended
    /// texture scene). Written back verbatim — Blender's negated-rotation/
    /// reciprocal-scaling is an import convention, the raw values are
    /// authoritative. `None` = source carries no Mapping values.
    pub mapping: Option<crate::MappingOut>,
    /// True = source texture is a LayeredTexture; [`export`] preserves the
    /// composite exactly (ordered layers + BlendModes/Alphas; M2M-035-R1
    /// layered preservation).
    pub layered: bool,
    /// LayeredTexture child layers in source child order (underlying
    /// texture index, blend mode, alpha). Empty for file textures.
    pub layered_layers: Vec<LayeredLayerOut>,
    /// Authoritative raw BlendModes/Alphas arrays (loader raw scan; HAL
    /// UV-layered validation gate). Required for layered textures: the
    /// emitted arrays come from here verbatim (fbx-rs/ufbx coerce unknown
    /// blend modes, so the typed layers are for structure/child refs only).
    pub layered_raw_modes: Option<Vec<i32>>,
    pub layered_raw_alphas: Option<Vec<f64>>,
}

/// One UV set (M2M-035-R1 multi-UV support): name as authored + per-triangle-
/// corner UVs, in source layer order. The writer emits one LayerElementUV
/// per set; a texture's `uv_set` binds to the matching layer name.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportUvSet {
    pub name: String,
    pub uvs: Vec<[f32; 2]>,
}

/// One opaque authored sRGB RGBA corner layer; values are kept as f64
/// to preserve authenticated FBX source rows without lossy re-encoding.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportColorSet {
    pub name: String,
    pub colors: Vec<[f64; 4]>,
}

/// Authored UV0 tangent and binormal in the same exact corner order as
/// positions, normals and UVs. FBX keeps both axes, including mirrored UVs.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportTangentFrame {
    pub uv_name: String,
    pub tangents: Vec<[f64; 3]>,
    pub binormals: Vec<[f64; 3]>,
}

/// One skinned mesh, de-indexed (one corner per polygon vertex).
#[derive(Debug)]
pub struct ExportMesh {
    pub name: String,
    /// Explicit non-mesh parent in the edited snapshot. Legacy source-loader
    /// DTO has no mesh parent evidence and keeps its existing root behavior.
    pub parent: Option<ExportParent>,
    /// Corner positions (3 per triangle, in triangle order).
    pub corners: Vec<[f32; 3]>,
    /// Corner normals (parallel to `corners`; empty when unavailable).
    pub corner_normals: Vec<[f32; 3]>,
    /// UV sets (M2M-035-R1 multi-UV support): per-triangle-corner UVs in
    /// source layer order (the first set is the default sampling layer).
    /// The writer emits one LayerElementUV per set; a texture's `uv_set`
    /// binds to the matching layer name. Empty = the mesh carries no UVs.
    pub uv_sets: Vec<ExportUvSet>,
    pub color_set: Option<ExportColorSet>,
    pub tangent_frame: Option<ExportTangentFrame>,
    /// Skin clusters in CORNER space (indices address `corners` slots),
    /// mirroring the reference exporter's convention.
    pub clusters: Vec<ExportCluster>,
    /// Mesh node local transform (FBX a[16] row-major), taken from the
    /// source scene node — never a silent identity (M2M-035-R1-FIXES
    /// item 3).
    pub node_transform: [f64; 16],
    /// Source material slot indices (into `ExportScene::materials`) this mesh
    /// carries, in file order (M2M-035-R1-MATERIAL-INTEGRATION). Empty = the
    /// default material path. Every slot is preserved — one material object
    /// per source material, one OO(material, model) edge per slot, and the
    /// per-face assignment via `face_material`.
    pub materials: Vec<usize>,
    /// Per-face material slot (index into `materials`, parallel to the
    /// triangle sequence); empty = single-material/AllSame emission.
    pub face_material: Vec<u32>,
}

/// Identity of an animated emitted model, not an assumed bone index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportTrackTarget {
    Bone(usize),
    Ancestor(usize),
}
/// One animation track (per emitted model, per transform property).
#[derive(Debug)]
pub struct ExportTrack {
    pub target: ExportTrackTarget,
    pub property: TrackProperty,
    /// Key times in seconds (ascending).
    pub times: Vec<f64>,
    /// Flattened values: quaternion = 4 per key, position/scale = 3 per key.
    pub values: Vec<f64>,
}

/// One animation clip (FBX animation stack + layer).
#[derive(Debug)]
pub struct ExportClip {
    pub name: String,
    pub duration_s: f64,
    pub tracks: Vec<ExportTrack>,
}

/// Everything the exporter needs.
#[derive(Debug)]
pub struct ExportScene {
    pub bones: Vec<ExportBone>,
    /// Non-bone ancestor nodes (emitted as `Null` models).
    pub ancestors: Vec<ExportAncestor>,
    pub meshes: Vec<ExportMesh>,
    /// Source materials in file order (M2M-035-R1-MATERIAL-INTEGRATION);
    /// meshes reference them via `ExportMesh::material`.
    pub materials: Vec<ExportMaterial>,
    /// Source textures in file order (M2M-035-R1-MATERIAL-INTEGRATION),
    /// including embedded image bytes.
    pub textures: Vec<ExportTexture>,
    /// Skinned bones without a determined bind pose (loader-reported);
    /// non-empty refuses the export (pose coverage gate).
    pub pose_gaps: Vec<String>,
    pub clips: Vec<ExportClip>,
    /// Source-file metadata (axis system + frame rate) reproduced exactly in
    /// the output; `None` falls back to
    /// [`SourceMetadata::reference_defaults`](crate::SourceMetadata::reference_defaults)
    /// — callers should surface the fallback, never hide it (M2M-035-R1-FIXES
    /// item 6).
    pub source_metadata: Option<crate::SourceMetadata>,
}

// ---------------------------------------------------------------------------
// Math helpers
// ---------------------------------------------------------------------------

/// fbx-rs column-major affine `[f64; 12]` (columns 0..2 = basis, column 3 =
/// translation at elements 9..11) → FBX row-major `a[16]`.
///
/// FBX stores the TRANSPOSE of the column-vector matrix (row-vector
/// convention `p' = p·A`, `A = Mᵀ`): `a[r*4+c] = M(c,r)`. Equivalently, the
/// loader's basis COLUMNS land at the stride-4 groups `a[0..2]`, `a[4..6]`,
/// `a[8..10]` — the layout the reference BindPose matrices use (verified
/// against the app's three.js `Matrix4.fromArray` column-major read and
/// `decompose_fbx_matrix`). Storing M untransposed inverts every rotation
/// and swaps scale row/column norms — found via the transformed-fixture
/// corpus (non-uniform scale exposed it; rigid golden bones hid it).
pub fn fbxrs_matrix_to_fbx(m: &[f64; 12]) -> [f64; 16] {
    [
        m[0], m[1], m[2], 0.0, //
        m[3], m[4], m[5], 0.0, //
        m[6], m[7], m[8], 0.0, //
        m[9], m[10], m[11], 1.0,
    ]
}

pub const IDENTITY_MAT4: [f64; 16] = [
    1.0, 0.0, 0.0, 0.0, //
    0.0, 1.0, 0.0, 0.0, //
    0.0, 0.0, 1.0, 0.0, //
    0.0, 0.0, 0.0, 1.0,
];

/// Decompose an FBX row-major matrix into translation / euler degrees / scale.
///
/// FBX stores row-major with the row-vector convention (p' = p·M), i.e. the
/// stored matrix is the transpose of the column-vector matrix; the reference
/// BindPose (hips pitch) confirmed column-vector `M[i][j] = m[4j + i]`.
/// Euler order: FBX RotationOrder 0 ≡ three.js `ZYX` (R = Rz·Ry·Rx, XYZ
/// extrinsic), matching the app's `getEulerOrder(0)`.
pub fn decompose_fbx_matrix(m: &[f64; 16]) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let cv = |i: usize, j: usize| m[4 * j + i];
    let translation = [m[12], m[13], m[14]];
    let sx = (cv(0, 0) * cv(0, 0) + cv(1, 0) * cv(1, 0) + cv(2, 0) * cv(2, 0)).sqrt();
    let sy = (cv(0, 1) * cv(0, 1) + cv(1, 1) * cv(1, 1) + cv(2, 1) * cv(2, 1)).sqrt();
    let sz = (cv(0, 2) * cv(0, 2) + cv(1, 2) * cv(1, 2) + cv(2, 2) * cv(2, 2)).sqrt();
    let (sx, sy, sz) = if sx > 0.0 && sy > 0.0 && sz > 0.0 {
        (sx, sy, sz)
    } else {
        (1.0, 1.0, 1.0)
    };
    let m00 = cv(0, 0) / sx;
    let m10 = cv(1, 0) / sx;
    let m20 = cv(2, 0) / sx;
    let m21 = cv(2, 1) / sy;
    let m22 = cv(2, 2) / sz;
    let rad_to_deg = 180.0 / std::f64::consts::PI;
    let ry = (-m20).clamp(-1.0, 1.0).asin();
    let rx = m21.atan2(m22);
    let rz = m10.atan2(m00);
    (
        translation,
        [rx * rad_to_deg, ry * rad_to_deg, rz * rad_to_deg],
        [sx, sy, sz],
    )
}

/// Quaternion (x, y, z, w) → euler degrees in FBX order-0 convention
/// (R = Rz·Ry·Rx, column-vector matrices).
pub fn quaternion_to_euler_deg(q: [f64; 4]) -> [f64; 3] {
    let [x, y, z, w] = q;
    let n2 = x * x + y * y + z * z + w * w;
    let (x, y, z, w) = if n2 > 0.0 {
        let s = 1.0 / n2.sqrt();
        (x * s, y * s, z * s, w * s)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let m00 = 1.0 - 2.0 * (y * y + z * z);
    let m10 = 2.0 * (x * y + z * w);
    let m20 = 2.0 * (x * z - y * w);
    let m21 = 2.0 * (y * z + x * w);
    let m22 = 1.0 - 2.0 * (x * x + y * y);
    let rad_to_deg = 180.0 / std::f64::consts::PI;
    let ry = (-m20).clamp(-1.0, 1.0).asin();
    let rx = m21.atan2(m22);
    let rz = m10.atan2(m00);
    [rx * rad_to_deg, ry * rad_to_deg, rz * rad_to_deg]
}

/// Seconds → FBX KTime ticks (i64).
pub fn seconds_to_ktime(seconds: f64) -> i64 {
    (seconds * KTIME_PER_SECOND).round() as i64
}

// ---------------------------------------------------------------------------
// Conversion from the loader's Scene
// ---------------------------------------------------------------------------

/// Build an [`ExportScene`] from a parsed loader [`Scene`].
///
/// Uses the loader's shared bone set, bind poses, cluster skin and baked
/// clips. Bone names are emitted normalized (namespace separators stripped —
/// the app convention).
///
/// Every input ambiguity is a typed error, never a silent guess: colliding
/// normalized bone names, tracks/clusters referencing unknown bones,
/// out-of-range indices, length mismatches and missing mesh transforms all
/// refuse the export (M2M-035-R1-FIXES items 3–5).
pub fn from_loader_scene(scene: &Scene) -> Result<ExportScene, ExportError> {
    // Unit restoration (M2M-035-R1-FIXES, app-parser parity): fbx-rs scales
    // geometry translations and animated positions by
    // `unit_scale_factor * 0.01` on import — empirically (unit-compare vs
    // the app's own FBXLoader on the golden fixture): vertices and position
    // keys arrive 1/100 for a UnitScaleFactor=1.0 file, while bind poses
    // (PoseNode matrices) are NOT scaled. The app's FBX parser reads raw
    // file values with no unit conversion, so restore file units here:
    //   file_value = loader_value * 100 / unit_scale_factor
    let unit_scale_factor = scene
        .source_metadata
        .as_ref()
        .map(|m| m.unit_scale_factor)
        .unwrap_or(1.0);
    let unit_restore = if unit_scale_factor.is_finite() && unit_scale_factor > 0.0 {
        100.0 / unit_scale_factor
    } else {
        100.0 // degenerate declaration — matches fbx-rs's default domain
    };
    // Normalized name → bone index. Two DISTINCT raw names normalizing to
    // one app name make track/cluster identity ambiguous: refuse instead of
    // silently resolving first-wins (item 4).
    let mut bone_index: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, bone) in scene.bones.iter().enumerate() {
        match bone_index.get(bone.normalized_name.as_str()) {
            Some(&first) if scene.bones[first].name != bone.name => {
                return Err(ExportError::AmbiguousBoneName(bone.normalized_name.clone()));
            }
            _ => {
                bone_index.insert(bone.normalized_name.as_str(), i);
            }
        }
    }
    // Node index → bone index.
    let mut node_to_bone: std::collections::HashMap<usize, usize> =
        std::collections::HashMap::new();
    for (i, bone) in scene.bones.iter().enumerate() {
        for &node in &bone.node_indices {
            node_to_bone.entry(node).or_insert(i);
        }
    }
    // Node index → ancestor index (non-bone wrapper nodes, M2M-035-R1-
    // INDEPENDENT-BIND).
    let node_to_ancestor: std::collections::HashMap<usize, usize> = scene
        .ancestor_nodes
        .iter()
        .enumerate()
        .map(|(ai, a)| (a.node, ai))
        .collect();

    let bones: Vec<ExportBone> = scene
        .bones
        .iter()
        .map(|bone| {
            let (to_parent, to_world) = scene
                .bind_poses
                .iter()
                .find(|p| bone.node_indices.contains(&p.bone_node))
                .map(|p| {
                    // Bind-pose matrices live in fbx-rs's scaled domain
                    // (Blender evidence: hips Lcl came out 1/100) — restore
                    // file units on the translation components (FBX row-major
                    // a[16], translation at 12..14). These matrices feed the
                    // bone Model Lcl, the PoseNode bind poses and the
                    // clusters' TransformLink, so the restoration applies to
                    // all three at once.
                    let mut tp = fbxrs_matrix_to_fbx(&p.to_parent);
                    let mut tw = fbxrs_matrix_to_fbx(&p.to_world);
                    for m in [&mut tp, &mut tw] {
                        m[12] *= unit_restore;
                        m[13] *= unit_restore;
                        m[14] *= unit_restore;
                    }
                    (tp, tw)
                })
                .unwrap_or((IDENTITY_MAT4, IDENTITY_MAT4));
            // Parent resolution (M2M-035-R1-INDEPENDENT-BIND): a bone keeps
            // its source-parent-relative `to_parent` only when its FBX parent
            // is an emitted bone OR an emitted ancestor Null — in both cases
            // the emitted parent's world equals the source parent's world, so
            // nothing is re-expressed. Non-bone ancestors are emitted (below)
            // precisely so this holds for armature objects/wrappers.
            let self_index = bone_index[bone.normalized_name.as_str()];
            let parent = match bone.parent_node {
                None => None,
                Some(pn) => {
                    if let Some(&bi) = node_to_bone.get(&pn) {
                        if bi != self_index {
                            Some(ExportParent::Bone(bi))
                        } else {
                            None
                        }
                    } else if let Some(&ai) = node_to_ancestor.get(&pn) {
                        Some(ExportParent::Ancestor(ai))
                    } else {
                        // Parent node not emitted (pathological input): root.
                        None
                    }
                }
            };
            ExportBone {
                name: bone.normalized_name.clone(),
                parent,
                to_parent,
                to_world,
            }
        })
        .collect();

    // Non-bone ancestor nodes → emitted `Null` models. Translations restore
    // file units exactly once (same domain as node transforms). Empty names
    // become "Null" (the reference exporter's root-null convention).
    let ancestors: Vec<ExportAncestor> = scene
        .ancestor_nodes
        .iter()
        .enumerate()
        .map(|(ai, anc)| {
            let mut local = fbxrs_matrix_to_fbx(&anc.local);
            local[12] *= unit_restore;
            local[13] *= unit_restore;
            local[14] *= unit_restore;
            let parent = match anc.parent_node {
                None => None,
                Some(pn) => {
                    if let Some(&bi) = node_to_bone.get(&pn) {
                        Some(ExportParent::Bone(bi))
                    } else if let Some(&pa) = node_to_ancestor.get(&pn) {
                        if pa != ai {
                            Some(ExportParent::Ancestor(pa))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            };
            ExportAncestor {
                name: if anc.name.is_empty() {
                    "Null".to_string()
                } else {
                    anc.name.clone()
                },
                local,
                parent,
            }
        })
        .collect();

    let meshes: Vec<ExportMesh> = scene
        .meshes
        .iter()
        .enumerate()
        .map(|(mi, mesh)| {
            // Instanced/shared geometry: the loader exposes the geometry once
            // (first node's transform) — refuse explicitly instead of
            // silently dropping the other instances (M2M-035-R1-
            // INDEPENDENT-BIND).
            if mesh.instance_count > 1 {
                return Err(ExportError::MeshInstanceUnsupported {
                    mesh: mi,
                    instances: mesh.instance_count,
                });
            }
            // Materials (M2M-035-R1-MATERIAL-INTEGRATION): every source slot
            // is preserved — material objects, OO(material, model) edges and
            // the per-face assignment all survive; empty = default-material
            // path for meshes the source carries no material for.
            let materials = mesh.material_slots.clone();
            let face_material = mesh.face_material.clone();
            // De-index: expand triangles into corners; build the
            // control-point → corner-slot map used for corner-space skin.
            let mut corners: Vec<[f32; 3]> = Vec::with_capacity(mesh.triangles.len() * 3);
            let mut cp_to_corners: Vec<Vec<u32>> = vec![Vec::new(); mesh.vertices.len()];
            for (t_idx, [a, b, c]) in mesh.triangles.iter().enumerate() {
                let base = (t_idx * 3) as u32;
                for (cp, slot) in [(*a, base), (*b, base + 1), (*c, base + 2)] {
                    let cp = cp as usize;
                    if cp >= mesh.vertices.len() {
                        return Err(ExportError::IndexOutOfRange(format!(
                            "mesh {mi}: triangle references vertex {cp} (have {})",
                            mesh.vertices.len()
                        )));
                    }
                    corners.push([
                        mesh.vertices[cp][0] * unit_restore as f32,
                        mesh.vertices[cp][1] * unit_restore as f32,
                        mesh.vertices[cp][2] * unit_restore as f32,
                    ]);
                    cp_to_corners[cp].push(slot);
                }
            }
            // Per-corner normals/UVs are parallel to the corner sequence
            // built above (loader contract: empty = absent, never
            // fabricated; present-but-mismatched = hard error).
            let n_corners = mesh.triangles.len() * 3;
            if !mesh.corner_normals.is_empty() && mesh.corner_normals.len() != n_corners {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi}: {} corner normals vs {n_corners} corners",
                    mesh.corner_normals.len()
                )));
            }
            if !mesh.uvs.is_empty() && mesh.uvs.len() != n_corners {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi}: {} corner UVs vs {n_corners} corners",
                    mesh.uvs.len()
                )));
            }
            let clusters = match &mesh.skin {
                None => Vec::new(),
                Some(skin) => {
                    let mut out = Vec::with_capacity(skin.clusters.len());
                    for cluster in &skin.clusters {
                        // Unknown bones are refused, never silently dropped.
                        let bone = *bone_index
                            .get(cluster.normalized_bone_name.as_str())
                            .ok_or_else(|| {
                                ExportError::UnknownClusterBone(
                                    cluster.normalized_bone_name.clone(),
                                )
                            })?;
                        // Corner-space expansion, mirroring the reference
                        // exporter's convention (proven: reference cluster
                        // indices reach 84,815 = corner slots; each
                        // control-point entry becomes one entry per corner
                        // slot carrying it, with the same weight).
                        let mut indices = Vec::new();
                        let mut weights = Vec::new();
                        for (&cp, &w) in cluster.vertices.iter().zip(cluster.weights.iter()) {
                            let cp = cp as usize;
                            if cp >= cp_to_corners.len() {
                                return Err(ExportError::IndexOutOfRange(format!(
                                    "mesh {mi}: cluster '{}' references vertex {cp} (have {})",
                                    cluster.normalized_bone_name,
                                    cp_to_corners.len()
                                )));
                            }
                            for &slot in &cp_to_corners[cp] {
                                indices.push(slot);
                                weights.push(w as f32);
                            }
                        }
                        out.push(ExportCluster {
                            source_id: cluster.source_id,
                            transform_associate_model: cluster.transform_associate_model.clone(),
                            edited_armature_bind: None,
                            bone,
                            indices,
                            weights,
                            // Cluster bind-space matrices (M2M-035-R1-
                            // INDEPENDENT-BIND): Transform = geometry_to_bone
                            // (B_bind^-1 * M_bind), TransformLink =
                            // bind_to_world (B_bind). Same fbx-rs scaled
                            // domain as the bind poses — restore translation
                            // units EXACTLY ONCE (verified: bind_to_world ==
                            // pose to_world on the golden to 1e-15).
                            transform: restore_translation(
                                fbxrs_matrix_to_fbx(&cluster.geometry_to_bone),
                                unit_restore,
                            ),
                            transform_link: restore_translation(
                                fbxrs_matrix_to_fbx(&cluster.bind_to_world),
                                unit_restore,
                            ),
                        });
                    }
                    // Cluster bind-space invariant: B_bind_i * G_i must agree
                    // across every cluster of one mesh — at rest, each
                    // influencing joint recovers the SAME mesh bind transform
                    // (independent-bind-oracle handoff). Computed in the
                    // loader's scaled domain (the unit factor cancels in the
                    // comparison). Golden deviation: 2.9e-15; oracle scene:
                    // exact. 1e-6 (≈1 µm in the scaled domain) refuses
                    // genuinely inconsistent files instead of picking one.
                    if out.len() > 1 {
                        let bg0 = compose_affine_colmajor(
                            &skin.clusters[0].bind_to_world,
                            &skin.clusters[0].geometry_to_bone,
                        );
                        let mut max_dev = 0.0f64;
                        for c in &skin.clusters {
                            let bg = compose_affine_colmajor(&c.bind_to_world, &c.geometry_to_bone);
                            for k in 0..12 {
                                max_dev = max_dev.max((bg[k] - bg0[k]).abs());
                            }
                        }
                        if max_dev > 1e-6 {
                            return Err(ExportError::InconsistentClusterBind {
                                mesh: mi,
                                deviation: max_dev,
                            });
                        }
                    }
                    out
                }
            };
            // The mesh node's real local transform (no silent identity).
            // Its translation lives in fbx-rs's scaled domain (node Lcl
            // translations are unit-scaled on import) — restore file units.
            let node_transform = mesh
                .node_transform
                .map(|m| {
                    let mut nt = fbxrs_matrix_to_fbx(&m);
                    nt[12] *= unit_restore;
                    nt[13] *= unit_restore;
                    nt[14] *= unit_restore;
                    nt
                })
                .ok_or(ExportError::MissingMeshTransform(mi))?;
            Ok(ExportMesh {
                parent: None,
                name: mesh.name.clone(),
                corners,
                corner_normals: mesh.corner_normals.clone(),
                color_set: None,
                tangent_frame: None,
                // The loader exposes UVs per de-indexed triangle corner,
                // parallel to the corner sequence built above — ALL sets
                // (M2M-035-R1 multi-UV), in source layer order.
                uv_sets: mesh
                    .uv_sets
                    .iter()
                    .map(|s| ExportUvSet {
                        name: s.name.clone(),
                        uvs: s.uvs.clone(),
                    })
                    .collect(),
                clusters,
                node_transform,
                materials,
                face_material,
            })
        })
        .collect::<Result<Vec<_>, ExportError>>()?;

    let clips: Vec<ExportClip> = scene
        .clips
        .iter()
        .map(|clip| {
            let mut tracks = Vec::with_capacity(clip.tracks.len());
            for track in &clip.tracks {
                // Unknown nodes are refused, never silently dropped.
                let bone = *bone_index
                    .get(track.normalized_node.as_str())
                    .ok_or_else(|| ExportError::UnknownTrackNode(track.normalized_node.clone()))?;
                // Unit restoration for animated positions (see the unit
                // note at the top of this function): fbx-rs scales position
                // keys by unit_scale*0.01 on import; rotations and scales
                // are unitless and pass through untouched.
                let mut values = track.values.clone();
                if track.property == TrackProperty::Position {
                    for v in values.iter_mut() {
                        *v *= unit_restore;
                    }
                }
                tracks.push(ExportTrack {
                    target: ExportTrackTarget::Bone(bone),
                    property: track.property,
                    times: track.times.clone(),
                    values,
                });
            }
            Ok(ExportClip {
                name: clip.name.clone(),
                duration_s: clip.duration_s,
                tracks,
            })
        })
        .collect::<Result<Vec<_>, ExportError>>()?;

    let (materials, textures) = source_material_resources(scene);

    Ok(ExportScene {
        bones,
        ancestors,
        meshes,
        materials,
        textures,
        pose_gaps: scene.pose_gaps.clone(),
        clips,
        source_metadata: scene.source_metadata.clone(),
    })
}

/// Existing source-material projection, separately reusable by a canonical
/// skin writer after source acquisition has authenticated the exact bytes.
/// No skin/geometry/animation path is selected here.
pub fn source_material_resources(scene: &Scene) -> (Vec<ExportMaterial>, Vec<ExportTexture>) {
    project_export_material_resources(&scene.materials, &scene.textures)
}

/// Authenticated nonordinary material snapshot without passing through the
/// deliberately ordinary-only loader. The caller must independently qualify
/// geometry, skin and clips; this API exposes the raw material graph only.
type RawMaterialObject = crate::raw_settings::editor_raw::AuthoredMaterialObject;
type NamedMaterialRecords = crate::raw_settings::editor_raw::NamedAuthoredMaterialObjects;
struct SourceResourceIndex {
    materials: Vec<i64>,
    textures: Vec<i64>,
}
pub struct AuthoredMaterialRecords(
    std::collections::BTreeMap<Vec<u8>, RawMaterialObject>,
    Option<NamedMaterialRecords>,
    Option<crate::raw_settings::editor_raw::AuthoredFileTextureTemplate>,
    Option<SourceResourceIndex>,
);
impl AuthoredMaterialRecords {
    fn lookup(&self, kind: &[u8], name: &str, id: Option<i64>) -> Option<&RawMaterialObject> {
        if let Some(named) = &self.1 {
            let value = named.get(&(kind.to_vec(), id?))?;
            (value.label == obj_name(name, std::str::from_utf8(kind).ok()?).as_bytes())
                .then_some(value)
        } else {
            self.0.get(kind)
        }
    }
    fn material_id(&self, i: usize) -> Option<i64> {
        self.3.as_ref()?.materials.get(i).copied()
    }
    fn texture_id(&self, i: usize) -> Option<i64> {
        self.3.as_ref()?.textures.get(i).copied()
    }
    fn verify_emitted(
        &self,
        scene: &ExportScene,
        encoded: &[u8],
        materials: &[i64],
        textures: &[i64],
        video_sources: &[i64],
        videos: &[i64],
    ) -> Result<(), ExportError> {
        let Some(expected) = &self.1 else {
            return Ok(());
        };
        let actual = crate::raw_settings::editor_raw::authored_named_material_objects(encoded)
            .map_err(|e| {
                ExportError::LengthMismatch(format!("encoded resource evidence: {e:?}"))
            })?;
        let missing =
            || ExportError::LengthMismatch("encoded FBX resource ID mapping changed".into());
        if expected.len() != actual.len() {
            return Err(missing());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut check =
            |kind: &[u8], source: Option<i64>, emitted: i64| -> Result<(), ExportError> {
                let src = (kind.to_vec(), source.ok_or_else(missing)?);
                let dst = (kind.to_vec(), emitted);
                if !ids.insert(src.clone())
                    || expected.get(&src).is_none()
                    || expected.get(&src) != actual.get(&dst)
                {
                    return Err(missing());
                }
                Ok(())
            };
        for (i, &id) in materials.iter().enumerate() {
            check(b"Material", self.material_id(i), id)?;
        }
        for (i, &id) in textures.iter().enumerate() {
            check(
                if scene.textures[i].layered {
                    b"LayeredTexture"
                } else {
                    b"Texture"
                },
                self.texture_id(i),
                id,
            )?;
        }
        for (&source, &id) in video_sources.iter().zip(videos) {
            check(b"Video", Some(source), id)?;
        }
        if ids.len() != expected.len() {
            return Err(missing());
        }
        Ok(())
    }
}
impl AuthoredMaterialRecords {
    /// Insert only the already-qualified explicit companion payload into an
    /// absent/empty authored Video Content field. All other raw fields retain
    /// exact source bytes. The transfer caller proves Video identity and
    /// that every texture sharing this Video resolved to the same selection.
    pub fn embed_selected_video(
        &mut self,
        video_source_id: i64,
        video_name: &str,
        payload: &[u8],
    ) -> Result<(), crate::raw_settings::editor_raw::Error> {
        use crate::raw_settings::editor_raw::Error;
        if payload.is_empty() || payload.len() > 8 * 1024 * 1024 {
            return Err(Error::Capability("selected Video byte extent"));
        }
        let named = self
            .1
            .as_mut()
            .ok_or(Error::Capability("missing authored named source records"))?;
        let key = (b"Video".to_vec(), video_source_id);
        let video = named
            .get_mut(&key)
            .ok_or(Error::Capability("selected Video source identity missing"))?;
        if video.label != obj_name(video_name, "Video").as_bytes() {
            return Err(Error::Capability("selected Video source identity mismatch"));
        }
        if video
            .leaves
            .get("Content")
            .is_some_and(|v| v.as_slice() != b"R\0\0\0\0")
        {
            return Err(Error::Capability(
                "selected companion would overwrite authored embedded Video",
            ));
        }
        let mut raw = Vec::with_capacity(payload.len() + 5);
        raw.push(b'R');
        raw.extend((payload.len() as u32).to_le_bytes());
        raw.extend_from_slice(payload);
        video.leaves.insert("Content".into(), raw);
        Ok(())
    }
    /// Post-write raw record proof against the exact authenticated inventory,
    /// including any explicit permitted external-to-contained Video addition.
    pub fn verify_named_output(
        &self,
        encoded: &[u8],
    ) -> Result<(), crate::raw_settings::editor_raw::Error> {
        use crate::raw_settings::editor_raw::{self, Error};
        let expected = self.1.as_ref().ok_or(Error::Capability(
            "missing authenticated named material records",
        ))?;
        if !editor_raw::same_material_record_inventory(
            expected,
            &editor_raw::authored_named_material_objects(encoded)?,
        ) || (self.2.is_some()
            && self.2.as_ref() != Some(&editor_raw::authored_file_texture_template(encoded)?))
        {
            return Err(Error::Capability(
                "encoded material records or texture template changed",
            ));
        }
        Ok(())
    }
}
pub struct OrdinaryNamedSourceResources {
    pub authored: AuthoredMaterialRecords,
    pub diagnostic: crate::raw_settings::editor_raw::Diagnostic,
    pub materials: Vec<ExportMaterial>,
    pub textures: Vec<ExportTexture>,
}
pub type OrdinaryLayeredSourceResources = OrdinaryNamedSourceResources;
pub fn source_ordinary_layered_material_resources(
    bytes: &[u8],
) -> Result<OrdinaryNamedSourceResources, crate::raw_settings::editor_raw::Error> {
    source_ordinary_named_material_resources(bytes, true)
}
pub fn source_ordinary_named_material_resources(
    bytes: &[u8],
    layered: bool,
) -> Result<OrdinaryNamedSourceResources, crate::raw_settings::editor_raw::Error> {
    let diagnostic = crate::raw_settings::ordinary_associate::acquire_ordinary(bytes)?.diagnostic;
    named_material_resources(bytes, layered, diagnostic)
}
/// The exact named resource collector is independent of skin deformation.
pub fn source_nonordinary_named_material_resources(
    bytes: &[u8],
    layered: bool,
) -> Result<OrdinaryNamedSourceResources, crate::raw_settings::editor_raw::Error> {
    use crate::raw_settings::editor_raw;
    let diagnostic = editor_raw::acquire_unassociated_nonordinary_skin_evidence(bytes)?;
    if diagnostic
        .blockers
        .contains(&editor_raw::Blocker::AssociateMatrixNotQualified)
    {
        return Err(editor_raw::Error::Capability(
            "nonordinary source requires no associate matrix",
        ));
    }
    named_material_resources(bytes, layered, diagnostic)
}
fn named_material_resources(
    bytes: &[u8],
    layered: bool,
    diagnostic: crate::raw_settings::editor_raw::Diagnostic,
) -> Result<OrdinaryNamedSourceResources, crate::raw_settings::editor_raw::Error> {
    use crate::raw_settings::editor_raw;
    let graph = editor_raw::checked_layered_video_graph(bytes)?;
    if graph.layered.is_empty() == layered {
        return Err(editor_raw::Error::Capability(
            "source material graph type differs",
        ));
    }
    let (materials, textures) = crate::project_material_resources(&diagnostic.scene, &graph);
    let (materials, textures) = project_export_material_resources(&materials, &textures);
    let named = editor_raw::authored_named_material_objects(bytes)?;
    let template = if textures.is_empty() {
        None
    } else {
        Some(editor_raw::authored_file_texture_template(bytes)?)
    };
    let index = SourceResourceIndex {
        materials: diagnostic
            .scene
            .materials()
            .iter()
            .map(|m| {
                m.source_id()
                    .ok_or(editor_raw::Error::Capability("material source ID missing"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        textures: diagnostic
            .scene
            .textures()
            .iter()
            .map(|t| {
                t.source_id()
                    .ok_or(editor_raw::Error::Capability("texture source ID missing"))
            })
            .collect::<Result<Vec<_>, _>>()?,
    };
    let authored = AuthoredMaterialRecords(Default::default(), Some(named), template, Some(index));
    Ok(OrdinaryNamedSourceResources {
        authored,
        diagnostic,
        materials,
        textures,
    })
}

pub struct NonordinarySourceResources {
    pub authored: AuthoredMaterialRecords,
    pub diagnostic: crate::raw_settings::editor_raw::Diagnostic,
    pub materials: Vec<ExportMaterial>,
    pub textures: Vec<ExportTexture>,
}

pub fn source_nonordinary_material_resources(
    bytes: &[u8],
) -> Result<NonordinarySourceResources, crate::raw_settings::editor_raw::Error> {
    use crate::raw_settings::{editor_raw, read_video_graph};
    let diagnostic = editor_raw::acquire_unassociated_nonordinary_skin_evidence(bytes)?;
    if diagnostic
        .blockers
        .contains(&editor_raw::Blocker::AssociateMatrixNotQualified)
    {
        return Err(editor_raw::Error::Capability(
            "nonordinary source requires no associate matrix",
        ));
    }
    let graph = read_video_graph(bytes);
    let (materials, textures) = crate::project_material_resources(&diagnostic.scene, &graph);
    let (materials, textures) = project_export_material_resources(&materials, &textures);
    let authored = AuthoredMaterialRecords(
        editor_raw::authored_material_objects(bytes)?,
        None,
        None,
        None,
    );
    Ok(NonordinarySourceResources {
        authored,
        diagnostic,
        materials,
        textures,
    })
}

fn project_export_material_resources(
    source_materials: &[crate::MaterialOut],
    source_textures: &[crate::TextureOut],
) -> (Vec<ExportMaterial>, Vec<ExportTexture>) {
    // Source materials + textures (M2M-035-R1-MATERIAL-INTEGRATION): direct
    // projections of the loader output — names, map values, attachments and
    // embedded bytes pass through untouched (no unit domain involved).
    let materials: Vec<ExportMaterial> = source_materials
        .iter()
        .map(|m| ExportMaterial {
            name: m.name.clone(),
            shading_model: if m.shading_model.is_empty() {
                "Phong".to_string()
            } else {
                m.shading_model.clone()
            },
            maps: m
                .maps
                .iter()
                .map(|mp| ExportMap {
                    name: mp.name.clone(),
                    value: mp.value,
                    value_int: mp.value_int,
                    components: mp.value_components,
                    has_value: mp.has_value,
                    texture: mp.texture,
                    texture_enabled: mp.texture_enabled,
                })
                .collect(),
            textures: m
                .textures
                .iter()
                .map(|t| ExportMapTexture {
                    material_prop: t.material_prop.clone(),
                    texture: t.texture,
                })
                .collect(),
        })
        .collect();
    let textures: Vec<ExportTexture> = source_textures
        .iter()
        .map(|t| ExportTexture {
            name: t.name.clone(),
            filename: t.filename.clone(),
            relative_filename: t.relative_filename.clone(),
            content: t.content.clone(),
            uv_set: t.uv_set.clone(),
            wrap: t.wrap,
            video_name: t.video_name.clone(),
            video_id: t.video_id,
            video_edge_count: t.video_edge_count,
            video_filename: t.video_filename.clone(),
            video_relative_filename: t.video_relative_filename.clone(),
            mapping: t.mapping.clone(),
            layered: t.layered,
            layered_layers: t.layered_layers.clone(),
            layered_raw_modes: t.layered_raw_modes.clone(),
            layered_raw_alphas: t.layered_raw_alphas.clone(),
        })
        .collect();

    (materials, textures)
}

/// Restore file units on an FBX a[16] matrix: scale the translation
/// components (12..14) by `unit_restore` — exactly once, never twice.
fn restore_translation(mut m: [f64; 16], unit_restore: f64) -> [f64; 16] {
    m[12] *= unit_restore;
    m[13] *= unit_restore;
    m[14] *= unit_restore;
    m
}

/// Pre-emit validation: every index in range, every parallel array matched,
/// every value finite, no parent cycles. Refuses before any byte is written
/// (M2M-035-R1-FIXES item 5).
fn validate_scene(scene: &ExportScene) -> Result<(), ExportError> {
    // Pose coverage gate (M2M-035-R1-MATERIAL-INTEGRATION): a skin cluster
    // bone without a determined bind pose would be exported with a silent
    // identity — refuse instead of deforming the mesh invisibly.
    if let Some(bone) = scene.pose_gaps.first() {
        return Err(ExportError::PoseCoverageIncomplete { bone: bone.clone() });
    }
    for (texture, tex) in scene.textures.iter().enumerate() {
        // Layered textures (M2M-035-R1 layered preservation): validate the
        // composite layer structure; file textures carry the video-identity
        // check below (HAL identity gate 3cb1596).
        if tex.layered {
            // Layered preservation (M2M-035-R1): a LayeredTexture composes
            // other textures — it carries NO source Video edge of its own
            // (the oracle's graph confirms: children are the underlying
            // textures), so the video-identity check does not apply.
            // Validate the layer structure instead.
            if tex.layered_layers.is_empty() {
                return Err(ExportError::LayeredTextureMalformed {
                    texture,
                    reason: "no layers",
                });
            }
            for (layer, l) in tex.layered_layers.iter().enumerate() {
                if !l.alpha.is_finite() {
                    return Err(ExportError::NonFinite(format!(
                        "texture {texture} layer {layer} alpha"
                    )));
                }
                // FBX SDK defines Overlay (30), which this loader recovers
                // with verified raw child order despite the pinned codec.
                // Unknown values must never truncate or default.
                if !(0..=30).contains(&l.blend_mode) {
                    return Err(ExportError::LayeredTextureMalformed {
                        texture,
                        reason: "unsupported layer blend mode (expected 0..=30)",
                    });
                }
                match scene.textures.get(l.texture) {
                    Some(child) if child.layered => {
                        return Err(ExportError::LayeredTextureNestedUnsupported { texture });
                    }
                    Some(_) => {}
                    None => {
                        return Err(ExportError::LayeredTextureMalformed {
                            texture,
                            reason: "layer references a missing texture",
                        });
                    }
                }
            }
            // Authoritative raw arrays (HAL raw-array gate): fbx-rs/ufbx
            // coerce values the pinned parser does not accept (e.g. raw
            // blend mode 999 -> 0, valid Overlay 30 omitted), so authoritative
            // raw BlendModes/Alphas are required. The loader recovers Overlay
            // only with exact source child order; all effective layers must
            // match the raw arrays and have known mode [0,30], finite alpha.
            // No silent reinterpretation, truncating cast or unknown coercion.
            let (Some(rmodes), Some(ralphas)) = (&tex.layered_raw_modes, &tex.layered_raw_alphas)
            else {
                return Err(ExportError::LayeredTextureRawMissing { texture });
            };
            if rmodes.len() != ralphas.len() || rmodes.len() != tex.layered_layers.len() {
                return Err(ExportError::LayeredRawArrayMismatch {
                    texture,
                    modes: rmodes.len(),
                    alphas: ralphas.len(),
                    layers: tex.layered_layers.len(),
                });
            }
            for (li, (mode, alpha)) in rmodes.iter().zip(ralphas.iter()).enumerate() {
                if !(0..=30).contains(mode) {
                    return Err(ExportError::LayeredBlendModeUnsupported {
                        texture,
                        layer: li,
                        mode: *mode,
                    });
                }
                if !alpha.is_finite() {
                    return Err(ExportError::LayeredAlphaNonFinite { texture, layer: li });
                }
            }
            for (li, l) in tex.layered_layers.iter().enumerate() {
                let Ok(m32) = i32::try_from(l.blend_mode) else {
                    // The typed loop above already refuses out-of-range
                    // i64s; unreachable in practice, but never cast blindly.
                    return Err(ExportError::LayeredTextureMalformed {
                        texture,
                        reason: "layer blend mode does not fit i32",
                    });
                };
                if m32 != rmodes[li] || l.alpha != ralphas[li] {
                    return Err(ExportError::LayeredRawTypedMismatch { texture, layer: li });
                }
            }
        } else {
            // Video identity (HAL identity gate 3cb1596): the source Video
            // OBJECT id is the stable identity — a missing or ambiguous OO
            // link has no identity to preserve; refuse before emission. A
            // hand-constructed edge count without an id is equally invalid
            // (typed refusal, never a panic at grouping — HAL video-link
            // gate note).
            if tex.video_edge_count == 0 || tex.video_id.is_none() {
                return Err(ExportError::TextureVideoLinkMissing { texture });
            }
            if tex.video_edge_count > 1 {
                return Err(ExportError::TextureVideoLinkAmbiguous {
                    texture,
                    links: tex.video_edge_count,
                });
            }
        }
        if let Some(mapping) = &tex.mapping {
            for (field, values) in [
                ("translation", mapping.translation),
                ("rotation", mapping.rotation),
                ("scaling", mapping.scaling),
            ] {
                if let Some(values) = values {
                    for (component, value) in values.iter().enumerate() {
                        if !value.is_finite() {
                            return Err(ExportError::NonFinite(format!(
                                "texture {texture} mapping {field} component {component}"
                            )));
                        }
                    }
                }
            }
        }
        if tex.wrap.iter().any(|mode| !matches!(mode, 0 | 1)) {
            return Err(ExportError::TextureWrapModeUnsupported {
                texture,
                wrap: tex.wrap,
            });
        }
    }
    let validate_sampling = |mi: usize, mesh: &ExportMesh, ti: usize| -> Result<(), ExportError> {
        let texture = &scene.textures[ti];
        // Composite sampling comes from its actual file-texture children,
        // not the LayeredTexture's own (usually empty) UV field. The global
        // layer graph validation above rejects missing and nested children.
        let children: Vec<usize> = if texture.layered {
            texture
                .layered_layers
                .iter()
                .map(|layer| layer.texture)
                .collect()
        } else {
            vec![ti]
        };
        for child in children {
            let requested = &scene.textures[child].uv_set;
            // An empty binding samples the default/first layer. A named
            // binding must resolve uniquely, never first-wins on duplicates.
            if !requested.is_empty()
                && mesh.uv_sets.iter().filter(|s| &s.name == requested).count() != 1
            {
                let available: Vec<&str> = mesh.uv_sets.iter().map(|s| s.name.as_str()).collect();
                return Err(ExportError::TextureUvSetUnsupported {
                    mesh: mi,
                    texture: child,
                    requested: requested.clone(),
                    available: available.join(", "),
                });
            }
        }
        Ok(())
    };
    // Material/texture references: in range, per-face assignment valid, map
    // values finite (M2M-035-R1-MATERIAL-INTEGRATION).
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        if let Some(colors) = &mesh.color_set {
            if colors.colors.len() != mesh.corners.len()
                || colors.name.len() > 4096
                || colors.name.contains('\0')
            {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi} invalid vertex color extent/name"
                )));
            }
            for (i, c) in colors.colors.iter().enumerate() {
                if c[3] != 1. || c.iter().any(|v| !v.is_finite() || !(0. ..=1.).contains(v)) {
                    return Err(ExportError::UnsupportedVertexColor {
                        mesh: mi,
                        corner: i,
                    });
                }
            }
        }
        if let Some(frame) = &mesh.tangent_frame {
            let count = mesh.corners.len();
            if mesh.corner_normals.len() != count
                || frame.tangents.len() != count
                || frame.binormals.len() != count
                || frame.uv_name.is_empty()
                || frame.uv_name.len() > 4096
                || frame.uv_name.contains('\0')
                || mesh.uv_sets.first().is_none_or(|u| u.name != frame.uv_name)
            {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi} invalid tangent frame/UV0 extent"
                )));
            }
            if mesh
                .materials
                .iter()
                .filter_map(|&i| scene.materials.get(i))
                .flat_map(|m| &m.textures)
                .any(|t| {
                    scene.textures.get(t.texture).is_none_or(|texture| {
                        texture.layered
                            || (t.material_prop.to_ascii_lowercase().contains("normal")
                                && ((!texture.uv_set.is_empty()
                                    && texture.uv_set != frame.uv_name)
                                    || texture.mapping.as_ref().is_some_and(|m| {
                                        m.translation.unwrap_or([0.; 3]) != [0.; 3]
                                            || m.rotation.unwrap_or([0.; 3]) != [0.; 3]
                                            || m.scaling.unwrap_or([1.; 3]) != [1.; 3]
                                    })))
                    })
                })
            {
                return Err(ExportError::UnsupportedTangentFrame {
                    mesh: mi,
                    reason: "normal map requires identity UV0 sampling; layered tangent sampling not qualified",
                });
            }
            for i in 0..count {
                crate::tangent_frame::authored_to_gltf(
                    mesh.corner_normals[i].map(f64::from),
                    frame.tangents[i],
                    frame.binormals[i],
                )
                .map_err(|reason| ExportError::UnsupportedTangentFrame { mesh: mi, reason })?;
            }
        }
        // Every authored UV layer is parallel to de-indexed corners;
        // checking only the first/legacy set permits corrupt extra layers.
        for (layer, uv) in mesh.uv_sets.iter().enumerate() {
            if uv.uvs.len() != mesh.corners.len() {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi} UV layer {layer} ({:?}): {} UVs vs {} corners",
                    uv.name,
                    uv.uvs.len(),
                    mesh.corners.len()
                )));
            }
            for (corner, values) in uv.uvs.iter().enumerate() {
                for (component, value) in values.iter().enumerate() {
                    if !value.is_finite() {
                        return Err(ExportError::NonFinite(format!(
                            "mesh {mi} UV layer {layer} corner {corner} component {component}"
                        )));
                    }
                }
            }
        }
        for (si, &mat) in mesh.materials.iter().enumerate() {
            if mat >= scene.materials.len() {
                return Err(ExportError::IndexOutOfRange(format!(
                    "mesh {mi} material slot {si} -> {mat} out of range ({} materials)",
                    scene.materials.len()
                )));
            }
        }
        let n_faces = mesh.corners.len() / 3;
        if !mesh.face_material.is_empty() {
            if mesh.face_material.len() != n_faces {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi}: {} face materials vs {n_faces} faces",
                    mesh.face_material.len()
                )));
            }
            for (fi, &slot) in mesh.face_material.iter().enumerate() {
                if slot as usize >= mesh.materials.len().max(1) {
                    return Err(ExportError::IndexOutOfRange(format!(
                        "mesh {mi} face {fi}: material slot {slot} out of range ({} slots)",
                        mesh.materials.len()
                    )));
                }
            }
        }
        for &mat in &mesh.materials {
            let m = &scene.materials[mat];
            for (ai, at) in m.textures.iter().enumerate() {
                if at.texture >= scene.textures.len() {
                    return Err(ExportError::IndexOutOfRange(format!(
                        "mesh {mi} material {mat} attachment {ai}: texture {} out of range ({} textures)",
                        at.texture,
                        scene.textures.len()
                    )));
                }
                validate_sampling(mi, mesh, at.texture)?;
            }
            for (gi, map) in m.maps.iter().enumerate() {
                for (k, v) in map.value.iter().enumerate() {
                    if !v.is_finite() {
                        return Err(ExportError::NonFinite(format!(
                            "mesh {mi} material {mat} map {gi} ({}) value component {k}",
                            map.name
                        )));
                    }
                }
                if let Some(t) = map.texture {
                    if t >= scene.textures.len() {
                        return Err(ExportError::IndexOutOfRange(format!(
                            "mesh {mi} material {mat} map {gi} ({}) texture {t} out of range ({} textures)",
                            map.name,
                            scene.textures.len()
                        )));
                    }
                    validate_sampling(mi, mesh, t)?;
                }
            }
        }
    }
    // Bone parent graph: in-range parents, no cycles (Bone links only —
    // ancestor/null parents terminate the walk; the ancestor graph is checked
    // separately below).
    for i in 0..scene.bones.len() {
        let mut cur = i;
        let mut steps = 0;
        while let Some(p) = scene.bones[cur].parent {
            let b = match p {
                ExportParent::Bone(b) => b,
                ExportParent::Ancestor(_) | ExportParent::Root => break,
            };
            if b >= scene.bones.len() {
                return Err(ExportError::IndexOutOfRange(format!(
                    "bone {i} parent {b} out of range ({} bones)",
                    scene.bones.len()
                )));
            }
            if b == cur || steps >= scene.bones.len() {
                return Err(ExportError::ParentCycle(i));
            }
            cur = b;
            steps += 1;
        }
    }
    // Ancestor parent graph: in-range indices, no cycles.
    for i in 0..scene.ancestors.len() {
        let mut cur = i;
        let mut steps = 0;
        while let Some(p) = scene.ancestors[cur].parent {
            let a = match p {
                ExportParent::Ancestor(a) => a,
                ExportParent::Bone(_) | ExportParent::Root => break,
            };
            if a >= scene.ancestors.len() {
                return Err(ExportError::IndexOutOfRange(format!(
                    "ancestor {i} parent {a} out of range ({} ancestors)",
                    scene.ancestors.len()
                )));
            }
            if a == cur || steps >= scene.ancestors.len() {
                return Err(ExportError::ParentCycle(i));
            }
            cur = a;
            steps += 1;
        }
    }
    // Bone/ancestor parent indices into the other list must be in range.
    for (i, bone) in scene.bones.iter().enumerate() {
        if let Some(ExportParent::Ancestor(a)) = bone.parent {
            if a >= scene.ancestors.len() {
                return Err(ExportError::IndexOutOfRange(format!(
                    "bone {i} ancestor parent {a} out of range ({} ancestors)",
                    scene.ancestors.len()
                )));
            }
        }
    }
    // Finite bone/ancestor transforms.
    for (i, b) in scene.bones.iter().enumerate() {
        finite_mat4(b.to_parent, &format!("bone {i} to_parent"))?;
        finite_mat4(b.to_world, &format!("bone {i} to_world"))?;
    }
    for (i, a) in scene.ancestors.iter().enumerate() {
        finite_mat4(a.local, &format!("ancestor {i} local"))?;
    }
    let mut associate_ids = std::collections::BTreeSet::new();
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        finite_mat4(mesh.node_transform, &format!("mesh {mi} node_transform"))?;
        match mesh.parent {
            Some(ExportParent::Bone(i)) if i >= scene.bones.len() => {
                return Err(ExportError::UnknownBone(i))
            }
            Some(ExportParent::Ancestor(i)) if i >= scene.ancestors.len() => {
                return Err(ExportError::IndexOutOfRange(format!(
                    "mesh {mi} parent ancestor {i}"
                )))
            }
            _ => {}
        }
        for (ci, corner) in mesh.corners.iter().enumerate() {
            for (k, v) in corner.iter().enumerate() {
                if !v.is_finite() {
                    return Err(ExportError::NonFinite(format!(
                        "mesh {mi} corner {ci} component {k}"
                    )));
                }
            }
        }
        for (ci, cluster) in mesh.clusters.iter().enumerate() {
            if let Some(m) = cluster.edited_armature_bind {
                if cluster.source_id.is_some() || cluster.transform_associate_model.is_some() {
                    return Err(ExportError::UnsupportedAssociateModel {
                        mesh: mi,
                        cluster: ci,
                        reason: "new edited armature bind conflicts with raw provenance",
                    });
                }
                finite_mat4(m, &format!("mesh {mi} cluster {ci} edited armature bind"))?;
            }
            if let Some(associate) = &cluster.transform_associate_model {
                let reject = |reason| ExportError::UnsupportedAssociateModel {
                    mesh: mi,
                    cluster: ci,
                    reason,
                };
                let id = cluster
                    .source_id
                    .ok_or_else(|| reject("missing source cluster identity"))?;
                if id == 0 {
                    return Err(reject("reserved source cluster identity"));
                }
                if !associate_ids.insert(id) {
                    return Err(reject("duplicate source cluster identity"));
                }
                let metadata = scene
                    .source_metadata
                    .as_ref()
                    .ok_or_else(|| reject("missing source coordinate frame"))?;
                let mut axes = [
                    associate.source_axes[0],
                    associate.source_axes[2],
                    associate.source_axes[4],
                ];
                axes.sort_unstable();
                if axes != [0, 1, 2]
                    || ![
                        associate.source_axes[1],
                        associate.source_axes[3],
                        associate.source_axes[5],
                    ]
                    .iter()
                    .all(|v| matches!(v, -1 | 1))
                    || !associate.source_unit_scale_factor.is_finite()
                    || associate.source_unit_scale_factor <= 0.0
                    || associate.source_axes != crate::RawAssociateModel::axes(metadata)
                    || associate.source_unit_scale_factor.to_bits()
                        != metadata.unit_scale_factor.to_bits()
                {
                    return Err(reject("source coordinate frame changed"));
                }
                finite_mat4(
                    associate.values,
                    &format!("mesh {mi} cluster {ci} raw TransformAssociateModel"),
                )?;
            }
            if cluster.bone >= scene.bones.len() {
                return Err(ExportError::UnknownBone(cluster.bone));
            }
            finite_mat4(
                cluster.transform,
                &format!("mesh {mi} cluster {ci} transform"),
            )?;
            finite_mat4(
                cluster.transform_link,
                &format!("mesh {mi} cluster {ci} transform_link"),
            )?;
            if cluster.indices.len() != cluster.weights.len() {
                return Err(ExportError::LengthMismatch(format!(
                    "mesh {mi} cluster {ci}: {} indices vs {} weights",
                    cluster.indices.len(),
                    cluster.weights.len()
                )));
            }
            for (k, &slot) in cluster.indices.iter().enumerate() {
                if slot as usize >= mesh.corners.len() {
                    return Err(ExportError::IndexOutOfRange(format!(
                        "mesh {mi} cluster {ci} entry {k}: corner slot {slot} out of range ({} corners)",
                        mesh.corners.len()
                    )));
                }
                if !cluster.weights[k].is_finite() {
                    return Err(ExportError::NonFinite(format!(
                        "mesh {mi} cluster {ci} weight {k}"
                    )));
                }
            }
        }
    }
    for (ci, clip) in scene.clips.iter().enumerate() {
        for (ti, track) in clip.tracks.iter().enumerate() {
            match track.target {
                ExportTrackTarget::Bone(i) if i >= scene.bones.len() => {
                    return Err(ExportError::UnknownBone(i))
                }
                ExportTrackTarget::Ancestor(i) if i >= scene.ancestors.len() => {
                    return Err(ExportError::IndexOutOfRange(format!(
                        "clip {ci} track {ti} ancestor {i}"
                    )))
                }
                _ => {}
            }
            let dim = track.property.dim();
            if track.values.len() != track.times.len() * dim {
                return Err(ExportError::LengthMismatch(format!(
                    "clip {ci} track {ti}: {} values vs {} times x {dim}",
                    track.values.len(),
                    track.times.len()
                )));
            }
            for (k, &t) in track.times.iter().enumerate() {
                if !t.is_finite() {
                    return Err(ExportError::NonFinite(format!(
                        "clip {ci} track {ti} time {k}"
                    )));
                }
            }
            for (k, &v) in track.values.iter().enumerate() {
                if !v.is_finite() {
                    return Err(ExportError::NonFinite(format!(
                        "clip {ci} track {ti} value {k}"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn finite_mat4(m: [f64; 16], what: &str) -> Result<(), ExportError> {
    if m.iter().any(|v| !v.is_finite()) {
        return Err(ExportError::NonFinite(format!(
            "{what} has non-finite components"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// FBX structure emission
// ---------------------------------------------------------------------------

/// Deterministic id allocator (ids must be unique within the file).
struct Ids {
    next: i64,
}

impl Ids {
    fn new() -> Self {
        Self { next: 1_000 }
    }
    fn take(&mut self) -> i64 {
        self.next += 1;
        self.next
    }
}

/// Connection rows accumulated during emission.
enum Conn {
    /// [from, to]
    OO(i64, i64),
    /// [src, dst, property]
    OP(i64, i64, String),
}

/// The object trio every object node starts with: [L id][S name][S attrType].
///
/// FBX SDK convention (required by Blender's importer, proven on the
/// reference and the Mixamo original): the name property carries the FBX
/// class as a `\x00\x01`-separated suffix — `name\x00\x01Model`,
/// `name\x00\x01NodeAttribute`, cluster bones use `SubDeformer`, animation
/// objects use `AnimCurve`/`AnimStack`/`AnimCurveNode`/`AnimLayer`.
fn trio(n: &mut NodeWriter, id: i64, name: &str, attr_type: &str) {
    n.i64(id);
    n.str(name);
    n.str(attr_type);
}

/// `name\x00\x01class` — the FBX SDK object-name convention.
fn obj_name(name: &str, class: &str) -> String {
    format!("{name}\x00\x01{class}")
}

/// Video node name derived from the texture reference (Blender's convention:
/// the Video node is named after the image datablock — the file name WITHOUT
/// its extension, e.g. `embedded.fbm/real_tex.png` → `real_tex`). Falls back
/// to "video" when the source carries no reference (a dangling reference is
/// preserved as-is, never fabricated).
fn derive_video_name(tex: &ExportTexture) -> String {
    let src = if !tex.relative_filename.is_empty() {
        tex.relative_filename.as_str()
    } else {
        tex.filename.as_str()
    };
    match src.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => match tail.rsplit_once('.') {
            Some((stem, _)) if !stem.is_empty() => stem.to_string(),
            _ => tail.to_string(),
        },
        _ => "video".to_string(),
    }
}

/// Material Properties70 entries (M2M-035-R1-MATERIAL-INTEGRATION): the
/// proven property shape — the same entry set the default material has
/// always written, so every reader sees a consistent structure — filled
/// from the source maps when the file sets them (`maps`), default values
/// otherwise. Color entries are RGB doubles, factors are plain numbers;
/// `specular_exponent` additionally writes the Shininess/ShininessExponent
/// pair Blender itself emits.
fn material_p70(p: &mut P70Writer, maps: Option<&[ExportMap]>) {
    let get = |name: &str| maps.and_then(|ms| ms.iter().find(|m| m.name == name && m.has_value));
    let color = |m: &ExportMap| [m.value[0], m.value[1], m.value[2]];
    let num = |m: &ExportMap| m.value[0];
    let diffuse = get("diffuse_color");
    p.entry(
        "DiffuseColor",
        "Color",
        "",
        "A",
        P70Value::Vec3(diffuse.map(color).unwrap_or([0.405_910_34; 3])),
    );
    let diffuse_factor = get("diffuse_factor");
    p.entry(
        "DiffuseFactor",
        "Number",
        "",
        "A",
        P70Value::F64(diffuse_factor.map(num).unwrap_or(1.0)),
    );
    let emissive = get("emission_color");
    p.entry(
        "EmissiveColor",
        "Color",
        "",
        "A",
        P70Value::Vec3(emissive.map(color).unwrap_or([0.0; 3])),
    );
    let emissive_factor = get("emission_factor");
    p.entry(
        "EmissiveFactor",
        "Number",
        "",
        "A",
        P70Value::F64(emissive_factor.map(num).unwrap_or(1.0)),
    );
    let ambient = get("ambient_color");
    p.entry(
        "AmbientColor",
        "Color",
        "",
        "A",
        P70Value::Vec3(ambient.map(color).unwrap_or([0.0; 3])),
    );
    let ambient_factor = get("ambient_factor");
    p.entry(
        "AmbientFactor",
        "Number",
        "",
        "A",
        P70Value::F64(ambient_factor.map(num).unwrap_or(0.0)),
    );
    let transparent = get("transparency_color");
    p.entry(
        "TransparentColor",
        "Color",
        "",
        "A",
        P70Value::Vec3(transparent.map(color).unwrap_or([0.0; 3])),
    );
    let transparency_factor = get("transparency_factor");
    p.entry(
        "TransparencyFactor",
        "Number",
        "",
        "A",
        P70Value::F64(transparency_factor.map(num).unwrap_or(0.0)),
    );
    p.entry(
        "Opacity",
        "Number",
        "",
        "A",
        P70Value::F64(get("opacity").map(num).unwrap_or(1.0)),
    );
    let normal = get("normal_map");
    p.entry(
        "NormalMap",
        "Vector3D",
        "Vector",
        "",
        P70Value::Vec3(normal.map(color).unwrap_or([0.0; 3])),
    );
    let bump = get("bump_factor");
    p.entry(
        "BumpFactor",
        "double",
        "Number",
        "",
        P70Value::F64(bump.map(num).unwrap_or(1.0)),
    );
    let specular = get("specular_color");
    p.entry(
        "SpecularColor",
        "Color",
        "",
        "A",
        P70Value::Vec3(specular.map(color).unwrap_or([0.405_910_34; 3])),
    );
    let specular_factor = get("specular_factor");
    p.entry(
        "SpecularFactor",
        "Number",
        "",
        "A",
        P70Value::F64(specular_factor.map(num).unwrap_or(0.101_180_88)),
    );
    if let Some(reflection) = get("reflection_color") {
        p.entry(
            "ReflectionColor",
            "Color",
            "",
            "A",
            P70Value::Vec3(color(reflection)),
        );
    }
    if let Some(reflection) = get("reflection_factor") {
        p.entry(
            "ReflectionFactor",
            "Number",
            "",
            "A",
            P70Value::F64(num(reflection)),
        );
    }
    if let Some(shininess) = get("specular_exponent") {
        let v = num(shininess);
        p.entry("Shininess", "Number", "", "A", P70Value::F64(v));
        p.entry("ShininessExponent", "Number", "", "A", P70Value::F64(v));
    }
}

/// Standard Model transform fields (Version + Lcl T/R/S + misc), mirroring
/// the reference exporter's single-property-child style.
fn model_fields(n: &mut NodeWriter, t: [f64; 3], r: [f64; 3], s: [f64; 3]) {
    n.single_i32("Version", 232);
    n.properties70(|p| {
        p.entry(
            "Lcl Translation",
            "Lcl Translation",
            "",
            "A",
            P70Value::Vec3(t),
        );
        p.entry("Lcl Rotation", "Lcl Rotation", "", "A", P70Value::Vec3(r));
        p.entry("Lcl Scaling", "Lcl Scaling", "", "A", P70Value::Vec3(s));
        // Visibility is a DOUBLE in the reference (Blender asserts
        // props_type[4] == FLOAT64); Lcl T/R/S are vec3 doubles; the two int
        // entries below are 'I' in the reference too.
        p.entry("Visibility", "Visibility", "", "A", P70Value::F64(1.0));
        p.entry(
            "DefaultAttributeIndex",
            "int",
            "Integer",
            "",
            P70Value::I32(0),
        );
        p.entry("InheritType", "enum", "", "", P70Value::I32(1));
    });
    n.single_i32("MultiLayer", 0);
    n.single_i32("MultiTake", 0);
    n.single_bool("Shading", true);
    n.single_str("Culling", "CullingOff");
}

/// One single full-weight additive FBX shape channel, in emitted deindexed
/// control-point space. Positions are already in declared FBX file units;
/// normals remain unitless. No in-betweens, shape animation or tangent deltas.
#[derive(Debug, Clone)]
pub struct ExportMorphShape {
    pub name: String,
    pub default_weight: f64,
    pub position_deltas: Vec<[f64; 3]>,
    pub normal_deltas: Option<Vec<[f64; 3]>>,
}
fn validate_morph_shapes(
    scene: &ExportScene,
    morphs: &[Vec<ExportMorphShape>],
) -> Result<(), ExportError> {
    if morphs.len() != scene.meshes.len() {
        return Err(ExportError::LengthMismatch("morph mesh inventory".into()));
    }
    let mut budget = 0usize;
    for (mesh, targets) in scene.meshes.iter().zip(morphs) {
        let mut names = std::collections::BTreeSet::new();
        for t in targets {
            if t.name.is_empty()
                || t.name.len() > 512
                || t.name.contains('\0')
                || !names.insert(&t.name)
                || !(0. ..=1.).contains(&t.default_weight)
            {
                return Err(ExportError::LengthMismatch(
                    "unsupported morph name or weight".into(),
                ));
            }
            if mesh.corners.is_empty()
                || t.position_deltas.len() != mesh.corners.len()
                || t.normal_deltas.as_ref().is_some_and(|d| {
                    d.len() != mesh.corners.len() || mesh.corner_normals.len() != mesh.corners.len()
                })
            {
                return Err(ExportError::LengthMismatch(
                    "morph control-point row extent".into(),
                ));
            }
            if t.position_deltas
                .iter()
                .flatten()
                .chain(t.normal_deltas.iter().flatten().flatten())
                .any(|v| !v.is_finite())
            {
                return Err(ExportError::NonFinite("morph offsets".into()));
            }
            budget = budget
                .checked_add(mesh.corners.len())
                .filter(|n| *n <= 4_000_000)
                .ok_or_else(|| ExportError::LengthMismatch("morph export row budget".into()))?;
        }
    }
    Ok(())
}
/// Native typed morph emission with the existing normal FBX writer.
pub fn export_with_prepared_curves_and_morphs(
    scene: &ExportScene,
    curves: &[PreparedClipCurves],
    morphs: &[Vec<ExportMorphShape>],
) -> Result<Vec<u8>, ExportError> {
    validate_prepared_curves(scene, curves)?;
    validate_morph_shapes(scene, morphs)?;
    export_internal(scene, Some(curves), None, None, Some(morphs), None)
}
/// Scalar source shape track, keyed by emitted mesh and ordered shape slot,
/// never by a duplicate-capable display name. Values store FBX percent.
#[derive(Debug)]
pub struct PreparedMorphCurveRows {
    pub mesh: usize,
    pub slot: usize,
    pub ticks: Vec<i64>,
    pub percents: Vec<f32>,
    pub step: bool,
}
/// Normal native writer with authenticated mesh/slot scalar animation.
pub fn export_with_prepared_curves_and_animated_morphs(
    scene: &ExportScene,
    curves: &[PreparedClipCurves],
    morphs: &[Vec<ExportMorphShape>],
    animated: &[Vec<PreparedMorphCurveRows>],
) -> Result<Vec<u8>, ExportError> {
    validate_prepared_curves(scene, curves)?;
    validate_morph_shapes(scene, morphs)?;
    if animated.len() != scene.clips.len() {
        return Err(ExportError::LengthMismatch(
            "animated morph take inventory".into(),
        ));
    }
    let mut keys = 0usize;
    for (tracks, clip) in animated.iter().zip(curves) {
        let mut seen = std::collections::BTreeSet::new();
        for t in tracks {
            if morphs.get(t.mesh).and_then(|m| m.get(t.slot)).is_none()
                || !seen.insert((t.mesh, t.slot))
                || t.ticks.is_empty()
                || t.ticks.len() != t.percents.len()
                || t.ticks[0] < 0
                || t.ticks.last().is_some_and(|v| *v > clip.stop)
                || t.ticks.windows(2).any(|p| p[0] >= p[1])
                || t.percents.iter().any(|v| !(0. ..=100.).contains(v))
            {
                return Err(ExportError::LengthMismatch(
                    "animated morph curve source slot/range".into(),
                ));
            }
            keys = keys
                .checked_add(t.ticks.len())
                .filter(|n| *n <= 500_000)
                .ok_or_else(|| ExportError::LengthMismatch("animated morph key budget".into()))?;
        }
    }
    export_internal(
        scene,
        Some(curves),
        None,
        None,
        Some(morphs),
        Some(animated),
    )
}
/// Write the complete FBX file for `scene`.
pub fn export(scene: &ExportScene) -> Result<Vec<u8>, ExportError> {
    export_internal(scene, None, None, None, None, None)
}

/// Explicit alternate editor animation encoding. Rows are prepared by the
/// independently qualified legacy ZYX/microseconds conversion in the Rust
/// transfer crate. The source-replay writer remains unchanged.
#[derive(Debug)]
pub struct PreparedCurveRows {
    pub ticks: Vec<i64>,
    pub axes: [Vec<f32>; 3],
    pub step: bool,
}

#[derive(Debug)]
pub struct PreparedClipCurves {
    pub stop: i64,
    pub tracks: Vec<PreparedCurveRows>,
}

pub fn export_with_prepared_curves(
    scene: &ExportScene,
    curves: &[PreparedClipCurves],
) -> Result<Vec<u8>, ExportError> {
    validate_prepared_curves(scene, curves)?;
    export_internal(scene, Some(curves), None, None, None, None)
}

fn validate_prepared_curves(
    scene: &ExportScene,
    curves: &[PreparedClipCurves],
) -> Result<(), ExportError> {
    if curves.len() != scene.clips.len() {
        return Err(ExportError::LengthMismatch(
            "prepared clip inventory".into(),
        ));
    }
    for (clip, prepared) in scene.clips.iter().zip(curves) {
        if prepared.stop < 0
            || !clip.duration_s.is_finite()
            || prepared.tracks.len() != clip.tracks.len()
        {
            return Err(ExportError::LengthMismatch(
                "prepared track inventory".into(),
            ));
        }
        for (track, rows) in clip.tracks.iter().zip(&prepared.tracks) {
            if rows.ticks.is_empty()
                || rows.ticks.len() != track.times.len()
                || rows.ticks[0] < 0
                || rows.ticks.last().is_some_and(|t| *t > prepared.stop)
                || rows.ticks.windows(2).any(|p| p[0] >= p[1])
                || rows
                    .axes
                    .iter()
                    .any(|a| a.len() != rows.ticks.len() || a.iter().any(|v| !v.is_finite()))
            {
                return Err(ExportError::LengthMismatch(
                    "prepared curve extent/time/value".into(),
                ));
            }
        }
    }
    Ok(())
}

/// Explicit unassociated skin semantics. No guessed associate reference and
/// no fallback to ordinary LBS. Slots remain in source cluster-connection order.
#[derive(Debug)]
pub enum NonordinarySkinKind {
    TotalOne,
    AdditiveOrdered,
    DualQuaternion,
    Blend { corner_dq_weights: Vec<f64> },
}

#[derive(Debug)]
pub struct NonordinarySkinRows {
    pub kind: NonordinarySkinKind,
    /// One exact original f64 weight array per emitted cluster, parallel to
    /// ExportCluster::indices. No normalization, pruning, or narrowing.
    pub weights: Vec<Vec<f64>>,
}

impl NonordinarySkinKind {
    fn declarations(&self) -> (&'static str, &'static str) {
        match self {
            Self::TotalOne => ("Linear", "TotalOne"),
            Self::AdditiveOrdered => ("Linear", "Additive"),
            Self::DualQuaternion => ("DualQuaternion", "Normalize"),
            Self::Blend { .. } => ("Blend", "Normalize"),
        }
    }
}

/// New static unassociated skin export. Historical ordinary writer and source
/// conversion paths are untouched. A caller must supply the actual canonical
/// source-bound rows, including zero entries, ordered cluster slots and blend
/// factors; the legacy f32 field must contain only explicit zero placeholders.
/// This writer does not authenticate source files or qualify animation curves.
pub fn export_with_nonordinary_skin(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
) -> Result<Vec<u8>, ExportError> {
    if !scene.clips.is_empty() {
        return Err(ExportError::UnsupportedNonordinarySkin {
            mesh: 0,
            reason: "static nonordinary mesh inventory",
        });
    }
    validate_nonordinary_skin(scene, rows)?;
    export_internal(scene, None, Some(rows), None, None, None)
}

/// Mode-aware animated default-material writer. The caller must qualify the
/// exact linear Euler/TRS paths before invoking this codec, just as for
/// ordinary animation; skin modes and authored f64 rows are validated here.
pub fn export_with_nonordinary_skin_animation(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
) -> Result<Vec<u8>, ExportError> {
    export_nonordinary_skin_animation_impl(scene, rows, None)
}

/// Explicit per-channel FBX interpolation on authenticated nonordinary
/// geometry. Same skin validation and curve codec as existing writers.
pub fn export_with_nonordinary_skin_animation_curves(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    curves: &[PreparedClipCurves],
) -> Result<Vec<u8>, ExportError> {
    validate_prepared_curves(scene, curves)?;
    export_nonordinary_skin_animation_impl(scene, rows, Some(curves))
}

fn export_nonordinary_skin_animation_impl(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    curves: Option<&[PreparedClipCurves]>,
) -> Result<Vec<u8>, ExportError> {
    if scene.clips.is_empty() || !scene.materials.is_empty() || !scene.textures.is_empty() {
        return Err(ExportError::UnsupportedNonordinarySkin {
            mesh: 0,
            reason: "animated default-material nonordinary scope",
        });
    }
    validate_nonordinary_skin(scene, rows)?;
    export_internal(scene, curves, Some(rows), None, None, None)
}

/// Explicit material-bearing nonordinary route. The transfer caller must
/// authenticate material bindings and qualify animation curves. The ordinary
/// source writer and the static/default-material interfaces remain unchanged.
pub fn export_with_nonordinary_skin_source_material(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    authored: &AuthoredMaterialRecords,
) -> Result<Vec<u8>, ExportError> {
    export_nonordinary_skin_source_material_impl(scene, rows, authored, None)
}

/// Preserve actual authored resources and exact STEP/LINEAR curve flags.
pub fn export_with_nonordinary_skin_source_material_curves(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    authored: &AuthoredMaterialRecords,
    curves: &[PreparedClipCurves],
) -> Result<Vec<u8>, ExportError> {
    validate_prepared_curves(scene, curves)?;
    export_nonordinary_skin_source_material_impl(scene, rows, authored, Some(curves))
}

fn export_nonordinary_skin_source_material_impl(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    authored: &AuthoredMaterialRecords,
    curves: Option<&[PreparedClipCurves]>,
) -> Result<Vec<u8>, ExportError> {
    if scene.materials.is_empty() || scene.meshes.iter().any(|m| m.materials.is_empty()) {
        return Err(ExportError::UnsupportedNonordinarySkin {
            mesh: 0,
            reason: "missing authenticated material assignment",
        });
    }
    if scene.materials.len() != 1
        || scene.textures.len() > 1
        || authored.0.len() != 1 + 2 * scene.textures.len()
    {
        return Err(ExportError::UnsupportedNonordinarySkin {
            mesh: 0,
            reason: "source material resource inventory mismatch",
        });
    }
    validate_nonordinary_skin(scene, rows)?;
    export_internal(scene, curves, Some(rows), Some(authored), None, None)
}

/// Authenticated ordinary layered material route: no fallback to generated
/// material P70 records. Every projected named object must exist, before emit.
pub fn export_with_ordinary_named_source_material(
    scene: &ExportScene,
    authored: &AuthoredMaterialRecords,
    curves: Option<&[PreparedClipCurves]>,
) -> Result<Vec<u8>, ExportError> {
    export_with_named_source_material(scene, authored, curves, None)
}
pub fn export_with_nonordinary_named_source_material(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
    authored: &AuthoredMaterialRecords,
    curves: Option<&[PreparedClipCurves]>,
) -> Result<Vec<u8>, ExportError> {
    validate_nonordinary_skin(scene, rows)?;
    export_with_named_source_material(scene, authored, curves, Some(rows))
}
fn export_with_named_source_material(
    scene: &ExportScene,
    authored: &AuthoredMaterialRecords,
    curves: Option<&[PreparedClipCurves]>,
    rows: Option<&[NonordinarySkinRows]>,
) -> Result<Vec<u8>, ExportError> {
    let Some(named) = &authored.1 else {
        return Err(ExportError::LengthMismatch(
            "missing authored layered resource records".into(),
        ));
    };
    if scene.materials.is_empty() {
        return Err(ExportError::LengthMismatch(
            "missing source material assignment".into(),
        ));
    }
    let missing = || {
        ExportError::LengthMismatch(
            "named layered source resource differs from actual projected graph".into(),
        )
    };
    let mut keys = std::collections::BTreeSet::new();
    for (i, m) in scene.materials.iter().enumerate() {
        let id = authored.material_id(i).ok_or_else(missing)?;
        if authored.lookup(b"Material", &m.name, Some(id)).is_none()
            || !keys.insert((b"Material".to_vec(), id))
        {
            return Err(missing());
        }
    }
    for (i, t) in scene.textures.iter().enumerate() {
        let kind = if t.layered {
            b"LayeredTexture".as_slice()
        } else {
            b"Texture".as_slice()
        };
        let id = authored.texture_id(i).ok_or_else(missing)?;
        if authored.lookup(kind, &t.name, Some(id)).is_none() || !keys.insert((kind.to_vec(), id)) {
            return Err(missing());
        }
        if !t.layered {
            let video = t.video_name.as_deref().ok_or_else(missing)?;
            let vid = t.video_id.ok_or_else(missing)?;
            if authored.lookup(b"Video", video, Some(vid)).is_none() {
                return Err(missing());
            }
            keys.insert((b"Video".to_vec(), vid));
        }
    }
    if keys.len() != named.len() {
        return Err(missing());
    }
    if let Some(c) = curves {
        validate_prepared_curves(scene, c)?;
    }
    export_internal(scene, curves, rows, Some(authored), None, None)
}
fn validate_nonordinary_skin(
    scene: &ExportScene,
    rows: &[NonordinarySkinRows],
) -> Result<(), ExportError> {
    let bad = |mesh, reason| ExportError::UnsupportedNonordinarySkin { mesh, reason };
    if scene.meshes.is_empty() || scene.meshes.len() != rows.len() || scene.meshes.len() > 4096 {
        return Err(bad(0, "nonordinary mesh inventory"));
    }
    let mut budget = 0usize;
    for (mi, (mesh, skin)) in scene.meshes.iter().zip(rows).enumerate() {
        let count = mesh.corners.len();
        budget = budget
            .checked_add(count)
            .filter(|n| *n <= 250_000)
            .ok_or_else(|| bad(mi, "corner budget"))?;
        if count == 0
            || count % 3 != 0
            || mesh.clusters.is_empty()
            || mesh.clusters.len() > 4096
            || mesh.clusters.len() != skin.weights.len()
        {
            return Err(bad(mi, "nonordinary cluster extent"));
        }
        let mut totals = vec![0.0f64; count];
        let mut cardinalities = vec![0u8; count];
        let mut joints = std::collections::BTreeSet::new();
        for (cluster, exact) in mesh.clusters.iter().zip(&skin.weights) {
            if cluster.transform_associate_model.is_some()
                || cluster.edited_armature_bind.is_some()
                || !joints.insert(cluster.bone)
                || cluster.indices.len() != exact.len()
                || cluster.weights.len() != exact.len()
                || cluster.weights.iter().any(|w| w.to_bits() != 0)
                || exact.len() > count
            {
                return Err(bad(
                    mi,
                    "associate, duplicate joint, or inconsistent exact cluster rows",
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for (&slot, &weight) in cluster.indices.iter().zip(exact) {
                let i = slot as usize;
                if i >= count
                    || !seen.insert(slot)
                    || !weight.is_finite()
                    || weight < 0.
                    || cardinalities[i] >= 4
                {
                    return Err(bad(
                        mi,
                        "invalid or more than four authored corner influences",
                    ));
                }
                cardinalities[i] += 1;
                totals[i] += weight;
            }
        }
        for total in totals {
            if !total.is_finite()
                || match &skin.kind {
                    NonordinarySkinKind::TotalOne => total > 1.,
                    NonordinarySkinKind::AdditiveOrdered => false,
                    NonordinarySkinKind::DualQuaternion | NonordinarySkinKind::Blend { .. } => {
                        (total - 1.).abs() > 1e-6
                    }
                }
            {
                return Err(bad(mi, "invalid authored mode weight sum"));
            }
        }
        if let NonordinarySkinKind::Blend { corner_dq_weights } = &skin.kind {
            if corner_dq_weights.len() != count
                || corner_dq_weights
                    .iter()
                    .any(|w| !w.is_finite() || !(0. ..=1.).contains(w))
            {
                return Err(bad(mi, "incomplete or invalid corner DQ factors"));
            }
        }
    }
    Ok(())
}

fn emit_authored_resource(
    n: &mut NodeWriter,
    id: i64,
    raw: &crate::raw_settings::editor_raw::AuthoredMaterialObject,
) {
    n.i64(id);
    n.w.buf.extend_from_slice(&raw.direct_strings);
    n.num_props += 2;
    n.prop_len += raw.direct_strings.len() as u64;
    for (name, props) in &raw.leaves {
        n.node(name, |p| {
            p.w.buf.extend_from_slice(props);
            p.add(props.len() as u64);
        });
    }
    if raw.has_p70 {
        n.node("Properties70", |p| {
            for prop in raw.properties.values() {
                p.node("P", |entry| {
                    entry.w.buf.extend_from_slice(&prop.raw_props);
                    entry.num_props += prop.count;
                    entry.prop_len += prop.raw_props.len() as u64;
                });
            }
        });
    }
}

fn export_internal(
    scene: &ExportScene,
    prepared: Option<&[PreparedClipCurves]>,
    nonordinary: Option<&[NonordinarySkinRows]>,
    authored_materials: Option<&AuthoredMaterialRecords>,
    morphs: Option<&[Vec<ExportMorphShape>]>,
    morph_curves: Option<&[Vec<PreparedMorphCurveRows>]>,
) -> Result<Vec<u8>, ExportError> {
    // Pre-emit validation: ranges, lengths, finiteness, parent cycles —
    // refuse before writing any byte (M2M-035-R1-FIXES item 5).
    validate_scene(scene)?;

    let mut ids = Ids::new();
    let mut conns: Vec<Conn> = Vec::new();

    // ---- Pre-allocate object ids (structure is known up front). ----
    let bone_model_ids: Vec<i64> = scene.bones.iter().map(|_| ids.take()).collect();
    let bone_attr_ids: Vec<i64> = scene.bones.iter().map(|_| ids.take()).collect();
    // Non-bone ancestors: Model only (no NodeAttribute — same pattern as mesh
    // models, proven readable by Blender/app/fbx-rs; hierarchy comes from the
    // OO connections).
    let ancestor_model_ids: Vec<i64> = scene.ancestors.iter().map(|_| ids.take()).collect();
    let mesh_model_ids: Vec<i64> = scene.meshes.iter().map(|_| ids.take()).collect();
    let geometry_ids: Vec<i64> = scene.meshes.iter().map(|_| ids.take()).collect();
    let material_ids: Vec<i64> = scene.meshes.iter().map(|_| ids.take()).collect();
    // Source materials + textures + videos (M2M-035-R1-MATERIAL-INTEGRATION).
    let source_material_ids: Vec<i64> = scene.materials.iter().map(|_| ids.take()).collect();
    let texture_ids: Vec<i64> = scene.textures.iter().map(|_| ids.take()).collect();
    // Video identity (M2M-035-R1 extended texture scene + HAL identity gate
    // 3cb1596): the SOURCE Video object id is the stable identity — textures
    // linked to the same source Video share ONE emitted Video node; distinct
    // source Videos stay distinct even when name/reference/payload are
    // identical (a content/name heuristic would conflate separate objects;
    // the oracle proves distinct-ID identical-tuple sources must NOT merge).
    // validate_scene refuses missing/ambiguous links before this point, so
    // every texture carries exactly one source video id here.
    let mut video_group_of: Vec<usize> = Vec::with_capacity(scene.textures.len());
    let mut video_group_first: Vec<usize> = Vec::new();
    let mut video_group_src_ids: Vec<i64> = Vec::new();
    for (ti, tex) in scene.textures.iter().enumerate() {
        if tex.layered {
            // LayeredTexture composes file textures; it carries no Video of
            // its own (no source video edge) — no group.
            video_group_of.push(usize::MAX);
            continue;
        }
        let vid = tex
            .video_id
            .expect("validate_scene: exactly one video link");
        match video_group_src_ids.iter().position(|&g| g == vid) {
            Some(gi) => {
                // Group metadata consistency (HAL video-link gate): members
                // sharing a source Video id must agree on the Video record
                // metadata + payload — otherwise no single authoritative
                // record can be derived (hand-constructed/corrupted scene);
                // refuse before emission rather than picking one.
                let rep = &scene.textures[video_group_first[gi]];
                if rep.video_name != tex.video_name
                    || rep.video_filename != tex.video_filename
                    || rep.video_relative_filename != tex.video_relative_filename
                    || rep.content != tex.content
                {
                    return Err(ExportError::VideoGroupMetadataInconsistent { texture: ti });
                }
                video_group_of.push(gi);
            }
            None => {
                video_group_src_ids.push(vid);
                video_group_first.push(ti);
                video_group_of.push(video_group_src_ids.len() - 1);
            }
        }
    }
    let video_ids: Vec<i64> = video_group_src_ids.iter().map(|_| ids.take()).collect();
    let skin_ids: Vec<i64> = scene.meshes.iter().map(|_| ids.take()).collect();
    let mut cluster_ids: Vec<Vec<i64>> = Vec::new();
    for mesh in &scene.meshes {
        cluster_ids.push(mesh.clusters.iter().map(|_| ids.take()).collect());
    }
    let pose_ids: Vec<i64> = scene.meshes.iter().map(|_| ids.take()).collect();
    let stack_ids: Vec<i64> = scene.clips.iter().map(|_| ids.take()).collect();
    let layer_ids: Vec<i64> = scene.clips.iter().map(|_| ids.take()).collect();
    let mut curvenode_ids: Vec<Vec<i64>> = Vec::new();
    let mut curve_ids: Vec<Vec<[i64; 3]>> = Vec::new();
    for clip in &scene.clips {
        curvenode_ids.push(clip.tracks.iter().map(|_| ids.take()).collect());
        curve_ids.push(
            clip.tracks
                .iter()
                .map(|_| [ids.take(), ids.take(), ids.take()])
                .collect(),
        );
    }
    let document_id = ids.take();
    let morph_count = morphs.map_or(0, |m| m.iter().map(Vec::len).sum());
    let morph_mesh_count = morphs.map_or(0, |m| m.iter().filter(|v| !v.is_empty()).count());
    // Existing reference byte profiles remain unchanged. The new shape
    // profile declares actual corresponding Skin and BindPose objects.
    let skin_mesh_count = if morphs.is_some() {
        scene
            .meshes
            .iter()
            .filter(|m| !m.clusters.is_empty())
            .count()
    } else {
        scene.meshes.len()
    };

    // ---- Definitions counts (mirror the reference: includes GlobalSettings). ----
    let total_clusters: usize = scene.meshes.iter().map(|m| m.clusters.len()).sum();
    let track_total: usize = scene.clips.iter().map(|c| c.tracks.len()).sum();
    let morph_track_total: usize = morph_curves.map_or(0, |m| m.iter().map(Vec::len).sum());
    let mut morph_channel_ids: Vec<Vec<i64>> = vec![vec![]; scene.meshes.len()];
    // Material objects = source materials + one default per mesh the source
    // carries no material for (M2M-035-R1-MATERIAL-INTEGRATION).
    let default_material_count = scene
        .meshes
        .iter()
        .filter(|m| m.materials.is_empty())
        .count();
    let material_count = scene.materials.len() + default_material_count;
    // Layered vs file textures (M2M-035-R1 layered preservation): the
    // Definitions Texture count excludes LayeredTexture composites, which
    // carry their own declared type (the oracle counts actual nodes).
    let layered_texture_count = scene.textures.iter().filter(|t| t.layered).count();
    let file_texture_count = scene.textures.len() - layered_texture_count;
    let count = scene.bones.len() * 2
        + scene.ancestors.len()
        + scene.meshes.len() * 2
        + skin_mesh_count
        + material_count
        + total_clusters
        + skin_mesh_count
        + scene.textures.len()
        + video_group_src_ids.len()
        + scene.clips.len() * 2
        + track_total
        + track_total * 3
        + morph_track_total * 2
        + morph_count * 2
        + morph_mesh_count
        + 1;

    let mut w = FbxWriter::new();

    // ---- FBXHeaderExtension ----
    w.node("FBXHeaderExtension", |n| {
        n.single_i32("FBXHeaderVersion", 1003);
        n.single_i32("FBXVersion", FBX_VERSION_7400 as i32);
        n.single_i32("EncryptionType", 0);
        n.node("CreationTimeStamp", |t| {
            t.single_i32("Version", 1000);
            t.single_i32("Year", 1970);
            t.single_i32("Month", 1);
            t.single_i32("Day", 1);
            t.single_i32("Hour", 0);
            t.single_i32("Minute", 0);
            t.single_i32("Second", 0);
            t.single_i32("Millisecond", 0);
        });
        n.single_str(
            "Creator",
            "Mesh2Motion Rust Fork Desktop (mesh2motion-rust-fork-desktop-fbx)",
        );
    });

    // ---- GlobalSettings (top-level, mirroring the reference layout) ----
    // Axis system + frame rate reproduced from the SOURCE file's metadata
    // (M2M-035-R1-FIXES item 6). fbx-rs applies its axis conversion from
    // these; a mismatch conjugates the animation values (observed: Rz(180°)
    // flip of quaternions). Unreadable metadata falls back to the reference
    // convention (all-positive axes, 24 fps) — callers surface the fallback
    // via `Scene::source_metadata == None`, never silently.
    let md = scene
        .source_metadata
        .clone()
        .unwrap_or_else(crate::SourceMetadata::reference_defaults);
    w.node("GlobalSettings", |n| {
        n.single_i32("Version", 1000);
        n.properties70(|p| {
            p.entry("UpAxis", "int", "Integer", "", P70Value::I32(md.up_axis));
            p.entry(
                "UpAxisSign",
                "int",
                "Integer",
                "",
                P70Value::I32(md.up_axis_sign),
            );
            p.entry(
                "FrontAxis",
                "int",
                "Integer",
                "",
                P70Value::I32(md.front_axis),
            );
            p.entry(
                "FrontAxisSign",
                "int",
                "Integer",
                "",
                P70Value::I32(md.front_axis_sign),
            );
            p.entry(
                "CoordAxis",
                "int",
                "Integer",
                "",
                P70Value::I32(md.coord_axis),
            );
            p.entry(
                "CoordAxisSign",
                "int",
                "Integer",
                "",
                P70Value::I32(md.coord_axis_sign),
            );
            // Frame rate. Blender's importer derives scene.render.fps from
            // TimeMode (enum; 11 -> 24 fps per FBX_FRAMERATES) with
            // CustomFrameRate as the explicit rate (import_fbx.py:3179).
            // Without these it defaults to 25 fps and the action frame
            // range comes out wrong. Values come from the source file.
            p.entry("TimeMode", "enum", "", "", P70Value::I32(md.time_mode));
            p.entry(
                "CustomFrameRate",
                "double",
                "Number",
                "",
                P70Value::F64(md.custom_frame_rate),
            );
            // Unit scale reproduced from the source file: fbx-rs (and the
            // app's parser ecosystem) derive geometry/animation unit scaling
            // from this. Writing the source's value keeps re-imports in the
            // same unit domain (round-trip stability).
            p.entry(
                "UnitScaleFactor",
                "double",
                "Number",
                "",
                P70Value::F64(md.unit_scale_factor),
            );
        });
    });

    // ---- Documents ----
    let active_clip = scene
        .clips
        .first()
        .map(|c| c.name.clone())
        .unwrap_or_default();
    w.node("Documents", |n| {
        n.single_i32("Count", 1);
        n.node("Document", |d| {
            trio(d, document_id, "Scene", "Scene");
            d.properties70(|p| {
                p.entry(
                    "ActiveAnimStackName",
                    "KString",
                    "",
                    "",
                    P70Value::Str(active_clip.clone()),
                );
            });
        });
    });

    // ---- References (empty) ----
    w.node("References", |_| {});

    // ---- Definitions ----
    w.node("Definitions", |n| {
        n.single_i32("Version", 100);
        n.single_i32("Count", count as i32);
        let types: [(&str, usize); 14] = [
            ("GlobalSettings", 1),
            ("NodeAttribute", scene.bones.len()),
            (
                "Model",
                scene.bones.len() + scene.ancestors.len() + scene.meshes.len(),
            ),
            ("Geometry", scene.meshes.len() + morph_count),
            ("Material", material_count),
            (
                "Deformer",
                skin_mesh_count + total_clusters + morph_count + morph_mesh_count,
            ),
            ("Pose", skin_mesh_count),
            ("Texture", file_texture_count),
            ("LayeredTexture", layered_texture_count),
            // Video count = ACTUAL emitted Video objects (one per distinct
            // source video id group), never scene.textures.len() (HAL
            // identity gate 3cb1596: declared count must equal emitted
            // nodes — the shared-Video source declares/emits 1, the
            // distinct-ID source 2).
            ("Video", video_group_src_ids.len()),
            ("AnimationStack", scene.clips.len()),
            ("AnimationLayer", scene.clips.len()),
            ("AnimationCurveNode", track_total + morph_track_total),
            ("AnimationCurve", track_total * 3 + morph_track_total),
        ];
        for (name, cnt) in types {
            n.node("ObjectType", |t| {
                t.str(name);
                t.single_i32("Count", cnt as i32);
                if name == "Texture" {
                    if let Some(raw) = authored_materials.and_then(|m| m.2.as_ref()) {
                        t.node("PropertyTemplate", |p| {
                            p.w.buf.extend_from_slice(&raw.label);
                            p.add(raw.label.len() as u64);
                            p.node("Properties70", |props| {
                                for (count, data) in &raw.entries {
                                    props.node("P", |entry| {
                                        entry.w.buf.extend_from_slice(data);
                                        entry.num_props += *count;
                                        entry.prop_len += data.len() as u64;
                                    });
                                }
                            });
                        });
                    }
                }
            });
        }
    });

    // ---- Objects ----
    w.node("Objects", |objects| {
        // Bone NodeAttributes + Models.
        for (i, bone) in scene.bones.iter().enumerate() {
            let attr_id = bone_attr_ids[i];
            let model_id = bone_model_ids[i];
            let attr_name = obj_name(&bone.name, "NodeAttribute");
            objects.node("NodeAttribute", |n| {
                trio(n, attr_id, &attr_name, "LimbNode");
                n.single_str("TypeFlags", "Skeleton");
                n.properties70(|p| {
                    p.entry("Size", "double", "Number", "", P70Value::F64(1.0));
                });
            });
            let (t, r, s) = decompose_fbx_matrix(&bone.to_parent);
            let model_name = obj_name(&bone.name, "Model");
            objects.node("Model", |n| {
                trio(n, model_id, &model_name, "LimbNode");
                model_fields(n, t, r, s);
            });
        }

        // Hierarchy connections (child → parent, mirroring the reference),
        // plus NodeAttribute → Model links (reference: OO(NodeAttribute,
        // Model) per bone — Blender's armature reader uses these).
        for (i, _bone) in scene.bones.iter().enumerate() {
            conns.push(Conn::OO(bone_attr_ids[i], bone_model_ids[i]));
        }
        // Non-bone ancestor models (armature objects / wrappers). Emitted so
        // bones keep their source-parent-relative locals AND animation curves
        // (M2M-035-R1-INDEPENDENT-BIND): the armature's world transform then
        // survives the round-trip instead of collapsing to the origin.
        for (ai, anc) in scene.ancestors.iter().enumerate() {
            let model_id = ancestor_model_ids[ai];
            let (t, r, s) = decompose_fbx_matrix(&anc.local);
            let model_name = obj_name(&anc.name, "Model");
            objects.node("Model", |n| {
                trio(n, model_id, &model_name, "Null");
                model_fields(n, t, r, s);
            });
            match anc.parent {
                Some(ExportParent::Bone(b)) => conns.push(Conn::OO(model_id, bone_model_ids[b])),
                Some(ExportParent::Ancestor(p)) => {
                    conns.push(Conn::OO(model_id, ancestor_model_ids[p]))
                }
                // Root/None: under the FBX root object (id 0), same convention
                // as parentless bones and meshes below.
                _ => conns.push(Conn::OO(model_id, 0)),
            }
        }
        // Bone hierarchy + root connections. Blender's importer builds the
        // hierarchy exclusively from connections and keys its virtual root
        // helper by id 0 (the reference exporter emits OO(root_node, 0) the
        // same way); without these the skeleton stays orphaned and no objects
        // are created on import.
        for (i, bone) in scene.bones.iter().enumerate() {
            match bone.parent {
                Some(ExportParent::Bone(p)) => {
                    conns.push(Conn::OO(bone_model_ids[i], bone_model_ids[p]))
                }
                Some(ExportParent::Ancestor(p)) => {
                    conns.push(Conn::OO(bone_model_ids[i], ancestor_model_ids[p]))
                }
                Some(ExportParent::Root) | None => conns.push(Conn::OO(bone_model_ids[i], 0)),
            }
        }

        // Mesh models + geometry + skins + clusters + bind poses.
        for (mi, mesh) in scene.meshes.iter().enumerate() {
            let model_id = mesh_model_ids[mi];
            let geo_id = geometry_ids[mi];
            let (t, r, s) = decompose_fbx_matrix(&mesh.node_transform);
            // De-indexed corners + FBX polygon index convention (~last).
            let mut corners: Vec<f32> = Vec::with_capacity(mesh.corners.len() * 3);
            let mut tri_indices: Vec<i32> = Vec::with_capacity(mesh.corners.len());
            for (t_idx, tri) in mesh.corners.chunks(3).enumerate() {
                for v in tri {
                    corners.extend_from_slice(v);
                }
                let base = t_idx * 3;
                tri_indices.push(base as i32);
                tri_indices.push((base + 1) as i32);
                tri_indices.push(-((base + 2) as i32) - 1);
            }
            let normals: Vec<f32> = mesh.corner_normals.iter().flatten().copied().collect();
            let has_normals = !normals.is_empty();
            let has_uvs = !mesh.uv_sets.is_empty();
            // Corner count (= normals/3 = uvs/2) — the length of the
            // IndexToDirect identity index arrays below.
            let corner_count = mesh.corners.len();
            let identity_idx: Vec<i32> = (0..corner_count as i32).collect();
            let mesh_name = mesh.name.clone();
            let mesh_model_name = obj_name(&mesh_name, "Model");
            let geo_name = obj_name(&mesh_name, "Geometry");
            objects.node("Model", |n| {
                trio(n, model_id, &mesh_model_name, "Mesh");
                model_fields(n, t, r, s);
            });
            // Geometry is a DIRECT child of Objects (flat, like the
            // reference exporter and required by fbx-rs's object lookup),
            // linked to the mesh model via an OO connection below
            // (reference direction: OO(geometry, model)).
            //
            // Layer-element structure mirrors the reference byte-for-byte:
            // every LayerElement* carries Version + Name children (Blender's
            // importer asserts on the missing Name), and normals/UVs use
            // ByPolygonVertex + IndexToDirect with an identity index array
            // (the de-indexed corner form needs no real remapping).
            objects.node("Geometry", |g| {
                trio(g, geo_id, &geo_name, "Mesh");
                g.single_i32("GeometryVersion", 124);
                g.single_arr_f32("Vertices", &corners);
                g.single_arr_i32("PolygonVertexIndex", &tri_indices);
                g.single_arr_i32("Edges", &[]);
                if has_normals {
                    g.node("LayerElementNormal", |ln| {
                        ln.i32(0);
                        ln.single_i32("Version", 101);
                        ln.single_str("Name", "");
                        ln.single_str("MappingInformationType", "ByPolygonVertex");
                        ln.single_str("ReferenceInformationType", "IndexToDirect");
                        ln.single_arr_f32("Normals", &normals);
                        ln.single_arr_i32("NormalsIndex", &identity_idx);
                    });
                }
                if has_uvs {
                    // One LayerElementUV per UV set (M2M-035-R1 multi-UV),
                    // in source layer order — the first set is the default
                    // sampling layer; a texture's `uv_set` binds by name.
                    // The leading i32 direct property is the layer's index
                    // (Blender writes 0, 1, 2, ... — the oracle compares it).
                    for (uv_index, uv_set) in mesh.uv_sets.iter().enumerate() {
                        let uv_flat: Vec<f32> = uv_set.uvs.iter().flatten().copied().collect();
                        let name_ref = if uv_set.name.is_empty() {
                            "UVMap"
                        } else {
                            uv_set.name.as_str()
                        };
                        g.node("LayerElementUV", |ln| {
                            ln.i32(uv_index as i32);
                            ln.single_i32("Version", 101);
                            ln.single_str("Name", name_ref);
                            ln.single_str("MappingInformationType", "ByPolygonVertex");
                            ln.single_str("ReferenceInformationType", "IndexToDirect");
                            ln.single_arr_f32("UV", &uv_flat);
                            ln.single_arr_i32("UVIndex", &identity_idx);
                        });
                    }
                }
                if let Some(frame) = &mesh.tangent_frame {
                    for (layer, values) in [
                        ("LayerElementTangent", &frame.tangents),
                        ("LayerElementBinormal", &frame.binormals),
                    ] {
                        let flat = values.iter().flatten().copied().collect::<Vec<_>>();
                        g.node(layer, |ln| {
                            ln.i32(0);
                            ln.single_i32("Version", 101);
                            ln.single_str("Name", &frame.uv_name);
                            ln.single_str("MappingInformationType", "ByPolygonVertex");
                            ln.single_str("ReferenceInformationType", "Direct");
                            ln.single_arr_f64(
                                if layer == "LayerElementTangent" {
                                    "Tangents"
                                } else {
                                    "Binormals"
                                },
                                &flat,
                            );
                        });
                    }
                }
                if let Some(colors) = &mesh.color_set {
                    let flat = colors.colors.iter().flatten().copied().collect::<Vec<_>>();
                    g.node("LayerElementColor", |ln| {
                        ln.i32(0);
                        ln.single_i32("Version", 101);
                        ln.single_str("Name", &colors.name);
                        ln.single_str("MappingInformationType", "ByPolygonVertex");
                        ln.single_str("ReferenceInformationType", "IndexToDirect");
                        ln.single_arr_f64("Colors", &flat);
                        ln.single_arr_i32("ColorIndex", &identity_idx);
                    });
                }
                g.node("LayerElementMaterial", |ln| {
                    ln.i32(0);
                    ln.single_i32("Version", 101);
                    ln.single_str("Name", "");
                    if mesh.materials.len() > 1 && !mesh.face_material.is_empty() {
                        // Multi-material (M2M-035-R1-MATERIAL-INTEGRATION):
                        // per-face assignment — Blender's ByPolygon form. The
                        // material index addresses the mesh's connected
                        // material list (slot order; the OO(material, model)
                        // edges define it).
                        ln.single_str("MappingInformationType", "ByPolygon");
                        ln.single_str("ReferenceInformationType", "IndexToDirect");
                        let mats: Vec<i32> = mesh.face_material.iter().map(|&v| v as i32).collect();
                        ln.single_arr_i32("Materials", &mats);
                    } else {
                        ln.single_str("MappingInformationType", "AllSame");
                        ln.single_str("ReferenceInformationType", "IndexToDirect");
                        ln.single_arr_i32("Materials", &[0]);
                    }
                });
                // Layer node (reference structure: Version + one empty
                // LayerElement placeholder per layer element).
                g.node("Layer", |ln| {
                    ln.i32(0);
                    ln.single_i32("Version", 100);
                    ln.node("LayerElement", |_| {});
                    ln.node("LayerElement", |_| {});
                    ln.node("LayerElement", |_| {});
                    if mesh.tangent_frame.is_some() {
                        for layer in [
                            "LayerElementUV",
                            "LayerElementTangent",
                            "LayerElementBinormal",
                        ] {
                            ln.node("LayerElement", |le| {
                                le.single_str("Type", layer);
                                le.single_i32("TypedIndex", 0);
                            });
                        }
                    }
                    if mesh.color_set.is_some() {
                        ln.node("LayerElement", |le| {
                            le.single_str("Type", "LayerElementColor");
                            le.single_i32("TypedIndex", 0);
                        });
                    }
                });
            });
            // The authored Blender profile establishes Shape→Channel→BlendShape→Geometry
            // OO edges and raw relative sparse positions/normals. FullWeights
            // contains one 100% entry per target shape; Blender's legacy vendor
            // exception repeats it per sparse row, but our native writer is not Blender.
            if let Some(targets) = morphs.map(|m| &m[mi]).filter(|t| !t.is_empty()) {
                let deformation = ids.take();
                objects.node("Deformer", |n| {
                    trio(
                        n,
                        deformation,
                        &obj_name(&mesh_name, "Deformer"),
                        "BlendShape",
                    );
                    n.single_i32("Version", 100);
                });
                conns.push(Conn::OO(deformation, geo_id));
                for target in targets {
                    let channel = ids.take();
                    let shape = ids.take();
                    morph_channel_ids[mi].push(channel);
                    let mut indices = Vec::new();
                    let mut positions = Vec::new();
                    let mut normals = Vec::new();
                    for (i, &p) in target.position_deltas.iter().enumerate() {
                        let v = target.normal_deltas.as_ref().map(|n| n[i]);
                        if p != [0.; 3] || v.is_some_and(|n| n != [0.; 3]) {
                            indices.push(i as i32);
                            positions.extend(p);
                            if let Some(v) = v {
                                normals.extend(v);
                            }
                        }
                    }
                    // A zero shape still has an authored channel; one exact
                    // zero row represents its no-op rather than dropping it.
                    if indices.is_empty() {
                        indices.push(0);
                        positions.extend([0.; 3]);
                        if target.normal_deltas.is_some() {
                            normals.extend([0.; 3]);
                        }
                    }
                    objects.node("Geometry", |g| {
                        trio(g, shape, &obj_name(&target.name, "Geometry"), "Shape");
                        g.properties70(|_| {});
                        g.single_i32("Version", 100);
                        g.single_arr_i32("Indexes", &indices);
                        g.single_arr_f64("Vertices", &positions);
                        if target.normal_deltas.is_some() {
                            g.single_arr_f64("Normals", &normals);
                        }
                    });
                    objects.node("Deformer", |n| {
                        trio(
                            n,
                            channel,
                            &obj_name(&target.name, "SubDeformer"),
                            "BlendShapeChannel",
                        );
                        n.single_i32("Version", 100);
                        n.single_f64("DeformPercent", target.default_weight * 100.);
                        n.single_arr_f64("FullWeights", &[100.]);
                    });
                    conns.push(Conn::OO(channel, deformation));
                    conns.push(Conn::OO(shape, channel));
                }
            }
            conns.push(Conn::OO(geo_id, model_id));
            // Preserve explicit parent evidence for edited scene snapshots.
            // Legacy source loader uses None (the existing root contract).
            let parent = match mesh.parent {
                Some(ExportParent::Bone(i)) => bone_model_ids[i],
                Some(ExportParent::Ancestor(i)) => ancestor_model_ids[i],
                Some(ExportParent::Root) | None => 0,
            };
            conns.push(Conn::OO(model_id, parent));

            // Material links (M2M-035-R1-MATERIAL-INTEGRATION): every source
            // slot gets its OO(material, model) edge — the material objects
            // themselves are emitted globally below (once per source
            // material); meshes the source carries no material for keep the
            // proven default Phong material.
            if mesh.materials.is_empty() {
                let mat_id = material_ids[mi];
                let mat_name = obj_name(&mesh_name, "Material");
                objects.node("Material", |n| {
                    trio(n, mat_id, &mat_name, "");
                    n.single_i32("Version", 102);
                    n.single_str("ShadingModel", "Phong");
                    n.single_i32("MultiLayer", 0);
                    n.properties70(|p| {
                        p.entry(
                            "ShadingModel",
                            "KString",
                            "",
                            "",
                            P70Value::Str("Phong".into()),
                        );
                        material_p70(p, None);
                    });
                });
                conns.push(Conn::OO(mat_id, model_id));
            }
            for &mat in &mesh.materials {
                conns.push(Conn::OO(source_material_ids[mat], model_id));
            }

            if !mesh.clusters.is_empty() {
                // Skin deformer + clusters. The skin attaches to the GEOMETRY
                // object (reference convention: OO(skin, geometry)), clusters
                // attach to the skin and to their bone's model node.
                let skin_id = skin_ids[mi];
                let skin_name = obj_name(&mesh_name, "Deformer");
                let nonordinary_skin = nonordinary.map(|rows| &rows[mi]);
                objects.node("Deformer", |n| {
                    trio(n, skin_id, &skin_name, "Skin");
                    n.single_i32("Version", 100);
                    if let Some(skin) = nonordinary_skin {
                        n.single_str("SkinningType", skin.kind.declarations().0);
                        if let NonordinarySkinKind::Blend { corner_dq_weights } = &skin.kind {
                            let indexes = (0..mesh.corners.len() as i32).collect::<Vec<_>>();
                            n.single_arr_i32("Indexes", &indexes);
                            n.single_arr_f64("BlendWeights", corner_dq_weights);
                        }
                    }
                    n.node("UserData", |u| {
                        u.str("");
                        u.str("");
                    });
                });
                conns.push(Conn::OO(skin_id, geo_id));
                for (ci, cluster) in mesh.clusters.iter().enumerate() {
                    let cluster_id = cluster_ids[mi][ci];
                    let bone_name = scene.bones[cluster.bone].name.clone();
                    // Cluster class suffix is SubDeformer (FBX SDK convention).
                    let cluster_name = obj_name(&bone_name, "SubDeformer");
                    objects.node("Deformer", |n| {
                        trio(n, cluster_id, &cluster_name, "Cluster");
                        n.single_i32("Version", 100);
                        n.node("UserData", |u| {
                            u.str("");
                            u.str("");
                        });
                        let ints: Vec<i32> = cluster.indices.iter().map(|&v| v as i32).collect();
                        n.single_arr_i32("Indexes", &ints);
                        if let Some(skin) = nonordinary_skin {
                            n.single_str("Mode", skin.kind.declarations().1);
                            n.single_arr_f64("Weights", &skin.weights[ci]);
                        } else {
                            n.single_arr_f32("Weights", &cluster.weights);
                        }
                        // Transform: the cluster's geometry-to-bone bind matrix
                        // (B_bind^-1 * M_bind) — at rest, B_bind * Transform
                        // recovers the mesh bind transform for every influencing
                        // joint (invariant enforced in from_loader_scene;
                        // M2M-035-R1-INDEPENDENT-BIND). Without it, blended
                        // deformation across joints is wrong even when every
                        // single-weight case looks right.
                        n.single_arr_f64("Transform", &cluster.transform);
                        // TransformLink: the bone's world matrix at bind time
                        // (B_bind; FBX row-major a[16], translation at 12..14) —
                        // the app's FBX parser REQUIRES this on every cluster (it
                        // computes bone inverses from it and throws otherwise);
                        // ufbx/Blender read it as the cluster link matrix.
                        // Mirrors the reference exporter (app-parser parity).
                        n.single_arr_f64("TransformLink", &cluster.transform_link);
                        // Raw source values are already in the original file's
                        // axis/unit frame; never apply converted-unit restoration
                        // or manufacture an absent associate matrix.
                        if let Some(associate) = &cluster.transform_associate_model {
                            n.single_arr_f64("TransformAssociateModel", &associate.values);
                        } else if let Some(m) = &cluster.edited_armature_bind {
                            n.single_arr_f64("TransformAssociateModel", m);
                        }
                    });
                    conns.push(Conn::OO(cluster_id, skin_id));
                    // Bone → cluster (reference direction: the bone model is the
                    // source; fbx-rs resolves the cluster's bone via incoming
                    // connections, so the reverse would drop the cluster).
                    conns.push(Conn::OO(bone_model_ids[cluster.bone], cluster_id));
                }

                // Bind pose (one per mesh, mirroring the reference).
                let pose_id = pose_ids[mi];
                let pose_name = obj_name(&mesh_name, "Pose");
                let pose_nodes: Vec<(i64, [f64; 16])> = scene
                    .bones
                    .iter()
                    .enumerate()
                    .map(|(bi, _)| (bone_model_ids[bi], scene.bones[bi].to_world))
                    .collect();
                objects.node("Pose", |n| {
                    trio(n, pose_id, &pose_name, "BindPose");
                    n.single_str("Type", "BindPose");
                    n.single_i32("Version", 100);
                    n.single_i32("NbPoseNodes", pose_nodes.len() as i32);
                    for (node_id, mat) in &pose_nodes {
                        n.node("PoseNode", |p| {
                            p.single_i64("Node", *node_id);
                            p.single_arr_f64("Matrix", mat);
                        });
                    }
                });
                conns.push(Conn::OO(pose_id, model_id));
            }
        }

        // Source material objects (M2M-035-R1-MATERIAL-INTEGRATION): one per
        // source material — name, shading model and map values (the proven
        // property shape, filled from the source maps) — plus the
        // texture-attachment OP connections (reference direction: texture ->
        // material, property = the source's byte-exact material_prop). The
        // mesh-side OO(material, model) edges were emitted with the meshes.
        for (si, mat) in scene.materials.iter().enumerate() {
            let mat_id = source_material_ids[si];
            let mat_name = obj_name(&mat.name, "Material");
            let shading = mat.shading_model.clone();
            let maps = mat.maps.clone();
            objects.node("Material", |n| {
                if let Some(raw) = authored_materials
                    .and_then(|m| m.lookup(b"Material", &mat.name, m.material_id(si)))
                {
                    emit_authored_resource(n, mat_id, raw);
                    return;
                }
                trio(n, mat_id, &mat_name, "");
                n.single_i32("Version", 102);
                n.single_str("ShadingModel", &shading);
                n.single_i32("MultiLayer", 0);
                n.properties70(|p| {
                    p.entry(
                        "ShadingModel",
                        "KString",
                        "",
                        "",
                        P70Value::Str(shading.clone()),
                    );
                    material_p70(p, Some(&maps));
                });
            });
            for at in &mat.textures {
                conns.push(Conn::OP(
                    texture_ids[at.texture],
                    mat_id,
                    at.material_prop.clone(),
                ));
            }
        }

        // Textures + videos (M2M-035-R1-MATERIAL-INTEGRATION + extended
        // texture scene): one Texture node per source texture; ONE Video node
        // per unique (video name, file reference, embedded payload) group —
        // textures sharing a reference+payload share a single stable Video
        // identity (the baseline duplicated the shared Video). Embedded image
        // bytes are preserved verbatim as the `'R'` raw `Content` property
        // (exactly the form Blender writes for embed_textures exports and the
        // app's BinaryParser reads back); file references survive as written.
        // Connection OO(video, texture) — the app's loadTexture resolves a
        // texture's image through its children (the video), identical to the
        // Blender reference file's graph.
        for (gi, &fi) in video_group_first.iter().enumerate() {
            let vid_id = video_ids[gi];
            let src = &scene.textures[fi];
            let video_name = src
                .video_name
                .clone()
                .unwrap_or_else(|| derive_video_name(src));
            let vid_full_name = obj_name(&video_name, "Video");
            // The Video record's OWN reference metadata (HAL video-link
            // gate): the source Video's Filename/RelativeFilename win over
            // per-Texture aliases; the texture's own reference is only a
            // documented fallback for sources whose Video node carries no
            // metadata (never the other way around).
            let gfile = src
                .video_filename
                .clone()
                .unwrap_or_else(|| src.filename.clone());
            let grel = src
                .video_relative_filename
                .clone()
                .unwrap_or_else(|| src.relative_filename.clone());
            let gcontent = src.content.clone();
            objects.node("Video", |n| {
                if let Some(raw) =
                    authored_materials.and_then(|m| m.lookup(b"Video", &video_name, src.video_id))
                {
                    emit_authored_resource(n, vid_id, raw);
                    return;
                }
                trio(n, vid_id, &vid_full_name, "Clip");
                n.single_str("Type", "Clip");
                n.properties70(|p| {
                    p.entry("Path", "KString", "Url", "", P70Value::Str(gfile.clone()));
                });
                n.single_i32("UseMipMap", 0);
                n.single_str("Filename", &gfile);
                n.single_str("RelativeFilename", &grel);
                if !gcontent.is_empty() {
                    n.single_raw("Content", &gcontent);
                }
            });
        }
        for (ti, tex) in scene.textures.iter().enumerate() {
            let tex_id = texture_ids[ti];
            if tex.layered {
                // LayeredTexture (M2M-035-R1 layered preservation): a
                // composite node — OO edges to the underlying textures in
                // source child order + BlendModes / Alphas arrays, preserved
                // verbatim. The material binds it via the same OP edge as a
                // file texture (target-agnostic, emitted with the materials).
                // Exact raw preservation (HAL raw-array gate): BlendModes/
                // Alphas are written VERBATIM from the authoritative raw
                // arrays (validate_scene enforced presence, bounds and
                // typed consistency); the typed layers carry child
                // structure/order only — fbx-rs coercion never reaches the
                // output.
                let modes: Vec<i32> = tex.layered_raw_modes.clone().unwrap_or_default();
                let alphas: Vec<f64> = tex.layered_raw_alphas.clone().unwrap_or_default();
                let lt_full_name = obj_name(&tex.name, "LayeredTexture");
                objects.node("LayeredTexture", |n| {
                    if let Some(raw) = authored_materials
                        .and_then(|m| m.lookup(b"LayeredTexture", &tex.name, m.texture_id(ti)))
                    {
                        emit_authored_resource(n, tex_id, raw);
                        return;
                    }
                    trio(n, tex_id, &lt_full_name, "LayeredTexture");
                    n.single_arr_i32("BlendModes", &modes);
                    n.single_arr_f64("Alphas", &alphas);
                });
                for l in &tex.layered_layers {
                    conns.push(Conn::OO(texture_ids[l.texture], tex_id));
                }
                continue;
            }
            let gi = video_group_of[ti];
            let vid_id = video_ids[gi];
            let gsrc = &scene.textures[video_group_first[gi]];
            let gvideo_name = gsrc
                .video_name
                .clone()
                .unwrap_or_else(|| derive_video_name(gsrc));
            let vid_full_name = obj_name(&gvideo_name, "Video");
            let tex_full_name = obj_name(&tex.name, "Texture");
            let filename = tex.filename.clone();
            let relative = tex.relative_filename.clone();
            objects.node("Texture", |n| {
                if let Some(raw) = authored_materials
                    .and_then(|m| m.lookup(b"Texture", &tex.name, m.texture_id(ti)))
                {
                    emit_authored_resource(n, tex_id, raw);
                    return;
                }
                trio(n, tex_id, &tex_full_name, "");
                n.single_str("Type", "TextureVideoClip");
                n.single_i32("Version", 202);
                n.single_str("TextureName", &tex_full_name);
                n.single_str("Media", &vid_full_name);
                n.single_str("FileName", &filename);
                n.single_str("RelativeFilename", &relative);
                n.properties70(|p| {
                    p.entry("UseMaterial", "bool", "", "", P70Value::I32(1));
                    // fbx-rs reads these P70 properties and the active app
                    // FBX parser uses the enum values for texture sampling.
                    p.entry(
                        "WrapModeU",
                        "enum",
                        "",
                        "",
                        P70Value::I32(tex.wrap[0] as i32),
                    );
                    p.entry(
                        "WrapModeV",
                        "enum",
                        "",
                        "",
                        P70Value::I32(tex.wrap[1] as i32),
                    );
                    if !tex.uv_set.is_empty() {
                        p.entry(
                            "UVSet",
                            "KString",
                            "",
                            "",
                            P70Value::Str(tex.uv_set.clone()),
                        );
                    }
                    // Sampler Mapping written back VERBATIM (M2M-035-R1
                    // extended texture scene): the raw FBX values are
                    // authoritative — Blender's negated-rotation/reciprocal-
                    // scaling is an import convention, never an export
                    // transform (HAL: "preserve exact supported transform
                    // convention, not arbitrary inverse conversion").
                    if let Some(m) = &tex.mapping {
                        if let Some(t) = m.translation {
                            p.entry("Translation", "Vector3D", "Vector", "", P70Value::Vec3(t));
                        }
                        if let Some(r) = m.rotation {
                            p.entry("Rotation", "Vector3D", "Vector", "", P70Value::Vec3(r));
                        }
                        if let Some(s) = m.scaling {
                            p.entry("Scaling", "Vector3D", "Vector", "", P70Value::Vec3(s));
                        }
                    }
                });
            });
            conns.push(Conn::OO(vid_id, tex_id));
        }

        // Animation: one stack + layer per clip.
        for (ci, clip) in scene.clips.iter().enumerate() {
            let stack_id = stack_ids[ci];
            let layer_id = layer_ids[ci];
            let stop = prepared.map_or_else(|| seconds_to_ktime(clip.duration_s), |p| p[ci].stop);
            let clip_name = clip.name.clone();
            let stack_name = obj_name(&clip_name, "AnimStack");
            let layer_name = obj_name(&clip_name, "AnimLayer");
            objects.node("AnimationStack", |n| {
                trio(n, stack_id, &stack_name, "");
                n.properties70(|p| {
                    p.entry("LocalStart", "KTime", "Time", "", P70Value::I64(0));
                    p.entry("LocalStop", "KTime", "Time", "", P70Value::I64(stop));
                    p.entry("ReferenceStart", "KTime", "Time", "", P70Value::I64(0));
                    p.entry("ReferenceStop", "KTime", "Time", "", P70Value::I64(stop));
                });
            });
            objects.node("AnimationLayer", |n| {
                trio(n, layer_id, &layer_name, "");
            });
            conns.push(Conn::OO(layer_id, stack_id));

            // Curve nodes + curves per track.
            for (ti, track) in clip.tracks.iter().enumerate() {
                let cn_id = curvenode_ids[ci][ti];
                let curves = curve_ids[ci][ti];
                let attr = match track.property {
                    TrackProperty::Quaternion => "R",
                    TrackProperty::Position => "T",
                    TrackProperty::Scale => "S",
                };
                let prop_conn = match track.property {
                    TrackProperty::Quaternion => "Lcl Rotation",
                    TrackProperty::Position => "Lcl Translation",
                    TrackProperty::Scale => "Lcl Scaling",
                }
                .to_string();
                let prepared_rows = prepared.map(|p| &p[ci].tracks[ti]);
                let comps = if let Some(rows) = prepared_rows {
                    rows.axes
                        .iter()
                        .map(|axis| axis.iter().map(|v| f64::from(*v)).collect::<Vec<_>>())
                        .collect::<Vec<_>>()
                } else {
                    let dim = track.property.dim();
                    // Component values per key (quaternion keys → euler degrees).
                    let mut comps: Vec<Vec<f64>> = vec![Vec::new(), Vec::new(), Vec::new()];
                    for ki in 0..track.times.len() {
                        let slice = &track.values[ki * dim..ki * dim + dim];
                        let euler = if dim == 4 {
                            let mut q = [0.0f64; 4];
                            q[..4].copy_from_slice(slice);
                            quaternion_to_euler_deg(q)
                        } else {
                            let mut e = [0.0; 3];
                            e[..dim].copy_from_slice(&slice[..dim]);
                            e
                        };
                        for c in 0..3 {
                            comps[c].push(euler[c]);
                        }
                    }
                    comps
                };
                let init = [
                    comps[0].first().copied().unwrap_or(0.0),
                    comps[1].first().copied().unwrap_or(0.0),
                    comps[2].first().copied().unwrap_or(0.0),
                ];
                let init0 = init[0];
                let init1 = init[1];
                let init2 = init[2];
                let cn_name = obj_name(attr, "AnimCurveNode");
                objects.node("AnimationCurveNode", |n| {
                    trio(n, cn_id, &cn_name, "");
                    n.properties70(|p| {
                        p.entry("d|X", "Number", "", "A", P70Value::F64(init0));
                        p.entry("d|Y", "Number", "", "A", P70Value::F64(init1));
                        p.entry("d|Z", "Number", "", "A", P70Value::F64(init2));
                    });
                });
                let model = match track.target {
                    ExportTrackTarget::Bone(i) => bone_model_ids[i],
                    ExportTrackTarget::Ancestor(i) => ancestor_model_ids[i],
                };
                conns.push(Conn::OP(cn_id, model, prop_conn));
                // Curve node belongs to the clip's layer (reference
                // direction: OO(curvenode, layer)).
                conns.push(Conn::OO(cn_id, layer_id));

                let times_k: Vec<i64> = prepared_rows.map_or_else(
                    || track.times.iter().map(|&t| seconds_to_ktime(t)).collect(),
                    |rows| rows.ticks.clone(),
                );
                for (c, curve_id) in curves.iter().enumerate() {
                    let comp_name = ["d|X", "d|Y", "d|Z"][c].to_string();
                    let comp_vals: Vec<f32> = comps[c].iter().map(|&v| v as f32).collect();
                    let default_val = init[c];
                    let key_count = times_k.len() as i32;
                    objects.node("AnimationCurve", |n| {
                        trio(n, *curve_id, "\x00\x01AnimCurve", "");
                        n.single_f64("Default", default_val);
                        n.single_i32("KeyVer", 4008);
                        n.single_arr_i64("KeyTime", &times_k);
                        n.single_arr_f32("KeyValueFloat", &comp_vals);
                        // Compact run-length tangent representation, mirroring
                        // the reference exporter byte-for-byte: one flag for
                        // the whole curve, one 4-float data run, refcount =
                        // key count. fbx-rs's preflight requires all five
                        // arrays (counts: N==N, 1==1, 1*4==4).
                        // Constant-previous is FBX bit 2; 0x100 (constant-next)
                        // deliberately remains clear. Legacy linear source
                        // curves keep their original flag value unchanged.
                        n.single_arr_i32(
                            "KeyAttrFlags",
                            &[if prepared_rows.is_some_and(|r| r.step) {
                                2
                            } else {
                                24836
                            }],
                        );
                        #[allow(clippy::excessive_precision)]
                        n.single_arr_f32(
                            "KeyAttrDataFloat",
                            &[0.0, 0.0, 9.419963346924634e-30, 0.0],
                        );
                        n.single_arr_i32("KeyAttrRefCount", &[key_count]);
                    });
                    conns.push(Conn::OP(*curve_id, cn_id, comp_name));
                }
            }
            if let Some(tracks) = morph_curves.map(|c| &c[ci]) {
                for track in tracks {
                    let cn_id = ids.take();
                    let curve_id = ids.take();
                    let target = morph_channel_ids[track.mesh][track.slot];
                    let initial = f64::from(track.percents[0]);
                    objects.node("AnimationCurveNode", |n| {
                        trio(n, cn_id, &obj_name("DeformPercent", "AnimCurveNode"), "");
                        n.properties70(|p| {
                            p.entry("d|DeformPercent", "Number", "", "A", P70Value::F64(initial))
                        });
                    });
                    conns.push(Conn::OP(cn_id, target, "DeformPercent".into()));
                    conns.push(Conn::OO(cn_id, layer_id));
                    objects.node("AnimationCurve", |n| {
                        trio(n, curve_id, "\x00\x01AnimCurve", "");
                        n.single_f64("Default", initial);
                        n.single_i32("KeyVer", 4008);
                        n.single_arr_i64("KeyTime", &track.ticks);
                        n.single_arr_f32("KeyValueFloat", &track.percents);
                        n.single_arr_i32("KeyAttrFlags", &[if track.step { 2 } else { 24836 }]);
                        #[allow(clippy::excessive_precision)]
                        n.single_arr_f32("KeyAttrDataFloat", &[0., 0., 9.419963346924634e-30, 0.]);
                        n.single_arr_i32("KeyAttrRefCount", &[track.ticks.len() as i32]);
                    });
                    conns.push(Conn::OP(curve_id, cn_id, "d|DeformPercent".into()));
                }
            }
        }
    });

    // ---- Connections ----
    w.node("Connections", |n| {
        for conn in &conns {
            match conn {
                Conn::OO(from, to) => {
                    n.node("C", |c| {
                        c.str("OO");
                        c.i64(*from);
                        c.i64(*to);
                    });
                }
                Conn::OP(src, dst, prop) => {
                    let prop = prop.clone();
                    n.node("C", |c| {
                        c.str("OP");
                        c.i64(*src);
                        c.i64(*dst);
                        c.str(&prop);
                    });
                }
            }
        }
    });

    // ---- Takes ----
    w.node("Takes", |n| {
        n.single_str("Current", "");
    });

    // Top-level null terminator: closes the root child list (the reference
    // file ends with this, then a 165-byte SDK footer that no reader in this
    // pipeline consumes — fbx-rs and the app parser stop at the null).
    w.finish_null();

    let encoded = w.finish();
    if let Some(authored) = authored_materials {
        authored.verify_emitted(
            scene,
            &encoded,
            &source_material_ids,
            &texture_ids,
            &video_group_src_ids,
            &video_ids,
        )?;
    }
    Ok(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_node_record_byte_layout() {
        let mut w = FbxWriter::new();
        w.node("Test", |n| {
            n.i32(42);
        });
        let bytes = w.finish();
        assert_eq!(&bytes[..23], b"Kaydara FBX Binary  \x00\x1a\x00");
        assert_eq!(u32::from_le_bytes(bytes[23..27].try_into().unwrap()), 7400);
        let end = u32::from_le_bytes(bytes[27..31].try_into().unwrap());
        let num_props = u32::from_le_bytes(bytes[31..35].try_into().unwrap());
        let prop_len = u32::from_le_bytes(bytes[35..39].try_into().unwrap());
        assert_eq!(num_props, 1);
        assert_eq!(prop_len, 5);
        assert_eq!(bytes[39], 4);
        assert_eq!(&bytes[40..44], b"Test");
        assert_eq!(bytes[44], b'I');
        assert_eq!(i32::from_le_bytes(bytes[45..49].try_into().unwrap()), 42);
        assert_eq!(end as usize, 49);
        assert_eq!(bytes.len(), 49);
    }

    #[test]
    fn single_property_child_nodes_are_hoistable_shape() {
        // A single-property child node must have numProperties=1 and its
        // endOffset immediately after the property (the app parser's
        // singleProperty rule).
        let mut w = FbxWriter::new();
        w.node("Outer", |n| {
            n.single_i32("Version", 232);
        });
        let bytes = w.finish();
        // Outer header at 27; child 'Version' starts after it.
        let outer_end = u32::from_le_bytes(bytes[27..31].try_into().unwrap());
        assert_eq!(outer_end as usize, bytes.len());
        // Child record: find nameLen=7 'Version'.
        let vpos = bytes
            .windows(4)
            .position(|win| win == [7u8, b'V', b'e', b'r'])
            .expect("Version name");
        let num_props = u32::from_le_bytes(bytes[vpos - 8..vpos - 4].try_into().unwrap());
        assert_eq!(num_props, 1);
    }

    #[test]
    fn raw_property_byte_layout() {
        // 'R' raw property: [u8 'R'][u32 len][bytes] — the embedded-image
        // (Video Content) form Blender writes and the app's BinaryParser
        // reads (M2M-035-R1-MATERIAL-INTEGRATION).
        let mut w = FbxWriter::new();
        w.node("Video", |n| {
            n.single_raw("Content", &[1, 2, 3, 4]);
        });
        let bytes = w.finish();
        let needle: &[u8] = &[b'R', 4, 0, 0, 0, 1, 2, 3, 4];
        assert!(
            bytes.windows(needle.len()).any(|win| win == needle),
            "'R' property layout not found"
        );
    }

    #[test]
    fn ktime_conversion() {
        assert_eq!(seconds_to_ktime(0.0), 0);
        assert_eq!(seconds_to_ktime(1.0), 46_186_158_000);
        // Reference: 4.9 s -> 226,312,174,200 (TS exporter output).
        assert_eq!(seconds_to_ktime(4.9), 226_312_174_200);
    }

    #[test]
    fn quaternion_to_euler_identity() {
        let e = quaternion_to_euler_deg([0.0, 0.0, 0.0, 1.0]);
        assert!(e.iter().all(|v| v.abs() < 1e-9), "identity -> {e:?}");
    }

    #[test]
    fn quaternion_to_euler_roundtrip_zyx() {
        let (rx, ry, rz) = (30.0f64.to_radians(), 45.0, -60.0);
        let q = euler_deg_to_quat([rx, ry, rz]);
        let back = quaternion_to_euler_deg(q);
        for (a, b) in [(rx, back[0]), (ry, back[1]), (rz, back[2])] {
            assert!(
                (a - b).abs() < 1e-6,
                "roundtrip mismatch: {a} vs {b} (full {back:?})"
            );
        }
    }

    /// Test-side inverse: quaternion from euler degrees in the FBX order-0
    /// convention (R = Rz·Ry·Rx, column-vector).
    fn euler_deg_to_quat(e: [f64; 3]) -> [f64; 4] {
        let (rx, ry, rz) = (e[0].to_radians(), e[1].to_radians(), e[2].to_radians());
        let (cx, sx) = (rx.cos(), rx.sin());
        let (cy, sy) = (ry.cos(), ry.sin());
        let (cz, sz) = (rz.cos(), rz.sin());
        let m00 = cz * cy;
        let m01 = cz * sy * sx - sz * cx;
        let m02 = cz * sy * cx + sz * sx;
        let m10 = sz * cy;
        let m11 = sz * sy * sx + cz * cx;
        let m12 = sz * sy * cx - cz * sx;
        let m20 = -sy;
        let m21 = cy * sx;
        let m22 = cy * cx;
        let trace = m00 + m11 + m22;
        if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, 0.25 * s]
        } else if m00 > m11 && m00 > m22 {
            let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
            [0.25 * s, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s]
        } else if m11 > m22 {
            let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
            [(m01 + m10) / s, 0.25 * s, (m12 + m21) / s, (m02 - m20) / s]
        } else {
            let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
            [(m02 + m20) / s, (m12 + m21) / s, 0.25 * s, (m10 - m01) / s]
        }
    }

    #[test]
    fn decompose_identity() {
        let (t, r, s) = decompose_fbx_matrix(&IDENTITY_MAT4);
        assert_eq!(t, [0.0, 0.0, 0.0]);
        assert!(r.iter().all(|v| v.abs() < 1e-9));
        assert_eq!(s, [1.0, 1.0, 1.0]);
    }

    #[test]
    fn decompose_translation_and_pitch() {
        // FBX row-major, row-vector convention: stored rows 0..2 are the
        // column-vector matrix's columns. A 10° pitch about X:
        // column-vector Rx(10°) columns: (1,0,0), (0,cos,sin), (0,-sin,cos).
        let mut m = IDENTITY_MAT4;
        let angle = 10.0f64.to_radians();
        m[0] = 1.0;
        m[1] = 0.0;
        m[2] = 0.0;
        m[4] = 0.0;
        m[5] = angle.cos();
        m[6] = angle.sin();
        m[8] = 0.0;
        m[9] = -angle.sin();
        m[10] = angle.cos();
        m[12] = 1.0;
        m[13] = 2.0;
        m[14] = 3.0;
        let (t, r, s) = decompose_fbx_matrix(&m);
        assert_eq!(t, [1.0, 2.0, 3.0]);
        assert!((r[0] - 10.0).abs() < 1e-6, "pitch: {r:?}");
        assert!(r[1].abs() < 1e-6 && r[2].abs() < 1e-6);
        assert!((s[0] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn fbxrs_matrix_conversion() {
        // fbx-rs column-major [f64; 12]: col0=(1,2,3), col1=(4,5,6),
        // col2=(7,8,9), t=(10,11,12). FBX row-major stores the TRANSPOSE
        // (a[r*4+c] = M(c,r)): the loader's columns land at the stride-4
        // groups a[0..2], a[4..6], a[8..10].
        let m = [
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0,
        ];
        let fbx = fbxrs_matrix_to_fbx(&m);
        assert_eq!(&fbx[0..3], &[1.0, 2.0, 3.0], "a row 0 = M column 0");
        assert_eq!(&fbx[4..7], &[4.0, 5.0, 6.0], "a row 1 = M column 1");
        assert_eq!(&fbx[8..11], &[7.0, 8.0, 9.0], "a row 2 = M column 2");
        assert_eq!(fbx[12], 10.0);
        assert_eq!(fbx[13], 11.0);
        assert_eq!(fbx[14], 12.0);
        assert_eq!(fbx[15], 1.0);
    }

    #[test]
    fn decompose_scale_uses_column_norms() {
        // M = Rz(0) * diag(2, 0.5, 1): column norms (2, 0.5, 1) are the
        // scale; ROW norms would be (2, 0.5, 1) too for this axis-aligned
        // case, so use a rotated scaled basis to discriminate.
        // M = Rz(90°) * diag(2, 0.5, 1): columns = (0,2,0)*... col0 =
        // Rz90*(2,0,0) = (0,2,0) |col0|=2; col1 = Rz90*(0,0.5,0) =
        // (-0.5,0,0) |col1|=0.5; col2=(0,0,1). Row norms would be
        // (2, 0.5, 1) as well — use a non-axis rotation: Rz(30°)*diag(2,1,1):
        // col0 = (2cos30, 2sin30, 0) = (1.732, 1.0, 0) |.|=2; col1 =
        // (-sin30, cos30, 0) = (-0.5, 0.866, 0) |.|=1; row0 = (1.732, -0.5,
        // 0) |.|=1.802 ≠ 2 → discriminates column vs row norms.
        let a30 = 30.0f64.to_radians().cos();
        let b30 = 30.0f64.to_radians().sin();
        let m = [
            2.0 * a30,
            2.0 * b30,
            0.0, // col0 (scaled by 2)
            -b30,
            a30,
            0.0, // col1 (scale 1)
            0.0,
            0.0,
            1.0, // col2 (scale 1)
            0.0,
            0.0,
            0.0,
        ];
        let fbx = fbxrs_matrix_to_fbx(&m);
        let (t, _r, s) = decompose_fbx_matrix(&fbx);
        assert!(t.iter().all(|v| *v == 0.0));
        assert!(
            (s[0] - 2.0).abs() < 1e-9 && (s[1] - 1.0).abs() < 1e-9 && (s[2] - 1.0).abs() < 1e-9,
            "scale must come from COLUMN norms, got {s:?}"
        );
    }
}
