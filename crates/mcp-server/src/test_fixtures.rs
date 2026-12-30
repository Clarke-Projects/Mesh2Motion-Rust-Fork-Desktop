//! Shared protocol fixture for both host-only and complete sidecar tests.

use crate::{
    AnimationInfo, AnimationOrigin, AnimationSource, AppPage, AppPhase, ApplicationInfo,
    CameraSummary, CanvasInfo, ControlSnapshot, ModelSummary, RenderLoopInfo, RendererInfo,
    RigInfo, SceneAnimationSummary, SceneInfo, SkeletonSummary, SnapshotMeta,
};

pub(crate) fn mock_snapshot() -> ControlSnapshot {
    ControlSnapshot {
        meta: SnapshotMeta {
            schema_version: "1.0".to_owned(),
            sequence: 9,
            captured_at: chrono::Utc::now().to_rfc3339(),
            age_ms: 42,
        },
        application: ApplicationInfo {
            phase: AppPhase::Ready,
            page: AppPage::Explore,
            version: "0.1.10".to_owned(),
            build: "test-fixture".to_owned(),
            uptime_ms: 5_000,
            diagnostics_enabled: false,
            last_error: None,
            phase_inputs: None,
        },
        renderer: RendererInfo {
            created: true,
            context_lost: false,
            loop_state: RenderLoopInfo {
                active: true,
                stopped: false,
                consecutive_failures: 0,
            },
            canvas: CanvasInfo {
                width: 640,
                height: 480,
            },
            gl: None,
            last_error: None,
        },
        rigs: vec![RigInfo {
            key: "human".to_owned(),
            display_name: "Human".to_owned(),
            model_asset: "models/model-human.glb".to_owned(),
            rig_asset: "rigs/rig-human.glb".to_owned(),
            animation_assets: vec!["animations/human-base-animations.glb".to_owned()],
        }],
        animations: vec![
            AnimationInfo {
                index: 0,
                name: "Walk".to_owned(),
                duration_s: 1.2,
                track_count: 3,
                source_type: AnimationSource::DefaultLibrary,
                tags: vec!["locomotion".to_owned()],
                rig: Some("human".to_owned()),
                origin: AnimationOrigin::Loaded,
            },
            AnimationInfo {
                index: 1,
                name: "Private Import".to_owned(),
                duration_s: 2.0,
                track_count: 2,
                source_type: AnimationSource::CustomImport,
                tags: Vec::new(),
                rig: Some("human".to_owned()),
                origin: AnimationOrigin::Loaded,
            },
            AnimationInfo {
                index: 2,
                name: "Configured Clip".to_owned(),
                duration_s: 0.0,
                track_count: 0,
                source_type: AnimationSource::DefaultLibrary,
                tags: Vec::new(),
                rig: Some("human".to_owned()),
                origin: AnimationOrigin::Manifest,
            },
        ],
        scene: SceneInfo {
            process_step: "load-model".to_owned(),
            model: ModelSummary {
                loaded: true,
                mesh_count: 1,
                vertex_count: 100,
                triangle_count: 50,
            },
            skeleton: SkeletonSummary {
                loaded: true,
                skeleton_type: "human".to_owned(),
                bone_count: 3,
                truncated: None,
                bone_names: vec!["root".to_owned(), "hip".to_owned(), "knee".to_owned()],
                root_name: Some("root".to_owned()),
            },
            animations: SceneAnimationSummary {
                loaded_count: 1,
                active_index: Some(0),
            },
            camera: CameraSummary {
                position: [0.0, 1.0, 5.0],
            },
            object_count: 2,
        },
    }
}
