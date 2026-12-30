//! Shared self-contained GLB prefix policy. Browser admission and native
//! managed-inbox resource admission intentionally remain distinct profiles.
use serde_json::Value;

// Retain the original synchronous browser, animation and FBX envelope.
pub const MAX_IMPORT_BYTES: usize = 16 * 1024 * 1024;
// Native desktop Create/Retarget already admits contained GLB up to 64 MiB.
pub const MAX_NATIVE_MODEL_GLB_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_IMPORT_CHUNK: usize = 96 * 1024;
pub const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;

pub fn valid_file_name(name: &str) -> bool {
    name.len() <= 128
        && !name.starts_with('.')
        && name.to_ascii_lowercase().ends_with(".glb")
        && name.len() > 4
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Explicit format for the native managed model inbox. The legacy GLB
/// application contract remains unchanged; FBX is a separate tool and never
/// dispatches via a filename-only fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ManagedImportFormat {
    #[default]
    Glb,
    Fbx,
}
impl ManagedImportFormat {
    pub const fn max_import_bytes(self, kind: ImportKind) -> usize {
        match (self, kind) {
            (Self::Glb, ImportKind::Model) => MAX_NATIVE_MODEL_GLB_BYTES,
            _ => MAX_IMPORT_BYTES,
        }
    }

    pub fn valid_file_name(self, name: &str) -> bool {
        match self {
            Self::Glb => valid_file_name(name),
            Self::Fbx => {
                name.len() <= 128
                    && name.len() > 4
                    && !name.starts_with('.')
                    && name.to_ascii_lowercase().ends_with(".fbx")
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            }
        }
    }
    /// A transport check, not scene admission. The native worker performs
    /// full Rust FBX parsing and rejects missing external resources, without
    /// following paths from the file. Internal dependency-envelope bytes must
    /// never be accepted as a single owner-staged FBX.
    pub fn validate_payload(self, bytes: &[u8], kind: ImportKind) -> Result<(), String> {
        match self {
            Self::Glb => validate_self_contained_glb(bytes, kind),
            Self::Fbx => {
                if !matches!(kind, ImportKind::Model)
                    || !(27..=MAX_IMPORT_BYTES).contains(&bytes.len())
                {
                    return Err("Managed FBX requires a model within the 16 MiB limit".into());
                }
                if bytes.starts_with(b"M2FBXDEP") {
                    return Err(
                        "Managed FBX accepts a single raw model, not an internal dependency bundle"
                            .into(),
                    );
                }
                if bytes.starts_with(b"Kaydara FBX Binary  \x00\x1a\x00")
                    || std::str::from_utf8(bytes)
                        .is_ok_and(|txt| !txt.contains('\0') && txt.contains("FBXHeaderExtension"))
                {
                    Ok(())
                } else {
                    Err("Invalid binary or ASCII FBX transport header".into())
                }
            }
        }
    }
}

fn embedded_uris(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().all(embedded_uris),
        Value::Object(values) => values.iter().all(|(key, value)| {
            (key != "uri" || value.as_str().is_some_and(|uri| uri.starts_with("data:")))
                && embedded_uris(value)
        }),
        _ => true,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportKind {
    #[default]
    Model,
    Animation,
}

#[derive(Debug)]
pub enum ContainmentError {
    Size,
    Magic,
    Header,
    JsonBounds,
    JsonParse(serde_json::Error),
    Policy,
}

/// Read only the fixed header. Return the exact prefix extent; the caller
/// never copies the binary payload across the synchronous browser ABI.
pub fn glb_json_extent(header: &[u8], total: u64) -> Result<usize, ContainmentError> {
    glb_json_extent_with_limit(header, total, MAX_IMPORT_BYTES)
}

fn glb_json_extent_with_limit(header: &[u8], total: u64, max_bytes: usize) -> Result<usize, ContainmentError> {
    if !(20..=max_bytes as u64).contains(&total) || header.len() < 20 {
        return Err(ContainmentError::Size);
    }
    if &header[..4] != b"glTF" {
        return Err(ContainmentError::Magic);
    }
    let read = |offset: usize| {
        u32::from_le_bytes(
            header[offset..offset + 4]
                .try_into()
                .expect("bounded GLB header"),
        )
    };
    if read(4) != 2 || u64::from(read(8)) != total || &header[16..20] != b"JSON" {
        return Err(ContainmentError::Header);
    }
    let json_len = u64::from(read(12));
    let end = 20 + json_len;
    if json_len > MAX_JSON_BYTES as u64 || end > total {
        return Err(ContainmentError::JsonBounds);
    }
    Ok(end as usize)
}

fn parse_prefix(prefix: &[u8], total: u64, max_bytes: usize) -> Result<Value, ContainmentError> {
    let end = glb_json_extent_with_limit(prefix, total, max_bytes)?;
    let json = prefix.get(20..end).ok_or(ContainmentError::JsonBounds)?;
    // Strict UTF-8/depth/numeric admission already used by the native inbox.
    // Malformed JS replacement-decoded JSON is intentionally refused.
    serde_json::from_slice(json).map_err(ContainmentError::JsonParse)
}

pub fn validate_browser_prefix(
    prefix: &[u8],
    total: u64,
    kind: ImportKind,
) -> Result<(), ContainmentError> {
    let value = parse_prefix(prefix, total, MAX_IMPORT_BYTES)?;
    if value["asset"]["version"].as_str() != Some("2.0")
        || match kind {
            ImportKind::Model => value["meshes"].as_array().is_none_or(|v| v.is_empty()),
            ImportKind::Animation => value["animations"]
                .as_array()
                .is_none_or(|v| v.is_empty() || v.len() > 8),
        }
        || !embedded_uris(&value)
    {
        return Err(ContainmentError::Policy);
    }
    Ok(())
}

pub fn validate_self_contained_glb(bytes: &[u8], kind: ImportKind) -> Result<(), String> {
    let max_bytes = ManagedImportFormat::Glb.max_import_bytes(kind);
    let value = parse_prefix(bytes, bytes.len() as u64, max_bytes).map_err(|error| match error {
        ContainmentError::Size | ContainmentError::Magic => "Invalid GLB size or magic".into(),
        ContainmentError::Header => "Invalid GLB version, length or JSON chunk".into(),
        ContainmentError::JsonBounds => "GLB JSON chunk exceeds safe bounds".into(),
        ContainmentError::JsonParse(error) => error.to_string(),
        ContainmentError::Policy => {
            "Only self-contained GLB 2.0 models with bounded embedded resources are supported"
                .into()
        }
    })?;
    if value["asset"]["version"].as_str() != Some("2.0")
        || match kind {
            ImportKind::Model => value["meshes"]
                .as_array()
                .is_none_or(|meshes| meshes.is_empty() || meshes.len() > 256),
            ImportKind::Animation => {
                value["animations"].as_array().is_none_or(|animations| {
                    animations.is_empty()
                        || animations.len() > 8
                        || animations.iter().any(|clip| {
                            clip["channels"].as_array().is_none_or(|channels| {
                                channels.is_empty()
                                    || channels.len() > 1024
                                    || channels.iter().any(|channel| {
                                        channel["target"]["node"].as_u64().is_none()
                                            || !matches!(
                                                channel["target"]["path"].as_str(),
                                                Some("translation" | "rotation" | "scale")
                                            )
                                    })
                            }) || clip["samplers"]
                                .as_array()
                                .is_none_or(|samplers| samplers.is_empty() || samplers.len() > 1024)
                        })
                }) || value["meshes"]
                    .as_array()
                    .is_some_and(|meshes| meshes.len() > 256)
            }
        }
        || value["nodes"]
            .as_array()
            .is_some_and(|nodes| nodes.len() > 10000)
        || value["images"]
            .as_array()
            .is_some_and(|images| images.len() > 64)
        || !embedded_uris(&value)
    {
        return Err(
            "Only self-contained GLB 2.0 models with bounded embedded resources are supported"
                .into(),
        );
    }
    if let Some(accessors) = value["accessors"].as_array() {
        let mut total = 0u64;
        if accessors.len() > 4096 {
            return Err("Too many GLB accessors".into());
        }
        for accessor in accessors {
            let count = accessor["count"]
                .as_u64()
                .ok_or("Invalid GLB accessor count")?;
            if count > 1_000_000 {
                return Err("GLB accessor count exceeds limit".into());
            }
            total += count;
            if total > 10_000_000 {
                return Err("GLB accessor total exceeds limit".into());
            }
        }
    }
    if value["buffers"].as_array().is_some_and(|buffers| {
        buffers.iter().any(|buffer| {
            buffer["byteLength"]
                .as_u64()
                .is_none_or(|length| length > max_bytes as u64)
        })
    }) {
        return Err("GLB buffer length exceeds limit".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(json: &[u8], total: usize) -> Vec<u8> {
        let n = 20 + json.len();
        let mut b = Vec::with_capacity(n);
        b.extend(b"glTF");
        b.extend(2u32.to_le_bytes());
        b.extend((total as u32).to_le_bytes());
        b.extend((json.len() as u32).to_le_bytes());
        b.extend(b"JSON");
        b.extend(json);
        b
    }
    #[test]
    fn header_prefix_only_and_checked_extent() {
        let json = br#"{"asset":{"version":"2.0"},"meshes":[{}]}"#;
        let total = MAX_IMPORT_BYTES;
        let mut p = fixture(json, total);
        assert_eq!(glb_json_extent(&p[..20], total as u64).unwrap(), p.len());
        assert!(validate_browser_prefix(&p, total as u64, ImportKind::Model).is_ok());
        assert!(matches!(
            validate_browser_prefix(&p[..20], total as u64, ImportKind::Model),
            Err(ContainmentError::JsonBounds)
        ));
        p[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(
            glb_json_extent(&p[..20], total as u64),
            Err(ContainmentError::JsonBounds)
        ));
        assert!(matches!(
            glb_json_extent(&p, u64::MAX),
            Err(ContainmentError::Size)
        ));
    }
    #[test]
    fn native_model_glb_limit_does_not_change_browser_animation_or_fbx() {
        let json = br#"{"asset":{"version":"2.0"},"meshes":[{}]}"#;
        let size = 31_097_928;
        let p = fixture(json, size);
        assert!(glb_json_extent(&p, size as u64).is_err());
        assert_eq!(glb_json_extent_with_limit(&p, size as u64, ManagedImportFormat::Glb.max_import_bytes(ImportKind::Model)).unwrap(), p.len());
        assert_eq!(ManagedImportFormat::Glb.max_import_bytes(ImportKind::Animation), MAX_IMPORT_BYTES);
        assert_eq!(ManagedImportFormat::Fbx.max_import_bytes(ImportKind::Model), MAX_IMPORT_BYTES);
        let oversized = MAX_NATIVE_MODEL_GLB_BYTES + 1;
        let p = fixture(json, oversized);
        assert!(glb_json_extent_with_limit(&p, oversized as u64, MAX_NATIVE_MODEL_GLB_BYTES).is_err());
    }
    #[test]
    fn intentional_browser_and_managed_policy_difference() {
        let json = br#"{"asset":{"version":"2.0"},"animations":[{}]}"#;
        let p = fixture(json, 20 + json.len());
        assert!(validate_browser_prefix(&p, p.len() as u64, ImportKind::Animation).is_ok());
        assert!(validate_self_contained_glb(&p, ImportKind::Animation).is_err());
        let json=br#"{"asset":{"version":"2.0"},"animations":[{"channels":[{"target":{"node":1,"path":"translation"}}],"samplers":[{}]}]}"#;
        let p = fixture(json, 20 + json.len());
        assert!(validate_browser_prefix(&p, p.len() as u64, ImportKind::Animation).is_ok());
        assert!(validate_self_contained_glb(&p, ImportKind::Animation).is_ok());
        let json=br#"{"asset":{"version":"2.0"},"meshes":[{}],"extras":[{"u\u0072i":"https://external.invalid/a"}]}"#;
        let p = fixture(json, 20 + json.len());
        assert!(matches!(
            validate_browser_prefix(&p, p.len() as u64, ImportKind::Model),
            Err(ContainmentError::Policy)
        ));
        assert!(validate_self_contained_glb(&p, ImportKind::Model).is_err());
    }
    #[test]
    fn strict_json_and_native_messages() {
        let json = br#"{"asset":{"version":"2.0"},"meshes":[{}],"extra":"\ud800"}"#;
        let p = fixture(json, 20 + json.len());
        assert!(matches!(
            validate_browser_prefix(&p, p.len() as u64, ImportKind::Model),
            Err(ContainmentError::JsonParse(_))
        ));
        assert_eq!(
            validate_self_contained_glb(b"", ImportKind::Model).unwrap_err(),
            "Invalid GLB size or magic"
        );
        let p = fixture(b"{}", 22);
        assert_eq!(
            validate_self_contained_glb(&p, ImportKind::Model).unwrap_err(),
            "Only self-contained GLB 2.0 models with bounded embedded resources are supported"
        );
    }
}
