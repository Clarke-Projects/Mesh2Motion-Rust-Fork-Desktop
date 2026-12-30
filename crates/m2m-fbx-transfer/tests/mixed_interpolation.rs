//! PHASE3-NATIVE-GUI-MIXED-STEP — true per-property STEP/LINEAR coexistence.
//!
//! Real-source fixture: an FBX written at runtime by the crate's own legacy
//! writer (`encode_editor_curve_modes`) with Position = constant-previous
//! (STEP) and Scale = linear on the same bone, exact authored times/values
//! frozen below. Decoded through the FULL pipeline
//! (acquire -> ordinary_clips -> validate -> project_animations), so the
//! assertions land on the editor DTO (`ClipTransfer`/`ChannelTransfer`).
//!
//! Acceptance oracle:
//! 1. separate channels coexist with their exact authored modes through the
//!    DTO — no silent bake, no fallback, no resample;
//! 2. the STEP discontinuity holds exactly at the authored key time
//!    (source `evaluate` authority, ±epsilon samples before/at/after);
//! 3. the LINEAR channel regresses exactly: scale(t) = 1 + t;
//! 4. all-linear sources stay on the existing bake route (regression guard).

use m2m_fbx_transfer::{
    legacy_preset::LegacyExportPreset,
    legacy_writer::encode_editor_curve_modes,
    ordinary_animation_source::decode_skeleton_animation,
    step_animation_source::{plan_per_property, plan_uniform_step, ChannelMode},
    TransferError,
};
use mesh2motion_rust_fork_desktop_fbx::{
    export::{ExportBone, ExportClip, ExportScene, ExportTrack, ExportTrackTarget},
    raw_settings::editor_raw,
    TrackProperty,
};

const ID: [f64; 16] = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

/// Position: STEP, exact authored keys t=[0, 0.5, 1] -> x=[0, 0.02, 0.03].
/// Scale: LINEAR, exact authored keys t=[0, 1] -> s=[1, 2] (per axis).
fn mixed_scene() -> ExportScene {
    ExportScene {
        bones: vec![ExportBone {
            name: "StepBone".into(),
            parent: None,
            to_parent: ID,
            to_world: ID,
        }],
        ancestors: vec![],
        meshes: vec![],
        materials: vec![],
        textures: vec![],
        pose_gaps: vec![],
        source_metadata: None,
        clips: vec![ExportClip {
            name: "Mixed".into(),
            duration_s: 1.,
            tracks: vec![
                ExportTrack {
                    target: ExportTrackTarget::Bone(0),
                    property: TrackProperty::Position,
                    times: vec![0., 0.5, 1.],
                    values: vec![0., 0., 0., 0.02, 0., 0., 0.03, 0., 0.],
                },
                ExportTrack {
                    target: ExportTrackTarget::Bone(0),
                    property: TrackProperty::Scale,
                    times: vec![0., 1.],
                    values: vec![1., 1., 1., 2., 2., 2.],
                },
            ],
        }],
    }
}

fn mixed_bytes() -> Vec<u8> {
    encode_editor_curve_modes(
        mixed_scene(),
        LegacyExportPreset::Unity,
        Some(&[vec![true, false]]),
    )
    .unwrap()
}

#[test]
fn mixed_step_linear_channels_coexist_with_exact_authored_modes_through_dto() {
    let bytes = mixed_bytes();
    // The uniform planner's contract is unchanged: mixed stacks remain a
    // precise refusal there (no resample, no coercion).
    let d = editor_raw::acquire(&bytes).unwrap();
    assert!(matches!(
        plan_uniform_step(&d, 0),
        Err(TransferError::Unsupported(
            "mixed or non-previous STEP interpolation"
        ))
    ));
    // The per-property route plans both channels exactly.
    let plan = plan_per_property(&d, 0).unwrap().unwrap();
    assert_eq!(plan.channels.len(), 2);
    // Full decode pipeline -> editor DTO: modes survive per channel.
    let t = decode_skeleton_animation(&bytes).unwrap();
    assert_eq!(t.clips.len(), 1);
    let clip = &t.clips[0];
    assert_eq!(clip.name, "Mixed");
    assert_eq!(clip.duration, 1.);
    let pos = clip
        .channels
        .iter()
        .find(|c| c.property == "translation")
        .unwrap();
    let scale = clip
        .channels
        .iter()
        .find(|c| c.property == "scale")
        .unwrap();
    assert_eq!(pos.interpolation, "step");
    assert_eq!(scale.interpolation, "linear");
    assert_eq!(pos.width, 3);
    assert_eq!(scale.width, 3);
    // Exact authored STEP keys: no resample, no bake.
    assert_eq!(pos.keys.len(), 3);
    assert_eq!(pos.keys[0].time, 0.);
    assert_eq!(pos.keys[1].time, 0.5);
    assert_eq!(pos.keys[2].time, 1.);
    // Loader-space values (the source's evaluate authority, identical to the
    // uniform route): fbx-rs scales animated positions by
    // unit_scale_factor * 0.01 on import (fbx-loader/src/export.rs:917-926),
    // mapping authored raw x=[0, 0.02, 0.03] to [0, 0.0002, 0.0003].
    assert!(pos.keys[0].value[0].abs() < 1e-8);
    assert!((pos.keys[1].value[0] - 0.0002).abs() < 1e-8);
    assert!((pos.keys[2].value[0] - 0.0003).abs() < 1e-8);
    // Exact authored LINEAR keys on their own channel.
    assert_eq!(scale.keys.len(), 2);
    assert_eq!(scale.keys[0].time, 0.);
    assert_eq!(scale.keys[1].time, 1.);
    assert!((scale.keys[0].value[0] - 1.).abs() < 1e-8);
    assert!((scale.keys[1].value[0] - 2.).abs() < 1e-8);
    // Authored provenance: the mixed route never bakes.
    assert!(matches!(
        clip.provenance,
        m2m_fbx_transfer::animation::Provenance::Authored
    ));
}

#[test]
fn mixed_source_step_boundaries_hold_and_linear_regresses_exactly() {
    let bytes = mixed_bytes();
    let d = editor_raw::acquire(&bytes).unwrap();
    let node = 1; // StepBone: first authored source node (1-based domain).
    assert!(d.scene.nodes().len() > node);
    let eps = 1e-3;
    let x = |t: f64| {
        d.scene
            .evaluate(Some(0), t)
            .unwrap()
            .nodes[node]
            .local_transform
            .translation[0]
    };
    let sy = |t: f64| {
        d.scene
            .evaluate(Some(0), t)
            .unwrap()
            .nodes[node]
            .local_transform
            .scale[0]
    };
    // STEP channel: constant-previous hold across the authored discontinuity
    // at t=0.5 — the value jumps exactly AT the authored key time, never
    // between keys. Loader-space hold values: fbx-rs's import unit convention
    // (unit_scale_factor * 0.01, fbx-loader/src/export.rs:917-926) maps raw
    // x=[0, 0.02, 0.03] to [0, 0.0002, 0.0003].
    assert!(x(0.5 - eps).abs() < 1e-8, "before: must hold 0.0");
    assert!(
        (x(0.5) - 0.0002).abs() < 1e-8,
        "at the discontinuity the authored value applies"
    );
    assert!(
        (x(0.5 + eps) - 0.0002).abs() < 1e-8,
        "after: the new value holds"
    );
    assert!((x(1.0 - eps) - 0.0002).abs() < 1e-8);
    assert!(
        (x(1.0) - 0.0003).abs() < 1e-8,
        "take end carries the last authored value"
    );
    // LINEAR channel: exact regression scale(t) = 1 + (2-1)*t across the
    // interior (the source formula is p*(1-t) + n*t — same line).
    for &t in &[0.1, 0.25, 0.5, 0.75, 0.9] {
        let expected = 1.0 + (2.0 - 1.0) * t;
        let got = sy(t);
        assert!(
            (got - expected).abs() < 1e-9,
            "linear regression mismatch at t={t}: {got} vs {expected}"
        );
    }
    // The DTO modes match the source semantics proven above.
    let plan = plan_per_property(&d, 0).unwrap().unwrap();
    let translation = plan
        .channels
        .iter()
        .find(|c| c.property == b"Lcl Translation".to_vec())
        .unwrap();
    let scaling = plan
        .channels
        .iter()
        .find(|c| c.property == b"Lcl Scaling".to_vec())
        .unwrap();
    assert_eq!(translation.mode, ChannelMode::Step);
    assert_eq!(scaling.mode, ChannelMode::Linear);
}

#[test]
fn all_linear_source_stays_on_the_existing_bake_route() {
    let bytes = encode_editor_curve_modes(
        mixed_scene(),
        LegacyExportPreset::Unity,
        Some(&[vec![false, false]]),
    )
    .unwrap();
    let d = editor_raw::acquire(&bytes).unwrap();
    // Uniform planner: no constant-previous content -> None (existing route);
    // the dispatch's mixed branch never fires for this source.
    assert!(plan_uniform_step(&d, 0).unwrap().is_none());
    let t = decode_skeleton_animation(&bytes).unwrap();
    assert!(t
        .clips[0]
        .channels
        .iter()
        .all(|c| c.interpolation == "linear"));
    // Bake provenance: the all-linear take is resampled by the existing route.
    assert!(matches!(
        t.clips[0].provenance,
        m2m_fbx_transfer::animation::Provenance::Baked { .. }
    ));
}