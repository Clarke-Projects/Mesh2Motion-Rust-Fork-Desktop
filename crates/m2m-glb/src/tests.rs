#[path = "../../test-support/native_asset_path.rs"]
mod native_asset_path;
use super::*;
struct Fingerprint(u64);
impl Fingerprint {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }
    fn bytes(&mut self, data: &[u8]) {
        for &byte in data {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }
    fn size(&mut self, n: usize) {
        self.bytes(&(n as u64).to_le_bytes());
    }
    fn text(&mut self, text: &str) {
        self.size(text.len());
        self.bytes(text.as_bytes());
    }
}
fn snapshot_glb(glb: &Glb) -> (u64, usize, usize, usize) {
    let mut h = Fingerprint::new();
    h.text(&glb.json.to_string());
    snapshot_payload(glb, h)
}
fn snapshot_payload(glb: &Glb, mut h: Fingerprint) -> (u64, usize, usize, usize) {
    h.size(glb.binary.len());
    h.bytes(&glb.binary);
    h.size(glb.buffer_offsets.len());
    for &v in &glb.buffer_offsets {
        h.size(v);
    }
    let accesses = glb
        .json
        .get("accessors")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    h.size(accesses);
    for i in 0..accesses {
        match read_accessor(glb, i) {
            Ok(Accessor::Float(a)) => {
                h.bytes(&[0]);
                h.size(a.len());
                for v in a {
                    h.bytes(&v.to_bits().to_le_bytes());
                }
            }
            Ok(Accessor::U8(a)) => {
                h.bytes(&[1]);
                h.size(a.len());
                h.bytes(&a);
            }
            Ok(Accessor::U16(a)) => {
                h.bytes(&[2]);
                h.size(a.len());
                for v in a {
                    h.bytes(&v.to_le_bytes());
                }
            }
            Ok(Accessor::U32(a)) => {
                h.bytes(&[3]);
                h.size(a.len());
                for v in a {
                    h.bytes(&v.to_le_bytes());
                }
            }
            Err(GlbError::InvalidScene(msg)) => {
                h.bytes(&[4]);
                h.text(&msg);
            }
        }
    }
    let views = glb
        .json
        .get("bufferViews")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    h.size(views);
    for i in 0..views {
        match read_buffer_view_bytes(glb, i) {
            Ok(bytes) => {
                h.bytes(&[0]);
                h.size(bytes.len());
                h.bytes(bytes);
            }
            Err(GlbError::InvalidScene(msg)) => {
                h.bytes(&[1]);
                h.text(&msg);
            }
        }
    }
    (h.0, accesses, views, glb.binary.len())
}

#[test]
fn exact_frozen_original_decoder_corpus() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../tests/fixtures/legacy-decoder.tsv");
    let mut count = 0;
    for row in manifest.lines() {
        let fields: Vec<_> = row.splitn(5, '\t').collect();
        assert_eq!(fields.len(), 5);
        let data =
            std::fs::read(native_asset_path::resolve(&root, fields[4])).unwrap_or_else(|e| panic!("{}: {e}", fields[4]));
        let expected = (
            u64::from_str_radix(fields[0], 16).unwrap(),
            fields[1].parse().unwrap(),
            fields[2].parse().unwrap(),
            fields[3].parse().unwrap(),
        );
        let actual = parse_glb(&data).unwrap();
        let corrected = include_str!("../tests/fixtures/corrected-decoder.tsv")
            .lines()
            .nth(count)
            .unwrap();
        let vals = corrected.split('\t').collect::<Vec<_>>();
        assert_eq!(fields[4], vals[4]);
        let expected_new = (
            u64::from_str_radix(vals[0], 16).unwrap(),
            vals[1].parse().unwrap(),
            vals[2].parse().unwrap(),
            vals[3].parse().unwrap(),
        );
        // Historical scalar-correction baseline is retained unchanged.
        // Recover it by restoring only the 18 independently located words,
        // never by running a second production decoder. The new actual stream
        // is separately required to equal the pinned WASM bytes exactly.
        let mut reconstructed = actual;
        for change in include_str!("../tests/fixtures/scalar-to-meshopt11-simd-words.tsv").lines() {
            let c = change.split('\t').collect::<Vec<_>>();
            if c[0] != fields[4] {
                continue;
            }
            let view: usize = c[1].parse().unwrap();
            let row: usize = c[2].parse().unwrap();
            let lane: usize = c[3].parse().unwrap();
            let before: i16 = c[4].parse().unwrap();
            let after: i16 = c[5].parse().unwrap();
            let start = reconstructed.json["bufferViews"][view]["byteOffset"]
                .as_u64()
                .unwrap() as usize
                + row * 8
                + lane * 2;
            assert_eq!(
                &reconstructed.binary[start..start + 2],
                &after.to_le_bytes()
            );
            reconstructed.binary[start..start + 2].copy_from_slice(&before.to_le_bytes());
        }
        assert_eq!(
            snapshot_glb(&reconstructed),
            expected_new,
            "{}: historical scalar correction or non-quaternion data changed",
            fields[4]
        );
        let manifest = include_str!("../tests/fixtures/meshopt-quaternion-oracle.tsv");
        for oracle in manifest
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
        {
            if oracle[0] != fields[4] {
                continue;
            }
            let raw = std::fs::read(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures")
                    .join(oracle[5]),
            )
            .unwrap();
            let mut words = raw
                .as_chunks::<8>()
                .0
                .iter()
                .map(|row| {
                    std::array::from_fn(|i| u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]))
                })
                .collect::<Vec<[u16; 4]>>();
            meshopt_rs::vertex::filter::decode_filter_quat(&mut words);
            let broken = words
                .iter()
                .flatten()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>();
            let view: usize = oracle[1].parse().unwrap();
            let start = reconstructed.json["bufferViews"][view]["byteOffset"]
                .as_u64()
                .unwrap() as usize;
            reconstructed.binary[start..start + broken.len()].copy_from_slice(&broken);
        }
        assert_eq!(
            snapshot_glb(&reconstructed),
            expected,
            "{}: non-quaternion baseline unexpectedly changed",
            fields[4]
        );
        count += 1;
    }
    assert_eq!(count, 21);
}

#[test]
fn independent_owned_glb_payload_and_raw_json_match() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let row = include_str!("../tests/fixtures/owned-decoder.tsv").trim_end();
    let f: Vec<_> = row.splitn(5, '\t').collect();
    assert_eq!(f.len(), 5);
    let bytes = std::fs::read(native_asset_path::resolve(&root, f[4])).unwrap();
    let json_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let raw_json: Value = serde_json::from_slice(&bytes[20..20 + json_len]).unwrap();
    let raw_bin = &bytes[28 + json_len..];
    let decoded = parse_glb(&bytes).unwrap();
    assert_eq!(decoded.json, raw_json);
    assert_eq!(decoded.binary, raw_bin);
    assert_eq!(decoded.buffer_offsets, vec![0]);
    assert_eq!(
        snapshot_payload(&decoded, Fingerprint::new()),
        (
            u64::from_str_radix(f[0], 16).unwrap(),
            f[1].parse().unwrap(),
            f[2].parse().unwrap(),
            f[3].parse().unwrap()
        )
    );
}

fn glb(json: &Value, bytes: &[u8]) -> Vec<u8> {
    let mut payload = json.to_string().into_bytes();
    while !payload.len().is_multiple_of(4) {
        payload.push(b' ');
    }
    let mut data = Vec::new();
    data.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    data.extend_from_slice(&2_u32.to_le_bytes());
    data.extend_from_slice(&((12 + 8 + payload.len() + 8 + bytes.len()) as u32).to_le_bytes());
    data.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    data.extend_from_slice(&JSON_CHUNK.to_le_bytes());
    data.extend_from_slice(&payload);
    data.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    data.extend_from_slice(&BIN_CHUNK.to_le_bytes());
    data.extend_from_slice(bytes);
    data
}
fn error(msg: &str) -> GlbError {
    GlbError::InvalidScene(msg.to_owned())
}

#[test]
fn envelope_truncation_and_header_errors_remain_exact() {
    let data = glb(
        &serde_json::json!({"buffers":[{"byteLength":4}]}),
        &[1, 2, 3, 4],
    );
    for cut in 0..data.len() {
        assert_eq!(
            parse_glb(&data[..cut]).unwrap_err(),
            error(if cut < 20 {
                "GLB header too short"
            } else {
                "invalid GLB header"
            })
        );
    }
    let mut corrupt = data.clone();
    corrupt[0] = 0;
    assert_eq!(
        parse_glb(&corrupt).unwrap_err(),
        error("invalid GLB header")
    );
    let mut corrupt = data.clone();
    corrupt[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        parse_glb(&corrupt).unwrap_err(),
        error("GLB chunk out of bounds")
    );
    let mut corrupt = data;
    corrupt[16..20].copy_from_slice(&0_u32.to_le_bytes());
    assert_eq!(
        parse_glb(&corrupt).unwrap_err(),
        error("GLB has no JSON chunk")
    );
}

#[test]
fn buffer_and_accessor_invalid_bounds_are_explicit_errors() {
    let too_large = glb(
        &serde_json::json!({"buffers":[{"byteLength":9}]}),
        &[1, 2, 3, 4],
    );
    assert_eq!(
        parse_glb(&too_large).unwrap_err(),
        error("buffers exceed BIN chunk")
    );
    let base = serde_json::json!({"buffers":[{"byteLength":8}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":8}],"accessors":[{"bufferView":0,"componentType":5126,"count":2,"type":"SCALAR"}]});
    let decoded = parse_glb(&glb(&base, &[0; 8])).unwrap();
    assert_eq!(
        read_accessor(&decoded, 1).unwrap_err(),
        error("missing accessor 1")
    );
    assert_eq!(
        read_buffer_view_bytes(&decoded, 1).unwrap_err(),
        error("missing image bufferView")
    );
    let mut oversized = base.clone();
    oversized["accessors"][0]["count"] = Value::from((MAX_ACCESSOR_COUNT + 1) as u64);
    assert_eq!(
        read_accessor(&parse_glb(&glb(&oversized, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("accessor count too large")
    );
    let mut truncated = base.clone();
    truncated["accessors"][0]["count"] = Value::from(3);
    assert_eq!(
        read_accessor(&parse_glb(&glb(&truncated, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("accessor out of bounds")
    );
    let mut stride = base.clone();
    stride["bufferViews"][0]["byteStride"] = Value::from(2);
    assert_eq!(
        read_accessor(&parse_glb(&glb(&stride, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("invalid accessor stride")
    );
    let mut offset = base.clone();
    offset["bufferViews"][0]["byteOffset"] = Value::from(usize::MAX as u64);
    assert_eq!(
        read_accessor(&parse_glb(&glb(&offset, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("accessor offset overflow")
    );
    assert_eq!(
        read_buffer_view_bytes(&parse_glb(&glb(&offset, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("image length overflow")
    );
    let mut stride = base;
    stride["bufferViews"][0]["byteStride"] = Value::from(usize::MAX as u64);
    assert_eq!(
        read_accessor(&parse_glb(&glb(&stride, &[0; 8])).unwrap(), 0).unwrap_err(),
        error("accessor offset overflow")
    );
}

#[test]
fn typed_accessor_indices_are_bounded_without_panics() {
    let f = Accessor::Float(vec![1., 2., 3., 4.]);
    assert_eq!(f.float2(1).unwrap(), [3., 4.]);
    assert_eq!(
        f.float2(usize::MAX).unwrap_err(),
        error("short VEC2 accessor")
    );
    assert_eq!(
        f.float3(usize::MAX).unwrap_err(),
        error("short VEC3 accessor")
    );
    assert_eq!(
        f.float4(usize::MAX).unwrap_err(),
        error("short VEC4 accessor")
    );
    assert_eq!(
        f.mat4(usize::MAX).unwrap_err(),
        error("short MAT4 accessor")
    );
    assert_eq!(
        f.color(usize::MAX, 4).unwrap_err(),
        error("short color accessor")
    );
    let u = Accessor::U16(vec![1, 2, 3, 4]);
    assert_eq!(
        u.u16_4(usize::MAX).unwrap_err(),
        error("short joint accessor")
    );
    assert_eq!(
        u.index(usize::MAX).unwrap_err(),
        error("short index accessor")
    );
    assert_eq!(normalized_i16(i16::MIN), -1.0);
    assert_eq!(normalized_i16(i16::MAX), 1.0);
}

#[test]
fn meshopt_bad_span_and_decoded_bound_fail_before_decode() {
    let mut json = serde_json::json!({"buffers":[{"byteLength":4}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":4,"extensions":{"EXT_meshopt_compression":{"buffer":0,"byteOffset":0,"byteLength":5,"byteStride":4,"count":1,"mode":"ATTRIBUTES","filter":"NONE"}}}]});
    assert_eq!(
        parse_glb(&glb(&json, &[0; 4])).unwrap_err(),
        error("meshopt source exceeds BIN chunk")
    );
    let cmp = &mut json["bufferViews"][0]["extensions"]["EXT_meshopt_compression"];
    cmp["byteLength"] = Value::from(4);
    cmp["count"] = Value::from(32 * 1024 * 1024);
    assert_eq!(
        parse_glb(&glb(&json, &[0; 4])).unwrap_err(),
        error("meshopt decoded stream exceeds limit")
    );
    let cmp = &mut json["bufferViews"][0]["extensions"]["EXT_meshopt_compression"];
    cmp["count"] = Value::from(1);
    cmp["mode"] = Value::from("UNKNOWN");
    assert_eq!(
        parse_glb(&glb(&json, &[0; 4])).unwrap_err(),
        error("unsupported meshopt mode UNKNOWN")
    );
}

fn strict_base() -> Value {
    serde_json::json!({
        "asset":{"version":"2.0"},
        "buffers":[{"byteLength":8}],
        "bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":4},{"buffer":0,"byteOffset":4,"byteLength":4}],
        "accessors":[{"bufferView":0,"componentType":5126,"count":1,"type":"SCALAR"}]
    })
}

fn strict_kind(data: &[u8], limits: &StrictLimits, kind: StrictErrorKind, location: &str) {
    match parse_glb_strict(data, limits).unwrap_err() {
        StrictGlbError::Preflight {
            kind: actual,
            location: at,
            ..
        } => {
            assert_eq!(actual, kind, "{at}");
            assert_eq!(at, location);
        }
        other => panic!("expected preflight, got {other:?}"),
    }
}

#[test]
fn strict_envelope_and_chunk_budgets_are_opt_in() {
    let source = glb(&strict_base(), &[0; 8]);
    let limits = StrictLimits::default();
    assert!(parse_glb_strict(&source, &limits).is_ok());
    let mut trailing = source.clone();
    trailing.push(0);
    assert!(parse_glb(&trailing).is_ok());
    strict_kind(&trailing, &limits, StrictErrorKind::Malformed, "header");

    let mut duplicate = source.clone();
    duplicate.extend_from_slice(&4u32.to_le_bytes());
    duplicate.extend_from_slice(&BIN_CHUNK.to_le_bytes());
    duplicate.extend_from_slice(&[0; 4]);
    let len = duplicate.len() as u32;
    duplicate[8..12].copy_from_slice(&len.to_le_bytes());
    assert!(parse_glb(&duplicate).is_ok());
    strict_kind(&duplicate, &limits, StrictErrorKind::Malformed, "chunks");

    let mut unknown = source.clone();
    unknown[16..20].copy_from_slice(&0u32.to_le_bytes());
    strict_kind(&unknown, &limits, StrictErrorKind::Unsupported, "chunks");
    strict_kind(
        &source,
        &StrictLimits {
            input_bytes: source.len() - 1,
            ..limits
        },
        StrictErrorKind::ResourceLimit,
        "header",
    );
    strict_kind(
        &source,
        &StrictLimits {
            json_bytes: 4,
            ..limits
        },
        StrictErrorKind::ResourceLimit,
        "chunks.JSON",
    );
    strict_kind(
        &source,
        &StrictLimits {
            decoded_bytes: 4,
            ..limits
        },
        StrictErrorKind::ResourceLimit,
        "chunks.BIN",
    );
}

#[test]
fn strict_view_and_accessor_metadata_never_cross_declared_boundaries() {
    let limits = StrictLimits::default();
    let mut value = strict_base();
    value["accessors"][0]["count"] = Value::from(2);
    let source = glb(&value, &[0; 8]);
    assert!(read_accessor(&parse_glb(&source).unwrap(), 0).is_ok());
    strict_kind(&source, &limits, StrictErrorKind::Malformed, "/accessors/0");
    value = strict_base();
    value["accessors"][0]["sparse"] = serde_json::json!({"count":1});
    assert!(parse_glb(&glb(&value, &[0; 8])).is_err());
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/accessors/0/sparse/indices",
    );
    value = strict_base();
    value["bufferViews"][1]["byteLength"] = Value::from(5);
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/bufferViews/1",
    );
    value = strict_base();
    value["accessors"][0]["byteOffset"] = Value::from(1);
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/accessors/0",
    );
    value = strict_base();
    value["accessors"][0]["normalized"] = Value::from("false");
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/accessors/0",
    );
    value = strict_base();
    let second = value["accessors"][0].clone();
    value["accessors"].as_array_mut().unwrap().push(second);
    strict_kind(
        &glb(&value, &[0; 8]),
        &StrictLimits {
            accessor_bytes: 7,
            ..limits
        },
        StrictErrorKind::ResourceLimit,
        "/accessors/1",
    );
}

#[test]
fn strict_extensions_and_external_resources_fail_closed() {
    let limits = StrictLimits::default();
    let mut value = strict_base();
    value["extensionsRequired"] = serde_json::json!(["KHR_draco_mesh_compression"]);
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Unsupported,
        "extensionsRequired",
    );
    value = strict_base();
    value["extensionsUsed"] = serde_json::json!(["KHR_materials_transmission"]);
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::Unsupported,
        "extensionsUsed",
    );
    value = strict_base();
    value["buffers"][0]["uri"] = Value::from("../outside.bin");
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::MissingResource,
        "/buffers/0",
    );
    value = strict_base();
    value["images"] = serde_json::json!([{"uri":"https://example.invalid/a.png"}]);
    strict_kind(
        &glb(&value, &[0; 8]),
        &limits,
        StrictErrorKind::MissingResource,
        "/images/0",
    );
}

#[test]
fn strict_aggregate_meshopt_preflight_refuses_before_decoding_any_stream() {
    let value = serde_json::json!({
      "asset":{"version":"2.0"},
      "extensionsUsed":["EXT_meshopt_compression"],
      "extensionsRequired":["EXT_meshopt_compression"],
      "buffers":[{"byteLength":4},{"byteLength":16,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}],
      "bufferViews":[
         {"buffer":1,"byteOffset":0,"byteLength":8,"extensions":{"EXT_meshopt_compression":{"buffer":0,"byteOffset":0,"byteLength":4,"mode":"ATTRIBUTES","byteStride":4,"count":2}}},
         {"buffer":1,"byteOffset":8,"byteLength":8,"extensions":{"EXT_meshopt_compression":{"buffer":0,"byteOffset":0,"byteLength":4,"mode":"ATTRIBUTES","byteStride":4,"count":2}}}
      ]
    });
    let limits = StrictLimits {
        decoded_bytes: 16,
        ..StrictLimits::default()
    };
    // These are intentionally invalid compressed bytes. A codec error would mean
    // we started decoding before proving the entire aggregate budget.
    strict_kind(
        &glb(&value, &[0; 4]),
        &limits,
        StrictErrorKind::ResourceLimit,
        "/bufferViews/1/extensions/EXT_meshopt_compression",
    );
    let mut bad = value.clone();
    bad["bufferViews"][1]["extensions"]["EXT_meshopt_compression"]["byteLength"] = Value::from(5);
    strict_kind(
        &glb(&bad, &[0; 4]),
        &StrictLimits::default(),
        StrictErrorKind::Malformed,
        "/bufferViews/1/extensions/EXT_meshopt_compression",
    );
    bad = value;
    bad["bufferViews"][1]
        .as_object_mut()
        .unwrap()
        .remove("extensions");
    strict_kind(
        &glb(&bad, &[0; 4]),
        &StrictLimits::default(),
        StrictErrorKind::Unsupported,
        "/bufferViews/1",
    );
}

#[test]
fn strict_corpus_keeps_all_corrected_decoder_bytes_after_material_admission() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let manifest = include_str!("../tests/fixtures/corrected-decoder.tsv");
    let owned = include_str!("../tests/fixtures/owned-decoder.tsv");
    let mut count = 0;
    for row in manifest.lines().chain(owned.lines()) {
        let path = row.splitn(5, '\t').nth(4).unwrap();
        let data = std::fs::read(native_asset_path::resolve(&root, path)).unwrap();
        let strict = parse_glb_strict(&data, &StrictLimits::default())
            .unwrap_or_else(|e| panic!("{path}: {e}"));
        let legacy = parse_glb(&data).unwrap();
        assert_eq!(strict.json, legacy.json, "{path}");
        assert_eq!(strict.binary, legacy.binary, "{path}");
        assert_eq!(strict.buffer_offsets, legacy.buffer_offsets, "{path}");
        count += 1;
    }
    assert_eq!(count, 22);
}

#[test]
fn strict_khr_material_extension_allowlist_is_exact_typed_and_located() {
    let limits = StrictLimits::default();
    let mut valid = strict_base();
    valid["extensionsUsed"] = serde_json::json!([
        "KHR_materials_ior",
        "KHR_materials_specular",
        "KHR_materials_clearcoat"
    ]);
    valid["extensionsRequired"] = serde_json::json!(["KHR_materials_specular"]);
    valid["textures"] = serde_json::json!([{}, {}]); // graph checked by scene adapter
    valid["materials"] = serde_json::json!([{"extensions":{
        "KHR_materials_ior":{"ior":0},
        "KHR_materials_specular":{"specularFactor":0.95,"specularColorFactor":[2.37,2.37,2.37],"specularTexture":{"index":0,"texCoord":1}},
        "KHR_materials_clearcoat":{"clearcoatFactor":0.1,"clearcoatRoughnessFactor":0.2,"clearcoatNormalTexture":{"index":1,"scale":-0.1}}
    }}]);
    assert!(parse_glb_strict(&glb(&valid, &[0; 8]), &limits).is_ok());
    let mut invalid = valid.clone();
    invalid["extensionsRequired"] = serde_json::json!(["EXT_meshopt_compression"]);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "extensionsRequired",
    );
    invalid = valid.clone();
    invalid["extensionsUsed"] = serde_json::json!(["KHR_materials_ior", "KHR_materials_ior"]);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "extensionsUsed",
    );
    invalid = valid.clone();
    invalid["extensionsUsed"] =
        serde_json::json!(["KHR_materials_specular", "KHR_materials_clearcoat"]);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/materials/0/extensions/KHR_materials_ior",
    );
    invalid = valid.clone();
    invalid["nodes"] = serde_json::json!([{"extensions":{"KHR_materials_ior":{"ior":1.45}}}]);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Unsupported,
        "/nodes/0/extensions/KHR_materials_ior",
    );
    invalid = valid.clone();
    invalid["materials/0"] = serde_json::json!({"extensions":{"KHR_materials_ior":{"ior":1.45}}});
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Unsupported,
        "/materials~10/extensions/KHR_materials_ior",
    );
    invalid = valid.clone();
    invalid["materials"][0]["extensions"]["KHR_materials_ior"]["ior"] = Value::from("1.45");
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/materials/0/extensions/KHR_materials_ior/ior",
    );
    invalid = valid.clone();
    invalid["materials"][0]["extensions"]["KHR_materials_specular"]["specularColorFactor"] =
        serde_json::json!([-1, 1, 1]);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/materials/0/extensions/KHR_materials_specular/specularColorFactor",
    );
    invalid = valid.clone();
    invalid["materials"][0]["extensions"]["KHR_materials_clearcoat"]["futureField"] =
        Value::from(1);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Unsupported,
        "/materials/0/extensions/KHR_materials_clearcoat/futureField",
    );
    invalid = valid.clone();
    invalid["materials"][0]["extensions"]["KHR_materials_specular"]["specularTexture"]["index"] =
        Value::from(9);
    strict_kind(
        &glb(&invalid, &[0; 8]),
        &limits,
        StrictErrorKind::Malformed,
        "/materials/0/extensions/KHR_materials_specular/specularTexture",
    );
    invalid = valid;
    invalid["extensionsUsed"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("KHR_texture_transform"));
    invalid["materials"][0]["extensions"]["KHR_materials_specular"]["specularTexture"]
        ["extensions"] = serde_json::json!({"KHR_texture_transform":{"offset":[0.5,0.5],"scale":[1.,-1.],"rotation":0.2,"texCoord":0}});
    assert!(parse_glb_strict(&glb(&invalid, &[0; 8]), &limits).is_ok());
    invalid["materials"][0]["extensions"]["KHR_materials_specular"]["specularTexture"]
        ["extensions"]["KHR_texture_transform"]["offset"] = serde_json::json!([0.5, 0.5, 0.5]);
    strict_kind(&glb(&invalid,&[0;8]),&limits,StrictErrorKind::Malformed,"/materials/0/extensions/KHR_materials_specular/specularTexture/extensions/KHR_texture_transform/offset");
}

#[test]
fn signed_quaternion_filter_matches_independent_three_wasm_all_nine() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let manifest = include_str!("../tests/fixtures/meshopt-quaternion-oracle.tsv");
    let mut total = 0;
    for row in manifest.lines() {
        let cols: Vec<_> = row.split('\t').collect();
        let count: usize = cols[2].parse().unwrap();
        let expected = std::fs::read(fixtures.join(cols[3])).unwrap();
        let raw = std::fs::read(fixtures.join(cols[5])).unwrap();
        let mut words = raw
            .as_chunks::<8>()
            .0
            .iter()
            .map(|row| std::array::from_fn(|i| u16::from_le_bytes([row[i * 2], row[i * 2 + 1]])))
            .collect::<Vec<[u16; 4]>>();
        let mut defective = words.clone();
        meshopt_rs::vertex::filter::decode_filter_quat(&mut defective);
        decode_signed_quaternion_filter(&mut words).unwrap();
        let output = words
            .iter()
            .flatten()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>();
        let old = defective
            .iter()
            .flatten()
            .flat_map(|w| w.to_le_bytes())
            .collect::<Vec<_>>();
        assert_ne!(old, expected, "{}", cols[0]);
        assert_eq!(output.len(), count * 8);
        let mismatches = output
            .as_chunks::<2>()
            .0
            .iter()
            .zip(expected.as_chunks::<2>().0)
            .filter(|(a, b)| a != b)
            .count();
        let max = output
            .as_chunks::<2>()
            .0
            .iter()
            .zip(expected.as_chunks::<2>().0)
            .map(|(a, b)| {
                (i32::from(i16::from_le_bytes(*a)) - i32::from(i16::from_le_bytes(*b))).abs()
            })
            .max()
            .unwrap_or(0);
        eprintln!(
            "{}: {mismatches} of {} components differ; max {max}",
            cols[0],
            count * 4
        );
        assert_eq!(max, 0, "{}", cols[0]);
        assert_eq!(mismatches, 0, "{}", cols[0]);
        assert_eq!(output, expected, "{}", cols[0]);
        // Full existing decoder actual stream must equal the corrected filter
        // over independent raw meshoptimizer output, not merely a norm check.
        let glb = parse_glb(&std::fs::read(native_asset_path::resolve(&root, cols[0])).unwrap()).unwrap();
        assert_eq!(
            read_buffer_view_bytes(&glb, cols[1].parse().unwrap()).unwrap(),
            output
        );
        let angle = |a: [i16; 4], b: [i16; 4]| {
            let a = a.map(f64::from);
            let b = b.map(f64::from);
            let dot = a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
            let na = a.iter().map(|x| x * x).sum::<f64>().sqrt();
            let nb = b.iter().map(|x| x * x).sum::<f64>().sqrt();
            2. * (dot / (na * nb)).abs().min(1.).acos().to_degrees()
        };
        let expected_rows = expected
            .as_chunks::<8>()
            .0
            .iter()
            .map(|row| std::array::from_fn(|i| i16::from_le_bytes([row[i * 2], row[i * 2 + 1]])))
            .collect::<Vec<[i16; 4]>>();
        let mut max_new_angle = 0.0_f64;
        for (row, w) in words.iter().enumerate() {
            max_new_angle = max_new_angle.max(angle(w.map(|v| v as i16), expected_rows[row]));
        }
        assert!(max_new_angle < 0.01, "{}", cols[0]);
        let view: usize = cols[1].parse().unwrap();
        let mut worst: Option<(f64, usize, String, f32)> = None;
        for clip in glb.json["animations"].as_array().unwrap() {
            for ch in clip["channels"].as_array().unwrap() {
                if ch["target"]["path"] != "rotation" {
                    continue;
                }
                let sampler = &clip["samplers"][ch["sampler"].as_u64().unwrap() as usize];
                let accessor = &glb.json["accessors"][sampler["output"].as_u64().unwrap() as usize];
                if accessor["bufferView"].as_u64() != Some(view as u64) {
                    continue;
                }
                let first = accessor["byteOffset"].as_u64().unwrap_or(0) as usize / 8;
                let n = accessor["count"].as_u64().unwrap() as usize;
                let times = match read_accessor(&glb, sampler["input"].as_u64().unwrap() as usize)
                    .unwrap()
                {
                    Accessor::Float(v) => v,
                    _ => panic!("expected float times"),
                };
                for (offset, time) in times.iter().copied().enumerate().take(n) {
                    let row = first + offset;
                    let degrees = angle(defective[row].map(|v| v as i16), expected_rows[row]);
                    if worst.as_ref().is_none_or(|w| degrees > w.0) {
                        let node =
                            &glb.json["nodes"][ch["target"]["node"].as_u64().unwrap() as usize];
                        worst = Some((
                            degrees,
                            row,
                            node["name"].as_str().unwrap_or("").into(),
                            time,
                        ));
                    }
                }
            }
        }
        let (old_angle, row, bone, time) = worst.unwrap();
        eprintln!("POSE_ORACLE {} bone={} t={time:.6} old_angle={old_angle:.6} new_max_angle={max_new_angle:.6} old={:?} corrected={:?} WASM={:?}",cols[0],bone,defective[row].map(|w|w as i16),words[row].map(|w|w as i16),expected_rows[row]);
        assert!(old_angle > 30., "{}", cols[0]);
        total += count;
    }
    assert_eq!(total, 8117);
}

#[test]
fn signed_quaternion_filter_reconstructs_negative_components_and_rejects_malformed_rows() {
    // 12-bit scale with largest component at W. Negative first component
    // must stay negative while omitted W is reconstructed as positive.
    let mut q = [[(-1000i16) as u16, 500, (-250i16) as u16, 2047]];
    decode_signed_quaternion_filter(&mut q).unwrap();
    let signed = q[0].map(|v| v as i16);
    assert!(signed[0] < 0 && signed[1] > 0 && signed[2] < 0 && signed[3] > 0);
    let norm = signed
        .iter()
        .map(|v| (f64::from(*v) / 32767.).powi(2))
        .sum::<f64>();
    assert!((norm - 1.).abs() < 1e-4);
    assert!(decode_signed_quaternion_filter(&mut [[0, 0, 0, 0]]).is_err());
    assert!(decode_signed_quaternion_filter(&mut [[u16::MAX / 2, 1, 1, 2047]]).is_err());
    assert!(decode_signed_quaternion_filter(&mut [[2047, 2047, 1, 2047]]).is_err());
    // Known half-step and missing-component cases from the independent
    // meshoptimizer 1.1 reference, not a production special case.
    let mut exact = [
        [15008, (-29400_i16) as u16, 11216, 32767],
        [
            (-26055_i16) as u16,
            (-19397_i16) as u16,
            (-7134_i16) as u16,
            32766,
        ],
    ];
    decode_signed_quaternion_filter(&mut exact).unwrap();
    assert_eq!(exact[0].map(|v| v as i16), [10612, -20789, 7931, 21586]);
    assert_eq!(exact[1].map(|v| v as i16), [-13716, -5044, 22818, -18424]);
}

#[test]
fn strict_implicit_zero_accessor_has_exact_rows_and_is_allocation_bounded() {
    let mut value = strict_base();
    value["accessors"][0] = serde_json::json!({"componentType":5126,"count":4,"type":"VEC3"});
    let raw = glb(&value, &[0; 8]);
    let data = parse_glb_strict(&raw, &StrictLimits::default()).unwrap();
    let rows = read_accessor(&data, 0).unwrap();
    assert_eq!(rows.len(), 12);
    for i in 0..4 {
        assert_eq!(rows.float3(i).unwrap(), [0.; 3]);
    }
    strict_kind(
        &raw,
        &StrictLimits {
            accessor_bytes: 47,
            ..StrictLimits::default()
        },
        StrictErrorKind::ResourceLimit,
        "/accessors/0",
    );
    value["accessors"][0]["byteOffset"] = Value::from(0);
    strict_kind(
        &glb(&value, &[0; 8]),
        &StrictLimits::default(),
        StrictErrorKind::Malformed,
        "/accessors/0",
    );
}

// Source-authored sparse GLB witnesses. The dense expected values below are
// independent closed-form row replacements, not calls into the decoder.
fn sparse_float_fixture(index_type: u32) -> (Value, Vec<u8>) {
    let mut bytes = vec![0; 40];
    let (first, last) = match index_type {
        5121 => (vec![1], vec![3]),
        5123 => (1u16.to_le_bytes().to_vec(), 3u16.to_le_bytes().to_vec()),
        5125 => (1u32.to_le_bytes().to_vec(), 3u32.to_le_bytes().to_vec()),
        _ => unreachable!(),
    };
    let width = first.len();
    bytes[4..4 + width].copy_from_slice(&first);
    bytes[4 + width..4 + 2 * width].copy_from_slice(&last);
    for (out, x) in bytes[16..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip([1.25f32, -2., 3., 4., 5., 6.])
    {
        out.copy_from_slice(&x.to_le_bytes());
    }
    let json = serde_json::json!({
        "asset":{"version":"2.0"},"buffers":[{"byteLength":40}],
        "bufferViews":[{"buffer":0,"byteLength":12},{"buffer":0,"byteOffset":12,"byteLength":28}],
        "accessors":[{"type":"VEC3","count":4,"componentType":5126,"sparse":{
            "count":2,"indices":{"bufferView":0,"byteOffset":4,"componentType":index_type},
            "values":{"bufferView":1,"byteOffset":4}
        }}]
    });
    (json, bytes)
}

#[test]
fn sparse_implicit_zero_float_vec3_supports_all_unsigned_index_types() {
    for index_type in [5121, 5123, 5125] {
        let (json, bytes) = sparse_float_fixture(index_type);
        let source = glb(&json, &bytes);
        for parsed in [
            parse_glb(&source).unwrap(),
            parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
        ] {
            let Accessor::Float(rows) = read_accessor(&parsed, 0).unwrap() else {
                panic!("expected float sparse rows")
            };
            assert_eq!(
                rows,
                vec![0., 0., 0., 1.25, -2., 3., 0., 0., 0., 4., 5., 6.]
            );
        }
    }
}

#[test]
fn sparse_replaces_values_in_nonzero_strided_base_without_touching_other_rows() {
    let mut bytes = vec![0; 76];
    for (row, values) in [[11.0f32, 12., 13.], [21., 22., 23.], [31., 32., 33.]]
        .iter()
        .enumerate()
    {
        for (out, x) in bytes[4 + row * 16..16 + row * 16]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(values)
        {
            out.copy_from_slice(&x.to_le_bytes());
        }
    }
    bytes[48..50].copy_from_slice(&[0, 2]);
    for (out, x) in bytes[52..]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip([100.0f32, 101., 102., -10., -11., -12.])
    {
        out.copy_from_slice(&x.to_le_bytes());
    }
    let json = serde_json::json!({
        "asset":{"version":"2.0"}, "buffers":[{"byteLength":76}],
        "bufferViews":[
            {"buffer":0,"byteLength":48,"byteStride":16,"target":34962},
            {"buffer":0,"byteOffset":48,"byteLength":2},
            {"buffer":0,"byteOffset":52,"byteLength":24}
        ],
        "accessors":[{"bufferView":0,"byteOffset":4,"type":"VEC3","count":3,"componentType":5126,
            "sparse":{"count":2,"indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}}}]
    });
    let source = glb(&json, &bytes);
    for parsed in [
        parse_glb(&source).unwrap(),
        parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
    ] {
        let Accessor::Float(rows) = read_accessor(&parsed, 0).unwrap() else {
            panic!("expected float sparse rows")
        };
        assert_eq!(
            rows,
            vec![100., 101., 102., 21., 22., 23., -10., -11., -12.]
        );
    }

    // Legacy path used to accept sparse metadata and silently return the base.
    let mut malformed = json.clone();
    malformed["bufferViews"][0]["byteLength"] = Value::from(47);
    assert!(parse_glb(&glb(&malformed, &bytes)).is_err());
    strict_kind(
        &glb(&malformed, &bytes),
        &StrictLimits::default(),
        StrictErrorKind::Malformed,
        "/accessors/0",
    );
}

#[test]
fn sparse_normalized_values_preserve_existing_component_representation() {
    for (component_type, width) in [(5121, 1usize), (5122, 2), (5123, 2)] {
        let mut bytes = vec![0; 4 + 4 * width];
        bytes[0] = 1;
        match component_type {
            5121 => bytes[4..].copy_from_slice(&[0, 128, 255, 1]),
            5122 => {
                for (out, x) in bytes[4..].as_chunks_mut::<2>().0.iter_mut().zip([
                    i16::MIN,
                    -16384,
                    0,
                    i16::MAX,
                ]) {
                    out.copy_from_slice(&x.to_le_bytes());
                }
            }
            5123 => {
                for (out, x) in bytes[4..]
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip([0u16, 32768, 65535, 1])
                {
                    out.copy_from_slice(&x.to_le_bytes());
                }
            }
            _ => unreachable!(),
        }
        let source = glb(
            &serde_json::json!({
                "asset":{"version":"2.0"},"buffers":[{"byteLength":bytes.len()}],
                "bufferViews":[{"buffer":0,"byteLength":1},{"buffer":0,"byteOffset":4,"byteLength":4*width}],
                "accessors":[{"type":"VEC4","count":2,"componentType":component_type,"normalized":true,
                    "sparse":{"count":1,"indices":{"bufferView":0,"componentType":5121},"values":{"bufferView":1}}}]
            }),
            &bytes,
        );
        for parsed in [
            parse_glb(&source).unwrap(),
            parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
        ] {
            let rows = read_accessor(&parsed, 0).unwrap();
            assert_eq!(rows.color(0, 4).unwrap(), [0.; 4]);
            let expected = match component_type {
                5121 => [0., 128. / 255., 1., 1. / 255.],
                5122 => [-1., -16384. / 32767., 0., 1.],
                5123 => [0., 32768. / 65535., 1., 1. / 65535.],
                _ => unreachable!(),
            };
            assert_eq!(rows.color(1, 4).unwrap(), expected);
            match rows {
                Accessor::U8(v) => assert_eq!(&v[4..], &[0, 128, 255, 1]),
                Accessor::U16(v) => assert_eq!(&v[4..], &[0, 32768, 65535, 1]),
                Accessor::Float(v) => assert_eq!(&v[4..], &expected),
                _ => panic!("unexpected normalized sparse representation"),
            }
        }
    }
}

#[test]
fn sparse_rejects_duplicate_descending_out_of_range_truncated_and_unaligned_rows() {
    let (json, bytes) = sparse_float_fixture(5123);
    let limits = StrictLimits::default();
    for pair in [[1u16, 1u16], [3, 1], [1, 4]] {
        let mut bad = bytes.clone();
        bad[4..6].copy_from_slice(&pair[0].to_le_bytes());
        bad[6..8].copy_from_slice(&pair[1].to_le_bytes());
        let source = glb(&json, &bad);
        assert!(parse_glb(&source).is_err());
        strict_kind(
            &source,
            &limits,
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/indices",
        );
    }
    for (pointer, value, kind, at) in [
        (
            "/bufferViews/0/byteLength",
            Value::from(7),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/indices",
        ),
        (
            "/bufferViews/1/byteLength",
            Value::from(27),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/values",
        ),
        (
            "/accessors/0/sparse/indices/byteOffset",
            Value::from(3),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/indices",
        ),
        (
            "/accessors/0/sparse/values/byteOffset",
            Value::from(2),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/values",
        ),
        (
            "/accessors/0/sparse/indices/componentType",
            Value::from(5122),
            StrictErrorKind::Unsupported,
            "/accessors/0/sparse/indices",
        ),
        (
            "/accessors/0/sparse/count",
            Value::from(0),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse",
        ),
        (
            "/accessors/0/sparse/count",
            Value::from(5),
            StrictErrorKind::Malformed,
            "/accessors/0/sparse",
        ),
        (
            "/accessors/0/count",
            Value::from(MAX_ACCESSOR_COUNT + 1),
            StrictErrorKind::ResourceLimit,
            "/accessors/0",
        ),
    ] {
        let mut bad = json.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        let source = glb(&bad, &bytes);
        assert!(parse_glb(&source).is_err(), "{pointer}");
        strict_kind(&source, &limits, kind, at);
    }

    for field in ["byteStride", "target"] {
        let mut bad = json.clone();
        bad["bufferViews"][1][field] = Value::from(if field == "byteStride" { 4 } else { 34962 });
        assert!(parse_glb(&glb(&bad, &bytes)).is_err());
        strict_kind(
            &glb(&bad, &bytes),
            &limits,
            StrictErrorKind::Malformed,
            "/accessors/0/sparse/values",
        );
    }
    let mut bad = bytes.clone();
    bad[16..20].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(parse_glb(&glb(&json, &bad)).is_err());
    strict_kind(
        &glb(&json, &bad),
        &limits,
        StrictErrorKind::Malformed,
        "/accessors/0/sparse/values",
    );

    // Structural metadata fits but the eight fake codec bytes are not a
    // valid compressed stream; combined support must not admit them.
    let mut compressed = json.clone();
    compressed["extensionsUsed"] = serde_json::json!(["EXT_meshopt_compression"]);
    compressed["bufferViews"][1]["extensions"] = serde_json::json!({
        "EXT_meshopt_compression":{"buffer":0,"byteOffset":0,"byteLength":8,
            "byteStride":4,"count":7,"mode":"ATTRIBUTES","filter":"NONE"}
    });
    assert!(parse_glb(&glb(&compressed, &bytes)).is_err());
    assert!(parse_glb_strict(&glb(&compressed, &bytes), &limits).is_err());

    let source = glb(&json, &bytes);
    strict_kind(
        &source,
        &StrictLimits {
            accessor_bytes: 47,
            ..limits
        },
        StrictErrorKind::ResourceLimit,
        "/accessors/0",
    );
}

// Genuine pinned Meshoptimizer 1.1.1 encoder and installed Three SIMD decoder
// independent reference (encoder SHA1838ec71953c9008ad2eb06bb2ab34c588e3403ed7db2206420b72dcdef208cd,
// decoder SHA d428e73a000057c6c94bfcedc3412d0c2dc14ca8800e88553aab05113ad2bf19).
// Khronos EXT_meshopt_compression V1 triangle and sequence streams; exact
// decoded integer arrays, not roundtrips through meshopt-rs.
fn meshopt_index_cases() -> [(&'static str, usize, &'static [u8], &'static [u32]); 4] {
    [
        (
            "TRIANGLES",
            2,
            &[
                0xe1, 0xf0, 0x10, 0xfe, 0x1f, 0x3d, 0xff, 0x00, 0x0a, 0x2f, 0x00, 0x04, 0x00, 0x76,
                0x87, 0x56, 0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
            ],
            &[0, 1, 2, 2, 1, 3, 0, 1, 2, 2, 1, 5, 2, 1, 4, 4, 5, 6],
        ),
        (
            "TRIANGLES",
            4,
            &[
                0xe1, 0xff, 0x1f, 0xff, 0x15, 0xff, 0xfc, 0xff, 0x07, 0x04, 0x0c, 0xd2, 0x45, 0xff,
                0xdb, 0xc5, 0x08, 0x04, 0x01, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86, 0x65,
                0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
            ],
            &[
                65534, 65536, 65542, 65542, 65536, 69999, 1, 3, 2, 2, 3, 65536,
            ],
        ),
        (
            "INDICES",
            2,
            &[
                0xd1, 0x00, 0xcd, 0x01, 0x04, 0x03, 0x04, 0x03, 0x98, 0x1f, 0xb5, 0xfe, 0x0f, 0x9e,
                0x1f, 0xf7, 0xff, 0x07, 0x14, 0x00, 0x00, 0x00, 0x00,
            ],
            &[0, 51, 1, 50, 2, 49, 1000, 65534, 0, 32768, 5],
        ),
        (
            "INDICES",
            4,
            &[
                0xd1, 0x00, 0x81, 0x80, 0x20, 0x04, 0x03, 0x04, 0xbb, 0xf4, 0x0e, 0x06, 0xc1, 0xc4,
                0x9b, 0xf3, 0x0e, 0x10, 0xff, 0xcf, 0x9c, 0xf3, 0x0e, 0x14, 0x00, 0x00, 0x00, 0x00,
            ],
            &[0, 131072, 1, 131071, 2, 70000, 0, 1000000000, 4, 65536, 9],
        ),
    ]
}

fn meshopt_index_glb_json(
    mode: &str,
    stride: usize,
    count: usize,
    source: &[u8],
) -> (Value, Vec<u8>) {
    let mut bytes = source.to_vec();
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    let json = serde_json::json!({
        "asset":{"version":"2.0"},
        "extensionsUsed":["EXT_meshopt_compression"],"extensionsRequired":["EXT_meshopt_compression"],
        "buffers":[{"byteLength":source.len()},
            {"byteLength":count*stride,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}],
        "bufferViews":[{"buffer":1,"byteLength":count*stride,"target":34963,
            "extensions":{"EXT_meshopt_compression":{"buffer":0,"byteLength":source.len(),
                "byteStride":stride,"count":count,"mode":mode}}}],
        "accessors":[{"bufferView":0,"componentType":if stride==2 {5123} else {5125},
            "type":"SCALAR","count":count}]
    });
    (json, bytes)
}

#[test]
fn actual_meshopt_v1_index_modes_match_pinned_three_oracle() {
    for (mode, stride, source, expect) in meshopt_index_cases() {
        let (json, bytes) = meshopt_index_glb_json(mode, stride, expect.len(), source);
        let source = glb(&json, &bytes);
        for parsed in [
            parse_glb(&source).unwrap(),
            parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
        ] {
            let rows = read_accessor(&parsed, 0).unwrap();
            assert_eq!(rows.len(), expect.len());
            assert_eq!(
                (0..rows.len())
                    .map(|i| rows.index(i).unwrap())
                    .collect::<Vec<_>>(),
                expect
            );
            assert_eq!(
                read_buffer_view_bytes(&parsed, 0).unwrap().len(),
                expect.len() * stride
            );
        }
    }
}

#[test]
fn meshopt_index_modes_refuse_overflow_bad_metadata_and_malformed_streams() {
    let limits = StrictLimits::default();
    let cases = meshopt_index_cases();
    for &(mode, stride, source, expect) in &cases {
        let (json, bytes) = meshopt_index_glb_json(mode, stride, expect.len(), source);
        let ext = "/bufferViews/0/extensions/EXT_meshopt_compression";
        for (field, new, kind) in [
            ("byteStride", Value::from(1), StrictErrorKind::Malformed),
            (
                "filter",
                Value::from("OCTAHEDRAL"),
                StrictErrorKind::Malformed,
            ),
            (
                "count",
                Value::from(MAX_ACCESSOR_COUNT + 1),
                if mode == "TRIANGLES" && !(MAX_ACCESSOR_COUNT + 1).is_multiple_of(3) {
                    StrictErrorKind::Malformed
                } else {
                    StrictErrorKind::ResourceLimit
                },
            ),
            ("mode", Value::from("UNKNOWN"), StrictErrorKind::Unsupported),
        ] {
            let mut bad = json.clone();
            bad.pointer_mut(ext).unwrap()[field] = new;
            let source = glb(&bad, &bytes);
            assert!(parse_glb(&source).is_err());
            strict_kind(&source, &limits, kind, ext);
        }
        let mut bad = json.clone();
        bad["buffers"][1]["byteLength"] = Value::from(expect.len() * stride - 1);
        assert!(parse_glb(&glb(&bad, &bytes)).is_err());

        for bad in [
            [&[0xff], &source[1..]].concat(),
            source[..source.len() - 1].to_vec(),
            [&source[..source.len() - 1], &[0xff]].concat(),
        ] {
            let (json, bytes) = meshopt_index_glb_json(mode, stride, expect.len(), &bad);
            let source = glb(&json, &bytes);
            assert!(parse_glb(&source).is_err());
            assert!(parse_glb_strict(&source, &limits).is_err());
        }
    }
    // A valid 32-bit stream cannot be silently narrowed into 16-bit indices.
    for &(mode, _, source, expect) in &[cases[1], cases[3]] {
        let (json, bytes) = meshopt_index_glb_json(mode, 2, expect.len(), source);
        let source = glb(&json, &bytes);
        assert!(parse_glb(&source)
            .unwrap_err()
            .to_string()
            .contains("exceeds unsigned short"));
        assert!(parse_glb_strict(&source, &limits)
            .unwrap_err()
            .to_string()
            .contains("exceeds unsigned short"));
    }

    // Invalid fifth LEB128 group and extra payload bytes cannot be ignored.
    for bad in [
        &[0xd1, 0x80, 0x80, 0x80, 0x80, 0x10, 0, 0, 0, 0][..],
        &[0xd1, 0, 0, 0, 0, 0, 0][..],
    ] {
        let (json, bytes) = meshopt_index_glb_json("INDICES", 4, 1, bad);
        assert!(parse_glb(&glb(&json, &bytes)).is_err());
    }
    let (_, _, source, expect) = cases[0];
    let (json, bytes) = meshopt_index_glb_json("TRIANGLES", 2, expect.len() - 1, source);
    assert!(parse_glb(&glb(&json, &bytes)).is_err());
    strict_kind(
        &glb(&json, &bytes),
        &limits,
        StrictErrorKind::Malformed,
        "/bufferViews/0/extensions/EXT_meshopt_compression",
    );
}

// Pinned Three SIMD decoder independent of the Rust scalar oracle; oct output
// tolerance is one signed integer unit as permitted by the extension.
#[test]
fn actual_meshopt_octahedral_rows_match_pinned_oracle() {
    for (stride, bits, source, expected) in [
        (
            4usize,
            8usize,
            &[
                160, 1, 63, 255, 0, 0, 4, 254, 254, 169, 209, 199, 233, 1, 3, 255, 0, 0, 254, 169,
                42, 166, 156, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 127, 0, 127, 129,
            ][..],
            &[
                127, 0, 0, -127, -127, 0, 0, 127, 0, 0, 127, -127, 0, 0, -127, 127, 73, 73, 74,
                127, -90, 90, 1, -127, 25, -51, -114, 127, -37, -50, 111, -127,
            ][..],
        ),
        (
            4usize,
            5usize,
            &[
                160, 1, 63, 255, 0, 0, 59, 30, 30, 19, 23, 36, 27, 1, 3, 255, 0, 0, 30, 19, 4, 39,
                18, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 15, 0, 15, 129,
            ][..],
            &[
                127, 0, 0, -127, -127, 0, 0, 127, 0, 0, 127, -127, 0, 0, -127, 127, 73, 73, 73,
                127, -89, 89, 13, -127, 25, -51, -114, 127, -40, -54, 108, -127,
            ][..],
        ),
        (
            8usize,
            16usize,
            &[
                160, 1, 53, 255, 0, 0, 4, 169, 174, 135, 131, 1, 47, 255, 0, 0, 255, 254, 169, 211,
                197, 235, 1, 1, 255, 0, 0, 169, 170, 70, 90, 1, 3, 255, 0, 0, 254, 169, 42, 164,
                156, 0, 0, 2, 3, 67, 4, 52, 0, 0, 0, 0, 1, 25, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 127, 0, 0, 255, 127, 1, 128,
            ][..],
            &[
                32767, 0, 0, -32767, -32767, 0, 0, 32767, 0, 0, 32767, -32767, 0, 0, -32767, 32767,
                18917, 18917, 18919, 32767, -23170, 23170, 1, -32767, 6553, -13106, -29308, 32767,
                -9830, -13106, 28378, -32767,
            ][..],
        ),
        (
            8usize,
            12usize,
            &[
                160, 1, 53, 255, 0, 0, 4, 169, 174, 75, 197, 1, 63, 255, 0, 0, 29, 16, 14, 9, 11,
                18, 13, 1, 1, 255, 0, 0, 169, 170, 40, 59, 1, 3, 239, 0, 0, 14, 9, 19, 8, 0, 0, 2,
                3, 67, 4, 52, 0, 0, 0, 0, 1, 25, 38, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 255, 7, 0, 0, 255, 7, 1, 128,
            ][..],
            &[
                32767, 0, 0, -32767, -32767, 0, 0, 32767, 0, 0, 32767, -32767, 0, 0, -32767, 32767,
                18909, 18909, 18937, 32767, -23170, 23170, 23, -32767, 6555, -13110, -29306, 32767,
                -9827, -13110, 28377, -32767,
            ][..],
        ),
    ] {
        let count = expected.len() / 4;
        let mut bytes = source.to_vec();
        while !bytes.len().is_multiple_of(4) {
            bytes.push(0);
        }
        let mut json = serde_json::json!({"asset":{"version":"2.0"},"extensionsUsed":["EXT_meshopt_compression"],"extensionsRequired":["EXT_meshopt_compression"],
            "buffers":[{"byteLength":source.len()},{"byteLength":count*stride,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}],
            "bufferViews":[{"buffer":1,"byteLength":count*stride,"byteStride":stride,"target":34962,"extensions":{"EXT_meshopt_compression":{"buffer":0,"byteLength":source.len(),"byteStride":stride,"count":count,"mode":"ATTRIBUTES","filter":"OCTAHEDRAL"}}}],
            "accessors":[{"bufferView":0,"componentType":if stride==4 {5120} else {5122},"count":count,"type":"VEC4","normalized":true}]});
        let source = glb(&json, &bytes);
        for parsed in [
            parse_glb(&source).unwrap(),
            parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
        ] {
            let raw = read_buffer_view_bytes(&parsed, 0).unwrap();
            let signed = if stride == 4 {
                raw.iter().map(|b| i32::from(*b as i8)).collect::<Vec<_>>()
            } else {
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i32::from(i16::from_le_bytes(*b)))
                    .collect()
            };
            let accessor = read_accessor(&parsed, 0).unwrap();
            let scale = if stride == 4 { 127.0 } else { 32767.0 };
            assert_eq!(signed.len(), expected.len());
            for (i, (a, b)) in signed.iter().zip(expected).enumerate() {
                assert!(
                    (a - b).abs() <= if i % 4 == 3 { 0 } else { 1 },
                    "stride={stride} bits={bits} component={i} actual={a} expected={b}"
                );
                assert_eq!(
                    accessor.float4(i / 4).unwrap()[i % 4],
                    (*a as f32 / scale).max(-1.)
                );
            }
        }
        json["bufferViews"][0]["byteLength"] = Value::from(count * stride - 1);
        let malformed = glb(&json, &bytes);
        assert!(parse_glb(&malformed).is_err());
        assert!(parse_glb_strict(&malformed, &StrictLimits::default()).is_err());
    }
}

#[test]
fn octahedral_refuses_invalid_signed_rows_before_filtering() {
    for raw in [
        [0u8, 0, 0, 77],
        [0, 0, 255, 77],
        [0, 0, 5, 77],
        [8, 0, 7, 77],
        [248, 0, 7, 77],
    ] {
        let mut row = raw;
        assert!(decode_checked_octahedral(&mut row, 4).is_err());
        assert_eq!(row, raw);
    }
    let mut row = [0u8; 8];
    row[4..6].copy_from_slice(&3i16.to_le_bytes());
    row[0..2].copy_from_slice(&(-4i16).to_le_bytes());
    assert!(decode_checked_octahedral(&mut row, 8).is_err());
    assert!(decode_checked_octahedral(&mut [0; 3], 4).is_err());
    assert!(decode_checked_octahedral(&mut [0; 4], 2).is_err());
}

#[test]
fn signed_byte_dense_sparse_and_budget_preserve_normalized_values() {
    let b = [128u8, 192, 0, 127, 1, 0, 0, 0, 255, 128, 64, 127];
    let mut json = serde_json::json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":b.len()}],"bufferViews":[{"buffer":0,"byteLength":4},{"buffer":0,"byteOffset":4,"byteLength":1},{"buffer":0,"byteOffset":8,"byteLength":4}],"accessors":[{"bufferView":0,"componentType":5120,"type":"VEC4","count":1,"normalized":true},{"componentType":5120,"type":"VEC4","count":2,"normalized":true,"sparse":{"count":1,"indices":{"bufferView":1,"componentType":5121},"values":{"bufferView":2}}}]});
    let source = glb(&json, &b);
    for p in [
        parse_glb(&source).unwrap(),
        parse_glb_strict(&source, &StrictLimits::default()).unwrap(),
    ] {
        assert_eq!(
            read_accessor(&p, 0).unwrap().float4(0).unwrap(),
            [-1., -64. / 127., 0., 1.]
        );
        let sparse = read_accessor(&p, 1).unwrap();
        assert_eq!(sparse.float4(0).unwrap(), [0.; 4]);
        assert_eq!(sparse.float4(1).unwrap(), [-1. / 127., -1., 64. / 127., 1.]);
    }
    assert!(parse_glb_strict(
        &source,
        &StrictLimits {
            accessor_bytes: 47,
            ..StrictLimits::default()
        }
    )
    .is_err());
    json["accessors"][0]["normalized"] = Value::Bool(false);
    let p = parse_glb_strict(&glb(&json, &b), &StrictLimits::default()).unwrap();
    assert_eq!(
        read_accessor(&p, 0).unwrap().float4(0).unwrap(),
        [-128., -64., 0., 127.]
    );
}

#[test]
fn materialized_meshopt_index_streams_keep_exact_rows_and_extension_metadata() {
    for (mode, stride, source, expected) in meshopt_index_cases() {
        let (mut doc, bin) = meshopt_index_glb_json(mode, stride, expected.len(), source);
        doc["extensionsUsed"] =
            serde_json::json!(["EXT_meshopt_compression", "KHR_mesh_quantization"]);
        doc["extensionsRequired"] = doc["extensionsUsed"].clone();
        doc["extras"] = serde_json::json!({"preserve":"metadata"});
        let compressed = glb(&doc, &bin);
        let (materialized, body) =
            materialize_contained_glb(&compressed, 64 * 1024 * 1024).unwrap();
        assert_eq!(materialized["buffers"].as_array().unwrap().len(), 1);
        assert_eq!(
            materialized["extensionsUsed"],
            serde_json::json!(["KHR_mesh_quantization"])
        );
        assert_eq!(
            materialized["extensionsRequired"],
            serde_json::json!(["KHR_mesh_quantization"])
        );
        assert_eq!(materialized["extras"], doc["extras"]);
        assert_eq!(materialized["accessors"], doc["accessors"]);
        assert_eq!(&body[..bin.len()], &bin);
        assert_eq!(materialized["bufferViews"][0]["buffer"], 0);
        assert!(materialized["bufferViews"][0].get("extensions").is_none());
        let restored =
            parse_glb_strict(&glb(&materialized, &body), &StrictLimits::default()).unwrap();
        let original = parse_glb_strict(&compressed, &StrictLimits::default()).unwrap();
        assert_eq!(
            read_buffer_view_bytes(&restored, 0).unwrap(),
            read_buffer_view_bytes(&original, 0).unwrap()
        );
        let rows = read_accessor(&restored, 0).unwrap();
        assert_eq!(
            (0..rows.len())
                .map(|i| rows.index(i).unwrap())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn materialization_refuses_virtual_uncompressed_views_and_preserves_ordinary_bin() {
    let (mode, stride, source, expected) = meshopt_index_cases()[0];
    let (mut doc, bin) = meshopt_index_glb_json(mode, stride, expected.len(), source);
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({"buffer":1,"byteOffset":0,"byteLength":2}));
    assert!(materialize_contained_glb(&glb(&doc, &bin), 64 * 1024 * 1024).is_err());
    doc["bufferViews"].as_array_mut().unwrap().pop();
    doc["buffers"][1]["extras"] = serde_json::json!({"must_not_drop":true});
    assert!(materialize_contained_glb(&glb(&doc, &bin), 64 * 1024 * 1024).is_err());
    doc["buffers"][1].as_object_mut().unwrap().remove("extras");
    let compressed = glb(&doc, &bin);
    assert!(materialize_contained_glb(&compressed, compressed.len() - 1).is_err());
    let plain = serde_json::json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":3,"name":"source"}],"bufferViews":[{"buffer":0,"byteLength":3}],"extras":{"preserve":1}});
    let bytes = [1u8, 2, 3, 0];
    let (out, buf) = materialize_contained_glb(&glb(&plain, &bytes), 64 * 1024 * 1024).unwrap();
    assert_eq!(out, plain);
    assert_eq!(buf, bytes);
}

// Independently captured Meshoptimizer V0 attribute + V1 index streams.
// Real sparse parent views have no byteStride or target, and virtual fallback
// has no physical payload. Decoder receipts, not source JSON, resolve spans.
fn combined_sparse_virtual_fixture(kind: &str) -> (Value, Vec<u8>) {
    let (base, indices, values) = match kind {
        "valid" => (
            &[
                160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 12, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128,
            ][..],
            &[209, 8, 4, 0, 0, 0, 0][..],
            &[
                160, 0, 0, 0, 0, 0, 0, 1, 48, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 62, 0, 0, 0, 128,
            ][..],
        ),
        "duplicate" => (
            &[
                160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 12, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128,
            ][..],
            &[209, 8, 0, 0, 0, 0, 0][..],
            &[
                160, 0, 0, 0, 0, 0, 0, 1, 48, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 62, 0, 0, 0, 128,
            ][..],
        ),
        "out-of-range" => (
            &[
                160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 12, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128,
            ][..],
            &[209, 8, 8, 0, 0, 0, 0][..],
            &[
                160, 0, 0, 0, 0, 0, 0, 1, 48, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128, 62, 0, 0, 0, 128,
            ][..],
        ),
        "nan" => (
            &[
                160, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 12, 0, 0, 0, 255, 0, 0, 0, 0, 0, 0, 0, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 128,
            ][..],
            &[209, 8, 4, 0, 0, 0, 0][..],
            &[
                160, 0, 0, 1, 48, 0, 0, 0, 128, 1, 48, 0, 0, 0, 253, 0, 0, 1, 48, 0, 0, 0, 255, 0,
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 192,
                127, 0, 0, 128, 62, 0, 0, 0, 128,
            ][..],
        ),
        _ => unreachable!(),
    };
    let mut bytes = Vec::new();
    let mut views = Vec::new();
    let mut virtual_offset = 0usize;
    for (data, stride, count, mode) in [
        (base, 12usize, 4usize, "ATTRIBUTES"),
        (indices, 4, 2, "INDICES"),
        (values, 12, 2, "ATTRIBUTES"),
    ] {
        let start = bytes.len();
        bytes.extend_from_slice(data);
        let length = stride * count;
        views.push(serde_json::json!({"buffer":1,"byteOffset":virtual_offset,"byteLength":length,"extensions":{"EXT_meshopt_compression":{"buffer":0,"byteOffset":start,"byteLength":data.len(),"byteStride":stride,"count":count,"mode":mode}}}));
        virtual_offset += length;
    }
    let doc = serde_json::json!({"asset":{"version":"2.0"},"extensionsUsed":["EXT_meshopt_compression"],"extensionsRequired":["EXT_meshopt_compression"],"buffers":[{"byteLength":bytes.len()},{"byteLength":virtual_offset,"extensions":{"EXT_meshopt_compression":{"fallback":true}}}],"bufferViews":views,"accessors":[{"bufferView":0,"type":"VEC3","componentType":5126,"count":4,"sparse":{"count":2,"indices":{"bufferView":1,"componentType":5125},"values":{"bufferView":2}}}]});
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    (doc, bytes)
}

#[test]
fn actual_combined_sparse_virtual_views_resolve_and_materialize_exact_rows() {
    let (doc, bin) = combined_sparse_virtual_fixture("valid");
    let bytes = glb(&doc, &bin);
    let strict = parse_glb_strict(&bytes, &StrictLimits::default()).unwrap();
    let legacy = parse_glb(&bytes).unwrap();
    let expected = [
        [0., 0., -0.],
        [0., 0., -0.],
        [0., 0.25, -0.],
        [0., 0.125, -0.],
    ];
    for parsed in [&strict, &legacy] {
        let a = read_accessor(parsed, 0).unwrap();
        for (i, row) in expected.into_iter().enumerate() {
            assert_eq!(
                a.float3(i).unwrap().map(f32::to_bits),
                row.map(f32::to_bits)
            );
        }
    }
    let (materialized, bin) = materialize_contained_glb(&bytes, 1 << 20).unwrap();
    assert_eq!(materialized["buffers"].as_array().unwrap().len(), 1);
    assert!(materialized.get("extensionsRequired").is_none());
    assert_eq!(materialized["accessors"], doc["accessors"]);
    let p = parse_glb_strict(&glb(&materialized, &bin), &StrictLimits::default()).unwrap();
    let a = read_accessor(&p, 0).unwrap();
    for (i, row) in expected.into_iter().enumerate() {
        assert_eq!(
            a.float3(i).unwrap().map(f32::to_bits),
            row.map(f32::to_bits)
        );
    }
}

#[test]
fn combined_sparse_metadata_and_decoded_contents_refuse_before_accessor_read() {
    let limits = StrictLimits::default();
    for (kind, location) in [
        ("duplicate", "/accessors/0/sparse/indices"),
        ("out-of-range", "/accessors/0/sparse/indices"),
        ("nan", "/accessors/0/sparse/values"),
    ] {
        let (doc, bin) = combined_sparse_virtual_fixture(kind);
        let b = glb(&doc, &bin);
        strict_kind(&b, &limits, StrictErrorKind::Malformed, location);
        assert!(parse_glb(&b).is_err());
        assert!(materialize_contained_glb(&b, 1 << 20).is_err());
    }
    let (doc, bin) = combined_sparse_virtual_fixture("valid");
    for (field, v, location) in [
        ("target", Value::from(34962), "/accessors/0/sparse/values"),
        ("byteStride", Value::from(12), "/accessors/0/sparse/values"),
    ] {
        let mut d = doc.clone();
        d["bufferViews"][2][field] = v;
        strict_kind(
            &glb(&d, &bin),
            &limits,
            StrictErrorKind::Malformed,
            location,
        );
    }
    let mut d = doc.clone();
    d["accessors"][0]["sparse"]["indices"]["byteOffset"] = Value::from(1);
    strict_kind(
        &glb(&d, &bin),
        &limits,
        StrictErrorKind::Malformed,
        "/accessors/0/sparse/indices",
    );
    let mut d = doc.clone();
    d["bufferViews"][1]["extensions"]["EXT_meshopt_compression"]["buffer"] = Value::from(1);
    assert!(parse_glb(&glb(&d, &bin)).is_err());
    let mut d = doc.clone();
    d["bufferViews"][1]
        .as_object_mut()
        .unwrap()
        .remove("extensions");
    assert!(parse_glb(&glb(&d, &bin)).is_err());
    let b = glb(&doc, &bin);
    assert!(parse_glb_strict(
        &b,
        &StrictLimits {
            decoded_bytes: bin.len() + 32,
            ..limits
        }
    )
    .is_err());
    assert!(parse_glb_strict(
        &b,
        &StrictLimits {
            accessor_bytes: 47,
            ..limits
        }
    )
    .is_err());
}

fn fixture_hex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect()
}
#[test]
#[ignore = "external pinned combined sparse meshopt actual skinned fixtures"]
fn actual_combined_sparse_external_fixture_corpus() {
    let root = std::path::PathBuf::from(
        std::env::var_os("M2M_COMBINED_SPARSE_FIXTURE_DIR")
            .expect("M2M_COMBINED_SPARSE_FIXTURE_DIR"),
    );
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(root.join("manifest.json")).unwrap()).unwrap();
    let cases = manifest["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 8);
    for c in cases {
        if let Some(bad) = c.get("invalid") {
            let data = std::fs::read(root.join(bad["name"].as_str().unwrap())).unwrap();
            assert!(parse_glb_strict(&data, &StrictLimits::default())
                .unwrap_err()
                .to_string()
                .contains(c["expectedRefusal"].as_str().unwrap()));
            assert!(parse_glb(&data).is_err());
            continue;
        }
        let expected = fixture_hex(c["expectedEffectiveHex"].as_str().unwrap());
        let index = c["accessor"].as_u64().unwrap() as usize;
        for variant in ["dense", "compressed"] {
            let data = std::fs::read(root.join(c[variant]["name"].as_str().unwrap())).unwrap();
            for parsed in [
                parse_glb(&data).unwrap(),
                parse_glb_strict(&data, &StrictLimits::default()).unwrap(),
            ] {
                let actual = match read_accessor(&parsed, index).unwrap() {
                    Accessor::Float(v) => {
                        v.into_iter().flat_map(f32::to_le_bytes).collect::<Vec<_>>()
                    }
                    Accessor::U16(v) => {
                        v.into_iter().flat_map(u16::to_le_bytes).collect::<Vec<_>>()
                    }
                    _ => panic!("wrong representation"),
                };
                assert_eq!(actual, expected);
            }
        }
    }
}
