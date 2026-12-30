use m2m_remix::boundary::*;
use m2m_remix::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    rig: RigBinding,
    selected: Vec<Source>,
    composed: Vec<Case>,
}
#[derive(Deserialize)]
struct Source {
    role: String,
    entry_id: String,
    entry_name: String,
    clip: SourceClip,
}
#[derive(Deserialize)]
struct Case {
    #[serde(rename = "upperRole")]
    upper_role: String,
    #[serde(rename = "lowerRole")]
    lower_role: String,
    name: String,
    fps: f64,
    expected: Expected,
}
#[derive(Deserialize)]
struct Expected {
    duration: f64,
    frame_times: Vec<f32>,
    tracks: Vec<Track>,
}
fn corpus() -> Corpus {
    serde_json::from_str(include_str!("fixtures/composer-real-sources.json")).unwrap()
}
const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn request(c: &Corpus, case: &Case) -> ComposeRequest {
    let source = |role: &str| {
        let s = c.selected.iter().find(|s| s.role == role).unwrap();
        BoundSource {
            entry_id: s.entry_id.clone(),
            entry_name: s.entry_name.clone(),
            display_clip: s.clip.clone(),
        }
    };
    ComposeRequest {
        schema_version: REQUEST_SCHEMA.into(),
        request_id: 1,
        owner_token: OWNER.into(),
        upper_root: "human:bone:002".into(),
        upper: source(&case.upper_role),
        lower: source(&case.lower_role),
        fps: case.fps,
        mode: CompositionMode::Split,
    }
}

#[test]
fn actual_bundled_processed_display_clips_compose_with_exact_root_motion_and_source_bind() {
    let c = corpus();
    assert_eq!(
        c.rig.fingerprint,
        "e02f544092433209e1360d242ed35e969bb50688d12cdc7136c5a51b61e4280a"
    );
    assert_eq!(c.rig.bones.len(), 66);
    assert_eq!(c.composed.len(), 2);
    for case in &c.composed {
        let r = request(&c, case);
        let receipt = calculate(&r, &c.rig, OWNER).unwrap();
        assert_eq!(receipt.schema_version, RESULT_SCHEMA);
        assert_eq!(receipt.owner_token, OWNER);
        assert_eq!(receipt.request_id, r.request_id);
        assert_eq!(receipt.upper_id, r.upper.entry_id);
        assert_eq!(receipt.lower_id, r.lower.entry_id);
        assert_eq!(receipt.clip_name, case.name);
        assert_eq!(receipt.mode, CompositionMode::Split);
        assert_eq!(receipt.rig_fingerprint, c.rig.fingerprint);
        let a = receipt.sampled;
        let e = &case.expected;
        assert_eq!(a.duration, e.duration);
        assert_eq!(a.frame_times, e.frame_times);
        assert_eq!(a.tracks.len(), e.tracks.len());
        for (x, y) in a.tracks.iter().zip(&e.tracks) {
            assert_eq!(x.bone_id, y.bone_id);
            assert_eq!(x.property, y.property);
            assert_eq!(x.mode, y.mode);
            assert_eq!(x.times, y.times);
            assert_eq!(x.values.len(), y.values.len());
            for (i, (v, w)) in x.values.iter().zip(&y.values).enumerate() {
                assert!(
                    (v - w).abs() <= 2e-6,
                    "{} {} {:?} {}: {} != {}",
                    case.name,
                    x.bone_id,
                    x.property,
                    i,
                    v,
                    w
                );
            }
            let stride = if x.property == Property::Quaternion {
                4
            } else {
                3
            };
            assert_eq!(&x.values[..stride], &y.values[..stride]);
            assert_eq!(
                &x.values[x.values.len() - stride..],
                &y.values[y.values.len() - stride..]
            );
        }
        let root_motion = a
            .tracks
            .iter()
            .find(|t| t.bone_id == "human:bone:000" && t.property == Property::Position);
        assert_eq!(root_motion.is_some(), case.lower_role == "root-motion");
    }
}
#[test]
fn typed_boundary_roundtrips_exact_request_and_refuses_schema_stale_and_forged_bind() {
    let c = corpus();
    let r = request(&c, &c.composed[0]);
    let json = serde_json::to_string(&r).unwrap();
    let mut decoded: ComposeRequest = serde_json::from_str(&json).unwrap();
    assert!(decoded == r, "roundtrip changed exact request fields");
    let mut extra: serde_json::Value = serde_json::from_str(&json).unwrap();
    extra["unknown"] = serde_json::json!(true);
    assert!(serde_json::from_value::<ComposeRequest>(extra).is_err());
    let mut extra: serde_json::Value = serde_json::from_str(&json).unwrap();
    extra["mode"] = serde_json::json!("fallback");
    assert!(serde_json::from_value::<ComposeRequest>(extra).is_err());
    decoded.schema_version = "future".into();
    assert_eq!(
        calculate(&decoded, &c.rig, OWNER),
        Err(BoundaryError::UnsupportedSchema)
    );
    decoded.schema_version = REQUEST_SCHEMA.into();
    decoded.request_id = 0;
    assert_eq!(
        calculate(&decoded, &c.rig, OWNER),
        Err(BoundaryError::InvalidRequestId)
    );
    decoded.request_id = 1;
    assert_eq!(
        calculate(&decoded, &c.rig, "bad"),
        Err(BoundaryError::InvalidOwnerToken)
    );
    assert_eq!(
        calculate(&decoded, &c.rig, &"b".repeat(64)),
        Err(BoundaryError::StaleOwner)
    );
    decoded.upper.entry_id = "\n".into();
    assert_eq!(
        calculate(&decoded, &c.rig, OWNER),
        Err(BoundaryError::InvalidEntryId)
    );
    decoded = r.clone();
    decoded.upper.entry_name = "".into();
    assert_eq!(
        calculate(&decoded, &c.rig, OWNER),
        Err(BoundaryError::InvalidEntryName)
    );
    decoded = r.clone();
    decoded.upper.display_clip.rig.rest[2].position[0] += 0.01;
    assert_eq!(
        calculate(&decoded, &c.rig, OWNER),
        Err(BoundaryError::Calculation(RemixError::RigMismatch))
    );
}
