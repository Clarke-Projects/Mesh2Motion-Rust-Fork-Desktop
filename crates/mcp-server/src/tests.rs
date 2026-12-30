use std::sync::Arc;

use rmcp::handler::server::wrapper::Parameters;

use crate::{
    server::{AnimationsListArgs, ApplicationStatusArgs, RendererStateArgs, SceneInspectArgs},
    test_fixtures::mock_snapshot,
    AppPhase, AppSnapshotSource, ControlSnapshot, Mesh2MotionMcp,
};

#[derive(Clone)]
struct MockSnapshotSource(ControlSnapshot);

impl AppSnapshotSource for MockSnapshotSource {
    fn snapshot(&self) -> crate::ipc::SnapshotFuture<'_> {
        let snapshot = self.0.clone();
        Box::pin(async move { Ok(snapshot) })
    }
}

fn server() -> Mesh2MotionMcp {
    server_with_snapshot(mock_snapshot())
}

fn server_with_snapshot(snapshot: ControlSnapshot) -> Mesh2MotionMcp {
    Mesh2MotionMcp::new(Arc::new(MockSnapshotSource(snapshot)))
}

#[test]
fn v1_accepts_remix_page_value() {
    let mut snapshot = mock_snapshot();
    snapshot.application.page = crate::AppPage::Remix;
    assert_eq!(snapshot.validate(), Ok(()));
}

#[tokio::test]
async fn status_and_renderer_return_only_mock_protocol_state() {
    let app = server();
    let status = app
        .application_get_status(Parameters(ApplicationStatusArgs::default()))
        .await
        .0;
    assert!(status.ok);
    let status_json = serde_json::to_value(status).unwrap();
    assert_eq!(status_json["data"]["version"], "0.1.10");
    assert_eq!(status_json["data"]["snapshot"]["sequence"], 9);

    let renderer = app
        .renderer_get_state(Parameters(RendererStateArgs::default()))
        .await
        .0;
    assert!(renderer.ok);
    let renderer_json = serde_json::to_value(renderer).unwrap();
    assert!(renderer_json["data"]["gl"].is_null());
}

#[tokio::test]
async fn animation_filters_exclude_custom_and_manifest_by_default() {
    let response = server()
        .animations_list(Parameters(AnimationsListArgs::default()))
        .await
        .0;
    assert!(response.ok);
    let json = serde_json::to_value(response).unwrap();
    assert_eq!(json["data"]["count"], 1);
    assert_eq!(json["data"]["items"][0]["name"], "Walk");
}

#[tokio::test]
async fn scene_rejects_out_of_range_bone_limit_and_caps_valid_results() {
    let bad = server()
        .scene_inspect(Parameters(SceneInspectArgs {
            include_counts: true,
            max_bones: 0,
        }))
        .await
        .0;
    assert_eq!(bad.error.unwrap().code, "INVALID_PARAMS");

    let capped = server()
        .scene_inspect(Parameters(SceneInspectArgs {
            include_counts: true,
            max_bones: 2,
        }))
        .await
        .0;
    assert!(capped.ok);
    let json = serde_json::to_value(capped).unwrap();
    assert_eq!(
        json["data"]["scene"]["skeleton"]["boneNames"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(json["data"]["truncated"], true);
}

#[tokio::test]
async fn absolute_asset_paths_are_denied() {
    let response = server()
        .rigs_list(Parameters(crate::server::RigsListArgs {
            include_asset_paths: true,
        }))
        .await
        .0;
    assert_eq!(response.error.unwrap().code, "PERMISSION_DENIED");
}

#[tokio::test]
async fn rigs_list_returns_only_relative_asset_keys() {
    let response = server()
        .rigs_list(Parameters(crate::server::RigsListArgs::default()))
        .await
        .0;
    assert!(response.ok);
    let json = serde_json::to_value(response).unwrap();
    assert_eq!(json["data"]["count"], 1);
    assert_eq!(
        json["data"]["items"][0]["modelAsset"],
        "models/model-human.glb"
    );
}

#[test]
fn ipc_snapshot_rejects_absolute_and_traversing_asset_keys() {
    let mut snapshot = mock_snapshot();
    assert!(snapshot.validate().is_ok());
    snapshot.rigs[0].model_asset = "/home/user/private.glb".to_owned();
    assert!(snapshot.validate().is_err());

    snapshot.rigs[0].model_asset = "models/../../private.glb".to_owned();
    assert!(snapshot.validate().is_err());
}

#[test]
fn rig_filter_is_a_closed_enum() {
    assert!(serde_json::from_str::<AnimationsListArgs>(r#"{"rig":"human"}"#).is_ok());
    assert!(serde_json::from_str::<AnimationsListArgs>(r#"{"rig":"/home/user"}"#).is_err());
}

#[tokio::test]
async fn stale_and_fatal_snapshots_return_explicit_errors() {
    let mut stale = mock_snapshot();
    stale.meta.age_ms = 5_001;
    let stale_server = server_with_snapshot(stale);
    let status = stale_server
        .application_get_status(Parameters(ApplicationStatusArgs::default()))
        .await
        .0;
    assert!(
        status.ok,
        "status remains available when its snapshot is stale"
    );
    let rigs = stale_server
        .rigs_list(Parameters(crate::server::RigsListArgs::default()))
        .await
        .0;
    assert_eq!(rigs.error.unwrap().code, "STALE_STATE");

    let mut fatal = mock_snapshot();
    fatal.application.phase = AppPhase::Fatal;
    let fatal_server = server_with_snapshot(fatal);
    let scene = fatal_server
        .scene_inspect(Parameters(SceneInspectArgs::default()))
        .await
        .0;
    assert_eq!(scene.error.unwrap().code, "ENGINE_FATAL");
}

#[tokio::test]
async fn production_without_app_ipc_reports_unavailable_without_mock_state() {
    let app = Mesh2MotionMcp::new(Arc::new(crate::IpcClient::default()));
    let response = app
        .application_get_status(Parameters(ApplicationStatusArgs::default()))
        .await
        .0;
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, "APP_UNAVAILABLE");
}

#[test]
fn arguments_reject_unknown_properties() {
    let unknown = r#"{"includeDiagnostics":false,"filesystemPath":"/private"}"#;
    assert!(serde_json::from_str::<ApplicationStatusArgs>(unknown).is_err());
}

#[tokio::test]
async fn conflict_does_not_attempt_to_cancel_another_client() {
    use crate::{AuthoringErrorCode, AuthoringOperation, AuthoringRequest};
    use std::sync::Mutex;

    struct ConflictSource(Arc<Mutex<Vec<AuthoringOperation>>>);
    impl AppSnapshotSource for ConflictSource {
        fn snapshot(&self) -> crate::ipc::SnapshotFuture<'_> {
            Box::pin(async { Ok(mock_snapshot()) })
        }

        fn authoring_request(&self, request: AuthoringRequest) -> crate::ipc::AuthoringFuture<'_> {
            self.0.lock().unwrap().push(request.operation);
            Box::pin(async move {
                Ok(request.error_response(request.error(
                    AuthoringErrorCode::SessionConflict,
                    "another client is active",
                )))
            })
        }
    }

    let operations = Arc::new(Mutex::new(Vec::new()));
    let mcp = Mesh2MotionMcp::new(Arc::new(ConflictSource(operations.clone())));
    let response = mcp
        .animation_session_status(Parameters(crate::server::EmptyArgs::default()))
        .await
        .0;
    assert!(!response.ok);
    assert_eq!(response.error.unwrap().code, "SESSION_CONFLICT");
    assert_eq!(
        *operations.lock().unwrap(),
        vec![AuthoringOperation::SessionStatus]
    );
}

#[test]
fn ipc_snapshot_rejects_unprojected_private_text_in_direct_transport() {
    let baseline = mock_snapshot();
    assert!(baseline.validate().is_ok());
    let mut snapshot = baseline.clone();
    snapshot.application.last_error = Some("failed at /tmp/synthetic".into());
    assert!(snapshot.validate().is_err());
    snapshot = baseline.clone();
    snapshot.scene.skeleton.root_name = Some("error C:/Synthetic/model.glb".into());
    assert!(snapshot.validate().is_err());
    snapshot = baseline.clone();
    snapshot
        .scene
        .skeleton
        .bone_names
        .push("file:///mnt/synthetic".into());
    assert!(snapshot.validate().is_err());
    snapshot = baseline.clone();
    snapshot.animations[0]
        .tags
        .push("error at /mnt/synthetic".into());
    assert!(snapshot.validate().is_err());
    snapshot = baseline.clone();
    snapshot.rigs[0].display_name = "error at D:\\Synthetic\\test".into();
    assert!(snapshot.validate().is_err());
    snapshot = baseline;
    snapshot.application.last_error = Some("[redacted]".into());
    snapshot.animations[0].tags.push("speed / time".into());
    assert!(snapshot.validate().is_ok());
}
