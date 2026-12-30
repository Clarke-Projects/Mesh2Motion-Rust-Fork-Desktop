//! FBX-LAYERED-ALPHA-SOURCE-ORACLE bounded varying-alpha subset tests.
//!
//! Fixtures: fixtures/layered-alpha/
//! — genuine contained binary FBX authored independently (Blender raw-tree
//! writer, never the Mesh2Motion decoder/exporter), with pinned-codec ASCII
//! twins (parse/preservation witnesses only; Content is dropped in ASCII).
//! Expected composite values: independent Python closed form
//! (alpha-fbx-oracle.json), NOT Rust re-runs. Refusal pins: N16/N17 wrong
//! flags on opaque images reach the sampler flag gate; N18 premultiplied
//! template with varying alpha stays refused; the genuine negative
//! wrong-flag case (PM=0 explicit + AlphaSource=1 ambiguous + varying image)
//! stays refused at the attestation boundary. SDK enum labels are unverified
//! source authority items: ambiguous sources remain typed-refused.
//!
//! Wiring note for integration: drop this file into
//! crates/m2m-fbx-transfer/tests/ unchanged; it uses only the public
//! module API (no lib.rs wiring).

use m2m_fbx_transfer::layered_sample_plan::project_layered_sample_plan;
use m2m_fbx_transfer::TransferError;

// Independent closed-form values (Python, sRGB->linear, W3C source-over,
// a = coverage * opacity, common-linear space). Base texel (200,60,30,255)
// at TextureUV centroid; top texel (0,200,100,a) at DetailUV centroid.
const CDST: [f64; 3] = [
    0.5775804404296506,
    0.04518620438567554,
    0.012983032342173012,
];
const CSRC: [f64; 3] = [0.0, 0.5775804404296506, 0.12743768043564743];
const EXPECT_A127: [f64; 3] = [
    0.28992273088233445,
    0.31033941214091015,
    0.06998593551029557,
];

fn hex(s: [u8; 32]) -> String {
    s.iter().map(|b| format!("{b:02x}")).collect()
}

macro_rules! fixture {
    ($name:expr) => {
        include_bytes!(concat!("fixtures/layered-alpha/", $name))
    };
}

fn plan_of(name: &str) -> m2m_fbx_transfer::layered_sample_plan::LayeredSamplePlan {
    let bytes: &[u8] = match name {
        "alpha-straight-a0.fbx" => fixture!("alpha-straight-a0.fbx"),
        "alpha-straight-a127.fbx" => fixture!("alpha-straight-a127.fbx"),
        "alpha-straight-a255.fbx" => fixture!("alpha-straight-a255.fbx"),
        _ => panic!("unknown fixture {name}"),
    };
    project_layered_sample_plan(bytes, None)
        .unwrap_or_else(|e| panic!("fixture {name} must qualify: {e:?}"))
}

fn refused(name: &str, expected: &'static str) {
    let bytes: &[u8] = match name {
        "alpha-negative-alphasource1.fbx" => fixture!("alpha-negative-alphasource1.fbx"),
        "alpha-negative-premultiply2.fbx" => fixture!("alpha-negative-premultiply2.fbx"),
        "alpha-negative-as1-varying.fbx" => fixture!("alpha-negative-as1-varying.fbx"),
        "alpha-source-over-a0.fbx" => fixture!("alpha-source-over-a0.fbx"),
        "alpha-source-over-a127.fbx" => fixture!("alpha-source-over-a127.fbx"),
        "alpha-source-over-a255.fbx" => fixture!("alpha-source-over-a255.fbx"),
        _ => panic!("unknown fixture {name}"),
    };
    match project_layered_sample_plan(bytes, None) {
        Err(TransferError::Unsupported(m)) => assert_eq!(
            m, expected,
            "{name}: refusal message changed (typed-refusal pin)"
        ),
        other => panic!("{name}: expected typed refusal, got {other:?}"),
    }
}

/// Positive witnesses: explicit straight-alpha (object-level PremultiplyAlpha=0,
/// AlphaSource=2, Texture alpha=1.0) + varying top image + opaque base.
/// The plan qualifies with coverage proofs; per-sample composites match the
/// independent closed-form oracle; provenance is "object" (object-level PM
/// overrode the template PM=1 — the resolution witness).
#[test]
fn straight_alpha_subset_qualifies_with_independent_oracle() {
    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "fixtures/layered-alpha/manifest-straight.json"
    ))
    .unwrap();
    let cases = [
        ("alpha-straight-a0.fbx", 0u8, CDST),
        ("alpha-straight-a127.fbx", 127, EXPECT_A127),
        ("alpha-straight-a255.fbx", 255, CSRC),
    ];
    for (name, alpha, expected) in cases {
        let p = plan_of(name);
        // Opaque base image proof unchanged; exactly one varying top proof.
        assert_eq!(p.opaque_images.len(), 1, "{name}: opaque base proofs");
        assert_eq!(p.opaque_images[0].decoded_pixels, 4);
        assert_eq!(p.coverage_images.len(), 1, "{name}: coverage proofs");
        let cov = &p.coverage_images[0];
        // The top PNG varies inside ONE image: row0col1 alpha=0, row1col0
        // alpha=127, sampled texel alpha=<alpha> => exact u8 range [0,255].
        assert_eq!((cov.min_coverage, cov.max_coverage), (0, 255), "{name}");
        assert!(cov.straight_alpha_attested, "{name}: attestation");
        assert_eq!(cov.flag_provenance, "object", "{name}: object PM=0 wins");
        assert_eq!(cov.source_id, 987747798, "{name}: VideoB linkage");
        let key = name
            .strip_prefix("alpha-")
            .unwrap()
            .strip_suffix(".fbx")
            .unwrap();
        let row = &manifest["cases"][key];
        assert_eq!(
            hex(cov.sha256),
            row["video_b_content_sha256"].as_str().unwrap(),
            "{name}: exact VideoB PNG"
        );
        assert_eq!(
            hex(p.opaque_images[0].sha256),
            row["video_a_content_sha256"].as_str().unwrap(),
            "{name}: exact VideoA PNG"
        );
        // One draw, two source-over layers, coverage only on the top layer.
        let [draw] = p.diffuse_draws.as_slice() else {
            panic!("{name}: one draw")
        };
        let [a, b] = draw.layers.as_slice() else {
            panic!("{name}: two layers")
        };
        assert_eq!([a.mode, b.mode], [0, 0], "{name}");
        assert_eq!([a.opacity, b.opacity], [1., 1.], "{name}");
        assert_eq!(
            [a.uv_name.as_str(), b.uv_name.as_str()],
            ["TextureUV", "DetailUV"],
            "{name}: independent UV sets"
        );
        assert!(
            !a.coverage_from_texture && b.coverage_from_texture,
            "{name}"
        );
        // Composite with per-texel coverage = authored factor a*opacity.
        let coverage = [1.0, f64::from(alpha) / 255.0];
        let got = draw
            .composite_resolved_samples_with_coverage(&[CDST, CSRC], &coverage)
            .unwrap_or_else(|e| panic!("{name}: composite: {e:?}"));
        for (g, e) in got.rgb.iter().zip(expected) {
            assert!((g - e).abs() < 1e-14, "{name}: rgb {got:?} vs {expected:?}");
        }
        assert_eq!(got.alpha, 1.0, "{name}: opaque base keeps alpha 1");
        assert!(matches!(
            draw.composite_resolved_samples(&[CDST, CSRC]),
            Err(TransferError::Unsupported(
                "varying layered alpha requires explicit image coverage"
            ))
        ));
        let full = draw
            .composite_resolved_samples_with_coverage(&[CDST, CSRC], &[1., 1.])
            .unwrap();
        assert_eq!(full.rgb, CSRC);
    }
    // a0/a127/a255 triple spans coverage 0/partial/1 across ONE image pair.
}

/// PNG bytes, Video IDs, Sampler/UV/ID linkage and wrap semantics preserved
/// exactly through qualification (export-preservation preconditions).
#[test]
fn png_id_uv_binding_preservation() {
    let p = plan_of("alpha-straight-a127.fbx");
    let videos: Vec<i64> = p
        .graph
        .files
        .images
        .iter()
        .map(|i| i.video_source_id)
        .collect();
    assert_eq!(videos, [782339938, 987747798], "original Video IDs kept");
    let base_sha = hex(p.graph.files.images[0].sha256);
    let top_sha = hex(p.graph.files.images[1].sha256);
    assert_eq!(
        base_sha, "eb21d0aaf4c45bee62ed7ec153ba15aa24098bad7ae68c74db4520175dd24d1b",
        "base PNG bytes unchanged"
    );
    assert_eq!(
        top_sha, "8ec0acd1d868f9a9300402209da0916af04e3466cef287fda7f12f37e9b7c1d9",
        "top PNG bytes unchanged"
    );
    let textures: Vec<(i64, String, [i64; 2])> = p
        .graph
        .files
        .textures
        .iter()
        .map(|t| (t.source_id, t.name.clone(), t.wrap))
        .collect();
    assert!(
        textures.contains(&(248818115, "LayerBase".into(), [1, 1]))
            && textures.contains(&(987747796, "LayerTop".into(), [1, 1])),
        "texture IDs/names/wrap kept: {textures:?}"
    );
    let [draw] = p.diffuse_draws.as_slice() else {
        panic!("one draw")
    };
    let [a, b] = draw.layers.as_slice() else {
        panic!("two layers")
    };
    assert_eq!(a.texture_source_id, 248818115);
    assert_eq!(b.texture_source_id, 987747796);
    // Source generator assigns identity placement to both named UV sets,
    // with distinct vertex UVs and authored layer indices 0 and 1.
    let identity = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
    assert_eq!(a.uv_matrix, identity);
    assert_eq!(b.uv_matrix, identity);
    assert_eq!([a.uv_index, b.uv_index], [0, 1]);
    assert_eq!(
        [a.uv_name.as_str(), b.uv_name.as_str()],
        ["TextureUV", "DetailUV"]
    );
}

/// N16/N17: genuine wrong-flag negatives on FULLY OPAQUE images — the
/// sampler flag gate (:122/:123) is reached and refuses with the exact
/// typed message (no coercion of AlphaSource=1, no accepting PremultiplyAlpha=2).
#[test]
fn n16_n17_opaque_wrong_flags_refused_at_flag_gate() {
    refused(
        "alpha-negative-alphasource1.fbx",
        "unqualified layered file sampler flags or alpha source",
    );
    refused(
        "alpha-negative-premultiply2.fbx",
        "unqualified layered file sampler flags or alpha source",
    );
}

/// N18: template PremultiplyAlpha=1 with varying (straight-alpha) image data
/// is NEVER reinterpreted as neutral — the varying path keeps the exact
/// typed refusal for all three coverage witnesses.
#[test]
fn n18_varying_premultiplied_template_refused() {
    for name in [
        "alpha-source-over-a0.fbx",
        "alpha-source-over-a127.fbx",
        "alpha-source-over-a255.fbx",
    ] {
        refused(name, "varying layered image alpha not yet qualified");
    }
}

/// Genuine negative wrong flag on the varying path: PremultiplyAlpha=0 is
/// explicit but AlphaSource=1 stays ambiguous (SDK labels unverified) —
/// attestation fails, typed refusal, no inference.
#[test]
fn genuine_negative_ambiguous_alphasource_varying_refused() {
    refused(
        "alpha-negative-as1-varying.fbx",
        "varying layered image alpha not yet qualified",
    );
}

/// Opaque family isolation: the already-qualified fully opaque fixture plans
/// exactly as before (no coverage proofs, no coverage flags, legacy composite
/// matches the independent separable oracle row).
#[test]
fn opaque_family_unchanged_and_coverage_path_isolated() {
    let manifest: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/generic-layered-separable.json")).unwrap();
    let bytes = include_bytes!("fixtures/generic-layered-mode-2.fbx");
    let p = project_layered_sample_plan(bytes, None).unwrap();
    assert!(
        p.coverage_images.is_empty(),
        "opaque family gains no coverage proofs"
    );
    let [draw] = p.diffuse_draws.as_slice() else {
        panic!("one draw")
    };
    assert!(draw.layers.iter().all(|l| !l.coverage_from_texture));
    let row = manifest["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["mode"] == 2)
        .unwrap();
    let triplet =
        |key: &str| -> [f64; 3] { std::array::from_fn(|k| row[key][k].as_f64().unwrap()) };
    let got = draw
        .composite_resolved_samples(&[triplet("linear_base"), triplet("linear_top")])
        .unwrap();
    for (g, e) in got.rgb.into_iter().zip(triplet("expected_linear_rgb")) {
        assert!((g - e).abs() < 1e-14);
    }
    assert_eq!(got.alpha, 1.);
}

/// Typed coverage-domain refusals on the new entry point; the full-coverage
/// (separable) path keeps its exact opaque gates and refuses partial coverage.
#[test]
fn coverage_domain_refusals_are_typed() {
    let p = plan_of("alpha-straight-a127.fbx");
    let [draw] = p.diffuse_draws.as_slice() else {
        panic!("one draw")
    };
    match draw.composite_resolved_samples_with_coverage(&[CDST, CSRC], &[1.0, 1.01]) {
        Err(TransferError::Invalid(m)) => {
            assert_eq!(m, "layered fragment coverage domain")
        }
        other => panic!("coverage domain: {other:?}"),
    }
    match draw.composite_resolved_samples_with_coverage(&[CDST, CSRC], &[1.0]) {
        Err(TransferError::Invalid(m)) => assert_eq!(m, "layered fragment coverage count"),
        other => panic!("coverage count: {other:?}"),
    }
    assert!(matches!(
        draw.composite_resolved_samples_with_coverage(&[CDST, CSRC], &[0.5, 1.0]),
        Err(TransferError::Invalid("layered opaque image coverage"))
    ));
    // Separable fixture draw: full-coverage path + partial coverage refused.
    let bytes = include_bytes!("fixtures/generic-layered-mode-2.fbx");
    let sep = project_layered_sample_plan(bytes, None).unwrap();
    let [sdraw] = sep.diffuse_draws.as_slice() else {
        panic!("one draw")
    };
    match sdraw.composite_resolved_samples_with_coverage(&[[0.5; 3], [0.2; 3]], &[1.0, 0.5]) {
        Err(TransferError::Invalid(m)) => assert_eq!(m, "layered opaque sample domain"),
        other => panic!("opaque domain: {other:?}"),
    }
}
