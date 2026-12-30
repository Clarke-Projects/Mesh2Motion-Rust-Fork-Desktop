//! Preflight for the existing decoder's strict contained-GLB entry point.
//! No second byte parser, accessor decoder, external resource resolver, or scene
//! projection. Legacy renderer calls do not use these stricter checks.

use super::{GlbError, BIN_CHUNK, JSON_CHUNK, MAX_ACCESSOR_COUNT};
use serde_json::Value;
use std::collections::BTreeSet;

const MESHOPT: &str = "EXT_meshopt_compression";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrictErrorKind {
    Malformed,
    Unsupported,
    ResourceLimit,
    MissingResource,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrictGlbError {
    Codec(GlbError),
    Preflight {
        kind: StrictErrorKind,
        location: String,
        detail: &'static str,
    },
}
impl std::fmt::Display for StrictGlbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Codec(error) => error.fmt(f),
            Self::Preflight {
                kind,
                location,
                detail,
            } => write!(f, "{kind:?} at {location}: {detail}"),
        }
    }
}
impl std::error::Error for StrictGlbError {}
impl From<GlbError> for StrictGlbError {
    fn from(value: GlbError) -> Self {
        Self::Codec(value)
    }
}
impl StrictGlbError {
    pub(super) fn into_legacy(self) -> GlbError {
        match self {
            Self::Codec(error) => error,
            error => GlbError::InvalidScene(error.to_string()),
        }
    }
}

/// Bounded opt-in decoder limits, independent of renderer/scene limits. The
/// accessor budget accounts for expanded output of *all* declared accessors.
#[derive(Debug, Clone, Copy)]
pub struct StrictLimits {
    pub input_bytes: usize,
    pub json_bytes: usize,
    pub decoded_bytes: usize,
    pub accessor_bytes: usize,
    pub records: usize,
}
impl Default for StrictLimits {
    fn default() -> Self {
        Self {
            input_bytes: 128 * 1024 * 1024,
            json_bytes: 16 * 1024 * 1024,
            decoded_bytes: 128 * 1024 * 1024,
            accessor_bytes: 256 * 1024 * 1024,
            records: 100_000,
        }
    }
}

fn err(kind: StrictErrorKind, location: &str, detail: &'static str) -> StrictGlbError {
    StrictGlbError::Preflight {
        kind,
        location: location.to_owned(),
        detail,
    }
}
pub(super) fn malformed(location: &str, detail: &'static str) -> StrictGlbError {
    err(StrictErrorKind::Malformed, location, detail)
}
fn unsupported(location: &str, detail: &'static str) -> StrictGlbError {
    err(StrictErrorKind::Unsupported, location, detail)
}
fn limit(location: &str, detail: &'static str) -> StrictGlbError {
    err(StrictErrorKind::ResourceLimit, location, detail)
}

pub(super) fn check_input_budget(data: &[u8], limits: &StrictLimits) -> Result<(), StrictGlbError> {
    if data.len() > limits.input_bytes {
        return Err(limit("header", "input byte budget exceeded"));
    }
    Ok(())
}

pub(super) fn check_chunk(
    kind: u32,
    length: usize,
    has_json: bool,
    has_bin: bool,
    limits: &StrictLimits,
) -> Result<(), StrictGlbError> {
    if length == 0 || !length.is_multiple_of(4) {
        return Err(malformed(
            "chunks",
            "chunk length must be nonzero and four-byte aligned",
        ));
    }
    match kind {
        JSON_CHUNK if !has_json && !has_bin => {
            if length > limits.json_bytes {
                return Err(limit("chunks.JSON", "JSON byte budget exceeded"));
            }
        }
        BIN_CHUNK if has_json && !has_bin => {
            if length > limits.decoded_bytes {
                return Err(limit("chunks.BIN", "initial BIN byte budget exceeded"));
            }
        }
        JSON_CHUNK | BIN_CHUNK => {
            return Err(malformed("chunks", "duplicate or out-of-order chunk"))
        }
        _ => return Err(unsupported("chunks", "unknown chunk type")),
    }
    Ok(())
}

fn array<'a>(object: &'a Value, key: &str, at: &str) -> Result<&'a [Value], StrictGlbError> {
    match object.get(key) {
        None => Ok(&[]),
        Some(value) => value
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| malformed(at, "expected array")),
    }
}
fn number(
    object: &Value,
    key: &str,
    default: Option<usize>,
    at: &str,
) -> Result<usize, StrictGlbError> {
    match object.get(key) {
        Some(value) => value
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or_else(|| malformed(at, "expected bounded unsigned integer")),
        None => default.ok_or_else(|| malformed(at, "required integer missing")),
    }
}
fn optional_bool(object: &Value, key: &str, at: &str) -> Result<bool, StrictGlbError> {
    match object.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| malformed(at, "expected boolean")),
        None => Ok(false),
    }
}
fn require_object(value: &Value, at: &str) -> Result<(), StrictGlbError> {
    if !value.is_object() {
        return Err(malformed(at, "expected object"));
    }
    Ok(())
}
fn span(offset: usize, length: usize, available: usize, at: &str) -> Result<(), StrictGlbError> {
    if length == 0 || offset.checked_add(length).is_none_or(|end| end > available) {
        return Err(malformed(
            at,
            "byte span exceeds declared range or is empty",
        ));
    }
    Ok(())
}

const IOR: &str = "KHR_materials_ior";
const SPECULAR: &str = "KHR_materials_specular";
const CLEARCOAT: &str = "KHR_materials_clearcoat";
const TEXTURE_TRANSFORM: &str = "KHR_texture_transform";
const MESH_QUANTIZATION: &str = "KHR_mesh_quantization";

fn allowed_extension(name: &str) -> bool {
    matches!(
        name,
        MESHOPT | IOR | SPECULAR | CLEARCOAT | TEXTURE_TRANSFORM | MESH_QUANTIZATION
    )
}
fn extension_list<'a>(json: &'a Value, key: &str) -> Result<BTreeSet<&'a str>, StrictGlbError> {
    let list = array(json, key, key)?;
    let mut declared = BTreeSet::new();
    for name in list {
        let name = name
            .as_str()
            .ok_or_else(|| malformed(key, "expected extension name"))?;
        if !allowed_extension(name) {
            return Err(unsupported(
                key,
                "extension is not supported by strict codec profile",
            ));
        }
        if !declared.insert(name) {
            return Err(malformed(key, "duplicate extension name"));
        }
    }
    Ok(declared)
}

fn direct_array_entry(path: &str, array: &str) -> bool {
    path.strip_prefix(array)
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|byte| byte.is_ascii_digit()))
}
fn pointer_segment(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}
fn finite_range(
    value: &Value,
    at: &str,
    predicate: impl Fn(f64) -> bool,
) -> Result<(), StrictGlbError> {
    if !value
        .as_f64()
        .is_some_and(|v| v.is_finite() && predicate(v))
    {
        return Err(malformed(at, "invalid material extension numeric value"));
    }
    Ok(())
}
fn check_extension_texture_info(
    value: &Value,
    at: &str,
    normal: bool,
    texture_count: usize,
) -> Result<(), StrictGlbError> {
    let fields = value
        .as_object()
        .ok_or_else(|| malformed(at, "expected textureInfo object"))?;
    for (field, v) in fields {
        let field_at = format!("{at}/{}", pointer_segment(field));
        match field.as_str() {
            "index" | "texCoord" => {
                number(value, field, None, &field_at)?;
            }
            "scale" if normal => finite_range(v, &field_at, |_| true)?,
            "extras" | "extensions" => {}
            _ => {
                return Err(unsupported(
                    &field_at,
                    "unsupported material extension textureInfo field",
                ))
            }
        }
    }
    if number(value, "index", None, at)? >= texture_count {
        return Err(malformed(
            at,
            "material extension texture index outside texture table",
        ));
    }
    Ok(())
}
/// Exact material extension fields we can retain in the shared scene domain.
fn check_material_extension(
    name: &str,
    payload: &Value,
    at: &str,
    texture_count: usize,
) -> Result<(), StrictGlbError> {
    let fields = payload
        .as_object()
        .ok_or_else(|| malformed(at, "expected material extension object"))?;
    for (field, value) in fields {
        let field_at = format!("{at}/{}", pointer_segment(field));
        match (name, field.as_str()) {
            (_, "extras") => {}
            (IOR, "ior") => finite_range(value, &field_at, |v| v == 0. || v >= 1.)?,
            (SPECULAR, "specularFactor")
            | (CLEARCOAT, "clearcoatFactor" | "clearcoatRoughnessFactor") => {
                finite_range(value, &field_at, |v| (0. ..=1.).contains(&v))?
            }
            (SPECULAR, "specularColorFactor") => {
                let rgb = value
                    .as_array()
                    .filter(|v| v.len() == 3)
                    .ok_or_else(|| malformed(&field_at, "specular color factor must be RGB"))?;
                for v in rgb {
                    finite_range(v, &field_at, |v| v >= 0.)?;
                }
            }
            (SPECULAR, "specularTexture" | "specularColorTexture")
            | (CLEARCOAT, "clearcoatTexture" | "clearcoatRoughnessTexture") => {
                check_extension_texture_info(value, &field_at, false, texture_count)?
            }
            (CLEARCOAT, "clearcoatNormalTexture") => {
                check_extension_texture_info(value, &field_at, true, texture_count)?
            }
            _ => {
                return Err(unsupported(
                    &field_at,
                    "unsupported material extension field",
                ))
            }
        }
    }
    Ok(())
}

fn material_texture_info_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/materials/") else {
        return false;
    };
    let Some((id, tail)) = rest.split_once('/') else {
        return false;
    };
    if id.is_empty() || !id.bytes().all(|v| v.is_ascii_digit()) {
        return false;
    }
    matches!(
        tail,
        "pbrMetallicRoughness/baseColorTexture"
            | "pbrMetallicRoughness/metallicRoughnessTexture"
            | "normalTexture"
            | "occlusionTexture"
            | "emissiveTexture"
            | "extensions/KHR_materials_specular/specularTexture"
            | "extensions/KHR_materials_specular/specularColorTexture"
            | "extensions/KHR_materials_clearcoat/clearcoatTexture"
            | "extensions/KHR_materials_clearcoat/clearcoatRoughnessTexture"
            | "extensions/KHR_materials_clearcoat/clearcoatNormalTexture"
    )
}
fn check_texture_transform(payload: &Value, at: &str) -> Result<(), StrictGlbError> {
    for (field, v) in payload
        .as_object()
        .ok_or_else(|| malformed(at, "expected texture transform object"))?
    {
        let at = format!("{at}/{field}");
        match field.as_str() {
            "offset" | "scale" => {
                let a = v
                    .as_array()
                    .filter(|v| v.len() == 2)
                    .ok_or_else(|| malformed(&at, "expected texture transform vec2"))?;
                for x in a {
                    finite_range(x, &at, |_| true)?;
                }
            }
            "rotation" => finite_range(v, &at, |_| true)?,
            "texCoord" => {
                if v.as_u64().is_none_or(|v| v > u16::MAX as u64) {
                    return Err(malformed(&at, "invalid texture coordinate override"));
                }
            }
            "extras" => {}
            _ => return Err(unsupported(&at, "unsupported texture transform field")),
        }
    }
    Ok(())
}
/// Traverse actual extension dictionaries, not application extras. Exact
/// extension names and JSON-pointer locations are required; material payloads
/// are checked field-by-field, and nested extension dictionaries fail closed.
fn inspect_extensions(
    value: &Value,
    path: &str,
    used: &BTreeSet<&str>,
    texture_count: usize,
) -> Result<(), StrictGlbError> {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                if key == "extras" {
                    continue;
                }
                let at = format!("{path}/{}", pointer_segment(key));
                if key == "extensions" {
                    let extensions = child
                        .as_object()
                        .ok_or_else(|| malformed(&at, "expected extension dictionary"))?;
                    for (extension, payload) in extensions {
                        let extension_at = format!("{at}/{}", pointer_segment(extension));
                        if !allowed_extension(extension) {
                            return Err(unsupported(
                                &extension_at,
                                "extension is not supported by strict codec profile",
                            ));
                        }
                        if !used.contains(extension.as_str()) {
                            return Err(malformed(
                                &extension_at,
                                "extension not declared in extensionsUsed",
                            ));
                        }
                        require_object(payload, &extension_at)?;
                        match extension.as_str() {
                            MESHOPT
                                if direct_array_entry(path, "/buffers/")
                                    || direct_array_entry(path, "/bufferViews/") => {}
                            IOR | SPECULAR | CLEARCOAT
                                if direct_array_entry(path, "/materials/") =>
                            {
                                check_material_extension(
                                    extension,
                                    payload,
                                    &extension_at,
                                    texture_count,
                                )?
                            }
                            TEXTURE_TRANSFORM if material_texture_info_path(path) => {
                                check_texture_transform(payload, &extension_at)?
                            }
                            _ => {
                                return Err(unsupported(
                                    &extension_at,
                                    "extension at unsupported location",
                                ))
                            }
                        }
                        inspect_extensions(payload, &extension_at, used, texture_count)?;
                    }
                } else {
                    inspect_extensions(child, &at, used, texture_count)?;
                }
            }
        }
        Value::Array(values) => {
            for (index, child) in values.iter().enumerate() {
                inspect_extensions(child, &format!("{path}/{index}"), used, texture_count)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Resolved sparse rows: ranges only from validated original physical views
/// or a decoder-produced appended view receipt, never untrusted rewritten JSON.
#[derive(Debug)]
pub(super) struct SparseLayout {
    pub indices: std::ops::Range<usize>,
    pub values: std::ops::Range<usize>,
    pub index_width: usize,
    pub component_width: usize,
    pub components: usize,
    pub component_type: usize,
    pub normalized: bool,
}

#[derive(Debug)]
struct SparseView {
    index: usize,
    start: usize,
    length: usize,
    stride: Option<usize>,
    compressed: bool,
}
#[derive(Debug)]
struct SparseSpan {
    view: SparseView,
    relative: std::ops::Range<usize>,
}
/// Metadata-only sparse preflight on original interval declarations. No BIN
/// content is read until all referenced compressed views have decoded.
#[derive(Debug)]
pub(super) struct SparsePlan {
    base: Option<SparseSpan>,
    indices: SparseSpan,
    values: SparseSpan,
    count: usize,
    index_width: usize,
    component_width: usize,
    components: usize,
    component_type: usize,
    normalized: bool,
}

impl SparsePlan {
    pub(super) fn needs_decode(&self) -> bool {
        self.base.as_ref().is_some_and(|p| p.view.compressed)
            || self.indices.view.compressed
            || self.values.view.compressed
    }
}

pub(super) fn sparse_index(bytes: &[u8]) -> usize {
    match bytes {
        [a] => usize::from(*a),
        [a, b] => usize::from(u16::from_le_bytes([*a, *b])),
        [a, b, c, d] => u32::from_le_bytes([*a, *b, *c, *d]) as usize,
        _ => unreachable!("validated sparse index width"),
    }
}

fn sparse_view(
    json: &Value,
    part: &Value,
    bin_len: usize,
    tight: bool,
    at: &str,
) -> Result<SparseView, StrictGlbError> {
    let index = number(part, "bufferView", None, at)?;
    let view = array(json, "bufferViews", "/bufferViews")?
        .get(index)
        .ok_or_else(|| malformed(at, "missing sparse bufferView reference"))?;
    require_object(view, at)?;
    let compressed = match view.get("extensions") {
        None => false,
        Some(v) => {
            let extensions = v
                .as_object()
                .ok_or_else(|| malformed(at, "invalid sparse view extensions"))?;
            if extensions.is_empty() {
                false
            } else if extensions.len() == 1 && extensions.contains_key(MESHOPT) {
                true
            } else {
                return Err(unsupported(at, "unsupported sparse bufferView extension"));
            }
        }
    };
    let buffer_index = number(view, "buffer", None, at)?;
    if (!compressed && buffer_index != 0) || buffer_index > 1 {
        return Err(unsupported(
            at,
            "sparse bufferView must reference physical BIN or declared meshopt fallback",
        ));
    }
    // Strict metadata validates all compressed view declarations, source
    // spans, codec strides/counts and aggregate budgets before this plan.
    // For ordinary physical sparse views retain the same independent bounds.
    let buffers = array(json, "buffers", "/buffers")?;
    let physical = buffers
        .first()
        .ok_or_else(|| malformed(at, "missing physical BIN buffer"))?;
    require_object(physical, at)?;
    if physical.get("uri").is_some()
        || physical
            .get("extensions")
            .is_some_and(|v| v.as_object().is_none_or(|o| !o.is_empty()))
    {
        return Err(unsupported(
            at,
            "sparse buffer must be contained physical BIN",
        ));
    }
    if number(physical, "byteLength", None, at)? > bin_len {
        return Err(malformed(
            at,
            "physical BIN length is shorter than its declaration",
        ));
    }
    let buffer = buffers
        .get(buffer_index)
        .ok_or_else(|| malformed(at, "missing sparse parent buffer"))?;
    if buffer_index == 1
        && (!compressed
            || buffer.get("uri").is_some()
            || buffer["extensions"][MESHOPT]["fallback"].as_bool() != Some(true))
    {
        return Err(unsupported(
            at,
            "sparse virtual parent is not a meshopt fallback",
        ));
    }
    let declared = number(buffer, "byteLength", None, at)?;
    let start = number(view, "byteOffset", Some(0), at)?;
    let length = number(view, "byteLength", None, at)?;
    span(start, length, declared, at)?;
    let stride = view
        .get("byteStride")
        .map(|_| number(view, "byteStride", None, at))
        .transpose()?;
    if tight && (stride.is_some() || view.get("target").is_some()) {
        return Err(malformed(
            at,
            "sparse indices/values views cannot declare byteStride or target",
        ));
    }
    if stride.is_some_and(|s| !(4..=252).contains(&s) || !s.is_multiple_of(4)) {
        return Err(malformed(at, "invalid sparse base view stride"));
    }
    Ok(SparseView {
        index,
        start,
        length,
        stride,
        compressed,
    })
}

fn sparse_span(
    view: SparseView,
    part: &Value,
    count: usize,
    row_width: usize,
    alignment: usize,
    stride: usize,
    at: &str,
) -> Result<SparseSpan, StrictGlbError> {
    let start = view.start;
    let view_len = view.length;
    let offset = number(part, "byteOffset", Some(0), at)?;
    let begin = start
        .checked_add(offset)
        .ok_or_else(|| malformed(at, "sparse data offset overflow"))?;
    if !offset.is_multiple_of(alignment)
        || !begin.is_multiple_of(alignment)
        || stride < row_width
        || !stride.is_multiple_of(alignment)
    {
        return Err(malformed(at, "invalid sparse data alignment or stride"));
    }
    let bytes = (count - 1)
        .checked_mul(stride)
        .and_then(|n| n.checked_add(row_width))
        .ok_or_else(|| malformed(at, "sparse data extent overflow"))?;
    span(offset, bytes, view_len, at)?;
    let end = offset
        .checked_add(bytes)
        .ok_or_else(|| malformed(at, "sparse data end overflow"))?;
    Ok(SparseSpan {
        view,
        relative: offset..end,
    })
}

pub(super) fn sparse_plan(
    json: &Value,
    accessor: &Value,
    bin_len: usize,
    at: &str,
) -> Result<Option<SparsePlan>, StrictGlbError> {
    let Some(sparse) = accessor.get("sparse") else {
        return Ok(None);
    };
    let sat = format!("{at}/sparse");
    require_object(sparse, &sat)?;
    let components = match accessor.get("type").and_then(Value::as_str) {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        Some("MAT4") => 16,
        _ => return Err(unsupported(at, "unsupported sparse accessor shape")),
    };
    let component_type = number(accessor, "componentType", None, at)?;
    let component_width = match component_type {
        5120 | 5121 => 1,
        5122 | 5123 => 2,
        5125 | 5126 => 4,
        _ => {
            return Err(unsupported(
                at,
                "unsupported sparse accessor component type",
            ))
        }
    };
    if components == 16 && component_type != 5126 {
        return Err(unsupported(at, "only float sparse MAT4 supported"));
    }
    let normalized = optional_bool(accessor, "normalized", at)?;
    if normalized && matches!(component_type, 5125 | 5126) {
        return Err(malformed(
            at,
            "normalization is not defined for component type",
        ));
    }
    let count = number(accessor, "count", None, at)?;
    if count == 0 || count > MAX_ACCESSOR_COUNT {
        return Err(limit(at, "accessor count outside decoder budget"));
    }
    let n = number(sparse, "count", None, &sat)?;
    if n == 0 || n > count {
        return Err(malformed(
            &sat,
            "sparse count must be between one and accessor count",
        ));
    }
    let row_width = component_width * components;

    let base = if accessor.get("bufferView").is_some() {
        let view = sparse_view(json, accessor, bin_len, false, at)?;
        let stride = view.stride.unwrap_or(row_width);
        Some(sparse_span(
            view,
            accessor,
            count,
            row_width,
            component_width,
            stride,
            at,
        )?)
    } else if accessor.get("byteOffset").is_some() {
        return Err(malformed(
            at,
            "implicit zero accessor cannot declare byteOffset",
        ));
    } else {
        None
    };

    let iat = format!("{sat}/indices");
    let indices = sparse
        .get("indices")
        .ok_or_else(|| malformed(&iat, "missing sparse indices"))?;
    require_object(indices, &iat)?;
    let index_width = match number(indices, "componentType", None, &iat)? {
        5121 => 1,
        5123 => 2,
        5125 => 4,
        _ => {
            return Err(unsupported(
                &iat,
                "sparse indices require unsigned byte, short or int",
            ))
        }
    };
    let view = sparse_view(json, indices, bin_len, true, &iat)?;
    let indices = sparse_span(
        view,
        indices,
        n,
        index_width,
        index_width,
        index_width,
        &iat,
    )?;
    let vat = format!("{sat}/values");
    let values = sparse
        .get("values")
        .ok_or_else(|| malformed(&vat, "missing sparse values"))?;
    require_object(values, &vat)?;
    let view = sparse_view(json, values, bin_len, true, &vat)?;
    let values = sparse_span(view, values, n, row_width, component_width, row_width, &vat)?;
    Ok(Some(SparsePlan {
        base,
        indices,
        values,
        count,
        index_width,
        component_width,
        components,
        component_type,
        normalized,
    }))
}

fn resolve_span(
    span: &SparseSpan,
    decoded: &std::collections::BTreeMap<usize, std::ops::Range<usize>>,
    bin_len: usize,
    at: &str,
) -> Result<std::ops::Range<usize>, StrictGlbError> {
    let start = if span.view.compressed {
        let receipt = decoded
            .get(&span.view.index)
            .ok_or_else(|| malformed(at, "missing decoded sparse view receipt"))?;
        if receipt.len() != span.view.length {
            return Err(malformed(
                at,
                "decoded sparse view extent differs from parent",
            ));
        }
        receipt.start
    } else {
        span.view.start
    };
    let a = start
        .checked_add(span.relative.start)
        .ok_or_else(|| malformed(at, "sparse decoded start overflow"))?;
    let b = start
        .checked_add(span.relative.end)
        .filter(|n| *n <= bin_len)
        .ok_or_else(|| malformed(at, "sparse decoded span outside BIN"))?;
    Ok(a..b)
}

pub(super) fn resolve_sparse_plan(
    plan: SparsePlan,
    decoded: &std::collections::BTreeMap<usize, std::ops::Range<usize>>,
    bin: &[u8],
    at: &str,
) -> Result<SparseLayout, StrictGlbError> {
    if let Some(base) = &plan.base {
        resolve_span(base, decoded, bin.len(), at)?;
    }
    let iat = format!("{at}/sparse/indices");
    let vat = format!("{at}/sparse/values");
    let indices = resolve_span(&plan.indices, decoded, bin.len(), &iat)?;
    let values = resolve_span(&plan.values, decoded, bin.len(), &vat)?;
    let mut previous = None;
    for bytes in bin[indices.clone()].chunks_exact(plan.index_width) {
        let i = sparse_index(bytes);
        if i >= plan.count || previous.is_some_and(|p| i <= p) {
            return Err(malformed(
                &iat,
                "sparse indices must be strictly increasing and in range",
            ));
        }
        previous = Some(i);
    }
    if plan.component_type == 5126
        && bin[values.clone()]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|b| !f32::from_le_bytes(*b).is_finite())
    {
        return Err(malformed(&vat, "nonfinite sparse float value"));
    }
    Ok(SparseLayout {
        indices,
        values,
        index_width: plan.index_width,
        component_width: plan.component_width,
        components: plan.components,
        component_type: plan.component_type,
        normalized: plan.normalized,
    })
}

// KHR_mesh_quantization is declaration-only. A narrow, explicit subset
// supports normalized signed BYTE/SHORT base normals/tangents; other geometry
// retains the pre-existing core glTF component restrictions. Do not equate
// recognizing the extension name with supporting its entire semantic table.
fn validate_mesh_quantization_subset(json: &Value) -> Result<(), StrictGlbError> {
    let accessors = array(json, "accessors", "/accessors")?;
    for (mi, mesh) in array(json, "meshes", "/meshes")?.iter().enumerate() {
        for (pi, primitive) in array(mesh, "primitives", "/meshes/primitives")?
            .iter()
            .enumerate()
        {
            let at = format!("/meshes/{mi}/primitives/{pi}");
            if let Some(attrs) = primitive.get("attributes") {
                let attrs = attrs
                    .as_object()
                    .ok_or_else(|| malformed(&at, "invalid primitive attribute dictionary"))?;
                for (semantic, value) in attrs {
                    let path = format!("{at}/attributes/{}", pointer_segment(semantic));
                    let index = value
                        .as_u64()
                        .and_then(|v| usize::try_from(v).ok())
                        .ok_or_else(|| malformed(&path, "invalid accessor reference"))?;
                    let a = accessors
                        .get(index)
                        .ok_or_else(|| malformed(&path, "missing accessor reference"))?;
                    let component = number(a, "componentType", None, &path)?;
                    let normalized = optional_bool(a, "normalized", &path)?;
                    let core_float = component == 5126 && !normalized;
                    let valid = match semantic.as_str() {
                        "POSITION" => core_float,
                        "NORMAL" | "TANGENT" => {
                            core_float || (normalized && matches!(component, 5120 | 5122))
                        }
                        s if s.starts_with("TEXCOORD_") => {
                            core_float || (normalized && matches!(component, 5121 | 5123))
                        }
                        _ => !matches!(component, 5120 | 5122),
                    };
                    if !valid {
                        return Err(unsupported(&path,"KHR_mesh_quantization attribute outside supported normalized base NORMAL/TANGENT subset"));
                    }
                }
            }
            for (ti, target) in array(primitive, "targets", &at)?.iter().enumerate() {
                let target = target
                    .as_object()
                    .ok_or_else(|| malformed(&at, "invalid morph target attributes"))?;
                for (semantic, value) in target {
                    let path = format!("{at}/targets/{ti}/{}", pointer_segment(semantic));
                    let index = value
                        .as_u64()
                        .and_then(|v| usize::try_from(v).ok())
                        .ok_or_else(|| malformed(&path, "invalid accessor reference"))?;
                    let a = accessors
                        .get(index)
                        .ok_or_else(|| malformed(&path, "missing accessor reference"))?;
                    if number(a, "componentType", None, &path)? != 5126
                        || optional_bool(a, "normalized", &path)?
                    {
                        return Err(unsupported(
                            &path,
                            "quantized morph target deltas not supported",
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

pub(super) fn validate_metadata(
    json: &Value,
    bin: &[u8],
    limits: &StrictLimits,
) -> Result<Vec<(usize, SparsePlan)>, StrictGlbError> {
    let bin_len = bin.len();
    require_object(json, "/")?;
    let asset = json
        .get("asset")
        .ok_or_else(|| malformed("/asset", "asset metadata missing"))?;
    require_object(asset, "/asset")?;
    if asset.get("version").and_then(Value::as_str) != Some("2.0")
        || asset
            .get("minVersion")
            .is_some_and(|v| v.as_str() != Some("2.0"))
    {
        return Err(unsupported("/asset", "only glTF 2.0 is supported"));
    }
    let used = extension_list(json, "extensionsUsed")?;
    let required = extension_list(json, "extensionsRequired")?;
    if !required.is_subset(&used) {
        return Err(malformed(
            "extensionsRequired",
            "required extension not declared as used",
        ));
    }
    if used.contains(MESH_QUANTIZATION) && !required.contains(MESH_QUANTIZATION) {
        return Err(malformed(
            "extensionsRequired",
            "KHR_mesh_quantization must be required",
        ));
    }
    let mut records = 0usize;
    for key in [
        "accessors",
        "animations",
        "buffers",
        "bufferViews",
        "cameras",
        "images",
        "materials",
        "meshes",
        "nodes",
        "samplers",
        "scenes",
        "skins",
        "textures",
    ] {
        let entries = array(json, key, key)?;
        records = records
            .checked_add(entries.len())
            .filter(|n| *n <= limits.records)
            .ok_or_else(|| limit(key, "top-level record budget exceeded"))?;
        for entry in entries {
            require_object(entry, key)?;
        }
    }
    inspect_extensions(json, "", &used, array(json, "textures", "/textures")?.len())?;
    if used.contains(MESH_QUANTIZATION) {
        validate_mesh_quantization_subset(json)?;
    }
    let buffers = array(json, "buffers", "/buffers")?;
    if buffers.len() > 2 {
        return Err(unsupported(
            "/buffers",
            "only contained BIN and one virtual meshopt fallback buffer supported",
        ));
    }
    let mut buffer_lengths = Vec::with_capacity(buffers.len());
    for (index, buffer) in buffers.iter().enumerate() {
        let at = format!("/buffers/{index}");
        if buffer.get("uri").is_some() {
            return Err(err(
                StrictErrorKind::MissingResource,
                &at,
                "external or data URI buffer is outside contained profile",
            ));
        }
        let length = number(buffer, "byteLength", None, &at)?;
        if length == 0 {
            return Err(malformed(&at, "empty buffer"));
        }
        let fallback_extension = buffer.get("extensions").and_then(|e| e.get(MESHOPT));
        if index == 0 {
            if fallback_extension.is_some() {
                return Err(unsupported(
                    &at,
                    "physical BIN buffer cannot be virtual fallback",
                ));
            }
            if length > bin_len || bin_len - length > 3 {
                return Err(malformed(
                    &at,
                    "BIN length does not match declared buffer plus alignment padding",
                ));
            }
        } else if !required.contains(MESHOPT)
            || fallback_extension
                .and_then(|e| e.get("fallback"))
                .and_then(Value::as_bool)
                != Some(true)
        {
            return Err(unsupported(
                &at,
                "second buffer must be a required meshopt virtual fallback",
            ));
        }
        buffer_lengths.push(length);
    }
    if buffers.is_empty() && bin_len != 0 {
        return Err(malformed(
            "/buffers",
            "BIN chunk without buffer declaration",
        ));
    }

    let views = array(json, "bufferViews", "/bufferViews")?;
    let mut lengths_strides = Vec::with_capacity(views.len());
    let mut decoded_total = bin_len;
    for (index, view) in views.iter().enumerate() {
        let at = format!("/bufferViews/{index}");
        let buffer = number(view, "buffer", None, &at)?;
        let offset = number(view, "byteOffset", Some(0), &at)?;
        let length = number(view, "byteLength", None, &at)?;
        let declared = *buffer_lengths
            .get(buffer)
            .ok_or_else(|| malformed(&at, "missing buffer reference"))?;
        span(offset, length, declared, &at)?;
        let stride = view
            .get("byteStride")
            .map(|_| number(view, "byteStride", None, &at))
            .transpose()?;
        if stride.is_some_and(|s| !(4..=252).contains(&s) || !s.is_multiple_of(4)) {
            return Err(malformed(&at, "invalid declared view stride"));
        }
        let compression = view.get("extensions").and_then(|e| e.get(MESHOPT));
        if let Some(compression) = compression {
            let at = format!("{at}/extensions/{MESHOPT}");
            let source = number(compression, "buffer", None, &at)?;
            if source != 0 || buffer_lengths.is_empty() {
                return Err(unsupported(
                    &at,
                    "meshopt compressed stream must reference physical BIN",
                ));
            }
            span(
                number(compression, "byteOffset", Some(0), &at)?,
                number(compression, "byteLength", None, &at)?,
                buffer_lengths[0],
                &at,
            )?;
            let mode = compression
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| malformed(&at, "missing meshopt mode"))?;
            let codec_stride = number(compression, "byteStride", None, &at)?;
            let count = number(compression, "count", None, &at)?;
            if codec_stride == 0 || count == 0 || stride.is_some_and(|s| s != codec_stride) {
                return Err(malformed(
                    &at,
                    "invalid or inconsistent meshopt stride/count",
                ));
            }
            let filter = match compression.get("filter") {
                None => "NONE",
                Some(value) => value
                    .as_str()
                    .ok_or_else(|| malformed(&at, "invalid meshopt filter"))?,
            };
            match mode {
                "ATTRIBUTES" => {
                    if codec_stride > 256 || !codec_stride.is_multiple_of(4) {
                        return Err(malformed(&at, "invalid meshopt attribute stride"));
                    }
                    if !matches!(filter, "NONE" | "EXPONENTIAL")
                        && !(filter == "QUATERNION" && codec_stride == 8)
                        && !(filter == "OCTAHEDRAL" && matches!(codec_stride, 4 | 8))
                    {
                        return Err(unsupported(&at, "unsupported meshopt filter/stride"));
                    }
                }
                "TRIANGLES" | "INDICES" => {
                    if !matches!(codec_stride, 2 | 4)
                        || stride.is_some()
                        || (mode == "TRIANGLES" && !count.is_multiple_of(3))
                    {
                        return Err(malformed(&at, "invalid meshopt index stride/count"));
                    }
                    if filter != "NONE" {
                        return Err(malformed(&at, "meshopt index mode requires NONE filter"));
                    }
                    if count > MAX_ACCESSOR_COUNT {
                        return Err(limit(&at, "meshopt index count outside decoder budget"));
                    }
                }
                _ => return Err(unsupported(&at, "unsupported meshopt mode")),
            }
            let bytes = codec_stride
                .checked_mul(count)
                .filter(|n| *n <= 32 * 1024 * 1024)
                .ok_or_else(|| limit(&at, "meshopt stream decoded byte budget exceeded"))?;
            if bytes != length {
                return Err(malformed(
                    &at,
                    "decoded extent differs from bufferView byteLength",
                ));
            }
            decoded_total = decoded_total
                .checked_add(3)
                .map(|n| n & !3)
                .and_then(|n| n.checked_add(bytes))
                .filter(|n| *n <= limits.decoded_bytes)
                .ok_or_else(|| limit(&at, "aggregate meshopt decoded byte budget exceeded"))?;
        } else if buffer != 0 {
            return Err(unsupported(
                &at,
                "virtual fallback view lacks compressed stream",
            ));
        }
        lengths_strides.push((length, stride, offset));
    }

    let mut accessor_total = 0usize;
    let mut sparse_plans = Vec::new();
    for (index, accessor) in array(json, "accessors", "/accessors")?.iter().enumerate() {
        let at = format!("/accessors/{index}");
        if let Some(plan) = sparse_plan(json, accessor, bin_len, &at)? {
            sparse_plans.push((index, plan));
        }
        let components = match accessor.get("type").and_then(Value::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => return Err(unsupported(&at, "unsupported accessor shape")),
        };
        let component = number(accessor, "componentType", None, &at)?;
        let size = match component {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return Err(unsupported(&at, "unsupported accessor component type")),
        };
        let normalized = optional_bool(accessor, "normalized", &at)?;
        if normalized && matches!(component, 5125 | 5126) {
            return Err(malformed(
                &at,
                "normalization is not defined for component type",
            ));
        }
        if components == 16 && component != 5126 {
            return Err(unsupported(&at, "only float MAT4 supported"));
        }
        let count = number(accessor, "count", None, &at)?;
        if count == 0 || count > MAX_ACCESSOR_COUNT {
            return Err(limit(&at, "accessor count outside decoder budget"));
        }
        if accessor.get("bufferView").is_none() {
            if accessor.get("byteOffset").is_some() {
                return Err(malformed(
                    &at,
                    "implicit zero accessor cannot declare byteOffset",
                ));
            }
        } else {
            let view = number(accessor, "bufferView", None, &at)?;
            let (length, stride, view_offset) = *lengths_strides
                .get(view)
                .ok_or_else(|| malformed(&at, "missing bufferView reference"))?;
            let element = size * components;
            let stride = stride.unwrap_or(element);
            let offset = number(accessor, "byteOffset", Some(0), &at)?;
            if stride < element
                || !stride.is_multiple_of(size)
                || !offset.is_multiple_of(size)
                || view_offset
                    .checked_add(offset)
                    .is_none_or(|n| !n.is_multiple_of(size))
            {
                return Err(malformed(
                    &at,
                    "invalid accessor stride or component alignment",
                ));
            }
            let bytes = (count - 1)
                .checked_mul(stride)
                .and_then(|n| n.checked_add(element))
                .ok_or_else(|| malformed(&at, "accessor span overflow"))?;
            span(offset, bytes, length, &at)?;
        }
        let expanded_size = if matches!(component, 5120 | 5122) {
            4
        } else {
            size
        };
        accessor_total = count
            .checked_mul(components)
            .and_then(|n| n.checked_mul(expanded_size))
            .and_then(|n| accessor_total.checked_add(n))
            .filter(|n| *n <= limits.accessor_bytes)
            .ok_or_else(|| limit(&at, "aggregate accessor allocation byte budget exceeded"))?;
    }

    for (index, image) in array(json, "images", "/images")?.iter().enumerate() {
        let at = format!("/images/{index}");
        if image.get("uri").is_some() {
            return Err(err(
                StrictErrorKind::MissingResource,
                &at,
                "image URI is outside contained profile",
            ));
        }
        let view = number(image, "bufferView", None, &at)?;
        if view >= views.len() {
            return Err(malformed(&at, "image references missing bufferView"));
        }
        if !matches!(
            image.get("mimeType").and_then(Value::as_str),
            Some("image/png" | "image/jpeg")
        ) {
            return Err(unsupported(&at, "unsupported contained image MIME"));
        }
    }
    Ok(sparse_plans)
}
