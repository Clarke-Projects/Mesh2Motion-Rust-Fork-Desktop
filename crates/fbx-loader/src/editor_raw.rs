//! Candidate source-bound editor data, acquired by the existing binary guard.
//! No default route. A single strict traversal collects scoped evidence before
//! the pinned public converter sees the same borrowed input.
use super::{associate_model, decode_array_bytes, CheckedRecord, Cursor};
use std::collections::{BTreeMap, BTreeSet};
#[path = "ascii_editor.rs"]
pub(super) mod ascii_editor;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SourceId(pub i64);
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scalar {
    I32(i32),
    I64(i64),
    F32(u32),
    F64(u64),
}
impl Scalar {
    fn numeric(&self) -> f64 {
        match *self {
            Self::I32(v) => f64::from(v),
            Self::I64(v) => v as f64,
            Self::F32(v) => f64::from(f32::from_bits(v)),
            Self::F64(v) => f64::from_bits(v),
        }
    }
    fn integer(&self) -> Option<i64> {
        match *self {
            Self::I32(v) => Some(i64::from(v)),
            Self::I64(v) => Some(v),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Property {
    pub record_offset: usize,
    pub name: Vec<u8>,
    pub descriptors: [Vec<u8>; 3],
    pub values: Vec<Scalar>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    pub record_offset: usize,
    pub name: Vec<u8>,
    pub f64_bits: [u64; 16],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    pub record_offset: usize,
    pub id: SourceId,
    pub kind: Vec<u8>,
    pub label: Vec<u8>,
    pub subtype: Vec<u8>,
    pub matrices: Vec<Matrix>,
    pub properties: Vec<Property>,
    pub skin_types: Vec<Vec<u8>>,
    pub link_modes: Vec<Vec<u8>>,
    /// Checked raw resource filename metadata (never a filesystem path).
    pub resource_names: Vec<(Vec<u8>, Vec<u8>)>,
    /// Direct authored geometry attribute layer records, including unlinked ones.
    pub geometry_layers: Vec<(Vec<u8>, i64)>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EdgeKind {
    Object,
    Property(Vec<u8>),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub record_offset: usize,
    pub kind: EdgeKind,
    pub from: SourceId,
    pub to: SourceId,
}
#[derive(Debug)]
pub struct Evidence {
    pub version: u32,
    pub objects: Vec<Object>,
    pub edges: Vec<Edge>,
    pub settings: Vec<Property>,
    pub authored_template_settings: Vec<Property>,
    /// Opt-in, explicitly associated Texture/FbxFileTexture template. Never
    /// implicitly mixed with the per-object property records.
    pub file_texture_template: Option<Vec<Property>>,
}
#[derive(Debug)]
pub enum Error {
    UnsupportedBinary,
    Raw(String),
    InvalidAssociation(&'static str),
    Public(String),
    Capability(&'static str),
    UnsupportedAssociate { cluster: i64, reason: &'static str },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocker {
    MissingSkinType,
    MissingLinkMode,
    AssociateMatrixNotQualified,
    AssociateSemanticsNotQualified,
    GeometryAuthoringNotQualified,
    MaterialEditorNotQualified,
    AnimationEditorNotQualified,
    NoEditorAdapter,
}
#[derive(Debug)]
pub struct NodeIdentity {
    pub index: usize,
    pub source: Option<SourceId>,
    pub effective_parent: Option<usize>,
    pub authored_parent: Option<SourceId>,
}
#[derive(Debug)]
pub struct MeshIdentity {
    pub index: usize,
    pub source: SourceId,
    pub instances: Vec<usize>,
}
#[derive(Debug)]
pub struct ClusterIdentity {
    pub index: usize,
    pub source: SourceId,
    pub target: usize,
    pub transform_authored: bool,
    pub transform_link_authored: bool,
}
#[derive(Debug)]
pub struct SkinIdentity {
    pub index: usize,
    pub source: SourceId,
    pub clusters: Vec<usize>,
}
#[derive(Debug)]
pub struct TrackIdentity {
    pub layer: SourceId,
    pub target: SourceId,
    pub target_node: Option<usize>,
    pub value: SourceId,
    pub property: Vec<u8>,
}
#[derive(Debug)]
pub struct Diagnostic {
    pub evidence: Evidence,
    pub scene: fbx_rs::Scene,
    pub nodes: Vec<NodeIdentity>,
    pub meshes: Vec<MeshIdentity>,
    pub clusters: Vec<ClusterIdentity>,
    pub skins: Vec<SkinIdentity>,
    pub tracks: Vec<TrackIdentity>,
    /// Always unqualified until an actual editor adapter and semantics gates exist.
    pub blockers: Vec<Blocker>,
}

fn invalid(message: &'static str) -> String {
    message.into()
}
fn bytes(c: &mut Cursor) -> Result<Vec<u8>, String> {
    if c.u8() != Some(b'S') {
        return Err(invalid("expected raw string tag"));
    }
    let n = c.u32().ok_or("truncated raw string length")? as usize;
    if n > 4096 {
        return Err(invalid("editor source string exceeds audit cap"));
    }
    let end = c.pos.checked_add(n).ok_or("raw string extent overflow")?;
    let out =
        c.b.get(c.pos..end)
            .ok_or("truncated raw string extent")?
            .to_vec();
    c.pos = end;
    Ok(out)
}
fn source_id(c: &mut Cursor) -> Result<SourceId, String> {
    if c.u8() != Some(b'L') {
        return Err(invalid("expected numeric FBX object ID"));
    }
    let id = c.i64().ok_or("truncated object ID")?;
    Ok(SourceId(id))
}
fn scalar(c: &mut Cursor) -> Result<Scalar, String> {
    let v = match c.u8() {
        Some(b'I') => Scalar::I32(c.i32().ok_or("truncated i32")?),
        Some(b'L') => Scalar::I64(c.i64().ok_or("truncated i64")?),
        Some(b'F') => Scalar::F32(c.u32().ok_or("truncated f32")?),
        Some(b'D') => Scalar::F64(c.u64().ok_or("truncated f64")?),
        _ => return Err(invalid("unqualified scalar type")),
    };
    if !v.numeric().is_finite() {
        return Err(invalid("nonfinite scalar"));
    }
    Ok(v)
}
fn finish(c: &Cursor) -> Result<(), String> {
    if c.pos == c.b.len() {
        Ok(())
    } else {
        Err(invalid("trailing selected property bytes"))
    }
}
fn named_property(
    r: CheckedRecord,
    select: impl FnOnce(&[u8]) -> bool,
) -> Result<Option<Property>, String> {
    let mut c = Cursor { b: r.props, pos: 0 };
    let name = bytes(&mut c)?;
    if !select(&name) {
        return Ok(None);
    }
    let values_expected = if relevant_settings(&name)
        || matches!(name.as_slice(), b"RotationOrder" | b"InheritType")
        || texture_scalar_property(&name)
    {
        1
    } else {
        3
    };
    if !r.leaf || r.nprops != 4 + values_expected {
        return Err(invalid("selected P record property count"));
    }
    let descriptors = [bytes(&mut c)?, bytes(&mut c)?, bytes(&mut c)?];
    let mut values = Vec::new();
    for _ in 4..r.nprops {
        // FBX bool properties can be I32 or the native single-byte C tag.
        // Preserve the exact logical value, never coerce arbitrary bytes.
        if texture_bool_property(&name) && c.b.get(c.pos) == Some(&b'C') {
            c.u8();
            let value = c.u8().ok_or("truncated texture boolean")?;
            if value > 1 {
                return Err(invalid("noncanonical texture boolean"));
            }
            values.push(Scalar::I32(i32::from(value)));
        } else {
            values.push(scalar(&mut c)?);
        }
    }
    finish(&c)?;
    Ok(Some(Property {
        record_offset: r.record_start,
        name,
        descriptors,
        values,
    }))
}
fn texture_bool_property(n: &[u8]) -> bool {
    matches!(
        n,
        b"PremultiplyAlpha" | b"UVSwap" | b"UseMaterial" | b"UseMipMap"
    )
}
fn texture_scalar_property(n: &[u8]) -> bool {
    texture_bool_property(n)
        || matches!(
            n,
            b"TextureTypeUse"
                | b"AlphaSource"
                | b"Texture alpha"
                | b"CurrentTextureBlendMode"
                | b"CurrentMappingType"
                | b"WrapModeU"
                | b"WrapModeV"
        )
}
fn texture_sampler_property(n: &[u8]) -> bool {
    texture_scalar_property(n)
        || matches!(
            n,
            b"Translation"
                | b"Scaling"
                | b"Rotation"
                | b"TextureRotationPivot"
                | b"TextureScalingPivot"
        )
}
fn relevant_model_property(n: &[u8]) -> bool {
    matches!(
        n,
        b"Lcl Translation"
            | b"Lcl Rotation"
            | b"Lcl Scaling"
            | b"GeometricTranslation"
            | b"GeometricRotation"
            | b"GeometricScaling"
            | b"RotationOffset"
            | b"RotationPivot"
            | b"ScalingOffset"
            | b"ScalingPivot"
            | b"PreRotation"
            | b"PostRotation"
            | b"RotationOrder"
            | b"InheritType"
    )
}
fn relevant_settings(n: &[u8]) -> bool {
    matches!(
        n,
        b"UpAxis"
            | b"UpAxisSign"
            | b"FrontAxis"
            | b"FrontAxisSign"
            | b"CoordAxis"
            | b"CoordAxisSign"
            | b"UnitScaleFactor"
            | b"TimeMode"
            | b"CustomFrameRate"
    )
}
fn insert_property(target: &mut Vec<Property>, p: Property) -> Result<(), String> {
    if target.iter().any(|q| q.name == p.name) {
        return Err(invalid("duplicate selected source property"));
    }
    target.push(p);
    Ok(())
}
const MAX_RECORDS: usize = 50_000;
const MAX_INPUT: usize = 16 << 20;
struct Collector {
    evidence: Evidence,
    path: Vec<Vec<u8>>,
    object: Option<usize>,
    ids: BTreeSet<SourceId>,
    records: usize,
    sections: BTreeSet<Vec<u8>>,
    collect_texture_sampler: bool,
    texture_object_type: bool,
    file_texture_template_active: bool,
}
impl Collector {
    fn visit(&mut self, r: CheckedRecord, assoc: Option<[f64; 16]>) -> Result<(), String> {
        self.records += 1;
        if r.record_start >= r.props_start
            || r.props_start > r.props_end
            || r.props_end > r.node_end
            || r.props_end - r.props_start != r.props.len()
        {
            return Err(invalid("checked record property extent mismatch"));
        }
        if self.records > MAX_RECORDS || r.depth > 64 {
            return Err(invalid("editor record/depth cap"));
        }
        self.path.truncate(r.depth);
        if self.path.len() != r.depth {
            return Err(invalid("record ancestry mismatch"));
        }
        let parent = self.path.last().map(Vec::as_slice);
        let root = self.path.first().map(Vec::as_slice);
        if r.depth == 0
            && matches!(
                r.name,
                b"Objects" | b"Connections" | b"GlobalSettings" | b"Definitions"
            )
            && !self.sections.insert(r.name.to_vec())
        {
            return Err(invalid("duplicate root section"));
        }
        // A template association is valid only for the exact parent
        // ObjectType "Texture" / PropertyTemplate "FbxFileTexture".
        // Reset on sibling records so unrelated templates cannot contribute.
        if self.collect_texture_sampler && root == Some(b"Definitions") {
            if r.depth == 1 {
                self.texture_object_type = false;
                self.file_texture_template_active = false;
                if r.name == b"ObjectType" && r.nprops == 1 {
                    let mut c = Cursor { b: r.props, pos: 0 };
                    self.texture_object_type = bytes(&mut c)? == b"Texture";
                    finish(&c)?;
                }
            } else if r.depth == 2 && self.texture_object_type {
                self.file_texture_template_active = false;
                if r.name == b"PropertyTemplate" && r.nprops == 1 {
                    let mut c = Cursor { b: r.props, pos: 0 };
                    if bytes(&mut c)? == b"FbxFileTexture" {
                        if self.evidence.file_texture_template.is_some() {
                            return Err(invalid("duplicate FbxFileTexture template"));
                        }
                        self.evidence.file_texture_template = Some(vec![]);
                        self.file_texture_template_active = true;
                    }
                    finish(&c)?;
                }
            }
        }
        if r.depth == 1 && root == Some(b"Objects") {
            if r.nprops != 3 {
                return Err(invalid("unsupported object identity count"));
            }
            let mut c = Cursor { b: r.props, pos: 0 };
            let id = source_id(&mut c)?;
            let label = bytes(&mut c)?;
            let subtype = bytes(&mut c)?;
            finish(&c)?;
            if id.0 == 0 || !self.ids.insert(id) {
                return Err(invalid("duplicate/reserved source ID"));
            }
            self.object = Some(self.evidence.objects.len());
            self.evidence.objects.push(Object {
                record_offset: r.record_start,
                id,
                kind: r.name.to_vec(),
                label,
                subtype,
                matrices: vec![],
                properties: vec![],
                skin_types: vec![],
                link_modes: vec![],
                resource_names: vec![],
                geometry_layers: vec![],
            });
        } else if r.depth == 1 && root == Some(b"Connections") {
            if !r.leaf || r.name != b"C" {
                return Err(invalid("unknown connection record"));
            }
            let mut c = Cursor { b: r.props, pos: 0 };
            let k = bytes(&mut c)?;
            let from = source_id(&mut c)?;
            let to = source_id(&mut c)?;
            let kind = match (k.as_slice(), r.nprops) {
                (b"OO", 3) => EdgeKind::Object,
                (b"OP", 4) => EdgeKind::Property(bytes(&mut c)?),
                _ => return Err(invalid("unsupported connection schema")),
            };
            finish(&c)?;
            self.evidence.edges.push(Edge {
                record_offset: r.record_start,
                kind,
                from,
                to,
            });
        } else if r.depth == 2 && root == Some(b"Objects") {
            let o = &mut self.evidence.objects[self.object.ok_or("no current object")?];
            if o.kind == b"Geometry"
                && o.subtype == b"Mesh"
                && matches!(
                    r.name,
                    b"LayerElementColor" | b"LayerElementTangent" | b"LayerElementBinormal"
                )
            {
                if r.nprops != 1 {
                    return Err(invalid("raw geometry layer index extent"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                let index = scalar(&mut c)?
                    .integer()
                    .ok_or("noninteger geometry layer index")?;
                finish(&c)?;
                o.geometry_layers.push((r.name.to_vec(), index));
            }

            if o.kind == b"Deformer"
                && o.subtype == b"Cluster"
                && matches!(
                    r.name,
                    b"Transform" | b"TransformLink" | b"TransformAssociateModel"
                )
            {
                if !r.leaf || r.nprops != 1 || o.matrices.iter().any(|m| m.name == r.name) {
                    return Err(invalid("duplicate/multi-property cluster matrix"));
                }
                if r.props.get(1..5) != Some(16u32.to_le_bytes().as_slice()) {
                    return Err(invalid("cluster matrix must declare exactly 16 elements"));
                }
                let bits = if r.name == b"TransformAssociateModel" {
                    // Same shared collector has already decoded and checked
                    // this record. No second decode or inferred fallback.
                    assoc
                        .ok_or("missing shared associate matrix evidence")?
                        .map(f64::to_bits)
                } else {
                    if assoc.is_some() {
                        return Err(invalid("unexpected associate matrix evidence"));
                    }
                    let raw = decode_array_bytes(r.props, 0, r.props.len(), b'd')
                        .ok_or("strict cluster matrix decode")?;
                    if raw.len() != 16 * 8 {
                        return Err(invalid("cluster matrix length"));
                    }
                    let mut bits = [0; 16];
                    for (dst, chunk) in bits.iter_mut().zip(raw.as_chunks::<8>().0) {
                        *dst = u64::from_le_bytes(*chunk);
                        if !f64::from_bits(*dst).is_finite() {
                            return Err(invalid("nonfinite matrix"));
                        }
                    }
                    bits
                };
                o.matrices.push(Matrix {
                    record_offset: r.record_start,
                    name: r.name.to_vec(),
                    f64_bits: bits,
                });
            } else if matches!(o.kind.as_slice(), b"Texture" | b"Video")
                && matches!(r.name, b"Filename" | b"FileName" | b"RelativeFilename")
            {
                if !r.leaf || r.nprops != 1 {
                    return Err(invalid("invalid resource filename property extent"));
                }
                let name = if r.name == b"RelativeFilename" {
                    b"RelativeFilename".as_slice()
                } else {
                    b"Filename".as_slice()
                };
                if o.resource_names.iter().any(|(n, _)| n == name) {
                    return Err(invalid("duplicate authored resource filename"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                let value = bytes(&mut c)?;
                finish(&c)?;
                o.resource_names.push((name.to_vec(), value));
            } else if o.kind == b"Deformer"
                && matches!(r.name, b"SkinningType" | b"Mode" | b"LinkMode")
            {
                if !r.leaf || r.nprops != 1 {
                    return Err(invalid("multiple mode fields"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                let value = bytes(&mut c)?;
                finish(&c)?;
                let dest = if r.name == b"SkinningType" {
                    &mut o.skin_types
                } else {
                    &mut o.link_modes
                };
                if !dest.is_empty() {
                    return Err(invalid("ambiguous mode fields"));
                }
                dest.push(value);
            }
        } else if r.name == b"P" && parent == Some(b"Properties70") {
            if r.depth == 2 && root == Some(b"GlobalSettings") {
                if let Some(p) = named_property(r, relevant_settings)? {
                    insert_property(&mut self.evidence.settings, p)?;
                }
            } else if r.depth == 3 && root == Some(b"Objects") {
                let o = &mut self.evidence.objects[self.object.ok_or("no current object")?];
                if o.kind == b"Model" {
                    if let Some(p) = named_property(r, relevant_model_property)? {
                        insert_property(&mut o.properties, p)?;
                    }
                } else if o.kind == b"Texture" {
                    if let Some(p) = named_property(r, |n| {
                        matches!(n, b"Translation" | b"Scaling" | b"Rotation")
                            || (self.collect_texture_sampler && texture_sampler_property(n))
                    })? {
                        insert_property(&mut o.properties, p)?;
                    }
                }
            } else if r.depth == 4 && root == Some(b"Definitions") {
                // Template records retained as evidence, not silently applied
                // to model local/geometry matrices (template association is
                // not yet qualified in this candidate).
                if let Some(p) = named_property(r, relevant_model_property)? {
                    self.evidence.authored_template_settings.push(p);
                }
                if self.collect_texture_sampler
                    && self.file_texture_template_active
                    && self.path.get(2).is_some_and(|p| p == b"PropertyTemplate")
                {
                    if let Some(p) = named_property(r, texture_sampler_property)? {
                        insert_property(
                            self.evidence
                                .file_texture_template
                                .as_mut()
                                .ok_or("missing selected texture template")?,
                            p,
                        )?;
                    }
                }
            }
        }
        self.path.push(r.name.to_vec());
        Ok(())
    }
}
/// Private trial route. The input is borrowed once; raw evidence comes from
/// the same mandatory structure traversal, then the pinned converter is
/// called once. Never uses syntax::parse or the permissive video walker.
pub fn acquire(bytes: &[u8]) -> Result<Diagnostic, Error> {
    acquire_impl(bytes, false, false)
}
/// Separate, bounded source-only sampler acquisition. It exposes exact raw
/// numeric texture flag/pivot/transform records and the associated template,
/// without changing ordinary editor admission or asserting rendered behavior.
pub fn acquire_texture_sampler_evidence(bytes: &[u8]) -> Result<Diagnostic, Error> {
    acquire_sampler_and_skin_evidence(bytes, false)
}

/// Explicit opt-in for source-only skin mode transport. Ordinary acquisition,
/// ASCII admission and the existing associate proof remain unchanged.
pub fn acquire_unassociated_nonordinary_skin_evidence(bytes: &[u8]) -> Result<Diagnostic, Error> {
    acquire_sampler_and_skin_evidence(bytes, true)
}

fn acquire_sampler_and_skin_evidence(
    bytes: &[u8],
    allow_nonordinary: bool,
) -> Result<Diagnostic, Error> {
    if bytes.len() > MAX_INPUT {
        return Err(Error::UnsupportedBinary);
    }
    if !bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return acquire_impl(bytes, true, allow_nonordinary);
    }
    checked_layered_video_graph(bytes)?;
    acquire_impl(bytes, true, allow_nonordinary)
}

/// Checked layered/video source evidence with the same bounded binary or
/// ASCII parser as editor admission. Callers must still prove each typed
/// child, material, UV and image association against the diagnostic.
pub fn checked_layered_video_graph(bytes: &[u8]) -> Result<super::VideoGraph, Error> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(Error::UnsupportedBinary);
    }
    let raw = if bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        super::check_layered_raw_arrays(bytes).map_err(Error::Raw)?;
        super::read_video_graph(bytes)
    } else {
        super::read_video_graph_ascii(&ascii_editor::parse(bytes)?).map_err(Error::Raw)?
    };
    validate_layered_numeric(&raw)?;
    Ok(raw)
}
fn validate_layered_numeric(raw: &super::VideoGraph) -> Result<(), Error> {
    for layer in &raw.layered {
        if layer.modes.len() != layer.alphas.len()
            || layer.modes.is_empty()
            || layer.modes.iter().any(|mode| !(0..=30).contains(mode))
            || layer.alphas.iter().any(|alpha| !alpha.is_finite())
        {
            return Err(Error::Raw("invalid authored layered numeric array".into()));
        }
    }
    Ok(())
}

/// Narrow post-encode source-material evidence. Compare authored per-object
/// P70 records and selected raw identity metadata without a second codec
/// load or array allocation. Inventing an unsupported property or silently
/// dropping one is forbidden: every source-authored record must occur in
/// the encoded file with its original value/type descriptors. Writer
/// defaults for otherwise absent records are allowed. Template defaults are
/// outside this raw record assertion and retain the existing typed policy.
#[derive(Debug, Clone, PartialEq)]
enum MaterialValue {
    Number(f64),
    Text(Vec<u8>),
}
#[derive(Debug, PartialEq)]
pub(crate) struct AuthoredMaterialProperty {
    pub(crate) raw_props: Vec<u8>,
    pub(crate) count: u32,
    descriptors: [Vec<u8>; 3],
    values: Vec<MaterialValue>,
}
#[derive(Debug, PartialEq)]
pub(crate) struct AuthoredMaterialObject {
    pub(crate) label: Vec<u8>,
    pub(crate) subtype: Vec<u8>,
    pub(crate) direct_strings: Vec<u8>,
    pub(crate) leaves: BTreeMap<String, Vec<u8>>,
    pub(crate) has_p70: bool,
    pub(crate) properties: BTreeMap<Vec<u8>, AuthoredMaterialProperty>,
    names: BTreeMap<Vec<u8>, Vec<u8>>,
}
fn material_value(c: &mut Cursor) -> Result<MaterialValue, String> {
    if c.b.get(c.pos) == Some(&b'S') {
        return bytes(c).map(MaterialValue::Text);
    }
    if c.b.get(c.pos) == Some(&b'C') {
        c.u8();
        let value = c.u8().ok_or("truncated authored material bool")?;
        if value > 1 {
            return Err(invalid("noncanonical authored material bool"));
        }
        return Ok(MaterialValue::Number(f64::from(value)));
    }
    let raw = scalar(c)?;
    // Numeric P70 values may change representation (e.g. C/I or F/D)
    // but not numeric meaning. Do not lose integer precision to f64.
    if matches!(raw, Scalar::I64(v) if v.unsigned_abs() > (1u64 << 53)) {
        return Err(invalid(
            "authored material integer outside exact scalar domain",
        ));
    }
    Ok(MaterialValue::Number(raw.numeric()))
}
fn insert_material_leaf(out: &mut AuthoredMaterialObject, r: CheckedRecord) -> Result<(), String> {
    let key = std::str::from_utf8(r.name)
        .map_err(|_| invalid("invalid material leaf name"))?
        .to_owned();
    if out.leaves.insert(key, r.props.to_vec()).is_some() {
        return Err(invalid("duplicate material leaf"));
    }
    Ok(())
}
pub(crate) type NamedAuthoredMaterialObjects = BTreeMap<(Vec<u8>, i64), AuthoredMaterialObject>;
pub(crate) fn authored_named_material_objects(
    input: &[u8],
) -> Result<NamedAuthoredMaterialObjects, Error> {
    if !input.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return ascii_editor::authored_named_material_objects(input);
    }
    if input.len() > MAX_INPUT || input.len() < 27 {
        return Err(Error::UnsupportedBinary);
    }
    let version = u32::from_le_bytes(
        input
            .get(23..27)
            .ok_or(Error::UnsupportedBinary)?
            .try_into()
            .unwrap(),
    );
    if !(7100..=7700).contains(&version) {
        return Err(Error::UnsupportedBinary);
    }
    let mut objects = BTreeMap::<(Vec<u8>, i64), AuthoredMaterialObject>::new();
    let mut path = vec![];
    let mut selected = None::<(Vec<u8>, i64)>;
    let mut records = 0usize;
    super::check_walk(
        input,
        27,
        input.len(),
        version >= 7500,
        0,
        false,
        &mut |r| {
            records += 1;
            if records > MAX_RECORDS || r.depth > 64 {
                return Err(invalid("authored material record/depth cap"));
            }
            path.truncate(r.depth);
            if path.len() != r.depth {
                return Err(invalid("authored material record ancestry"));
            }
            let root = path.first().map(Vec::as_slice);
            let parent = path.last().map(Vec::as_slice);
            if r.depth <= 1 {
                selected = None;
            }
            if r.depth == 1
                && root == Some(b"Objects")
                && matches!(
                    r.name,
                    b"Material" | b"Texture" | b"Video" | b"LayeredTexture"
                )
            {
                if r.nprops != 3 {
                    return Err(invalid("authored material object extent"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                let id = source_id(&mut c)?.0;
                let strings_start = c.pos;
                let label = bytes(&mut c)?;
                let subtype = bytes(&mut c)?;
                finish(&c)?;
                let key = (r.name.to_vec(), id);
                if objects
                    .insert(
                        key.clone(),
                        AuthoredMaterialObject {
                            label,
                            subtype,
                            direct_strings: r.props[strings_start..].to_vec(),
                            leaves: BTreeMap::new(),
                            has_p70: false,
                            properties: BTreeMap::new(),
                            names: BTreeMap::new(),
                        },
                    )
                    .is_some()
                {
                    return Err(invalid("duplicate authored material resource source ID"));
                }
                selected = Some(key);
            }
            if let Some(object) = &selected {
                let out = objects
                    .get_mut(object)
                    .ok_or("missing selected authored material object")?;
                if r.depth == 2 && r.name == b"Properties70" {
                    if r.nprops != 0 || !r.props.is_empty() || out.has_p70 {
                        return Err(invalid(
                            "authored material Properties70 extent or duplicate",
                        ));
                    }
                    out.has_p70 = true;
                } else if r.depth == 3 && parent == Some(b"Properties70") && r.name == b"P" {
                    if !r.leaf || !(5..=8).contains(&r.nprops) || out.properties.len() >= 256 {
                        return Err(invalid("unsupported authored material P70 extent"));
                    }
                    let mut c = Cursor { b: r.props, pos: 0 };
                    let name = bytes(&mut c)?;
                    let descriptors = [bytes(&mut c)?, bytes(&mut c)?, bytes(&mut c)?];
                    let values = (4..r.nprops)
                        .map(|_| material_value(&mut c))
                        .collect::<Result<Vec<_>, _>>()?;
                    finish(&c)?;
                    if out
                        .properties
                        .insert(
                            name,
                            AuthoredMaterialProperty {
                                raw_props: r.props.to_vec(),
                                count: r.nprops as u32,
                                descriptors,
                                values,
                            },
                        )
                        .is_some()
                    {
                        return Err(invalid("duplicate authored material P70 property"));
                    }
                } else if r.depth == 2
                    && matches!(
                        (object.0.as_slice(), r.name),
                        (b"Material", b"ShadingModel")
                            | (
                                b"Texture",
                                b"Type"
                                    | b"TextureName"
                                    | b"Media"
                                    | b"FileName"
                                    | b"RelativeFilename"
                            )
                            | (b"Video", b"Type" | b"Filename" | b"RelativeFilename")
                    )
                {
                    if !r.leaf || r.nprops != 1 {
                        return Err(invalid("authored material resource metadata extent"));
                    }
                    let mut c = Cursor { b: r.props, pos: 0 };
                    let value = bytes(&mut c)?;
                    finish(&c)?;
                    if out.names.insert(r.name.to_vec(), value).is_some() {
                        return Err(invalid("duplicate authored material resource metadata"));
                    }
                    insert_material_leaf(out, r)?;
                } else if r.depth == 2
                    && matches!(
                        (object.0.as_slice(), r.name),
                        (b"Material" | b"Texture", b"Version")
                            | (b"Material", b"MultiLayer")
                            | (b"Video", b"UseMipMap")
                    )
                {
                    if !r.leaf || r.nprops != 1 {
                        return Err(invalid("authored material scalar extent"));
                    }
                    let mut c = Cursor { b: r.props, pos: 0 };
                    material_value(&mut c)?;
                    finish(&c)?;
                    insert_material_leaf(out, r)?;
                } else if r.depth == 2 && object.0.as_slice() == b"Video" && r.name == b"Content" {
                    if !r.leaf || r.nprops != 1 || r.props.first() != Some(&b'R') {
                        return Err(invalid("authored video content extent"));
                    }
                    let len = u32::from_le_bytes(
                        r.props
                            .get(1..5)
                            .ok_or("content length")?
                            .try_into()
                            .unwrap(),
                    ) as usize;
                    // A zero-length Content record is an authored external
                    // reference. Only explicit selected dependencies may
                    // later replace it with a contained payload.
                    if len.checked_add(5) != Some(r.props.len()) {
                        return Err(invalid("authored video content length"));
                    }
                    insert_material_leaf(out, r)?;
                } else if r.depth == 2
                    && object.0.as_slice() == b"LayeredTexture"
                    && matches!(r.name, b"BlendModes" | b"Alphas")
                {
                    if !r.leaf || r.nprops != 1 {
                        return Err(invalid("authored layered array extent"));
                    }
                    // The checked layered graph separately verifies array types,
                    // lengths, modes and finite alphas. Preserve raw payload.
                    insert_material_leaf(out, r)?;
                } else if r.depth >= 2 {
                    return Err(invalid("unrepresented authored material object child"));
                }
            }
            path.push(r.name.to_vec());
            Ok(())
        },
    )
    .map_err(Error::Raw)?;
    let has = |kind: &[u8]| objects.keys().any(|k| k.0 == kind);
    if !has(b"Material") || has(b"Texture") != has(b"Video") {
        return Err(Error::Capability("authored material resource inventory"));
    }
    Ok(objects)
}

pub(crate) fn authored_material_objects(
    input: &[u8],
) -> Result<BTreeMap<Vec<u8>, AuthoredMaterialObject>, Error> {
    if !input.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return Err(Error::UnsupportedBinary);
    }
    let mut out = BTreeMap::new();
    for ((kind, _), value) in authored_named_material_objects(input)? {
        if kind == b"Video" && value.leaves.get("Content").is_some_and(|p| p.len() == 5) {
            return Err(Error::Capability(
                "empty authored nonordinary Video content",
            ));
        }
        if out.insert(kind, value).is_some() {
            return Err(Error::Capability(
                "multiple authored objects of material resource kind",
            ));
        }
    }
    Ok(out)
}
#[derive(Debug, PartialEq)]
pub(crate) struct AuthoredFileTextureTemplate {
    pub(crate) label: Vec<u8>,
    pub(crate) entries: Vec<(u32, Vec<u8>)>,
}
/// Preserve the actual named template supplying inherited sampler values;
/// no fallback to invented defaults when exact source template is available.
pub(crate) fn authored_file_texture_template(
    input: &[u8],
) -> Result<AuthoredFileTextureTemplate, Error> {
    if !input.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return ascii_editor::authored_file_texture_template(input);
    }
    if input.len() > MAX_INPUT || input.len() < 27 {
        return Err(Error::UnsupportedBinary);
    }
    let version = u32::from_le_bytes(input[23..27].try_into().unwrap());
    if !(7100..=7700).contains(&version) {
        return Err(Error::UnsupportedBinary);
    }
    let mut is_definition = false;
    let mut is_texture = false;
    let mut active = false;
    let mut p70 = false;
    let mut result = None::<AuthoredFileTextureTemplate>;
    super::check_walk(
        input,
        27,
        input.len(),
        version >= 7500,
        0,
        false,
        &mut |r| {
            if r.depth == 0 {
                is_definition = r.name == b"Definitions";
                is_texture = false;
                active = false;
            }
            if !is_definition {
                return Ok(());
            }
            if r.depth == 1 {
                is_texture = false;
                active = false;
                if r.name == b"ObjectType" && r.nprops == 1 {
                    let mut c = Cursor { b: r.props, pos: 0 };
                    is_texture = bytes(&mut c)? == b"Texture";
                    finish(&c)?;
                }
            }
            if r.depth == 2 {
                active = false;
                p70 = false;
                if is_texture && r.name == b"PropertyTemplate" && r.nprops == 1 {
                    let mut c = Cursor { b: r.props, pos: 0 };
                    let label = bytes(&mut c)?;
                    finish(&c)?;
                    if label == b"FbxFileTexture" {
                        if result
                            .replace(AuthoredFileTextureTemplate {
                                label: r.props.to_vec(),
                                entries: vec![],
                            })
                            .is_some()
                        {
                            return Err(invalid("duplicate raw file texture template"));
                        }
                        active = true;
                    }
                }
            } else if active && r.depth == 3 {
                if r.name != b"Properties70" || r.nprops != 0 || p70 {
                    return Err(invalid("unexpected authored file texture template child"));
                }
                p70 = true;
            } else if active && r.depth >= 4 {
                if r.depth != 4 || !p70 || r.name != b"P" || !r.leaf || !(5..=8).contains(&r.nprops)
                {
                    return Err(invalid(
                        "unrepresented authored file texture template record",
                    ));
                }
                let target = result.as_mut().ok_or("missing selected file template")?;
                if target.entries.len() >= 256 {
                    return Err(invalid("file texture template entry cap"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                for _ in 0..4 {
                    bytes(&mut c)?;
                }
                for _ in 4..r.nprops {
                    material_value(&mut c)?;
                }
                finish(&c)?;
                target.entries.push((r.nprops as u32, r.props.to_vec()));
            }
            Ok(())
        },
    )
    .map_err(Error::Raw)?;
    result
        .filter(|t| !t.entries.is_empty())
        .ok_or(Error::Capability("missing authored file texture template"))
}
/// Exact multiset comparison after a writer renumbers object IDs. For
/// duplicate names, retain the number and full raw content of every record.
/// The authenticated writer separately checks each remapped object ID.
pub(crate) fn same_material_record_inventory(
    a: &NamedAuthoredMaterialObjects,
    b: &NamedAuthoredMaterialObjects,
) -> bool {
    fn ordered(m: &NamedAuthoredMaterialObjects) -> Vec<(&[u8], &AuthoredMaterialObject)> {
        let mut rows = m
            .iter()
            .map(|((kind, _), value)| (kind.as_slice(), value))
            .collect::<Vec<_>>();
        rows.sort_by(|(ak, a), (bk, b)| {
            ak.cmp(bk)
                .then_with(|| a.direct_strings.cmp(&b.direct_strings))
                .then_with(|| a.has_p70.cmp(&b.has_p70))
                .then_with(|| a.leaves.cmp(&b.leaves))
                .then_with(|| a.names.cmp(&b.names))
                .then_with(|| {
                    a.properties
                        .iter()
                        .map(|(n, v)| (n, v.count, &v.raw_props))
                        .cmp(b.properties.iter().map(|(n, v)| (n, v.count, &v.raw_props)))
                })
        });
        rows
    }
    ordered(a) == ordered(b)
}
pub fn verify_named_source_material_records(source: &[u8], encoded: &[u8]) -> Result<(), Error> {
    // Exact raw named resource records; IDs may be remapped by the writer.
    let a = authored_named_material_objects(source)?;
    let b = authored_named_material_objects(encoded)?;
    if !same_material_record_inventory(&a, &b)
        || authored_file_texture_template(source)? != authored_file_texture_template(encoded)?
    {
        return Err(Error::Capability(
            "encoded named material, layered resource or texture template changed",
        ));
    }
    Ok(())
}
/// Compare source-authored material records after encoding, before any
/// bytes are returned. Existing checked traversal only; no external
/// parser, image decode or second FBX scene allocation.
pub fn verify_source_material_p70(source: &[u8], encoded: &[u8]) -> Result<(), Error> {
    let source = authored_material_objects(source)?;
    let encoded = authored_material_objects(encoded)?;
    if source.len() != encoded.len() {
        return Err(Error::Capability(
            "encoded material resource inventory changed",
        ));
    }
    for (kind, a) in source {
        let b = encoded
            .get(&kind)
            .ok_or(Error::Capability("encoded source material object missing"))?;
        if a.label != b.label
            || a.subtype != b.subtype
            || a.direct_strings != b.direct_strings
            || a.has_p70 != b.has_p70
            || a.leaves != b.leaves
            || a.names != b.names
        {
            return Err(Error::Capability(
                "encoded source material resource identity changed",
            ));
        }
        if a.properties != b.properties {
            return Err(Error::Capability(
                "encoded source-authored material P70 property missing or changed",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod source_material_p70_tests {
    use super::*;
    #[test]
    fn actual_source_authored_property_must_survive() {
        let source =
            include_bytes!("../../m2m-fbx-transfer/tests/fixtures/generic-skin-total-one.fbx");
        verify_source_material_p70(source, source).unwrap();
        // Rename the actual source-authored ReflectionFactor field in-place
        // (same byte extent, including every matching template record). The
        // true material P70 name must no longer match; no fixture whitelist.
        let mut changed = source.to_vec();
        let name = b"ReflectionFactor";
        let hits = changed
            .windows(name.len())
            .enumerate()
            .filter_map(|(i, v)| (v == name).then_some(i))
            .collect::<Vec<_>>();
        assert!(!hits.is_empty());
        for i in hits {
            changed[i] = b'X';
        }
        assert!(matches!(
            verify_source_material_p70(&changed, source),
            Err(Error::Capability(
                "encoded source-authored material P70 property missing or changed"
            ))
        ));
        let altered = authored_material_objects(&changed).unwrap();
        assert!(altered[b"Material".as_slice()]
            .properties
            .contains_key(b"XeflectionFactor".as_slice()));
    }
}

/// Native Retarget-only initial dispatch. This raw category does not prove
/// admissibility: the existing ordinary/nonordinary acquisition and mode
/// transport must still qualify every source binding and authored weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetargetSkinMode {
    Ordinary,
    TotalOne,
    AdditiveOrdered,
    DualQuaternion,
    Blend,
}
impl RetargetSkinMode {
    pub fn transfer_name(self) -> Option<&'static str> {
        match self {
            Self::Ordinary => None,
            Self::TotalOne => Some("total-one"),
            Self::AdditiveOrdered => Some("additive-ordered"),
            Self::DualQuaternion => Some("dual-quaternion"),
            Self::Blend => Some("blended-dual-linear"),
        }
    }
}
/// Select by authoritative raw declarations before any skin decoder. Never
/// treat a failed ordinary import as permission to switch engines. Ordinary
/// implicit/normalized sources (including proven associate sources) stay
/// on the unchanged ordinary route; nonbinary input cannot opt into schema 4.
pub fn classify_native_retarget_skin(input: &[u8]) -> Result<RetargetSkinMode, Error> {
    if input.is_empty() || input.len() > MAX_INPUT {
        return Err(Error::Capability("native Retarget source size"));
    }
    if !input.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00") {
        return Ok(RetargetSkinMode::Ordinary);
    }
    let version = u32::from_le_bytes(
        input
            .get(23..27)
            .ok_or(Error::UnsupportedBinary)?
            .try_into()
            .unwrap(),
    );
    if !(7100..=7700).contains(&version) {
        return Err(Error::UnsupportedBinary);
    }
    #[derive(Default)]
    struct Decl {
        skin: bool,
        skin_type: Option<Vec<u8>>,
        mode: Option<Vec<u8>>,
        associate: bool,
    }
    let mut objects = BTreeMap::<SourceId, Decl>::new();
    let mut records = 0usize;
    let mut in_objects = false;
    let mut selected = None;
    super::check_walk(
        input,
        27,
        input.len(),
        version >= 7500,
        0,
        false,
        &mut |r| {
            records += 1;
            if records > MAX_RECORDS || r.depth > 64 {
                return Err(invalid("native Retarget classification record/depth cap"));
            }
            if r.depth == 0 {
                in_objects = r.name == b"Objects";
            }
            if r.depth <= 1 {
                selected = None;
            }
            if in_objects && r.depth == 1 && r.name == b"Deformer" {
                if r.nprops != 3 {
                    return Err(invalid("native Retarget raw deformer extent"));
                }
                let mut c = Cursor { b: r.props, pos: 0 };
                let id = source_id(&mut c)?;
                bytes(&mut c)?;
                let subtype = bytes(&mut c)?;
                finish(&c)?;
                if matches!(subtype.as_slice(), b"Skin" | b"Cluster") {
                    if objects.len() >= 8192
                        || objects
                            .insert(
                                id,
                                Decl {
                                    skin: subtype == b"Skin",
                                    ..Decl::default()
                                },
                            )
                            .is_some()
                    {
                        return Err(invalid("native Retarget raw deformer identity or extent"));
                    }
                    selected = Some(id);
                }
            }
            if r.depth == 2 {
                if let Some(id) = selected {
                    let d = objects
                        .get_mut(&id)
                        .ok_or("native Retarget raw deformer identity")?;
                    if matches!(r.name, b"SkinningType" | b"Mode" | b"LinkMode") {
                        if r.nprops != 1 || !r.leaf {
                            return Err(invalid("native Retarget raw mode extent"));
                        }
                        let mut c = Cursor { b: r.props, pos: 0 };
                        let value = bytes(&mut c)?;
                        finish(&c)?;
                        let slot = if r.name == b"SkinningType" {
                            &mut d.skin_type
                        } else {
                            &mut d.mode
                        };
                        if slot.replace(value).is_some() {
                            return Err(invalid("duplicate native Retarget mode declaration"));
                        }
                    } else if r.name == b"TransformAssociateModel" {
                        d.associate = true;
                    }
                }
            }
            Ok(())
        },
    )
    .map_err(Error::Raw)?;
    let skins = objects.values().filter(|d| d.skin).collect::<Vec<_>>();
    let clusters = objects.values().filter(|d| !d.skin).collect::<Vec<_>>();
    if skins.iter().any(|d| d.mode.is_some() || d.associate)
        || clusters.iter().any(|d| d.skin_type.is_some())
    {
        return Err(Error::Capability(
            "cross-kind native Retarget skin declaration",
        ));
    }
    if skins.iter().any(|d| {
        !matches!(
            d.skin_type.as_deref(),
            None | Some(b"Linear" | b"Rigid" | b"DualQuaternion" | b"Blend")
        )
    }) || clusters.iter().any(|d| {
        !matches!(
            d.mode.as_deref(),
            None | Some(b"Normalize" | b"TotalOne" | b"Additive")
        )
    }) {
        return Err(Error::Capability(
            "unknown native Retarget skin type or link mode",
        ));
    }
    let advanced = skins
        .iter()
        .any(|d| matches!(d.skin_type.as_deref(), Some(b"DualQuaternion" | b"Blend")))
        || clusters
            .iter()
            .any(|d| matches!(d.mode.as_deref(), Some(b"TotalOne" | b"Additive")));
    if !advanced {
        return Ok(RetargetSkinMode::Ordinary);
    }
    if skins.is_empty() || clusters.is_empty() || clusters.iter().any(|d| d.associate) {
        return Err(Error::Capability(
            "native Retarget nonordinary skin requires unassociated authored clusters",
        ));
    }
    let all_type = |t: &[u8]| skins.iter().all(|d| d.skin_type.as_deref() == Some(t));
    let all_mode = |m: &[u8]| clusters.iter().all(|d| d.mode.as_deref() == Some(m));
    if all_type(b"Linear") && all_mode(b"TotalOne") {
        Ok(RetargetSkinMode::TotalOne)
    } else if all_type(b"Linear") && all_mode(b"Additive") {
        Ok(RetargetSkinMode::AdditiveOrdered)
    } else if all_type(b"DualQuaternion") && all_mode(b"Normalize") {
        Ok(RetargetSkinMode::DualQuaternion)
    } else if all_type(b"Blend") && all_mode(b"Normalize") {
        Ok(RetargetSkinMode::Blend)
    } else {
        Err(Error::Capability(
            "native Retarget mixed or implicit nonordinary skin type/link mode",
        ))
    }
}

fn acquire_impl(
    bytes: &[u8],
    collect_texture_sampler: bool,
    allow_nonordinary: bool,
) -> Result<Diagnostic, Error> {
    if bytes.is_empty() || bytes.len() > MAX_INPUT {
        return Err(Error::UnsupportedBinary);
    }
    let (evidence, associates, ascii_contents) = if bytes
        .starts_with(b"Kaydara FBX Binary  \x00\x1a\x00")
    {
        let version = u32::from_le_bytes(
            bytes
                .get(23..27)
                .ok_or(Error::UnsupportedBinary)?
                .try_into()
                .unwrap(),
        );
        if !(7100..=7700).contains(&version) {
            return Err(Error::UnsupportedBinary);
        }
        let mut c = Collector {
            evidence: Evidence {
                version,
                objects: vec![],
                edges: vec![],
                settings: vec![],
                authored_template_settings: vec![],
                file_texture_template: None,
            },
            path: vec![],
            object: None,
            ids: BTreeSet::new(),
            records: 0,
            sections: BTreeSet::new(),
            collect_texture_sampler,
            texture_object_type: false,
            file_texture_template_active: false,
        };
        let associates = if allow_nonordinary {
            associate_model::scan_with_nonordinary_visitor(bytes, &mut |r, assoc| c.visit(r, assoc))
        } else {
            associate_model::scan_with_visitor(bytes, &mut |r, assoc| c.visit(r, assoc))
        }
        .map_err(|e| match e {
            associate_model::ScanError::Malformed(message) => Error::Raw(message),
            associate_model::ScanError::Unsupported { cluster, reason } => {
                Error::UnsupportedAssociate { cluster, reason }
            }
        })?;
        if ![
            b"Objects".as_slice(),
            b"Connections".as_slice(),
            b"GlobalSettings".as_slice(),
        ]
        .iter()
        .all(|n| c.sections.contains(*n))
        {
            return Err(Error::InvalidAssociation("missing exact source section"));
        }
        (c.evidence, associates, None)
    } else {
        if allow_nonordinary {
            return Err(Error::Capability(
                "ASCII nonordinary skin not yet qualified",
            ));
        }
        let doc = ascii_editor::parse(bytes)?;
        let raw = super::read_video_graph_ascii(&doc).map_err(Error::Raw)?;
        validate_layered_numeric(&raw)?;
        let associates = associate_model::scan_ascii(&doc).map_err(|e| match e {
            associate_model::ScanError::Malformed(message) => Error::Raw(message),
            associate_model::ScanError::Unsupported { cluster, reason } => {
                Error::UnsupportedAssociate { cluster, reason }
            }
        })?;
        let (evidence, contents) = ascii_editor::collect(bytes, &doc, collect_texture_sampler)?;
        (evidence, associates, Some(contents))
    };
    let lookup = evidence
        .objects
        .iter()
        .map(|o| (o.id, o))
        .collect::<BTreeMap<_, _>>();
    for edge in &evidence.edges {
        if !lookup.contains_key(&edge.from) || (edge.to.0 != 0 && !lookup.contains_key(&edge.to)) {
            return Err(Error::InvalidAssociation("raw edge endpoint missing"));
        }
    }
    let setting = |key: &[u8]| {
        evidence
            .settings
            .iter()
            .find(|p| p.name == key)
            .filter(|p| p.values.len() == 1)
            .map(|p| &p.values[0])
    };
    let axes = [b"UpAxis".as_slice(), b"FrontAxis", b"CoordAxis"]
        .map(|k| setting(k).and_then(Scalar::integer));
    let signs = [b"UpAxisSign".as_slice(), b"FrontAxisSign", b"CoordAxisSign"]
        .map(|k| setting(k).and_then(Scalar::integer));
    if axes.iter().copied().collect::<BTreeSet<_>>() != BTreeSet::from([Some(0), Some(1), Some(2)])
        || signs.iter().any(|v| !matches!(v, Some(-1 | 1)))
        || setting(b"UnitScaleFactor").is_none_or(|v| v.numeric() <= 0.)
    {
        return Err(Error::Capability(
            "exact source axes/units missing or invalid",
        ));
    }
    let limits = fbx_rs::Limits {
        max_input_bytes: MAX_INPUT,
        max_depth: 64,
        max_nodes: MAX_RECORDS,
        max_properties: 200_000,
        max_array_elements: 1_500_000,
        max_decompressed_bytes: 16 << 20,
        max_string_length: 1 << 20,
        max_objects: 20_000,
        max_animation_keys: 20_000,
        max_connections: 50_000,
        max_allocation: 64 << 20,
        max_deformer_work: 2_000_000,
        max_animation_work: 2_000_000,
        max_meshes: 1000,
        max_layers: 2000,
        max_face_vertices: 1000,
        max_triangulation_work: 2_000_000,
    };
    let scene = fbx_rs::load_with_limits(bytes, &fbx_rs::LoadOptions::default(), &limits)
        .map_err(|e| Error::Public(format!("{e:?}")))?;
    if let Some(contents) = ascii_contents {
        for texture in scene.textures().iter().filter(|t| !t.is_layered()) {
            let id = texture
                .source_id()
                .map(SourceId)
                .ok_or(Error::InvalidAssociation("ASCII texture source ID"))?;
            let videos = evidence
                .edges
                .iter()
                .filter(|e| {
                    e.to == id && e.kind == EdgeKind::Object && contents.contains_key(&e.from)
                })
                .collect::<Vec<_>>();
            match videos.as_slice() {
                [video] if contents[&video.from].as_slice() == texture.content() => {}
                [] if texture.content().is_empty() => {}
                _ => {
                    return Err(Error::Capability(
                        "ASCII Video embedded content/source identity mismatch",
                    ))
                }
            }
        }
    }
    let mut blockers = vec![
        Blocker::GeometryAuthoringNotQualified,
        Blocker::MaterialEditorNotQualified,
        Blocker::AnimationEditorNotQualified,
        Blocker::NoEditorAdapter,
    ];
    let mut nodes = Vec::new();
    let mut node_index = BTreeMap::new();
    for (index, n) in scene.nodes().iter().enumerate() {
        let source = n.source_id().map(SourceId);
        if index == 0 {
            if source.is_some() || n.parent().is_some() {
                return Err(Error::InvalidAssociation("invalid synthetic root"));
            }
        } else if n.parent().is_none_or(|p| p >= index) {
            return Err(Error::InvalidAssociation("invalid effective parent"));
        }
        if let Some(s) = source {
            if lookup.get(&s).is_none_or(|o| o.kind != b"Model")
                || node_index.insert(s, index).is_some()
            {
                return Err(Error::InvalidAssociation("projected source node mismatch"));
            }
        }
        nodes.push(NodeIdentity {
            index,
            source,
            effective_parent: n.parent(),
            authored_parent: None,
        });
    }
    for n in &mut nodes {
        if let Some(id) = n.source {
            let parents = evidence
                .edges
                .iter()
                .filter(|e| {
                    e.from == id
                        && e.kind == EdgeKind::Object
                        && (e.to.0 == 0 || node_index.contains_key(&e.to))
                })
                .collect::<Vec<_>>();
            let [p] = parents.as_slice() else {
                return Err(Error::InvalidAssociation("missing/ambiguous raw parent"));
            };
            n.authored_parent = Some(p.to);
        }
    }
    for n in &nodes {
        if let Some(authored) = n.authored_parent {
            let mut parent = n
                .effective_parent
                .ok_or(Error::InvalidAssociation("source node lacks parent"))?;
            loop {
                if nodes[parent].source == Some(authored) || (parent == 0 && authored.0 == 0) {
                    break;
                }
                if nodes[parent].source.is_some() {
                    return Err(Error::InvalidAssociation(
                        "effective/authored parent mismatch",
                    ));
                }
                parent = nodes[parent]
                    .effective_parent
                    .ok_or(Error::InvalidAssociation("unresolved helper parent"))?;
            }
        }
    }
    if lookup.values().filter(|o| o.kind == b"Model").count() != node_index.len() {
        return Err(Error::InvalidAssociation("public model omitted"));
    }
    let mut meshes = Vec::new();
    for (index, m) in scene.meshes().iter().enumerate() {
        let source = SourceId(
            m.source_id()
                .ok_or(Error::InvalidAssociation("missing mesh source ID"))?,
        );
        if lookup
            .get(&source)
            .is_none_or(|o| o.kind != b"Geometry" || o.subtype != b"Mesh")
        {
            return Err(Error::InvalidAssociation("mesh source mismatch"));
        }
        let targets = evidence
            .edges
            .iter()
            .filter(|e| {
                e.from == source && e.kind == EdgeKind::Object && node_index.contains_key(&e.to)
            })
            .map(|e| node_index[&e.to])
            .collect::<Vec<_>>();
        if targets != m.instances()
            || targets.is_empty()
            || targets
                .iter()
                .any(|n| scene.nodes()[*n].mesh() != Some(index))
        {
            return Err(Error::InvalidAssociation("mesh attachment mismatch"));
        }
        meshes.push(MeshIdentity {
            index,
            source,
            instances: targets,
        });
    }
    let mut clusters = Vec::new();
    for (index, c) in scene.skin_clusters().iter().enumerate() {
        let source = SourceId(
            c.source_id
                .ok_or(Error::InvalidAssociation("missing cluster source"))?,
        );
        let raw = lookup
            .get(&source)
            .filter(|o| o.kind == b"Deformer" && o.subtype == b"Cluster")
            .ok_or(Error::InvalidAssociation("cluster source mismatch"))?;
        let targets = evidence
            .edges
            .iter()
            .filter(|e| {
                e.to == source && e.kind == EdgeKind::Object && node_index.contains_key(&e.from)
            })
            .map(|e| node_index[&e.from])
            .collect::<Vec<_>>();
        let target = c
            .bone_node
            .ok_or(Error::InvalidAssociation("cluster target missing"))?;
        if targets != [target] {
            return Err(Error::InvalidAssociation("raw cluster target mismatch"));
        }
        let has = |name: &[u8]| raw.matrices.iter().any(|m| m.name == name);
        if !has(b"Transform") || !has(b"TransformLink") {
            return Err(Error::Capability("missing authored bind matrix"));
        }
        if allow_nonordinary && !raw.skin_types.is_empty() {
            return Err(Error::Capability(
                "cluster carries cross-kind skin type evidence",
            ));
        }
        let allowed_mode = raw.link_modes.as_slice() == [b"Normalize".to_vec()]
            || (allow_nonordinary
                && (raw.link_modes.as_slice() == [b"TotalOne".to_vec()]
                    || raw.link_modes.as_slice() == [b"Additive".to_vec()]));
        if !raw.link_modes.is_empty() && !allowed_mode {
            return Err(Error::Capability(
                "explicit non-normalized cluster mode not independently qualified",
            ));
        }
        if raw.link_modes.is_empty() && !blockers.contains(&Blocker::MissingLinkMode) {
            blockers.push(Blocker::MissingLinkMode);
        }
        let observed = raw
            .matrices
            .iter()
            .find(|m| m.name == b"TransformAssociateModel");
        match (observed, associates.get(&source.0)) {
            (Some(raw), Some(shared))
                if raw.f64_bits == shared.matrix.map(f64::to_bits)
                    && node_index.get(&SourceId(shared.target_source_id)) == Some(&target) =>
            {
                if !blockers.contains(&Blocker::AssociateMatrixNotQualified) {
                    blockers.push(Blocker::AssociateMatrixNotQualified);
                }
            }
            (None, None) => {}
            _ => {
                return Err(Error::InvalidAssociation(
                    "shared associate evidence mismatch",
                ))
            }
        }
        clusters.push(ClusterIdentity {
            index,
            source,
            target,
            transform_authored: true,
            transform_link_authored: true,
        });
    }
    if !clusters.is_empty() {
        // Even an absent matrix does not authenticate generic blend/link
        // semantics. Numerical editor geometry remains explicitly blocked.
        blockers.push(Blocker::AssociateSemanticsNotQualified);
    }
    let mut skins = Vec::new();
    for (index, s) in scene.skin_deformers().iter().enumerate() {
        let source = SourceId(
            s.source_id
                .ok_or(Error::InvalidAssociation("missing skin source"))?,
        );
        let raw = lookup
            .get(&source)
            .filter(|o| o.kind == b"Deformer" && o.subtype == b"Skin")
            .ok_or(Error::InvalidAssociation("skin source mismatch"))?;
        if allow_nonordinary && !raw.link_modes.is_empty() {
            return Err(Error::Capability(
                "skin carries cross-kind cluster link mode evidence",
            ));
        }
        if !raw.skin_types.is_empty() {
            let mode = raw.skin_types[0].as_slice();
            let ordinary = matches!(
                (mode, s.skinning_method),
                (b"Linear", fbx_rs::SkinningMethod::Linear)
                    | (b"Rigid", fbx_rs::SkinningMethod::Rigid)
            );
            let nonordinary = allow_nonordinary
                && matches!(
                    (mode, s.skinning_method),
                    (b"DualQuaternion", fbx_rs::SkinningMethod::DualQuaternion)
                        | (b"Blend", fbx_rs::SkinningMethod::BlendedDqLinear)
                );
            if raw.skin_types.len() != 1 || !(ordinary || nonordinary) {
                return Err(Error::Capability(
                    "explicit skin type not independently qualified",
                ));
            }
        }
        if raw.skin_types.is_empty() && !blockers.contains(&Blocker::MissingSkinType) {
            blockers.push(Blocker::MissingSkinType);
        }
        let from_raw = evidence
            .edges
            .iter()
            .filter(|e| {
                e.to == source
                    && e.kind == EdgeKind::Object
                    && lookup.get(&e.from).is_some_and(|o| o.subtype == b"Cluster")
            })
            .map(|e| e.from)
            .collect::<Vec<_>>();
        let from_scene = s
            .clusters
            .iter()
            .map(|&i| {
                clusters
                    .get(i)
                    .map(|c| c.source)
                    .ok_or(Error::InvalidAssociation("missing projected cluster"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if from_raw != from_scene {
            return Err(Error::InvalidAssociation(
                "raw cluster/skin association mismatch",
            ));
        }
        skins.push(SkinIdentity {
            index,
            source,
            clusters: s.clusters.clone(),
        });
    }
    for m in &meshes {
        let from_raw = evidence
            .edges
            .iter()
            .filter(|e| {
                e.to == m.source
                    && e.kind == EdgeKind::Object
                    && lookup.get(&e.from).is_some_and(|o| o.subtype == b"Skin")
            })
            .map(|e| e.from)
            .collect::<Vec<_>>();
        let from_scene = scene.meshes()[m.index]
            .skin_deformers()
            .iter()
            .map(|&i| {
                skins
                    .get(i)
                    .map(|s| s.source)
                    .ok_or(Error::InvalidAssociation("missing projected skin"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if from_scene != from_raw {
            return Err(Error::InvalidAssociation(
                "raw skin/mesh association mismatch",
            ));
        }
    }
    let mut tracks = Vec::new();
    for layer in scene.animation_layers() {
        let lid = SourceId(layer.source_id);
        if lookup.get(&lid).is_none_or(|o| o.kind != b"AnimationLayer") {
            return Err(Error::InvalidAssociation("layer ID mismatch"));
        }
        for b in &layer.bindings {
            let value = scene
                .animation_values()
                .get(b.value)
                .ok_or(Error::InvalidAssociation("missing public animation value"))?;
            let vid = SourceId(value.source_id);
            let target = SourceId(b.source_id);
            if lookup
                .get(&vid)
                .is_none_or(|o| o.kind != b"AnimationCurveNode")
                || evidence
                    .edges
                    .iter()
                    .filter(|e| {
                        e.from == vid
                            && e.to == target
                            && e.kind == EdgeKind::Property(b.property.clone())
                    })
                    .count()
                    != 1
            {
                return Err(Error::InvalidAssociation("animation source edge mismatch"));
            }
            tracks.push(TrackIdentity {
                layer: lid,
                target,
                target_node: node_index.get(&target).copied(),
                value: vid,
                property: b.property.clone(),
            });
        }
    }
    // Require exact public typed object sets/order for every qualified slice.
    for (kind, subtype, actual) in [
        (
            b"Geometry".as_slice(),
            b"Mesh".as_slice(),
            meshes.iter().map(|m| m.source).collect::<Vec<_>>(),
        ),
        (
            b"Deformer".as_slice(),
            b"Skin".as_slice(),
            skins.iter().map(|m| m.source).collect::<Vec<_>>(),
        ),
        (
            b"Deformer".as_slice(),
            b"Cluster".as_slice(),
            clusters.iter().map(|m| m.source).collect::<Vec<_>>(),
        ),
    ] {
        let expected = evidence
            .objects
            .iter()
            .filter(|o| o.kind == kind && o.subtype == subtype)
            .map(|o| o.id)
            .collect::<Vec<_>>();
        if actual != expected {
            return Err(Error::InvalidAssociation(
                "projected source object set/order mismatch",
            ));
        }
    }
    Ok(Diagnostic {
        evidence,
        scene,
        nodes,
        meshes,
        clusters,
        skins,
        tracks,
        blockers,
    })
}

#[cfg(test)]
mod texture_sampler_provenance_tests {
    use super::*;
    fn prop<'a>(p: &'a [Property], name: &[u8]) -> &'a [Scalar] {
        &p.iter()
            .find(|q| q.name == name)
            .expect("exact authored property")
            .values
    }
    #[test]
    fn actual_layered_texture_template_and_per_object_flags_are_distinct() {
        for bytes in [
            include_bytes!("../tests/fixtures/fixture-extended-texture-layered.fbx").as_slice(),
            include_bytes!("../tests/fixtures/fixture-layered-combined-multi-uv.fbx").as_slice(),
        ] {
            let d=acquire_texture_sampler_evidence(bytes).unwrap();
            let template=d.evidence.file_texture_template.as_ref().unwrap();
            for (name,expected) in [
                (b"TextureTypeUse".as_slice(),0),
                (b"AlphaSource",2),(b"PremultiplyAlpha",1),(b"CurrentTextureBlendMode",1),
                (b"CurrentMappingType",0),(b"WrapModeU",0),(b"WrapModeV",0),
                (b"UVSwap",0),(b"UseMaterial",0),(b"UseMipMap",0)
            ] {
                assert_eq!(prop(template,name)[0].integer(),Some(expected),"{name:?}");
            }
            assert_eq!(prop(template,b"Texture alpha")[0].numeric(),1.);
            for name in [b"TextureRotationPivot".as_slice(),b"TextureScalingPivot"] {
                assert_eq!(prop(template,name).iter().map(Scalar::numeric).collect::<Vec<_>>(),vec![0.;3]);
            }
            let files=d.evidence.objects.iter().filter(|o|o.kind==b"Texture").collect::<Vec<_>>();
            assert_eq!(files.len(),2);
            for f in files {
                assert_eq!(prop(&f.properties,b"UseMaterial")[0].integer(),Some(1));
                // No fabricated override of a template value.
                assert!(f.properties.iter().all(|p| p.name != b"AlphaSource"));
            }
            let normal=acquire(bytes).unwrap();
            assert!(normal.evidence.file_texture_template.is_none());
            assert!(normal.evidence.objects.iter().filter(|o|o.kind==b"Texture").all(|o|o.properties.iter().all(|p|matches!(p.name.as_slice(),b"Translation"|b"Scaling"|b"Rotation"))));
        }
    }
    #[test]
    fn malformed_layer_array_refused_before_sampler_acquisition() {
        let bytes = include_bytes!(
            "../tests/fixtures/fixture-layered-nonfinite-alpha.fbx"
        );
        assert!(acquire_texture_sampler_evidence(bytes).is_err());
    }
}
