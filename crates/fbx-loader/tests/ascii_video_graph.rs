//! ASCII layered/video-graph acquisition (M2M-035-R1 Route 1 extension).
//!
//! Route 1 acquired associate + global-settings facts from ASCII sources; this
//! extends the same bounded-syntax acquisition to the Video / Texture /
//! LayeredTexture / connection classes (`raw_settings::read_video_graph_ascii`).
//! These tests prove the ASCII path is lossless against the qualified binary
//! ground truth (`fixture-extended-texture-layered.fbx`): identical raw
//! BlendModes/Alphas, source Video identity + basename, video-linked Filename
//! metadata, and sampler Mapping — including exact signed zero in the rotation
//! (`AsciiNegativeZero` -> `-0.0`).
//!
//! The ASCII twin's embedded Video `Content` (Raw) is intentionally absent (the
//! video-graph acquisition never reads pixels; the binary walker ignores content
//! too), so `TextureOut::content` is the ONE expected difference and is
//! excluded from the comparison.
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn read(name: &str) -> fbx::Scene {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{name}.fbx"));
    fbx::load(&std::fs::read(path).unwrap()).unwrap()
}

/// Sampler Mapping fact triple (translation, rotation, scaling) with each
/// component's f64 bits preserved (signed zero exact).
type MappingBits = (Option<[u64; 3]>, Option<[u64; 3]>, Option<[u64; 3]>);

/// Comparable video-graph facts for one texture (content excluded — the ASCII
/// twin drops the embedded video payload by design). f64s compared by bits so
/// signed zero is exact.
#[derive(Debug, PartialEq)]
struct Facts {
    name: String,
    filename: String,
    relative_filename: String,
    uv_set: String,
    video_name: Option<String>,
    video_id: Option<i64>,
    video_edge_count: u32,
    video_filename: Option<String>,
    video_relative_filename: Option<String>,
    mapping: Option<MappingBits>,
    layered: bool,
    layered_raw_modes: Option<Vec<i32>>,
    layered_raw_alphas_bits: Option<Vec<u64>>,
}

fn facts(t: &fbx::TextureOut) -> Facts {
    let map = t.mapping.as_ref().map(|m| {
        (
            m.translation.map(|v| v.map(f64::to_bits)),
            m.rotation.map(|v| v.map(f64::to_bits)),
            m.scaling.map(|v| v.map(f64::to_bits)),
        )
    });
    Facts {
        name: t.name.clone(),
        filename: t.filename.clone(),
        relative_filename: t.relative_filename.clone(),
        uv_set: t.uv_set.clone(),
        video_name: t.video_name.clone(),
        video_id: t.video_id,
        video_edge_count: t.video_edge_count,
        video_filename: t.video_filename.clone(),
        video_relative_filename: t.video_relative_filename.clone(),
        mapping: map,
        layered: t.layered,
        layered_raw_modes: t.layered_raw_modes.clone(),
        layered_raw_alphas_bits: t
            .layered_raw_alphas
            .as_ref()
            .map(|a| a.iter().map(|f| f.to_bits()).collect()),
    }
}

/// The ASCII twin must acquire the SAME video-graph facts as the binary source
/// it was transliterated from: raw BlendModes/Alphas, source Video identity +
/// basename, video-linked Filename metadata, and sampler Mapping (byte-exact,
/// including signed zero). No silent loss, no coercion.
#[test]
fn ascii_twin_acquires_video_graph_facts_losslessly() {
    let binary = read("fixture-extended-texture-layered");
    let ascii = read("fixture-ascii-layered-twin");

    assert_eq!(
        binary.textures.len(),
        ascii.textures.len(),
        "ASCII acquisition must surface every texture the binary path found"
    );
    for (b, a) in binary.textures.iter().zip(ascii.textures.iter()) {
        assert_eq!(
            facts(b),
            facts(a),
            "texture `{}` video-graph facts must be identical between the binary ground truth and ASCII acquisition",
            b.name
        );
    }
}

/// The layered texture's authoritative raw arrays must survive ASCII
/// acquisition exactly: BlendModes [0, 4] and Alphas [1.0, 0.35] (the values
/// fbx-rs would otherwise coerce/normalize — HAL raw-array gate).
#[test]
fn ascii_twin_layered_raw_arrays_are_exact() {
    let ascii = read("fixture-ascii-layered-twin");
    let layered = ascii
        .textures
        .iter()
        .find(|t| t.layered)
        .expect("ASCII twin must carry a LayeredTexture");
    assert_eq!(
        layered.layered_raw_modes.as_deref(),
        Some(&[0i32, 4][..]),
        "raw BlendModes must survive ASCII acquisition exactly"
    );
    let alphas = layered
        .layered_raw_alphas
        .as_ref()
        .expect("raw Alphas must survive ASCII acquisition");
    assert_eq!(alphas.len(), 2);
    assert_eq!(alphas[0].to_bits(), 1.0f64.to_bits());
    assert_eq!(alphas[1].to_bits(), 0.35f64.to_bits());
}

/// The source Video identity must survive: the texture linked to the embedded
/// video recovers the Video node's basename ("AsymmetricPixels") through the
/// OO edge — the binary path's packed `name\x00\x01Video` stripped by lib.rs,
/// the ASCII path's `Class::Name` token split to the same basename (HAL
/// identity gate: source Video object id, never a heuristic content/name merge).
#[test]
fn ascii_twin_video_identity_survives() {
    let ascii = read("fixture-ascii-layered-twin");
    let linked = ascii
        .textures
        .iter()
        .find(|t| t.video_id.is_some())
        .expect("ASCII twin must link a texture to its source Video");
    assert_eq!(
        linked.video_name.as_deref(),
        Some("AsymmetricPixels"),
        "source Video basename must be recovered (lib.rs split('\\x00') is a no-op on ASCII)"
    );
    assert_eq!(
        linked.video_edge_count, 1,
        "exactly one clean OO video edge (no ambiguity, no fabrication)"
    );
}

/// The validated ASCII twin as text — the base for deriving minimal malformed
/// variants (the malformation under test stays a small edit of a known-good,
/// independently validated source, so a parse error can never masquerade as a
/// passing refusal).
fn twin_text() -> String {
    std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/fixture-ascii-layered-twin.fbx"),
    )
    .unwrap()
}

/// Malformed ASCII layered arrays must refuse with a typed `FbxError::Malformed`
/// — never a silent coercion to an empty array. This mirrors the binary
/// `check_walk` gate (duplicate array node / property count / decode failure);
/// before this gate the ASCII path coerced every malformed array to `[]`
/// (M2M-035-R1 ASCII acquisition parity, TASKS-741).
#[test]
fn malformed_ascii_layered_arrays_refuse_not_coerce() {
    let twin = twin_text();
    // The unmodified validated twin must still load (positive case intact).
    assert!(
        fbx::load(twin.as_bytes()).is_ok(),
        "the validated ASCII twin must still load after the refusal gate"
    );

    let blend = "        BlendModes: *2 { a: 0, 4 }";
    let alphas = "        Alphas: *2 { a: 1.0, 0.35 }";
    assert!(
        twin.contains(blend),
        "twin must carry the BlendModes array line"
    );
    assert!(
        twin.contains(alphas),
        "twin must carry the Alphas array line"
    );

    // (1) Duplicate BlendModes array node -> refusal (binary: "duplicate array node").
    let dup_modes = twin.replace(blend, &format!("{blend}\n{blend}"));
    assert!(
        matches!(
            fbx::load(dup_modes.as_bytes()),
            Err(fbx::FbxError::Malformed(_))
        ),
        "duplicate BlendModes must refuse, not coerce: {:?}",
        fbx::load(dup_modes.as_bytes())
    );

    // (2) Duplicate Alphas array node -> refusal.
    let dup_alphas = twin.replace(alphas, &format!("{alphas}\n{alphas}"));
    assert!(
        matches!(
            fbx::load(dup_alphas.as_bytes()),
            Err(fbx::FbxError::Malformed(_))
        ),
        "duplicate Alphas must refuse, not coerce: {:?}",
        fbx::load(dup_alphas.as_bytes())
    );

    // (3) Array node carrying two properties -> refusal (binary: "expected
    //     exactly one property, got N"). The ASCII parser rejects an array
    //     followed by a scalar, so the two-property form uses two scalars —
    //     still a property-count violation the gate must catch, not a parse error.
    let two_props = twin.replace(blend, "        BlendModes: 5, 7");
    assert!(
        matches!(
            fbx::load(two_props.as_bytes()),
            Err(fbx::FbxError::Malformed(_))
        ),
        "BlendModes with two properties must refuse: {:?}",
        fbx::load(two_props.as_bytes())
    );

    // (4) Out-of-range element (> i32::MAX) -> decode-failure refusal, not an
    //     empty array (the old silent coercion produced `[]`).
    let out_of_range = twin.replace(blend, "        BlendModes: *1 { a: 3000000000 }");
    assert!(
        matches!(
            fbx::load(out_of_range.as_bytes()),
            Err(fbx::FbxError::Malformed(_))
        ),
        "out-of-range BlendModes element must refuse, not coerce to empty: {:?}",
        fbx::load(out_of_range.as_bytes())
    );
}

/// The ASCII twin must acquire the SAME video-graph facts as the binary source
/// it was transliterated from — across the full extended-texture fixture set,
/// not just the layered family: multi-UV (UV sets), transform-shared (sampler
/// Mapping), distinct-video-identity (source Video identity, never a heuristic
/// merge). Content (Raw) is excluded — the ASCII twin drops embedded video
/// pixels by design and the acquisition never reads them. (M2M-035-R1 ASCII
/// acquisition parity, TASKS-741.)
#[test]
fn ascii_twins_match_binary_across_extended_texture_set() {
    let pairs = [
        (
            "fixture-extended-texture-multi-uv",
            "fixture-ascii-multi-uv-twin",
        ),
        (
            "fixture-extended-texture-transform-shared",
            "fixture-ascii-transform-shared-twin",
        ),
        (
            "fixture-extended-texture-distinct-video-identity",
            "fixture-ascii-distinct-video-identity-twin",
        ),
    ];
    for (binary_name, ascii_name) in pairs {
        let binary = read(binary_name);
        let ascii = read(ascii_name);
        assert_eq!(
            binary.textures.len(),
            ascii.textures.len(),
            "{ascii_name}: ASCII acquisition must surface every texture the binary path found"
        );
        for (b, a) in binary.textures.iter().zip(ascii.textures.iter()) {
            assert_eq!(
                facts(b),
                facts(a),
                "{ascii_name}: texture `{}` video-graph facts must be identical between the binary ground truth and ASCII acquisition",
                b.name
            );
        }
    }
}

/// Bit-exact comparable projections of the material graph. The MaterialOut
/// types derive Debug/Clone/Serialize but not PartialEq, and float map values
/// must compare exactly (signed zero / precision), so the parity test compares
/// these projections (floats by bits) instead of the structs directly.
#[derive(Debug, PartialEq)]
struct MapFacts {
    name: String,
    value_bits: [u64; 4],
    value_int: i64,
    value_components: u8,
    has_value: bool,
    texture: Option<usize>,
    texture_enabled: bool,
}

#[derive(Debug, PartialEq)]
struct AttachFacts {
    material_prop: String,
    shader_prop: String,
    texture: usize,
}

#[derive(Debug, PartialEq)]
struct MatFacts {
    name: String,
    shading_model: String,
    maps: Vec<MapFacts>,
    textures: Vec<AttachFacts>,
}

fn mat_facts(m: &fbx::MaterialOut) -> MatFacts {
    MatFacts {
        name: m.name.clone(),
        shading_model: m.shading_model.clone(),
        maps: m
            .maps
            .iter()
            .map(|mp| MapFacts {
                name: mp.name.clone(),
                value_bits: mp.value.map(f64::to_bits),
                value_int: mp.value_int,
                value_components: mp.value_components,
                has_value: mp.has_value,
                texture: mp.texture,
                texture_enabled: mp.texture_enabled,
            })
            .collect(),
        textures: m
            .textures
            .iter()
            .map(|t| AttachFacts {
                material_prop: t.material_prop.clone(),
                shader_prop: t.shader_prop.clone(),
                texture: t.texture,
            })
            .collect(),
    }
}

/// The ASCII twin's material graph must match the binary source exactly:
/// material identity + shading model, map values (bit-exact), and the
/// material→texture OP attachments. Materials flow through the shared
/// fbx_rs::load scene on BOTH paths, so this proves the ASCII source's
/// material graph survives losslessly — closing the TASKS-741 "material"
/// item (M2M-035-R1 ASCII acquisition parity).
#[test]
fn ascii_twins_material_graph_matches_binary() {
    let pairs = [
        (
            "fixture-extended-texture-multi-uv",
            "fixture-ascii-multi-uv-twin",
        ),
        (
            "fixture-extended-texture-transform-shared",
            "fixture-ascii-transform-shared-twin",
        ),
        (
            "fixture-extended-texture-distinct-video-identity",
            "fixture-ascii-distinct-video-identity-twin",
        ),
    ];
    for (binary_name, ascii_name) in pairs {
        let binary = read(binary_name);
        let ascii = read(ascii_name);
        assert_eq!(
            binary.materials.len(),
            ascii.materials.len(),
            "{ascii_name}: ASCII acquisition must surface every material the binary path found"
        );
        for (b, a) in binary.materials.iter().zip(ascii.materials.iter()) {
            assert_eq!(
                mat_facts(b),
                mat_facts(a),
                "{ascii_name}: material `{}` graph must be identical between the binary ground truth and ASCII acquisition",
                b.name
            );
        }
    }
}
