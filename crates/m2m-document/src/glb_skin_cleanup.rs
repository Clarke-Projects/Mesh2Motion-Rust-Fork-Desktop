//! Detached pure GLB skin-skeleton cleanup (M2M-035 row 205).
//!
//! Mirrors `GlbSkinCleanupService.remove_skin_skeleton_properties`: drop every glTF
//! `skins[*].skeleton` property (a GLTFExporter hint that validators reject when the
//! exporter wrote a non-root bone) and rebuild the JSON chunk padded to 4 bytes with
//! spaces, carrying all remaining chunks (BIN) over verbatim. Every refusal path
//! (short buffer, bad magic, non-JSON first chunk, out-of-bounds JSON length, no
//! `skins` array, no skin carrying `skeleton`, non-object glTF root) returns the
//! INPUT BYTES UNCHANGED — byte-identical, as the TS service returns the same buffer.
//!
//! Error parity: the TS service THROWS (uncaught) on malformed JSON (SyntaxError), a
//! null glTF root (TypeError reading `.skins`), and null/primitive skin entries
//! (TypeError from `'skeleton' in <non-object>`). This port fails loudly with typed
//! errors instead, before any mutation — same observable outcome (exception vs Err,
//! no partial state), better diagnosability. Array skin entries are legal (`in` works
//! on arrays, always false for "skeleton") and pass through untouched.
//!
//! Documented platform differences (semantic equivalence, not byte equivalence — the
//! repo's own TS test suite asserts the parsed-document contract, not bytes):
//! - Re-serialization uses serde_json: object keys emit in sorted order (TS: insertion
//!   order, with JS integer-key reordering); f64 formatting is shortest round-trip
//!   (ryu) which may differ textually from JS `Number::toString` (e.g. `1.0` vs `1`)
//!   while parsing back to the same value.
//! - Numbers beyond i64/u64 range or f64 range: serde_json refuses (typed error);
//!   JS JSON.parse silently rounds to f64. Fail-loud over silent precision loss.
//!
//! Frozen oracle: 20 cases captured from the ACTUAL service + real GLTFExporter output
//! via vitest (FROZEN_ORACLE_GLB_SKIN_CLEANUP_20261227.json), mirrored by the tests below.

use serde_json::Value;

const GLB_HEADER_BYTES: usize = 12;
const CHUNK_HEADER_BYTES: usize = 8;
const GLB_MAGIC: u32 = 0x4654_6C67; // 'glTF'
const JSON_CHUNK_TYPE: u32 = 0x4E4F_534A; // 'JSON'

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlbSkinCleanupError {
    /// JSON chunk is not valid JSON (TS: uncaught SyntaxError from JSON.parse).
    JsonParseFailed,
    /// glTF root is null (TS: TypeError reading `.skins` of null).
    InvalidGltfRoot,
    /// A `skins` entry is null or a primitive (TS: TypeError from `'skeleton' in <value>`).
    InvalidSkinsEntry(usize),
    /// A prefix transport omitted required bytes, or contradicted the actual total.
    InvalidPrefix,
    /// Length arithmetic cannot be represented by the checked transport.
    LengthOverflow,
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("bounds checked by caller"),
    )
}

/// Pure header + JSON-chunk plan for the skin-skeleton cleanup (M2M-035 hardening for
/// live large binary exports): the plan NEVER touches or copies the GLB tail (BIN chunk
/// and everything after it) — it carries the tail by offset so callers can apply it in
/// place or into a freshly sized buffer. Allocation beyond the input reference is
/// JSON-sized only (`padded_json`), which keeps 64MiB+ exports cheap to plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlbPlan {
    /// Every refusal path (and the no-skeleton case): the caller keeps the input bytes.
    Unchanged,
    /// Rebuild: write `header` at offset 0, `padded_json` at offset 20, then carry
    /// `glb[tail_offset..]` verbatim to offset `20 + padded_json.len()`. When
    /// `20 + padded_json.len() + (glb.len() - tail_offset)` exceeds the input length
    /// the caller must grow the buffer; otherwise the tail shift fits in place.
    Rebuild {
        /// Full 20-byte GLB header: magic, verbatim version, total length, padded
        /// JSON chunk length, JSON chunk type (all little-endian u32).
        header: [u8; 20],
        /// The re-serialized, space-padded (4-byte aligned) JSON chunk.
        padded_json: Vec<u8>,
        /// Offset where the untouched tail (BIN chunk etc.) starts in the INPUT.
        tail_offset: usize,
    },
}

/// Plan the skin-skeleton cleanup WITHOUT producing output bytes: refusal paths and
/// the no-skeleton case yield `GlbPlan::Unchanged`. Typed errors mirror the TS
/// service's uncaught throws (malformed JSON, null root, non-object skin entries).
/// Uses the same prefix planner as the WebAssembly route; the tail is never inspected.
pub fn plan_skin_skeleton_removal(glb: &[u8]) -> Result<GlbPlan, GlbSkinCleanupError> {
    plan_skin_skeleton_removal_prefix(glb, glb.len() as u64)
}

/// The host can provide only the GLB header and complete JSON chunk, together
/// with the actual byte length of its original buffer. No fabricated tail or
/// allocation proportional to BIN data is needed. A valid full-buffer refusal
/// remains Unchanged; a missing required prefix is a distinct transport error.
/// Widen JSON offset arithmetic before comparison, including on wasm32.
pub fn plan_skin_skeleton_removal_prefix(
    prefix: &[u8],
    total_len: u64,
) -> Result<GlbPlan, GlbSkinCleanupError> {
    let min_length = GLB_HEADER_BYTES + CHUNK_HEADER_BYTES;
    if prefix.len() as u64 > total_len {
        return Err(GlbSkinCleanupError::InvalidPrefix);
    }
    if total_len < min_length as u64 {
        return Ok(GlbPlan::Unchanged);
    }
    if prefix.len() < min_length {
        return Err(GlbSkinCleanupError::InvalidPrefix);
    }
    if read_u32_le(prefix, 0) != GLB_MAGIC {
        return Ok(GlbPlan::Unchanged);
    }
    // The JSON chunk is required to be first in a GLB.
    let json_chunk_length = u64::from(read_u32_le(prefix, GLB_HEADER_BYTES));
    let json_chunk_type = read_u32_le(prefix, GLB_HEADER_BYTES + 4);
    let tail_offset_wide = min_length as u64 + json_chunk_length;
    if json_chunk_type != JSON_CHUNK_TYPE || tail_offset_wide > total_len {
        return Ok(GlbPlan::Unchanged);
    }
    if tail_offset_wide > prefix.len() as u64 {
        return Err(GlbSkinCleanupError::InvalidPrefix);
    }
    // This offset is now bounded by an actual slice (including wasm32 usize).
    let tail_offset = tail_offset_wide as usize;
    let json_bytes = &prefix[min_length..tail_offset];
    let gltf: Value =
        serde_json::from_slice(json_bytes).map_err(|_| GlbSkinCleanupError::JsonParseFailed)?;

    // TS property access `gltf.skins`: null root throws; arrays/strings/numbers/bools
    // yield undefined (-> unchanged); objects yield the property or undefined.
    let skins_value = match &gltf {
        Value::Null => return Err(GlbSkinCleanupError::InvalidGltfRoot),
        Value::Object(map) => match map.get("skins") {
            Some(value) => value,
            None => return Ok(GlbPlan::Unchanged),
        },
        _ => return Ok(GlbPlan::Unchanged),
    };
    let skins = match skins_value {
        Value::Array(items) => items,
        _ => return Ok(GlbPlan::Unchanged),
    };

    // TS `skins.some(skin => 'skeleton' in skin)` — throws on null/primitives, arrays
    // are legal (always false). Checked fully BEFORE any mutation (fail-closed; TS's
    // short-circuit `some` can throw later in `delete` instead — same observable
    // outcome: throw, no partial state).
    let mut has_skeleton = false;
    for (index, skin) in skins.iter().enumerate() {
        match skin {
            Value::Object(map) => {
                if map.contains_key("skeleton") {
                    has_skeleton = true;
                }
            }
            Value::Array(_) => {}
            _ => return Err(GlbSkinCleanupError::InvalidSkinsEntry(index)),
        }
    }
    if !has_skeleton {
        return Ok(GlbPlan::Unchanged);
    }

    // Remove `skeleton` from every skin object (delete on objects without the key is
    // a no-op in TS; Map::remove mirrors that), then re-serialize.
    let mut gltf = gltf;
    if let Value::Object(map) = &mut gltf {
        if let Some(Value::Array(skins)) = map.get_mut("skins") {
            for skin in skins.iter_mut() {
                if let Value::Object(skin_map) = skin {
                    skin_map.remove("skeleton");
                }
            }
        }
    }
    let encoded_json = serde_json::to_vec(&gltf).expect("a parsed Value always serializes");

    // The spec requires the JSON chunk to be padded to 4 bytes with spaces.
    let padded_length = encoded_json
        .len()
        .div_ceil(4)
        .checked_mul(4)
        .ok_or(GlbSkinCleanupError::LengthOverflow)?;
    let total_length = (min_length as u64)
        .checked_add(padded_length as u64)
        .and_then(|length| length.checked_add(total_len - tail_offset_wide))
        .ok_or(GlbSkinCleanupError::LengthOverflow)?;

    let mut header = [0u8; 20];
    header[0..4].copy_from_slice(&GLB_MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&prefix[4..8]); // glTF version, copied verbatim
    header[8..12].copy_from_slice(&(total_length as u32).to_le_bytes());
    header[12..16].copy_from_slice(&(padded_length as u32).to_le_bytes());
    header[16..20].copy_from_slice(&JSON_CHUNK_TYPE.to_le_bytes());

    let mut padded_json = vec![0x20u8; padded_length];
    padded_json[..encoded_json.len()].copy_from_slice(&encoded_json);
    Ok(GlbPlan::Rebuild {
        header,
        padded_json,
        tail_offset,
    })
}

/// Apply a plan: header + padded JSON + the input's tail carried VERBATIM. This is the
/// only place the tail is copied — the plan itself never allocates beyond the JSON.
pub fn apply_glb_plan(plan: &GlbPlan, glb: &[u8]) -> Vec<u8> {
    match plan {
        GlbPlan::Unchanged => glb.to_vec(),
        GlbPlan::Rebuild {
            header,
            padded_json,
            tail_offset,
        } => {
            let tail = &glb[*tail_offset..];
            let mut output = Vec::with_capacity(header.len() + padded_json.len() + tail.len());
            output.extend_from_slice(header);
            output.extend_from_slice(padded_json);
            output.extend_from_slice(tail);
            output
        }
    }
}

/// TS `remove_skin_skeleton_properties` = plan + apply. Public API unchanged; returns
/// the cleaned GLB, or the input bytes unchanged on every refusal path. Fails loudly
/// (typed) where the TS service throws.
pub fn remove_skin_skeleton_properties(glb: &[u8]) -> Result<Vec<u8>, GlbSkinCleanupError> {
    Ok(apply_glb_plan(&plan_skin_skeleton_removal(glb)?, glb))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_le(value: u32) -> [u8; 4] {
        value.to_le_bytes()
    }

    /// Build a GLB from JSON bytes (+ optional BIN chunk), mirroring the capture helper.
    fn build_glb(json: &[u8], bin: Option<&[u8]>, version: u32) -> Vec<u8> {
        let padded = json.len().div_ceil(4) * 4;
        let bin_len = bin.map_or(0, |b| b.len());
        let total = 20 + padded + if bin_len > 0 { 8 + bin_len } else { 0 };
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&u32_le(GLB_MAGIC));
        out.extend_from_slice(&u32_le(version));
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(padded as u32).to_le_bytes());
        out.extend_from_slice(&u32_le(JSON_CHUNK_TYPE));
        out.extend_from_slice(json);
        out.resize(20 + padded, 0x20);
        if let Some(bin) = bin {
            out.extend_from_slice(&(8 + bin_len as u32).to_le_bytes());
            out.extend_from_slice(&u32_le(0x004E_4942)); // 'BIN\0'
            out.extend_from_slice(bin);
        }
        out
    }

    fn json_of(output: &[u8]) -> Value {
        let length = read_u32_le(output, GLB_HEADER_BYTES) as usize;
        serde_json::from_slice(&output[20..20 + length]).expect("output JSON chunk parses")
    }

    fn bin_region(output: &[u8]) -> Option<&[u8]> {
        if output.len() <= 20 {
            return None;
        }
        let json_len = read_u32_le(output, GLB_HEADER_BYTES) as usize;
        let offset = 20 + json_len;
        if offset + 8 > output.len() || read_u32_le(output, offset + 4) != 0x004E_4942 {
            return None;
        }
        let bin_len = read_u32_le(output, offset) as usize - 8;
        Some(&output[offset + 8..offset + 8 + bin_len])
    }

    /// Frozen-oracle replay: every captured refusal path returns the input bytes unchanged.
    #[test]
    fn frozen_refusal_paths_pass_through_byte_identically() {
        // too-short
        let short = vec![0u8; 10];
        assert_eq!(remove_skin_skeleton_properties(&short).unwrap(), short);

        // bad magic
        let mut bad_magic = build_glb(br#"{"skins":[{"skeleton":0}]}"#, None, 2);
        bad_magic[0..4].copy_from_slice(&0x5847_4C46u32.to_le_bytes()); // 'XGLF'
        assert_eq!(
            remove_skin_skeleton_properties(&bad_magic).unwrap(),
            bad_magic
        );

        // JSON length exceeds the buffer
        let mut overflow = build_glb(br#"{"skins":[{"skeleton":0}]}"#, None, 2);
        let declared = read_u32_le(&overflow, GLB_HEADER_BYTES) + 1000;
        overflow[GLB_HEADER_BYTES..GLB_HEADER_BYTES + 4].copy_from_slice(&declared.to_le_bytes());
        assert_eq!(
            remove_skin_skeleton_properties(&overflow).unwrap(),
            overflow
        );

        // no skins key / empty skins / non-array skins / skin without skeleton /
        // array skin entry / top-level array root
        for doc in [
            r#"{"asset":{"version":"2.0"}}"#,
            r#"{"skins":[]}"#,
            r#"{"skins":{"0":{"skeleton":1}}}"#,
            r#"{"skins":[{"joints":[0]}]}"#,
            r#"{"skins":[[1,2]]}"#,
            r#"[1,2,3]"#,
        ] {
            let glb = build_glb(doc.as_bytes(), None, 2);
            assert_eq!(
                remove_skin_skeleton_properties(&glb).unwrap(),
                glb,
                "refusal path {doc} must pass through unchanged"
            );
        }
    }

    /// Frozen-oracle replay: removal paths — semantic equivalence per the repo's own
    /// TS test contract (parsed document properties, structure, BIN carry-over).
    #[test]
    fn frozen_removal_paths_match_semantics() {
        // skin-with-skeleton: skeleton gone, name/joints preserved
        let glb = build_glb(
            br#"{"asset":{"version":"2.0"},"skins":[{"name":"s","joints":[0,1],"skeleton":5}]}"#,
            None,
            2,
        );
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        assert_ne!(output, glb);
        let doc = json_of(&output);
        let skin = &doc["skins"][0];
        assert!(skin.get("skeleton").is_none(), "skeleton must be removed");
        assert_eq!(skin["name"], "s");
        assert_eq!(skin["joints"], serde_json::json!([0, 1]));
        assert_eq!(
            read_u32_le(&output, 8) as usize,
            output.len(),
            "declared length"
        );
        let json_len = read_u32_le(&output, GLB_HEADER_BYTES) as usize;
        assert_eq!(json_len % 4, 0, "JSON chunk padded to 4");
        // padding bytes between the JSON text end and the chunk end must be spaces
        let text = &output[20..20 + json_len];
        let trimmed = text.iter().rposition(|&b| b != 0x20).map_or(0, |p| p + 1);
        assert!(
            text[trimmed..].iter().all(|&b| b == 0x20),
            "padding is spaces"
        );

        // multiple-skins-one-with: first untouched, second cleaned
        let glb = build_glb(
            br#"{"skins":[{"joints":[0]},{"joints":[1],"skeleton":2}]}"#,
            None,
            2,
        );
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        let doc = json_of(&output);
        assert_eq!(doc["skins"][0], serde_json::json!({"joints": [0]}));
        assert!(doc["skins"][1].get("skeleton").is_none());
        assert_eq!(doc["skins"][1]["joints"], serde_json::json!([1]));

        // skeleton-value-types: removed for null/string/number/array/object values
        let glb = build_glb(
            br#"{"skins":[{"skeleton":null},{"skeleton":"str"},{"skeleton":0},{"skeleton":[]},{"skeleton":{}}]}"#,
            None,
            2,
        );
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        let doc = json_of(&output);
        assert_eq!(doc["skins"].as_array().unwrap().len(), 5);
        for skin in doc["skins"].as_array().unwrap() {
            assert!(skin.get("skeleton").is_none());
        }

        // bin-carryover: BIN bytes identical, structure fixed
        let bin = [9u8, 8, 7, 6, 5, 0, 0, 0, 1, 1, 1, 1];
        let glb = build_glb(
            br#"{"skins":[{"joints":[0,1],"skeleton":1}]}"#,
            Some(&bin),
            2,
        );
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        assert_eq!(
            bin_region(&output),
            Some(bin.as_slice()),
            "BIN carried verbatim"
        );
        assert_eq!(read_u32_le(&output, 8) as usize, output.len());

        // version-preserved: non-2 version copied verbatim
        let glb = build_glb(br#"{"skins":[{"skeleton":0}]}"#, None, 7);
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        assert_eq!(read_u32_le(&output, 4), 7);
        assert!(json_of(&output)["skins"][0].get("skeleton").is_none());
    }

    /// Frozen-oracle replay: the four throwing paths become typed errors, pre-mutation.
    #[test]
    fn frozen_throwing_paths_are_typed_errors() {
        let malformed = build_glb(b"{invalid json", None, 2);
        assert_eq!(
            remove_skin_skeleton_properties(&malformed),
            Err(GlbSkinCleanupError::JsonParseFailed)
        );
        let root_null = build_glb(b"null", None, 2);
        assert_eq!(
            remove_skin_skeleton_properties(&root_null),
            Err(GlbSkinCleanupError::InvalidGltfRoot)
        );
        let entry_null = build_glb(br#"{"skins":[null]}"#, None, 2);
        assert_eq!(
            remove_skin_skeleton_properties(&entry_null),
            Err(GlbSkinCleanupError::InvalidSkinsEntry(0))
        );
        let entry_number = build_glb(br#"{"skins":[5]}"#, None, 2);
        assert_eq!(
            remove_skin_skeleton_properties(&entry_number),
            Err(GlbSkinCleanupError::InvalidSkinsEntry(0))
        );
    }

    /// Structural mirror of the real-exporter flagship case: a realistic skin object
    /// (the shape GLTFExporter writes for an unordered-bone rig) loses only `skeleton`.
    /// The live GLTFExporter path is covered by the TS capture; this anchors the
    /// byte-level rebuild around a representative document.
    #[test]
    fn representative_exporter_skin_structure() {
        let doc = r#"{"accessors":[{"bufferView":0,"componentType":5126,"count":24,"type":"VEC4"}],"asset":{"generator":"THREE.GLTFExporter","version":"2.0"},"buffers":[{"byteLength":384,"uri":"data:application/octet-stream;base64,AAAA"}],"bufferViews":[{"buffer":0,"byteLength":384}],"meshes":[{"primitives":[{"attributes":{"JOINTS_0":0},"indices":1,"mode":4,"material":0}]}],"materials":[{"pbrMetallicRoughness":{"baseColorFactor":[1,1,1,1],"metallicFactor":0,"roughnessFactor":1}}],"nodes":[{"mesh":0,"name":"Body","skin":0},{"children":[1],"name":"Hips"},{"name":"Spine","parent":1}],"samplers":[{"magFilter":9729,"minFilter":9987}],"scene":0,"scenes":[{"nodes":[0]}],"skin":{"inverseBindMatrices":2,"joints":[3,4],"name":"Body","skeleton":3},"skins":[{"inverseBindMatrices":2,"joints":[3,4],"name":"Body","skeleton":3}],"textures":[],"images":[]}"#;
        let glb = build_glb(doc.as_bytes(), None, 2);
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        let cleaned = json_of(&output);
        assert!(cleaned["skins"][0].get("skeleton").is_none());
        assert_eq!(cleaned["skins"][0]["joints"], serde_json::json!([3, 4]));
        assert_eq!(cleaned["skins"][0]["name"], "Body");
        // everything else preserved semantically
        assert_eq!(cleaned["asset"]["version"], "2.0");
        assert_eq!(cleaned["nodes"].as_array().unwrap().len(), 3);
        assert_eq!(cleaned["accessors"].as_array().unwrap().len(), 1);
        assert_eq!(read_u32_le(&output, 8) as usize, output.len());
        assert_eq!(read_u32_le(&output, GLB_HEADER_BYTES) as usize % 4, 0);
    }

    /// Padding semantics: JSON chunk length always a multiple of 4, pad bytes are 0x20.
    #[test]
    fn padding_is_space_filled_and_aligned() {
        // 3-byte JSON -> padded to 4; 5-byte -> 8; etc.
        for text in [
            b"{\"a\":1}".as_slice(),
            b"{\"ab\":1}".as_slice(),
            b"{\"abc\":1}".as_slice(),
            b"[1,2,3,4,5,6]".as_slice(),
        ] {
            let with_skeleton = {
                // wrap into a skin doc that triggers removal
                let mut doc = br#"{"skins":["#.to_vec();
                doc.extend_from_slice(text);
                doc.extend_from_slice(b",{\"skeleton\":0}]}");
                doc
            };
            let glb = build_glb(&with_skeleton, None, 2);
            let output = remove_skin_skeleton_properties(&glb).unwrap();
            let json_len = read_u32_le(&output, GLB_HEADER_BYTES) as usize;
            assert_eq!(json_len % 4, 0);
            assert_eq!(read_u32_le(&output, 8) as usize, output.len());
            let chunk = &output[20..20 + json_len];
            let text_end = chunk.iter().rposition(|&b| b != 0x20).map_or(0, |p| p + 1);
            assert!(chunk[text_end..].iter().all(|&b| b == 0x20));
            // The JSON itself parses and the skeleton is gone.
            let parsed: Value = serde_json::from_slice(chunk).expect("chunk parses");
            assert!(parsed["skins"]
                .as_array()
                .unwrap()
                .iter()
                .all(|s| s.get("skeleton").is_none()));
        }
    }

    /// Plan/refusal parity: every refusal path yields Unchanged (no output allocation).
    #[test]
    fn plan_is_unchanged_on_all_refusal_paths() {
        let short = vec![0u8; 10];
        assert_eq!(
            plan_skin_skeleton_removal(&short).unwrap(),
            GlbPlan::Unchanged
        );

        let mut bad_magic = build_glb(br#"{"skins":[{"skeleton":0}]}"#, None, 2);
        bad_magic[0..4].copy_from_slice(&0x5847_4C46u32.to_le_bytes());
        assert_eq!(
            plan_skin_skeleton_removal(&bad_magic).unwrap(),
            GlbPlan::Unchanged
        );

        let no_skins = build_glb(br#"{"asset":{"version":"2.0"}}"#, None, 2);
        assert_eq!(
            plan_skin_skeleton_removal(&no_skins).unwrap(),
            GlbPlan::Unchanged
        );

        let no_skeleton = build_glb(br#"{"skins":[{"joints":[0]}]}"#, None, 2);
        assert_eq!(
            plan_skin_skeleton_removal(&no_skeleton).unwrap(),
            GlbPlan::Unchanged
        );
    }

    #[test]
    fn prefix_only_matches_real_full_plan_and_virtual_large_tail() {
        let glb = build_glb(
            br#"{"skins":[{"joints":[0,1],"skeleton":1}]}"#,
            Some(&[7; 64]),
            2,
        );
        let prefix_len = 20 + read_u32_le(&glb, 12) as usize;
        let prefix = &glb[..prefix_len];
        assert_eq!(
            plan_skin_skeleton_removal_prefix(prefix, glb.len() as u64),
            plan_skin_skeleton_removal(&glb)
        );
        // A 64MiB or >u32 tail needs no allocation or slice in the planner.
        for total in [64 * 1024 * 1024u64, u64::from(u32::MAX) + 1234] {
            let GlbPlan::Rebuild {
                header,
                padded_json,
                tail_offset,
            } = plan_skin_skeleton_removal_prefix(prefix, total).unwrap()
            else {
                panic!("expected rebuild")
            };
            assert_eq!(tail_offset, prefix_len);
            assert!(padded_json.len() < 1024);
            assert_eq!(
                read_u32_le(&header, 8),
                (20 + padded_json.len() as u64 + total - prefix_len as u64) as u32
            );
        }
    }

    #[test]
    fn invalid_prefix_is_not_a_silent_pass_and_u32_max_json_never_wraps() {
        let glb = build_glb(br#"{"skins":[{"skeleton":0}]}"#, None, 2);
        assert_eq!(
            plan_skin_skeleton_removal_prefix(&glb[..19], glb.len() as u64),
            Err(GlbSkinCleanupError::InvalidPrefix)
        );
        assert_eq!(
            plan_skin_skeleton_removal_prefix(&glb[..20], glb.len() as u64),
            Err(GlbSkinCleanupError::InvalidPrefix)
        );
        assert_eq!(
            plan_skin_skeleton_removal_prefix(&glb, 1),
            Err(GlbSkinCleanupError::InvalidPrefix)
        );
        let mut malformed = glb;
        malformed[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            plan_skin_skeleton_removal(&malformed),
            Ok(GlbPlan::Unchanged)
        );
        assert_eq!(
            plan_skin_skeleton_removal_prefix(&malformed[..20], u64::from(u32::MAX) + 20),
            Err(GlbSkinCleanupError::InvalidPrefix)
        );
    }

    /// Plan/apply invariants: rebuild preserves the tail byte-for-byte, header fields
    /// are exact, and remove_skin_skeleton_properties == apply(plan) (API equivalence
    /// with the previous inline build).
    #[test]
    fn plan_rebuild_preserves_tail_and_header() {
        let bin = [9u8, 8, 7, 6, 5, 4, 3, 2, 1, 0];
        let glb = build_glb(
            br#"{"skins":[{"joints":[0,1],"skeleton":1}]}"#,
            Some(&bin),
            2,
        );
        let plan = plan_skin_skeleton_removal(&glb).unwrap();
        let GlbPlan::Rebuild {
            header,
            padded_json,
            tail_offset,
        } = &plan
        else {
            panic!("expected Rebuild plan");
        };
        assert_eq!(&header[0..4], &GLB_MAGIC.to_le_bytes());
        assert_eq!(
            &header[4..8],
            &2u32.to_le_bytes(),
            "version copied verbatim"
        );
        let old_json_len = read_u32_le(&glb, GLB_HEADER_BYTES) as usize;
        assert_eq!(*tail_offset, 20 + old_json_len);
        let total = read_u32_le(header, 8) as usize;
        assert_eq!(
            total,
            20 + padded_json.len() + (glb.len() - *tail_offset),
            "checked total length"
        );
        assert_eq!(
            total,
            20 + padded_json.len() + 8 + bin.len(),
            "BIN chunk header + data accounted"
        );
        assert_eq!(padded_json.len() % 4, 0, "JSON chunk 4-aligned");
        let output = apply_glb_plan(&plan, &glb);
        // The tail includes the BIN chunk HEADER + data — compare the full tail span.
        assert_eq!(
            &output[20 + padded_json.len()..],
            &glb[*tail_offset..],
            "tail carried verbatim"
        );
        assert_eq!(
            read_u32_le(&output, 8) as usize,
            output.len(),
            "declared length matches output"
        );
        assert_eq!(
            remove_skin_skeleton_properties(&glb).unwrap(),
            output,
            "public API == plan+apply"
        );
    }

    /// 64MiB synthetic tail: the plan's allocation stays JSON-sized and the tail is
    /// preserved byte-for-byte through apply (live large-binary-export hardening).
    #[test]
    fn plan_allocation_is_json_sized_with_64mib_tail() {
        let tail_size = 64 * 1024 * 1024;
        let tail: Vec<u8> = (0..tail_size).map(|i| (i % 251) as u8).collect();
        let doc = br#"{"skins":[{"joints":[0,1],"skeleton":1,"inverseBindMatrices":[1.0,0.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,0.0,1.0]}]}"#;
        let glb = build_glb(doc, Some(&tail), 2);
        let plan = plan_skin_skeleton_removal(&glb).unwrap();
        let GlbPlan::Rebuild {
            padded_json,
            tail_offset,
            ..
        } = &plan
        else {
            panic!("expected Rebuild plan");
        };
        assert!(
            padded_json.len() < 1024,
            "plan JSON allocation must stay JSON-sized, got {}",
            padded_json.len()
        );
        let old_json_len = read_u32_le(&glb, GLB_HEADER_BYTES) as usize;
        assert_eq!(*tail_offset, 20 + old_json_len);
        let output = apply_glb_plan(&plan, &glb);
        assert_eq!(output.len(), glb.len() - old_json_len + padded_json.len());
        // Compare the FULL tail span (BIN chunk header + data); the assert! form keeps
        // a 64MiB failure out of the test log.
        let out_tail = &output[20 + padded_json.len()..];
        assert_eq!(out_tail.len(), glb.len() - *tail_offset);
        assert!(
            out_tail == &glb[*tail_offset..],
            "64MiB tail byte-identical"
        );
    }

    /// float_roundtrip: exact f32->f64 widenings as written by GLTFExporter survive
    /// cleanup bit-exactly (matches V8 strtod exactness).
    #[test]
    fn float_roundtrip_preserves_exported_numbers() {
        let doc = r#"{"skins":[{"skeleton":0,"inverseBindMatrices":[1.0,0.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,0.0,1.0,0.0,0.10000000149011612,0.20000000298023224,0.30000001192092896,1.0]}]}"#;
        let glb = build_glb(doc.as_bytes(), None, 2);
        let input_doc: Value = serde_json::from_slice(doc.as_bytes()).unwrap();
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        let cleaned = json_of(&output);
        let cleaned_vals = cleaned["skins"][0]["inverseBindMatrices"]
            .as_array()
            .unwrap();
        let input_vals = input_doc["skins"][0]["inverseBindMatrices"]
            .as_array()
            .unwrap();
        assert_eq!(cleaned_vals.len(), input_vals.len());
        for (c, i) in cleaned_vals.iter().zip(input_vals.iter()) {
            assert_eq!(
                c.as_f64().unwrap().to_bits(),
                i.as_f64().unwrap().to_bits(),
                "f64 bits must survive cleanup exactly"
            );
        }
        assert!(cleaned["skins"][0].get("skeleton").is_none());
    }

    /// Semantic sweep on a representative exporter-shaped document: with `skeleton`
    /// removed from the input, every value must be bit-identical (numbers included)
    /// between input and cleaned document — the "actual exported semantic data"
    /// verification anchor.
    #[test]
    fn semantic_numeric_sweep_representative_doc() {
        fn assert_parity(before: &Value, after: &Value) {
            match (before, after) {
                (Value::Number(a), Value::Number(b)) => {
                    assert_eq!(a.as_f64().unwrap().to_bits(), b.as_f64().unwrap().to_bits())
                }
                (Value::String(a), Value::String(b)) => assert_eq!(a, b),
                (Value::Bool(a), Value::Bool(b)) => assert_eq!(a, b),
                (Value::Null, Value::Null) => {}
                (Value::Array(x), Value::Array(y)) => {
                    assert_eq!(x.len(), y.len());
                    for (a, b) in x.iter().zip(y.iter()) {
                        assert_parity(a, b);
                    }
                }
                (Value::Object(x), Value::Object(y)) => {
                    assert_eq!(x.len(), y.len(), "key set size must match");
                    for (k, xv) in x.iter() {
                        let yv = y
                            .get(k)
                            .unwrap_or_else(|| panic!("key {k} lost in cleanup"));
                        assert_parity(xv, yv);
                    }
                }
                _ => panic!("type mismatch between input and cleaned document"),
            }
        }

        // Magnitudes: f32 widenings, -0.0, exponent forms, exact-in-both integers
        // (< 2^53), small decimals. Out-of-range integers (JS silently rounds, serde
        // refuses) are a documented platform difference and excluded by design.
        let doc = r#"{"accessors":[{"bufferView":0,"componentType":5126,"count":24,"type":"VEC4"}],"asset":{"generator":"THREE.GLTFExporter","version":"2.0"},"buffers":[{"byteLength":384}],"nodes":[{"mesh":0,"name":"Body","skin":0,"translation":[0.10000000149011612,-0.0,1e-7],"scale":[1,1,1]}],"scene":0,"scenes":[{"nodes":[0]}],"skins":[{"inverseBindMatrices":[0.10000000149011612,0.20000000298023224,0.30000001192092896,-1.5,0.000001,1234567890123456,1e21],"joints":[0,1],"name":"Body","skeleton":3}]}"#;
        let glb = build_glb(doc.as_bytes(), None, 2);
        let output = remove_skin_skeleton_properties(&glb).unwrap();
        let cleaned = json_of(&output);
        let mut before: Value = serde_json::from_slice(doc.as_bytes()).unwrap();
        // Remove skeleton from the input the same way the service does, then demand
        // FULL parity (key sets included).
        if let Value::Object(map) = &mut before {
            if let Some(Value::Array(skins)) = map.get_mut("skins") {
                for skin in skins.iter_mut() {
                    if let Value::Object(skin_map) = skin {
                        skin_map.remove("skeleton");
                    }
                }
            }
        }
        assert_parity(&before, &cleaned);
        assert!(cleaned["skins"][0].get("skeleton").is_none());
    }
}
