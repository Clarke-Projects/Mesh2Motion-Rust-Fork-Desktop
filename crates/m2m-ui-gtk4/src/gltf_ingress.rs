//! Lossless selected-resource glTF JSON containment. No network, implicit
//! filesystem lookup, path traversal, decoded geometry rewrite, or fallback.
//! Converts the original JSON and exact admitted buffer/image bytes into a
//! contained GLB for the existing strict Rust GLB decoder.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Component, Path},
};
const MAX_BYTES: usize = 64 * 1024 * 1024;
fn bounded_uri(uri: &str, selected: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    if let Some(data) = uri.strip_prefix("data:") {
        let (meta, encoded) = data.split_once(',').ok_or("Malformed data URI")?;
        if !meta.ends_with(";base64") || encoded.len() > MAX_BYTES * 2 {
            return Err("Unsupported or oversized glTF data URI".into());
        }
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|e| format!("Invalid base64 resource: {e}"))?;
        if bytes.len() > MAX_BYTES {
            return Err("glTF data URI exceeds budget".into());
        }
        return Ok(bytes);
    }
    if uri.is_empty()
        || uri.contains([':', '%', '\\', '?', '#'])
        || Path::new(uri)
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(
            "Unadmitted glTF external URI; only explicitly selected relative resources allowed"
                .into(),
        );
    }
    selected
        .get(uri)
        .cloned()
        .ok_or_else(|| format!("Select the referenced local companion resource: {uri}"))
}
fn usize_field(v: &Value, key: &str) -> Result<usize, String> {
    v[key]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| format!("Invalid glTF {key}"))
}
fn append(bin: &mut Vec<u8>, bytes: &[u8]) -> Result<usize, String> {
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let at = bin.len();
    if at.checked_add(bytes.len()).is_none_or(|n| n > MAX_BYTES) {
        return Err("glTF aggregate resource budget exceeded".into());
    }
    bin.extend_from_slice(bytes);
    Ok(at)
}
pub fn contain(json_bytes: &[u8], selected: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>, String> {
    if json_bytes.is_empty() || json_bytes.len() > MAX_BYTES || selected.len() > 256 {
        return Err("glTF input resource limit".into());
    }
    let mut document: Value =
        serde_json::from_slice(json_bytes).map_err(|e| format!("glTF JSON: {e}"))?;
    if document["asset"]["version"] != "2.0" {
        return Err("Only glTF 2.0 supported".into());
    }
    let originals = document["buffers"].as_array().cloned().unwrap_or_default();
    let mut bin = Vec::new();
    // A logical meshopt fallback is not a resource: the required extension
    // supplies its bytes. Preserve it as output buffer 1; materialize only
    // actual selected resources into physical buffer 0.
    let meshopt = "EXT_meshopt_compression";
    let required = document["extensionsRequired"]
        .as_array()
        .is_some_and(|v| v.iter().any(|e| e.as_str() == Some(meshopt)));
    let used = document["extensionsUsed"]
        .as_array()
        .is_some_and(|v| v.iter().any(|e| e.as_str() == Some(meshopt)));
    let mut offsets: Vec<(Option<usize>, usize)> = Vec::new();
    let mut virtual_buffer = None;
    for buffer in &originals {
        let length = usize_field(buffer, "byteLength")?;
        let fallback = buffer.get("extensions").and_then(|e| e.get(meshopt));
        if fallback.is_some() && buffer.get("uri").is_none() {
            if !used
                || !required
                || fallback
                    .and_then(|e| e.get("fallback"))
                    .and_then(Value::as_bool)
                    != Some(true)
                || virtual_buffer.is_some()
                || length == 0
                || length > MAX_BYTES
            {
                return Err("Invalid or oversized required meshopt virtual fallback buffer".into());
            }
            offsets.push((None, length));
            virtual_buffer = Some(buffer.clone());
            continue;
        }
        // A URI-backed fallback has actual bytes: it can be merged into
        // physical buffer 0 alongside the compressed source without loss.
        if fallback.is_some()
            && (!used
                || fallback
                    .and_then(|e| e.get("fallback"))
                    .and_then(Value::as_bool)
                    != Some(true))
        {
            return Err("Invalid meshopt physical fallback declaration".into());
        }
        let uri = buffer["uri"]
            .as_str()
            .ok_or("JSON glTF buffer requires a data URI or explicitly selected dependency")?;
        let data = bounded_uri(uri, selected)?;
        if data.len() != length {
            return Err("glTF buffer byteLength differs from its selected resource".into());
        }
        offsets.push((Some(append(&mut bin, &data)?), length));
    }
    let rewrite = |view: &mut Value, allow_virtual: bool| -> Result<(), String> {
        let index = usize_field(view, "buffer")?;
        let (base, size) = offsets.get(index).copied().ok_or("glTF buffer index")?;
        let old = view
            .get("byteOffset")
            .map(|v| {
                v.as_u64()
                    .and_then(|x| usize::try_from(x).ok())
                    .ok_or("Malformed bufferView offset")
            })
            .transpose()?
            .unwrap_or(0);
        let length = usize_field(view, "byteLength")?;
        if old.checked_add(length).is_none_or(|n| n > size) {
            return Err("glTF view exceeds selected or virtual buffer".into());
        }
        match base {
            Some(base) => {
                view["buffer"] = json!(0);
                view["byteOffset"] =
                    json!(base.checked_add(old).ok_or("Buffer offset overflow")?);
            }
            None if allow_virtual => {
                view["buffer"] = json!(1);
                // Preserve fallback offset in its own logical address space.
            }
            None => return Err("Virtual meshopt buffer cannot supply physical data".into()),
        }
        Ok(())
    };
    if let Some(views) = document.get_mut("bufferViews") {
        for v in views.as_array_mut().ok_or("Malformed glTF bufferViews")? {
            let compressed = v.get("extensions").and_then(|e| e.get(meshopt)).is_some();
            rewrite(v, compressed)?;
            if let Some(extension) = v.get_mut("extensions").and_then(|x| x.get_mut(meshopt)) {
                rewrite(extension, false)?;
            }
        }
    }
    let mut new_views = Vec::new();
    let count = document["bufferViews"]
        .as_array()
        .map(Vec::len)
        .unwrap_or(0);
    if let Some(images) = document.get_mut("images") {
        for image in images.as_array_mut().ok_or("Malformed glTF images")? {
            if let Some(uri) = image.get("uri").and_then(Value::as_str) {
                if image.get("bufferView").is_some() {
                    return Err("glTF image has both URI and bufferView".into());
                }
                let data = bounded_uri(uri, selected)?;
                let mime = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "image/png"
                } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
                    "image/jpeg"
                } else {
                    return Err("Unsupported glTF image encoding".into());
                };
                if image
                    .get("mimeType")
                    .is_some_and(|v| v.as_str() != Some(mime))
                {
                    return Err("glTF image MIME does not match resource".into());
                }
                let at = append(&mut bin, &data)?;
                let id = count + new_views.len();
                new_views.push(json!({"buffer":0,"byteOffset":at,"byteLength":data.len()}));
                let object = image.as_object_mut().ok_or("Malformed glTF image")?;
                object.remove("uri");
                object.insert("bufferView".into(), json!(id));
                object.insert("mimeType".into(), json!(mime));
            }
        }
    }
    if !new_views.is_empty() {
        if document.get("bufferViews").is_none() {
            document["bufferViews"] = json!([]);
        }
        document["bufferViews"]
            .as_array_mut()
            .ok_or("Malformed glTF views")?
            .append(&mut new_views);
    }
    let has_virtual = virtual_buffer.is_some();
    if !bin.is_empty() {
        let mut buffers = vec![json!({"byteLength":bin.len()})];
        if let Some(fallback) = virtual_buffer {
            buffers.push(fallback);
        }
        document["buffers"] = json!(buffers);
    } else if has_virtual {
        return Err("Meshopt virtual fallback has no physical compressed buffer".into());
    } else if document.get("buffers").is_some() {
        document["buffers"] = json!([]);
    }
    let mut j = serde_json::to_vec(&document).map_err(|e| e.to_string())?;
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let total = 20usize
        .checked_add(j.len())
        .and_then(|n| {
            if bin.is_empty() {
                Some(n)
            } else {
                n.checked_add(8 + bin.len())
            }
        })
        .ok_or("GLB container size overflow")?;
    if total > MAX_BYTES {
        return Err("Contained GLB exceeds input budget".into());
    }
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((j.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(j);
    if !bin.is_empty() {
        out.extend((bin.len() as u32).to_le_bytes());
        out.extend(b"BIN\0");
        out.extend(bin);
    }
    Ok(out)
}
