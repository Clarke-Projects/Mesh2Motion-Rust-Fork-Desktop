//! Mechanically extracted CPU-only legacy GLB decoder. This deliberately retains
//! current supported envelope/accessor/meshopt semantics and error strings; it
//! does not claim complete glTF validation, general scene mapping, or ownership.
//! No file I/O, rendering, Tauri or network dependencies.

use serde_json::Value;

mod strict;
pub use strict::{StrictErrorKind, StrictGlbError, StrictLimits};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlbError {
    InvalidScene(String),
}
impl std::fmt::Display for GlbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidScene(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for GlbError {}

/// Legacy renderer bound, kept exact across extraction.
pub const MAX_ACCESSOR_COUNT: usize = 4_000_000;

fn checked_row(index: usize, width: usize, len: usize, message: &str) -> Result<usize, GlbError> {
    index
        .checked_mul(width)
        .filter(|offset| offset.checked_add(width).is_some_and(|end| end <= len))
        .ok_or_else(|| GlbError::InvalidScene(message.to_owned()))
}

const GLB_MAGIC: u32 = 0x46546c67;
const JSON_CHUNK: u32 = 0x4e4f534a;
const BIN_CHUNK: u32 = 0x004e4942;

fn normalized_i8(value: i8) -> f32 {
    (f32::from(value) / 127.0).max(-1.0)
}

fn normalized_i16(value: i16) -> f32 {
    (f32::from(value) / 32767.0).max(-1.0)
}

#[derive(Debug)]
pub struct Glb {
    json: Value,
    binary: Vec<u8>,
    /// Cumulative byte offset of each glTF buffer inside the BIN chunk.
    buffer_offsets: Vec<usize>,
    decoded_meshopt: bool,
    sparse_layouts: std::collections::BTreeMap<usize, strict::SparseLayout>,
}

#[derive(Debug, Clone)]
pub enum Accessor {
    Float(Vec<f32>),
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
}

impl Accessor {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Float(values) => values.len(),
            Self::U8(values) => values.len(),
            Self::U16(values) => values.len(),
            Self::U32(values) => values.len(),
        }
    }

    pub fn float2(&self, index: usize) -> Result<[f32; 2], GlbError> {
        match self {
            Self::Float(values) => {
                let offset = checked_row(index, 2, values.len(), "short VEC2 accessor")?;
                Ok([values[offset], values[offset + 1]])
            }
            _ => Err(GlbError::InvalidScene(
                "expected float VEC2 accessor".to_owned(),
            )),
        }
    }

    pub fn color(&self, index: usize, components: usize) -> Result<[f32; 4], GlbError> {
        if !(components == 3 || components == 4) {
            return Err(GlbError::InvalidScene(
                "color accessor must be VEC3 or VEC4".to_owned(),
            ));
        }
        let mut color = [1.0; 4];
        match self {
            Self::Float(values) => {
                let offset = checked_row(index, components, values.len(), "short color accessor")?;
                color[..components].copy_from_slice(&values[offset..offset + components]);
            }
            Self::U8(values) => {
                let offset = checked_row(index, components, values.len(), "short color accessor")?;
                for component in 0..components {
                    color[component] = f32::from(values[offset + component]) / 255.0;
                }
            }
            Self::U16(values) => {
                let offset = checked_row(index, components, values.len(), "short color accessor")?;
                for component in 0..components {
                    color[component] = f32::from(values[offset + component]) / 65535.0;
                }
            }
            Self::U32(_) => {
                return Err(GlbError::InvalidScene(
                    "unsupported integer color accessor".to_owned(),
                ));
            }
        }
        Ok(color)
    }

    pub fn float3(&self, index: usize) -> Result<[f32; 3], GlbError> {
        match self {
            Self::Float(values) => {
                let offset = checked_row(index, 3, values.len(), "short VEC3 accessor")?;
                Ok([values[offset], values[offset + 1], values[offset + 2]])
            }
            _ => Err(GlbError::InvalidScene("expected float accessor".to_owned())),
        }
    }

    pub fn float4(&self, index: usize) -> Result<[f32; 4], GlbError> {
        match self {
            Self::Float(values) => {
                let offset = checked_row(index, 4, values.len(), "short VEC4 accessor")?;
                Ok([
                    values[offset],
                    values[offset + 1],
                    values[offset + 2],
                    values[offset + 3],
                ])
            }
            _ => Err(GlbError::InvalidScene("expected float accessor".to_owned())),
        }
    }

    pub fn mat4(&self, index: usize) -> Result<[f32; 16], GlbError> {
        match self {
            Self::Float(values) => {
                let offset = checked_row(index, 16, values.len(), "short MAT4 accessor")?;
                let mut columns = [0.0; 16];
                columns.copy_from_slice(&values[offset..offset + 16]);
                Ok(columns)
            }
            _ => Err(GlbError::InvalidScene("expected float accessor".to_owned())),
        }
    }

    pub fn u16_4(&self, index: usize) -> Result<[u16; 4], GlbError> {
        match self {
            Self::U8(values) => {
                let offset = checked_row(index, 4, values.len(), "short joint accessor")?;
                Ok([
                    u16::from(values[offset]),
                    u16::from(values[offset + 1]),
                    u16::from(values[offset + 2]),
                    u16::from(values[offset + 3]),
                ])
            }
            Self::U16(values) => {
                let offset = checked_row(index, 4, values.len(), "short joint accessor")?;
                Ok([
                    values[offset],
                    values[offset + 1],
                    values[offset + 2],
                    values[offset + 3],
                ])
            }
            _ => Err(GlbError::InvalidScene("expected u16 accessor".to_owned())),
        }
    }

    pub fn index(&self, index: usize) -> Result<u32, GlbError> {
        match self {
            Self::U8(values) => values
                .get(index)
                .map(|value| u32::from(*value))
                .ok_or_else(|| GlbError::InvalidScene("short index accessor".to_owned())),
            Self::U16(values) => values
                .get(index)
                .map(|value| u32::from(*value))
                .ok_or_else(|| GlbError::InvalidScene("short index accessor".to_owned())),
            Self::U32(values) => values
                .get(index)
                .copied()
                .ok_or_else(|| GlbError::InvalidScene("short index accessor".to_owned())),
            Self::Float(_) => Err(GlbError::InvalidScene("expected index accessor".to_owned())),
        }
    }
}

pub fn parse_glb(data: &[u8]) -> Result<Glb, GlbError> {
    parse_glb_impl(data, None, None).map_err(StrictGlbError::into_legacy)
}

/// Strict contained GLB preflight and decode. The same binary decoder is used;
/// this additionally checks format metadata and allocation budgets before decoding.
pub fn parse_glb_strict(data: &[u8], limits: &StrictLimits) -> Result<Glb, StrictGlbError> {
    parse_glb_impl(data, Some(limits), None)
}

fn has_sparse_meshopt(json: &Value) -> bool {
    let Some(views) = json.get("bufferViews").and_then(Value::as_array) else {
        return false;
    };
    let compressed = |part: &Value| {
        part.get("bufferView")
            .and_then(Value::as_u64)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| views.get(i))
            .and_then(|v| v.get("extensions"))
            .and_then(|e| e.get("EXT_meshopt_compression"))
            .is_some()
    };
    json.get("accessors")
        .and_then(Value::as_array)
        .is_some_and(|accessors| {
            accessors.iter().any(|a| {
                a.get("sparse").is_some_and(|s| {
                    compressed(a)
                        || s.get("indices").is_some_and(compressed)
                        || s.get("values").is_some_and(compressed)
                })
            })
        })
}

fn parse_glb_impl(
    data: &[u8],
    strict: Option<&StrictLimits>,
    materialize: Option<&StrictLimits>,
) -> Result<Glb, StrictGlbError> {
    // Materializing must not ignore/truncate unknown or malformed chunks.
    let legacy_mixed_limits = StrictLimits::default();
    let mut envelope = strict.or(materialize);
    if let Some(limits) = envelope {
        strict::check_input_budget(data, limits)?;
    }
    if data.len() < 20 {
        return Err(GlbError::InvalidScene("GLB header too short".to_owned()).into());
    }
    let magic = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let version = u32::from_le_bytes(data[4..8].try_into().unwrap());
    let total = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    if magic != GLB_MAGIC || version != 2 || total > data.len() {
        return Err(GlbError::InvalidScene("invalid GLB header".to_owned()).into());
    }
    if envelope.is_some() && total != data.len() {
        return Err(strict::malformed(
            "header",
            "declared length must exactly equal input length",
        ));
    }
    let mut offset = 12;
    let mut json: Option<Value> = None;
    let mut binary = Vec::new();
    while offset + 8 <= total {
        let length = u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap()) as usize;
        let kind = u32::from_le_bytes(data[offset + 4..offset + 8].try_into().unwrap());
        offset += 8;
        if length > total.saturating_sub(offset) {
            return Err(GlbError::InvalidScene("GLB chunk out of bounds".to_owned()).into());
        }
        if let Some(limits) = envelope {
            strict::check_chunk(kind, length, json.is_some(), !binary.is_empty(), limits)?;
        }
        let chunk = &data[offset..offset + length];
        match kind {
            JSON_CHUNK => {
                let parsed: Value = serde_json::from_slice(chunk)
                    .map_err(|error| GlbError::InvalidScene(format!("GLB JSON: {error}")))?;
                if envelope.is_none() && has_sparse_meshopt(&parsed) {
                    // Newly admitted mixed legacy inputs use the bounded strict
                    // envelope BEFORE copying any following physical BIN.
                    if offset != 20 || total != data.len() {
                        return Err(strict::malformed(
                            "header",
                            "combined sparse/meshopt requires exact JSON-first contained GLB",
                        ));
                    }
                    strict::check_input_budget(data, &legacy_mixed_limits)?;
                    strict::check_chunk(
                        kind,
                        length,
                        json.is_some(),
                        !binary.is_empty(),
                        &legacy_mixed_limits,
                    )?;
                    envelope = Some(&legacy_mixed_limits);
                }
                json = Some(parsed)
            }
            BIN_CHUNK => binary.extend_from_slice(chunk),
            _ => {}
        }
        offset += length;
    }
    if envelope.is_some() && offset != total {
        return Err(strict::malformed("chunks", "incomplete chunk header"));
    }
    let mut json =
        json.ok_or_else(|| GlbError::InvalidScene("GLB has no JSON chunk".to_owned()))?;
    let has_meshopt = json
        .get("bufferViews")
        .and_then(Value::as_array)
        .is_some_and(|views| {
            views.iter().any(|view| {
                view.get("extensions")
                    .and_then(|ext| ext.get("EXT_meshopt_compression"))
                    .is_some()
            })
        });
    // Export has a smaller output/decompression budget. Only compressed
    // sources require strict codec metadata here; ordinary sources can own
    // unrelated, untouched material extensions beyond the codec's profile.
    let strict = strict
        .or(materialize.filter(|_| has_meshopt))
        .or_else(|| has_sparse_meshopt(&json).then_some(&legacy_mixed_limits));
    let sparse_plans = if let Some(limits) = strict {
        strict::validate_metadata(&json, &binary, limits)?
    } else {
        let mut plans = Vec::new();
        if let Some(accessors) = json.get("accessors").and_then(Value::as_array) {
            for (index, accessor) in accessors.iter().enumerate() {
                if let Some(plan) = strict::sparse_plan(
                    &json,
                    accessor,
                    binary.len(),
                    &format!("/accessors/{index}"),
                )? {
                    plans.push((index, plan));
                }
            }
        }
        plans
    };
    let mut sparse_layouts = std::collections::BTreeMap::new();
    let (pending, physical): (Vec<_>, Vec<_>) = sparse_plans
        .into_iter()
        .partition(|(_, plan)| plan.needs_decode());
    let mut decoded_views = std::collections::BTreeMap::new();
    for (index, plan) in physical {
        let layout = strict::resolve_sparse_plan(
            plan,
            &decoded_views,
            &binary,
            &format!("/accessors/{index}"),
        )?;
        sparse_layouts.insert(index, layout);
    }

    let mut buffer_offsets = Vec::new();
    let mut cursor: usize = 0;
    if let Some(buffers) = json.get("buffers").and_then(Value::as_array) {
        for buffer in buffers {
            buffer_offsets.push(cursor);
            let length = buffer
                .get("byteLength")
                .and_then(Value::as_u64)
                .ok_or_else(|| GlbError::InvalidScene("buffer without byteLength".to_owned()))?
                as usize;
            cursor = cursor
                .checked_add(length)
                .ok_or_else(|| GlbError::InvalidScene("buffer offset overflow".to_owned()))?;
        }
    }
    if cursor > binary.len() && !has_meshopt {
        return Err(GlbError::InvalidScene("buffers exceed BIN chunk".to_owned()).into());
    }
    if has_meshopt {
        let original_bin_len = binary.len();
        let view_count = json["bufferViews"].as_array().map_or(0, Vec::len);
        for index in 0..view_count {
            let Some(compression) = json["bufferViews"][index]
                .get("extensions")
                .and_then(|extensions| extensions.get("EXT_meshopt_compression"))
                .cloned()
            else {
                continue;
            };
            let buffer_index = compression
                .get("buffer")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let source_offset = compression
                .get("byteOffset")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let source_length = compression
                .get("byteLength")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| {
                    GlbError::InvalidScene("meshopt stream without byteLength".to_owned())
                })?;
            let source_base = *buffer_offsets.get(buffer_index).ok_or_else(|| {
                GlbError::InvalidScene("meshopt stream references missing buffer".to_owned())
            })?;
            let source_start = source_base.checked_add(source_offset).ok_or_else(|| {
                GlbError::InvalidScene("meshopt source offset overflow".to_owned())
            })?;
            let source_end = source_start.checked_add(source_length).ok_or_else(|| {
                GlbError::InvalidScene("meshopt source length overflow".to_owned())
            })?;
            let source = binary.get(source_start..source_end).ok_or_else(|| {
                GlbError::InvalidScene("meshopt source exceeds BIN chunk".to_owned())
            })?;
            let mode = compression
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("");
            if !matches!(mode, "ATTRIBUTES" | "TRIANGLES" | "INDICES") {
                return Err(
                    GlbError::InvalidScene(format!("unsupported meshopt mode {mode}")).into(),
                );
            }
            let stride = compression
                .get("byteStride")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| {
                    GlbError::InvalidScene("meshopt attributes without byteStride".to_owned())
                })?;
            let count = compression
                .get("count")
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .ok_or_else(|| {
                    GlbError::InvalidScene("meshopt attributes without count".to_owned())
                })?;
            let expected = stride
                .checked_mul(count)
                .filter(|size| *size <= 32 * 1024 * 1024)
                .ok_or_else(|| {
                    GlbError::InvalidScene("meshopt decoded stream exceeds limit".to_owned())
                })?;
            let filter = match compression.get("filter") {
                Some(v) => v
                    .as_str()
                    .ok_or_else(|| GlbError::InvalidScene("invalid meshopt filter".into()))?,
                None => "NONE",
            };
            if mode != "ATTRIBUTES" || filter == "OCTAHEDRAL" {
                // New index/octahedral routes cannot read a fallback buffer, BIN
                // padding, or newly decoded bytes from another view.
                let declared = json["buffers"][0]["byteLength"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| {
                        GlbError::InvalidScene("missing meshopt physical BIN length".into())
                    })?;
                let parent = &json["bufferViews"][index];
                let parent_buffer = parent["buffer"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .and_then(|i| json["buffers"].get(i))
                    .ok_or_else(|| meshopt_index_error("missing meshopt index parent buffer"))?;
                let parent_length = parent_buffer["byteLength"]
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| {
                        meshopt_index_error("missing meshopt index parent buffer length")
                    })?;
                let parent_offset = match parent.get("byteOffset") {
                    None => 0,
                    Some(v) => v
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or_else(|| {
                            meshopt_index_error("invalid meshopt index parent offset")
                        })?,
                };
                if parent_buffer.get("uri").is_some()
                    || parent_offset
                        .checked_add(expected)
                        .is_none_or(|n| n > parent_length)
                    || compression["buffer"].as_u64() != Some(0)
                    || compression
                        .get("byteOffset")
                        .is_some_and(|v| v.as_u64().and_then(|n| usize::try_from(n).ok()).is_none())
                    || declared > original_bin_len
                    || source_end > declared
                    || parent
                        .get("byteStride")
                        .is_some_and(|v| mode != "ATTRIBUTES" || v.as_u64() != Some(stride as u64))
                    || json["bufferViews"][index]["byteLength"].as_u64() != Some(expected as u64)
                {
                    return Err(GlbError::InvalidScene(
                        "invalid meshopt index/octahedral source or parent view extent".into(),
                    )
                    .into());
                }
                if mode != "ATTRIBUTES" && filter != "NONE" {
                    return Err(GlbError::InvalidScene(
                        "meshopt index mode requires NONE filter".into(),
                    )
                    .into());
                }
                if filter == "OCTAHEDRAL" && (!matches!(stride, 4 | 8) || count == 0) {
                    return Err(GlbError::InvalidScene(
                        "invalid octahedral stride or count".into(),
                    )
                    .into());
                }
                // Strict preflight accounts for all decoded views; keep the
                // same default aggregate cap for newly admitted legacy views.
                if strict.is_none()
                    && binary
                        .len()
                        .checked_add(3)
                        .map(|n| n & !3)
                        .and_then(|n| n.checked_add(expected))
                        .is_none_or(|n| n > StrictLimits::default().decoded_bytes)
                {
                    return Err(GlbError::InvalidScene(
                        "aggregate meshopt index decode budget exceeded".into(),
                    )
                    .into());
                }
            }
            let mut decoded = if mode == "ATTRIBUTES" {
                decode_meshopt_attributes(source, stride, count)?
            } else {
                decode_meshopt_indices(source, mode, stride, count)?
            };
            match filter {
                "NONE" => {}
                "OCTAHEDRAL" if matches!(stride, 4 | 8) => {
                    decode_checked_octahedral(&mut decoded, stride)?;
                }
                "QUATERNION" if stride == 8 => {
                    let (compressed_quaternions, remainder) = decoded.as_chunks::<8>();
                    if !remainder.is_empty() {
                        return Err(GlbError::InvalidScene(
                            "invalid quaternion filter stride".to_owned(),
                        )
                        .into());
                    }
                    let mut quaternions = compressed_quaternions
                        .iter()
                        .map(|pair| {
                            [
                                u16::from_le_bytes([pair[0], pair[1]]),
                                u16::from_le_bytes([pair[2], pair[3]]),
                                u16::from_le_bytes([pair[4], pair[5]]),
                                u16::from_le_bytes([pair[6], pair[7]]),
                            ]
                        })
                        .collect::<Vec<_>>();
                    decode_signed_quaternion_filter(&mut quaternions)?;
                    let (decoded_quaternions, remainder) = decoded.as_chunks_mut::<8>();
                    if !remainder.is_empty() {
                        return Err(GlbError::InvalidScene(
                            "invalid decoded quaternion stride".to_owned(),
                        )
                        .into());
                    }
                    for (chunk, values) in decoded_quaternions.iter_mut().zip(quaternions) {
                        for (component, value) in
                            chunk.as_chunks_mut::<2>().0.iter_mut().zip(values)
                        {
                            *component = value.to_le_bytes();
                        }
                    }
                }
                "EXPONENTIAL" if stride.is_multiple_of(4) => {
                    let (compressed_values, remainder) = decoded.as_chunks::<4>();
                    if !remainder.is_empty() {
                        return Err(GlbError::InvalidScene(
                            "invalid exponential filter stride".to_owned(),
                        )
                        .into());
                    }
                    let mut values = compressed_values
                        .iter()
                        .map(|bytes| u32::from_le_bytes(*bytes))
                        .collect::<Vec<_>>();
                    meshopt_rs::vertex::filter::decode_filter_exp(&mut values);
                    let (decoded_values, remainder) = decoded.as_chunks_mut::<4>();
                    if !remainder.is_empty() {
                        return Err(GlbError::InvalidScene(
                            "invalid decoded exponential stride".to_owned(),
                        )
                        .into());
                    }
                    for (chunk, value) in decoded_values.iter_mut().zip(values) {
                        *chunk = value.to_le_bytes();
                    }
                }
                filter => {
                    return Err(GlbError::InvalidScene(format!(
                        "unsupported meshopt filter {filter} for stride {stride}"
                    ))
                    .into())
                }
            }
            if decoded.len() != expected {
                return Err(
                    GlbError::InvalidScene("meshopt decoded size mismatch".to_owned()).into(),
                );
            }
            while binary.len() % 4 != 0 {
                binary.push(0);
            }
            let decoded_offset = binary.len();
            binary.extend_from_slice(&decoded);
            if !pending.is_empty() {
                decoded_views.insert(index, decoded_offset..binary.len());
            }
            json["bufferViews"][index]["buffer"] = Value::from(0);
            json["bufferViews"][index]["byteOffset"] = Value::from(decoded_offset as u64);
            json["bufferViews"][index]["byteLength"] = Value::from(decoded.len() as u64);
            if let Some(extensions) = json["bufferViews"][index]
                .get_mut("extensions")
                .and_then(Value::as_object_mut)
            {
                extensions.remove("EXT_meshopt_compression");
                if materialize.is_some() && extensions.is_empty() {
                    json["bufferViews"][index]
                        .as_object_mut()
                        .ok_or_else(|| {
                            GlbError::InvalidScene("decoded bufferView is not an object".into())
                        })?
                        .remove("extensions");
                }
            }
        }
    }
    for (index, plan) in pending {
        // Use the immutable original metadata plan and decoder-owned receipt,
        // never infer a trusted decoded range from rewritten JSON.
        let layout = strict::resolve_sparse_plan(
            plan,
            &decoded_views,
            &binary,
            &format!("/accessors/{index}"),
        )?;
        sparse_layouts.insert(index, layout);
    }
    Ok(Glb {
        json,
        binary,
        buffer_offsets,
        decoded_meshopt: has_meshopt,
        sparse_layouts,
    })
}

/// Return a consistent, single contained buffer and its matching JSON. Meshopt
/// is materialized by the existing strictly preflighted Rust decoder, never by
/// guessing fallback offsets or reusing the physical compressed BIN alone.
/// The returned BIN is four-byte padded; buffer.byteLength excludes final padding.
/// Ordinary inputs preserve authored buffer bytes, JSON and alignment unchanged.
pub fn materialize_contained_glb(
    data: &[u8],
    max_bytes: usize,
) -> Result<(Value, Vec<u8>), GlbError> {
    let mut limits = StrictLimits::default();
    limits.input_bytes = limits.input_bytes.min(max_bytes);
    limits.json_bytes = limits.json_bytes.min(max_bytes);
    limits.decoded_bytes = limits.decoded_bytes.min(max_bytes);
    let Glb {
        mut json,
        mut binary,
        decoded_meshopt,
        ..
    } = parse_glb_impl(data, None, Some(&limits)).map_err(StrictGlbError::into_legacy)?;
    let bad = |detail: &str| GlbError::InvalidScene(format!("GLB materialization: {detail}"));
    let buffers = json
        .get_mut("buffers")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| bad("missing physical buffer"))?;
    if buffers.is_empty() || buffers.len() > 2 || buffers[0].get("uri").is_some() {
        return Err(bad(
            "expected one contained physical buffer and optional meshopt virtual buffer",
        ));
    }
    let physical_length = buffers[0]
        .get("byteLength")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| bad("invalid physical byteLength"))?;
    if physical_length > binary.len() {
        return Err(bad("physical buffer outside BIN"));
    }
    if buffers.len() == 2 {
        if !decoded_meshopt {
            return Err(bad("virtual fallback without decoded streams"));
        }
        let fallback = buffers[1]
            .as_object()
            .ok_or_else(|| bad("invalid virtual buffer"))?;
        let ext = fallback
            .get("extensions")
            .and_then(Value::as_object)
            .ok_or_else(|| bad("missing fallback extension"))?;
        // Cannot losslessly transfer arbitrary metadata on a buffer that no
        // longer exists. Refuse rather than discard names/extras/extensions.
        if fallback
            .keys()
            .any(|key| !matches!(key.as_str(), "byteLength" | "extensions"))
            || ext.len() != 1
            || ext
                .get("EXT_meshopt_compression")
                .and_then(Value::as_object)
                .is_none_or(|v| {
                    v.len() != 1 || v.get("fallback").and_then(Value::as_bool) != Some(true)
                })
        {
            return Err(bad(
                "virtual fallback contains metadata that cannot be materialized losslessly",
            ));
        }
        buffers.pop();
    }
    let logical_length = if decoded_meshopt {
        binary.len()
    } else {
        physical_length
    };
    if !decoded_meshopt && binary.len() - logical_length > 3 {
        return Err(bad("BIN length differs from physical buffer"));
    }
    if decoded_meshopt {
        buffers[0]["byteLength"] = Value::from(logical_length as u64);
    }
    if let Some(views) = json.get_mut("bufferViews") {
        for view in views
            .as_array_mut()
            .ok_or_else(|| bad("invalid buffer view table"))?
        {
            if view.get("buffer").and_then(Value::as_u64) != Some(0)
                || view
                    .get("extensions")
                    .and_then(|e| e.get("EXT_meshopt_compression"))
                    .is_some()
            {
                return Err(bad("unmaterialized buffer view"));
            }
            let offset = match view.get("byteOffset") {
                None => 0,
                Some(v) => v
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or_else(|| bad("invalid bufferView offset"))?,
            };
            let length = view
                .get("byteLength")
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| bad("invalid bufferView length"))?;
            if offset
                .checked_add(length)
                .is_none_or(|end| end > logical_length)
            {
                return Err(bad("bufferView outside materialized BIN"));
            }
        }
    }
    for key in ["extensionsUsed", "extensionsRequired"] {
        if let Some(list) = json.get_mut(key) {
            let list = list
                .as_array_mut()
                .ok_or_else(|| bad("invalid extension declaration"))?;
            if list
                .iter()
                .any(|e| e.as_str() == Some("EXT_meshopt_compression"))
            {
                if !decoded_meshopt {
                    return Err(bad("meshopt declared without decoded streams"));
                }
                list.retain(|e| e.as_str() != Some("EXT_meshopt_compression"));
                if list.is_empty() {
                    json.as_object_mut()
                        .ok_or_else(|| bad("document is not an object"))?
                        .remove(key);
                }
            }
        }
    }
    let padded = binary
        .len()
        .checked_add(3)
        .map(|size| size & !3)
        .filter(|size| *size <= max_bytes)
        .ok_or_else(|| bad("materialized BIN exceeds budget"))?;
    binary.resize(padded, 0);
    Ok((json, binary))
}

/// meshopt-rs 0.1.2's quaternion filter reads the signed component words as
/// unsigned u16 floats. Keep its attribute decompressor, but interpret the
/// documented signed filter words correctly. No post-decode normalization.
// EXT_meshopt_compression octahedral rows contain signed X/Y, positive
// (2^(K-1)-1) and an uninterpreted fourth component. Validate before invoking
// the existing scalar codec (which otherwise turns zero-length rows into zero).
fn validate_octahedral_row(x: i32, y: i32, k: i32, max: i32) -> Result<(), GlbError> {
    if !(1..=max).contains(&k) || (k & (k + 1)) != 0 || x.abs() > k || y.abs() > k {
        return Err(GlbError::InvalidScene(
            "invalid meshopt octahedral row mask or coordinate".into(),
        ));
    }
    Ok(())
}

fn decode_checked_octahedral(data: &mut [u8], stride: usize) -> Result<(), GlbError> {
    match stride {
        4 => {
            let (rows, rest) = data.as_chunks_mut::<4>();
            if !rest.is_empty() {
                return Err(GlbError::InvalidScene(
                    "invalid octahedral row extent".into(),
                ));
            }
            for row in rows.iter() {
                validate_octahedral_row(
                    i32::from(i8::from_le_bytes([row[0]])),
                    i32::from(i8::from_le_bytes([row[1]])),
                    i32::from(i8::from_le_bytes([row[2]])),
                    i32::from(i8::MAX),
                )?;
            }
            meshopt_rs::vertex::filter::decode_filter_oct_8(rows);
        }
        8 => {
            let (rows, rest) = data.as_chunks_mut::<8>();
            if !rest.is_empty() {
                return Err(GlbError::InvalidScene(
                    "invalid octahedral row extent".into(),
                ));
            }
            // Convert little-endian glTF bytes to native words before invoking
            // the crate. Its scalar codec preserves the fourth word verbatim.
            let mut words = rows
                .iter()
                .map(|row| {
                    std::array::from_fn::<_, 4, _>(|i| {
                        u16::from_le_bytes(row.as_chunks::<2>().0[i])
                    })
                })
                .collect::<Vec<_>>();
            for row in &words {
                validate_octahedral_row(
                    i32::from(row[0] as i16),
                    i32::from(row[1] as i16),
                    i32::from(row[2] as i16),
                    i32::from(i16::MAX),
                )?;
            }
            meshopt_rs::vertex::filter::decode_filter_oct_16(&mut words);
            for (row, values) in rows.iter_mut().zip(words) {
                for (bytes, word) in row.as_chunks_mut::<2>().0.iter_mut().zip(values) {
                    *bytes = word.to_le_bytes();
                }
            }
        }
        _ => return Err(GlbError::InvalidScene("invalid octahedral stride".into())),
    }
    Ok(())
}

fn decode_signed_quaternion_filter(data: &mut [[u16; 4]]) -> Result<(), GlbError> {
    // Match the pinned Three meshoptimizer 1.1 SIMD filter, using scalar
    // IEEE f32 operations in the observed order on every native target.
    // 0x46b50389 is the source filter's pre-scaled 32767/sqrt(2).
    const SCALE: f32 = f32::from_bits(0x46b5_0389);
    const SNAP: f32 = 12_582_912.0; // 0x4b400000, integral mantissa spacing
    for q in data {
        let sf = q[3] | 3;
        let signed = [q[0] as i16, q[1] as i16, q[2] as i16];
        if !(7..=32767).contains(&sf)
            || !(sf + 1).is_power_of_two()
            || signed.iter().any(|value| value.unsigned_abs() > sf)
        {
            return Err(GlbError::InvalidScene(
                "invalid meshopt signed quaternion encoding".to_owned(),
            ));
        }
        // Preserve invalid magnitude refusal; test the integer domain in
        // i64 before any f32 reconstruction so rounding cannot admit an
        // impossible omitted component. No post-filter normalization.
        let sf_i = i64::from(sf);
        let squared = signed.iter().map(|&v| i64::from(v).pow(2)).sum::<i64>();
        if squared > 2 * sf_i * sf_i {
            return Err(GlbError::InvalidScene(
                "invalid meshopt quaternion magnitude".to_owned(),
            ));
        }
        let sf = f32::from(sf);
        let ss = SCALE / sf;
        let [x, y, z] = signed.map(f32::from);
        let sf2 = sf * sf;
        let ww = (sf2 + sf2) - (x * x + (y * y + z * z));
        // The observed reference clamps only f32 reconstruction residual;
        // exact impossible magnitudes have already failed above.
        let w = ww.max(0.0).sqrt();
        // This is the actual SIMD nearest-even snap, including negative
        // halfway cases; extracting the low word preserves signed i16.
        let quantize = |value: f32| ((value * ss + SNAP).to_bits()) as u16;
        let index = usize::from(q[3] & 3);
        q[(index + 1) & 3] = quantize(x);
        q[(index + 2) & 3] = quantize(y);
        q[(index + 3) & 3] = quantize(z);
        q[index] = quantize(w);
    }
    Ok(())
}

fn meshopt_index_error(message: &str) -> GlbError {
    GlbError::InvalidScene(message.to_owned())
}

// Verify just the bitstream structure before entering the pinned codec. The
// Khronos V1 grammar uses at most five bytes for a 32-bit LEB128 varint.
// This rejects oversized/unterminated deltas rather than silently truncating.
fn consume_meshopt_varint(data: &mut &[u8]) -> Result<(), GlbError> {
    for group in 0..5 {
        let (&byte, rest) = data
            .split_first()
            .ok_or_else(|| meshopt_index_error("truncated meshopt index varint"))?;
        *data = rest;
        if group == 4 && byte > 15 {
            return Err(meshopt_index_error("meshopt index varint exceeds 32 bits"));
        }
        if byte & 128 == 0 {
            return Ok(());
        }
    }
    Err(meshopt_index_error("unterminated meshopt index varint"))
}

fn validate_meshopt_index_stream(source: &[u8], mode: &str, count: usize) -> Result<(), GlbError> {
    if mode == "TRIANGLES" {
        let triangles = count / 3;
        let code_end = 1 + triangles;
        if source.first() != Some(&0xe1) || source.len() < code_end + 16 {
            return Err(meshopt_index_error(
                "invalid meshopt V1 triangle header or extent",
            ));
        }
        let tail = &source[source.len() - 16..];
        if tail[14..] != [0, 0] || tail[..14].iter().any(|b| b & 15 == 15 || b >> 4 == 15) {
            return Err(meshopt_index_error(
                "invalid meshopt triangle codeaux table",
            ));
        }
        let mut data = &source[code_end..source.len() - 16];
        for &code in &source[1..code_end] {
            if code < 0xf0 {
                if code & 15 == 15 {
                    consume_meshopt_varint(&mut data)?;
                }
            } else if code >= 0xfe {
                let (&aux, rest) = data
                    .split_first()
                    .ok_or_else(|| meshopt_index_error("truncated meshopt triangle codeaux"))?;
                data = rest;
                if code == 0xff {
                    consume_meshopt_varint(&mut data)?;
                }
                if aux >> 4 == 15 {
                    consume_meshopt_varint(&mut data)?;
                }
                if aux & 15 == 15 {
                    consume_meshopt_varint(&mut data)?;
                }
            }
        }
        if !data.is_empty() {
            return Err(meshopt_index_error("extra meshopt triangle data"));
        }
    } else {
        if source.first() != Some(&0xd1) || source.len() < 1 + count + 4 {
            return Err(meshopt_index_error(
                "invalid meshopt V1 index sequence header or extent",
            ));
        }
        // Index-sequence tail is reserved and set to zero.
        if source[source.len() - 4..] != [0; 4] {
            return Err(meshopt_index_error("invalid meshopt index sequence tail"));
        }
        let mut data = &source[1..source.len() - 4];
        for _ in 0..count {
            consume_meshopt_varint(&mut data)?;
        }
        if !data.is_empty() {
            return Err(meshopt_index_error("extra meshopt index sequence data"));
        }
    }
    Ok(())
}

fn decode_meshopt_indices(
    source: &[u8],
    mode: &str,
    stride: usize,
    count: usize,
) -> Result<Vec<u8>, GlbError> {
    if !matches!(mode, "TRIANGLES" | "INDICES")
        || !matches!(stride, 2 | 4)
        || count == 0
        || count > MAX_ACCESSOR_COUNT
        || (mode == "TRIANGLES" && !count.is_multiple_of(3))
    {
        return Err(meshopt_index_error(
            "invalid meshopt index mode/stride/count",
        ));
    }
    validate_meshopt_index_stream(source, mode, count)?;
    // Decode U32 first even for a U16 destination; narrowing is checked, not
    // the upstream From<u32> casting pattern that silently loses upper bits.
    let mut decoded = vec![0u32; count];
    if mode == "TRIANGLES" {
        meshopt_rs::index::buffer::decode_index_buffer(&mut decoded, source)
            .map_err(|e| GlbError::InvalidScene(format!("meshopt triangle decode: {e:?}")))?;
        if decoded.contains(&u32::MAX) {
            return Err(meshopt_index_error(
                "meshopt triangle references uninitialized or reserved index",
            ));
        }
    } else {
        meshopt_rs::index::sequence::decode_index_sequence(&mut decoded, source)
            .map_err(|e| GlbError::InvalidScene(format!("meshopt index sequence decode: {e:?}")))?;
    }
    let mut output = Vec::with_capacity(count * stride);
    for value in decoded {
        if stride == 2 {
            output.extend_from_slice(
                &u16::try_from(value)
                    .map_err(|_| {
                        meshopt_index_error("meshopt decoded index exceeds unsigned short")
                    })?
                    .to_le_bytes(),
            );
        } else {
            output.extend_from_slice(&value.to_le_bytes());
        }
    }
    Ok(output)
}

fn decode_meshopt_attributes(
    source: &[u8],
    stride: usize,
    count: usize,
) -> Result<Vec<u8>, GlbError> {
    macro_rules! decode_words {
        ($words:literal) => {{
            let mut decoded = vec![[0_u32; $words]; count];
            meshopt_rs::vertex::buffer::decode_vertex_buffer(&mut decoded, source)
                .map_err(|error| GlbError::InvalidScene(format!("meshopt decode: {error:?}")))?;
            let mut bytes = Vec::with_capacity(count * stride);
            for vertex in decoded {
                for word in vertex {
                    bytes.extend_from_slice(&word.to_le_bytes());
                }
            }
            Ok(bytes)
        }};
    }
    if stride == 0 || stride > 256 || !stride.is_multiple_of(4) {
        return Err(GlbError::InvalidScene(format!(
            "unsupported meshopt attribute stride {stride}"
        )));
    }
    match stride / 4 {
        1 => decode_words!(1),
        2 => decode_words!(2),
        3 => decode_words!(3),
        4 => decode_words!(4),
        5 => decode_words!(5),
        6 => decode_words!(6),
        7 => decode_words!(7),
        8 => decode_words!(8),
        9 => decode_words!(9),
        10 => decode_words!(10),
        11 => decode_words!(11),
        12 => decode_words!(12),
        13 => decode_words!(13),
        14 => decode_words!(14),
        15 => decode_words!(15),
        16 => decode_words!(16),
        17 => decode_words!(17),
        18 => decode_words!(18),
        19 => decode_words!(19),
        20 => decode_words!(20),
        21 => decode_words!(21),
        22 => decode_words!(22),
        23 => decode_words!(23),
        24 => decode_words!(24),
        25 => decode_words!(25),
        26 => decode_words!(26),
        27 => decode_words!(27),
        28 => decode_words!(28),
        29 => decode_words!(29),
        30 => decode_words!(30),
        31 => decode_words!(31),
        32 => decode_words!(32),
        33 => decode_words!(33),
        34 => decode_words!(34),
        35 => decode_words!(35),
        36 => decode_words!(36),
        37 => decode_words!(37),
        38 => decode_words!(38),
        39 => decode_words!(39),
        40 => decode_words!(40),
        41 => decode_words!(41),
        42 => decode_words!(42),
        43 => decode_words!(43),
        44 => decode_words!(44),
        45 => decode_words!(45),
        46 => decode_words!(46),
        47 => decode_words!(47),
        48 => decode_words!(48),
        49 => decode_words!(49),
        50 => decode_words!(50),
        51 => decode_words!(51),
        52 => decode_words!(52),
        53 => decode_words!(53),
        54 => decode_words!(54),
        55 => decode_words!(55),
        56 => decode_words!(56),
        57 => decode_words!(57),
        58 => decode_words!(58),
        59 => decode_words!(59),
        60 => decode_words!(60),
        61 => decode_words!(61),
        62 => decode_words!(62),
        63 => decode_words!(63),
        64 => decode_words!(64),
        _ => Err(GlbError::InvalidScene(format!(
            "unsupported meshopt stride {stride}"
        ))),
    }
}

pub fn read_accessor(glb: &Glb, index: usize) -> Result<Accessor, GlbError> {
    let accessor = glb
        .json
        .get("accessors")
        .and_then(|v| v.get(index))
        .ok_or_else(|| GlbError::InvalidScene(format!("missing accessor {index}")))?;
    if accessor.get("sparse").is_none() {
        return read_dense_accessor(glb, accessor);
    }
    let sparse = glb
        .sparse_layouts
        .get(&index)
        .ok_or_else(|| GlbError::InvalidScene("missing validated sparse layout".into()))?;
    let mut result = read_dense_accessor(glb, accessor)?;
    {
        let s = sparse;
        let width = s.components * s.component_width;
        for (index_bytes, value) in glb.binary[s.indices.clone()]
            .chunks_exact(s.index_width)
            .zip(glb.binary[s.values.clone()].chunks_exact(width))
        {
            let at = strict::sparse_index(index_bytes) * s.components;
            match &mut result {
                Accessor::Float(dst) => {
                    for (dst, raw) in dst[at..at + s.components]
                        .iter_mut()
                        .zip(value.chunks_exact(s.component_width))
                    {
                        *dst = if s.component_type == 5126 {
                            f32::from_le_bytes(raw.try_into().expect("checked sparse float"))
                        } else if s.component_type == 5120 {
                            let raw = i8::from_le_bytes([raw[0]]);
                            if s.normalized {
                                normalized_i8(raw)
                            } else {
                                f32::from(raw)
                            }
                        } else {
                            let raw =
                                i16::from_le_bytes(raw.try_into().expect("checked sparse short"));
                            if s.normalized {
                                normalized_i16(raw)
                            } else {
                                f32::from(raw)
                            }
                        };
                    }
                }
                Accessor::U8(dst) => dst[at..at + s.components].copy_from_slice(value),
                Accessor::U16(dst) => {
                    for (dst, raw) in dst[at..at + s.components]
                        .iter_mut()
                        .zip(value.as_chunks::<2>().0)
                    {
                        *dst = u16::from_le_bytes(*raw);
                    }
                }
                Accessor::U32(dst) => {
                    for (dst, raw) in dst[at..at + s.components]
                        .iter_mut()
                        .zip(value.as_chunks::<4>().0)
                    {
                        *dst = u32::from_le_bytes(*raw);
                    }
                }
            }
        }
    }
    Ok(result)
}

fn read_dense_accessor(glb: &Glb, accessor: &Value) -> Result<Accessor, GlbError> {
    let component_type = accessor
        .get("componentType")
        .and_then(Value::as_u64)
        .ok_or_else(|| GlbError::InvalidScene("missing componentType".to_owned()))?;
    let components = match accessor.get("type").and_then(Value::as_str) {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        Some("MAT4") => 16,
        _ => {
            return Err(GlbError::InvalidScene(
                "unsupported accessor type".to_owned(),
            ))
        }
    };
    let count = accessor
        .get("count")
        .and_then(Value::as_u64)
        .ok_or_else(|| GlbError::InvalidScene("missing accessor count".to_owned()))?
        as usize;
    if count > MAX_ACCESSOR_COUNT {
        return Err(GlbError::InvalidScene(
            "accessor count too large".to_owned(),
        ));
    }
    // glTF initializes an accessor with no bufferView to zero. Blender
    // uses this representation for completely unchanged morph normals.
    if accessor.get("bufferView").is_none() {
        if count == 0 || accessor.get("byteOffset").is_some() {
            return Err(GlbError::InvalidScene(
                "invalid implicit-zero accessor metadata".into(),
            ));
        }
        let capacity = count
            .checked_mul(components)
            .ok_or_else(|| GlbError::InvalidScene("zero accessor extent overflow".into()))?;
        return match component_type {
            5120 | 5122 | 5126 => Ok(Accessor::Float(vec![0.; capacity])),
            5121 => Ok(Accessor::U8(vec![0; capacity])),
            5123 => Ok(Accessor::U16(vec![0; capacity])),
            5125 => Ok(Accessor::U32(vec![0; capacity])),
            _ => Err(GlbError::InvalidScene("unsupported componentType".into())),
        };
    }
    let view_index = accessor
        .get("bufferView")
        .and_then(Value::as_u64)
        .ok_or_else(|| GlbError::InvalidScene("missing bufferView".to_owned()))?
        as usize;
    let view = glb
        .json
        .get("bufferViews")
        .and_then(|value| value.get(view_index))
        .ok_or_else(|| GlbError::InvalidScene("missing bufferView entry".to_owned()))?;
    let view_offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let accessor_offset = accessor
        .get("byteOffset")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let stride = view
        .get("byteStride")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(
            components
                * match component_type {
                    5126 => 4,
                    5120 | 5121 => 1,
                    5123 => 2,
                    5122 => 2,
                    5125 => 4,
                    _ => 0,
                },
        );
    let buffer_index = view.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
    let buffer_base = glb
        .buffer_offsets
        .get(buffer_index)
        .copied()
        .ok_or_else(|| GlbError::InvalidScene("bufferView references missing buffer".to_owned()))?;
    let base = buffer_base
        .checked_add(view_offset)
        .and_then(|value| value.checked_add(accessor_offset))
        .ok_or_else(|| GlbError::InvalidScene("accessor offset overflow".to_owned()))?;
    let component_bytes = match component_type {
        5126 => 4,
        5120 | 5121 => 1,
        5123 => 2,
        5122 => 2,
        5125 => 4,
        _ => {
            return Err(GlbError::InvalidScene(
                "unsupported componentType".to_owned(),
            ))
        }
    };
    if stride < components * component_bytes {
        return Err(GlbError::InvalidScene("invalid accessor stride".to_owned()));
    }
    let normalized = accessor
        .get("normalized")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    if count > 0 {
        let last = (count - 1)
            .checked_mul(stride)
            .and_then(|offset| base.checked_add(offset))
            .and_then(|start| start.checked_add(components * component_bytes))
            .ok_or_else(|| GlbError::InvalidScene("accessor offset overflow".to_owned()))?;
        if last > glb.binary.len() {
            return Err(GlbError::InvalidScene("accessor out of bounds".to_owned()));
        }
    }
    // Allocate only the active component output; old parser allocated four
    // equally large vectors even though exactly one type could be populated.
    let capacity = count * components;
    let mut floats = Vec::with_capacity(if matches!(component_type, 5120 | 5122 | 5126) {
        capacity
    } else {
        0
    });
    let mut bytes_vec = Vec::with_capacity(if component_type == 5121 { capacity } else { 0 });
    let mut shorts = Vec::with_capacity(if component_type == 5123 { capacity } else { 0 });
    let mut ints = Vec::with_capacity(if component_type == 5125 { capacity } else { 0 });
    for item in 0..count {
        // Preflight above proves all ordered nonnegative offsets are in range.
        let start = base + item * stride;
        for component in 0..components {
            let at = start + component * component_bytes;
            let mut bytes = [0_u8; 4];
            bytes[..component_bytes].copy_from_slice(&glb.binary[at..at + component_bytes]);
            match component_type {
                5126 => floats.push(f32::from_le_bytes(bytes)),
                5120 => {
                    let value = i8::from_le_bytes([bytes[0]]);
                    floats.push(if normalized {
                        normalized_i8(value)
                    } else {
                        f32::from(value)
                    });
                }
                5122 => {
                    let value = i16::from_le_bytes([bytes[0], bytes[1]]);
                    floats.push(if normalized {
                        normalized_i16(value)
                    } else {
                        f32::from(value)
                    });
                }
                5121 => bytes_vec.push(bytes[0]),
                5123 => shorts.push(u16::from_le_bytes([bytes[0], bytes[1]])),
                5125 => ints.push(u32::from_le_bytes(bytes)),
                _ => unreachable!(),
            }
        }
    }
    match component_type {
        5120 | 5126 | 5122 => Ok(Accessor::Float(floats)),
        5121 => Ok(Accessor::U8(bytes_vec)),
        5123 => Ok(Accessor::U16(shorts)),
        _ => Ok(Accessor::U32(ints)),
    }
}

pub fn read_buffer_view_bytes(glb: &Glb, index: usize) -> Result<&[u8], GlbError> {
    let view = glb
        .json
        .get("bufferViews")
        .and_then(|views| views.get(index))
        .ok_or_else(|| GlbError::InvalidScene("missing image bufferView".to_owned()))?;
    let buffer_index = view.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
    let buffer_base = glb
        .buffer_offsets
        .get(buffer_index)
        .copied()
        .ok_or_else(|| GlbError::InvalidScene("image references missing buffer".to_owned()))?;
    let byte_offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let byte_length = view
        .get("byteLength")
        .and_then(Value::as_u64)
        .ok_or_else(|| GlbError::InvalidScene("image view without byteLength".to_owned()))?
        as usize;
    let start = buffer_base
        .checked_add(byte_offset)
        .ok_or_else(|| GlbError::InvalidScene("image offset overflow".to_owned()))?;
    let end = start
        .checked_add(byte_length)
        .ok_or_else(|| GlbError::InvalidScene("image length overflow".to_owned()))?;
    glb.binary
        .get(start..end)
        .ok_or_else(|| GlbError::InvalidScene("image bufferView out of bounds".to_owned()))
}

impl Glb {
    pub fn json(&self) -> &Value {
        &self.json
    }
}

#[cfg(test)]
mod tests;
