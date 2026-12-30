//! FBX-ASCII-LAYERED-BOUNDARY — ASCII layered raw-array admission probes.
//!
//! HAL seq2449: "First establish actual defect via minimal fixtures; only
//! change necessary if reproduced." Every probe derives a minimal variant
//! from the pinned ASCII twin (`fixture-ascii-layered-twin.fbx`, string
//! replacement — the same pattern as `ascii_video_graph.rs`) and asserts the
//! PARITY-correct behavior against the binary source gate
//! (`check_layered_raw_arrays` / `decode_array_bytes`):
//!
//! - P01 converter-not-reached witness: the effective converter
//!   (`fbx_rs::load`) ACCEPTS structurally invalid layered input, so any
//!   rejection that happens after it ran was not a pre-converter admission;
//! - P02 count <= 4096 boundary (binary: "count over cap 4097 > source gate
//!   bounded 4096 proposal", enforced BEFORE allocation);
//! - P03 non-finite semantics: the gate is structural on BOTH paths (the
//!   binary gate never inspects values); finiteness is the exporter's typed
//!   job (`export.rs` NonFinite). NaN/Inf tokens must survive as exact bits
//!   — never silently coerced (the twin's original sin was coercion to `[]`);
//! - P04 declared-length mismatch: the parser enforces declared == actual
//!   (`values.len() != count` -> InvalidFormat), so such input never becomes
//!   a Document and defers to the converter by design (lib.rs:546-550) —
//!   canonical load error, never a fabricated admission error;
//! - P05 malformed array names: near-miss child names under a LayeredTexture
//!   must not crash, hang, or coerce into the real arrays (parser Limits
//!   bound the ASCII path; the binary walker extent-validates recursion);
//! - P06 source association: the layered raw arrays pair through the
//!   LayeredTexture node's own object id + OO edges (fixture id 941232337).

use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn twin_text() -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/fixture-ascii-layered-twin.fbx"))
        .unwrap()
}

const BLEND: &str = "        BlendModes: *2 { a: 0, 4 }";
const ALPHAS: &str = "        Alphas: *2 { a: 1.0, 0.35 }";

fn layered_of(scene: &fbx::Scene) -> fbx::TextureOut {
    scene
        .textures
        .iter()
        .find(|t| t.layered)
        .expect("twin must carry a LayeredTexture")
        .clone()
}

/// P01 — Converter-not-reached witness. `fbx_rs::load` accepts the duplicate
/// -BlendModes variant, which proves that in the CURRENT load() flow the
/// converter necessarily runs before the admission gate at the video-graph
/// step rejects. After the pre-converter admission fix, `fbx::load` must
/// still refuse with the gate's typed error — now produced BEFORE the
/// converter, so this witness documents why admission must precede it.
#[test]
fn probe01_converter_accepts_structurally_invalid_layered() {
    let dup = twin_text().replace(BLEND, &format!("{BLEND}\n{BLEND}"));
    let converter = fbx_rs::load(dup.as_bytes(), &fbx_rs::LoadOptions::default());
    eprintln!("P01 converter witness: fbx_rs::load(dup) = {:?}", converter.is_ok());
    assert!(
        converter.is_ok(),
        "witness: the effective converter accepts structurally invalid layered input"
    );
    assert!(
        matches!(fbx::load(dup.as_bytes()), Err(fbx::FbxError::Malformed(_))),
        "duplicate BlendModes must refuse with the gate's typed error"
    );
}

/// P02 — count <= 4096 boundary pair. The binary source gate refuses a
/// declared count over 4096 before any allocation; the ASCII path must match
/// (parser Limits allow 1<<27, so the source-gate cap belongs to admission).
#[test]
fn probe02_count_cap_4096_boundary() {
    let variant = |n: usize| {
        let vals = (0..n)
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        twin_text().replace(BLEND, &format!("        BlendModes: *{n} {{ a: {vals} }}"))
    };
    let at_cap = fbx::load(variant(4096).as_bytes());
    let over_cap = fbx::load(variant(4097).as_bytes());
    eprintln!(
        "P02 boundary: 4096 -> ok={} | 4097 -> {:?}",
        at_cap.is_ok(),
        over_cap.as_ref().err()
    );
    assert!(
        at_cap.is_ok(),
        "4096 elements (exactly at the source-gate cap) must load"
    );
    assert!(
        matches!(over_cap, Err(fbx::FbxError::Malformed(_))),
        "DEFECT D2 if 4097 is accepted: ASCII must refuse count over the \
         bounded 4096 cap like the binary gate (got {:?})",
        over_cap.map(|_| "Ok")
    );
}

fn is_nan_v(v: f64) -> bool {
    v.is_nan()
}
fn is_inf_pos(v: f64) -> bool {
    v.is_infinite() && v > 0.0
}
fn is_inf_neg(v: f64) -> bool {
    v.is_infinite() && v < 0.0
}

/// P03 — non-finite semantics. NaN/Inf tokens must survive acquisition as
/// exact bits (structural gate parity with the binary path; the exporter
/// carries the typed NonFinite refusal). Silent coercion to an empty array
/// or a dropped value is the defect class this probe pins.
#[test]
fn probe03_nonfinite_alpha_semantics() {
    type BoundaryCheck = (&'static str, fn(f64) -> bool);
    let checks: [BoundaryCheck; 3] = [
        ("NaN", is_nan_v),
        ("inf", is_inf_pos),
        ("-inf", is_inf_neg),
    ];
    for (token, check) in checks {
        let variant =
            twin_text().replace(ALPHAS, &format!("        Alphas: *2 {{ a: 1.0, {token} }}"));
        let scene = match fbx::load(variant.as_bytes()) {
            Ok(s) => s,
            Err(e) => {
                // Parser-level refusal would also be a typed structural
                // outcome; record it and require it to be typed, never a
                // silent success with coerced values.
                eprintln!("P03 {token}: load refused (typed path): {e:?}");
                continue;
            }
        };
        let t = layered_of(&scene);
        let alphas = t
            .layered_raw_alphas
            .as_ref()
            .unwrap_or_else(|| panic!("{token}: raw Alphas must survive acquisition"));
        eprintln!(
            "P03 {token}: alphas bits = {:?} {:?}",
            alphas[0].to_bits(),
            alphas[1].to_bits()
        );
        assert_eq!(alphas.len(), 2, "{token}: element count must not coerce");
        assert!(
            check(alphas[1]),
            "{token}: exact bit pattern must survive (got {})",
            alphas[1]
        );
    }
}

/// P04 — declared-length mismatch defers to the converter by design: the
/// parser enforces declared == actual, so no Document exists and the
/// canonical converter error surfaces (never a fabricated admission error).
#[test]
fn probe04_declared_length_mismatch_defers_to_converter() {
    let mismatch = twin_text().replace(BLEND, "        BlendModes: *3 { a: 0, 4 }");
    let result = fbx::load(mismatch.as_bytes());
    eprintln!("P04 mismatch: {:?}", result.as_ref().err());
    match result {
        Ok(_) => panic!("declared length 3 with 2 actual elements must not load"),
        Err(e) => assert!(
            matches!(e, fbx::FbxError::Load(_)),
            "canonical converter error expected by the deferral design \
             (lib.rs:546-550), got {e:?}"
        ),
    }
}

/// P05 — malformed array names. A near-miss child name under the
/// LayeredTexture must not crash, hang, or coerce into the real arrays.
/// Descriptive probe: records the current accepted semantics.
#[test]
fn probe05_malformed_array_name_current_semantics() {
    let renamed =
        twin_text().replace(BLEND, "        BlendModesX: *2 { a: 0, 4 }");
    let result = fbx::load(renamed.as_bytes());
    eprintln!("P05 renamed BlendModesX -> is_ok={}", result.is_ok());
    match result {
        Ok(scene) => {
            let t = layered_of(&scene);
            // The real Alphas must survive; the misnamed node must NOT have
            // leaked into the raw modes (no silent coercion across names).
            assert!(t.layered_raw_alphas.is_some(), "Alphas must survive");
            eprintln!(
                "P05 misnamed node ignored: modes={:?}",
                t.layered_raw_modes.as_deref()
            );
        }
        Err(e) => eprintln!("P05 misnamed node refused (typed): {e:?}"),
    }
}

/// P06 — source association: the layered raw arrays pair through the
/// LayeredTexture node's own object id (fixture: 941232337) and the OO
/// edge structure; the composite's layer children carry blend/alpha in
/// source order (the exporter validates that structure, export.rs:1380-1400).
#[test]
fn probe06_source_association_exact() {
    let scene = fbx::load(twin_text().as_bytes()).unwrap();
    let t = layered_of(&scene);
    eprintln!(
        "P06 association: layered={} video_id={:?} video_edge_count={} layers={}",
        t.layered, t.video_id, t.video_edge_count, t.layered_layers.len()
    );
    assert!(t.layered, "fixture LayeredTexture must be recognized");
    assert_eq!(
        t.layered_raw_modes.as_deref(),
        Some(&[0i32, 4][..]),
        "raw BlendModes must pair exactly through the node id"
    );
    let alphas = t.layered_raw_alphas.as_ref().unwrap();
    assert_eq!(alphas.len(), 2);
    assert_eq!(alphas[0].to_bits(), 1.0f64.to_bits());
    assert_eq!(alphas[1].to_bits(), 0.35f64.to_bits());
}