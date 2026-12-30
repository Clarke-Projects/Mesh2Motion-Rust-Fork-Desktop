use m2m_document::{evaluate_document_at_time, AnimationBone, AnimationDocument, EvaluationError};
use serde::Deserialize;

#[derive(Deserialize)]
struct Corpus {
    fingerprint: String,
    catalog: Vec<AnimationBone>,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    id: String,
    document: AnimationDocument,
    time: f64,
    values: Vec<Vec<f64>>,
}
fn corpus() -> Corpus {
    serde_json::from_str(include_str!(
        "fixtures/evaluation-parity-v1.json"
    ))
    .unwrap()
}
#[test]
fn actual_shared_analytic_pose_samples() {
    let c = corpus();
    assert_eq!(c.cases.len(), 15);
    for case in c.cases {
        let before = case.document.clone();
        let values =
            evaluate_document_at_time(&case.document, &c.fingerprint, &c.catalog, case.time)
                .unwrap();
        assert_eq!(values.len(), case.values.len(), "{}", case.id);
        for (i, (actual, expected)) in values.iter().zip(&case.values).enumerate() {
            let channel = &case.document.channels[i];
            assert_eq!(actual.bone_id, channel.bone_id);
            assert_eq!(actual.property, channel.property);
            assert_eq!(
                actual.index,
                c.catalog
                    .iter()
                    .find(|bone| bone.id == channel.bone_id)
                    .unwrap()
                    .index
            );
            assert_eq!(actual.values.len(), expected.len());
            for (a, e) in actual.values.iter().zip(expected) {
                assert!((a - e).abs() <= 1e-12, "{}: {a} != {e}", case.id);
            }
        }
        assert_eq!(case.document, before);
        assert_eq!(
            values,
            evaluate_document_at_time(&case.document, &c.fingerprint, &c.catalog, case.time)
                .unwrap()
        );
    }
}
#[test]
fn invalid_catalog_timestamp_and_overflow_are_refused() {
    let c = corpus();
    let mut doc = c.cases[0].document.clone();
    assert!(matches!(
        evaluate_document_at_time(&doc, "wrong", &c.catalog, 0.0),
        Err(EvaluationError::InvalidDocument(_))
    ));
    for t in [-0.01, 2.01, f64::NAN, f64::INFINITY] {
        assert_eq!(
            evaluate_document_at_time(&doc, &c.fingerprint, &c.catalog, t),
            Err(EvaluationError::TimestampOutsideClip)
        );
    }
    doc.channels[0].keyframes[1].values[0] = -1e308;
    doc.channels[0].keyframes[2].values[0] = 1e308;
    assert!(matches!(
        evaluate_document_at_time(&doc, &c.fingerprint, &c.catalog, 1.5),
        Err(EvaluationError::NonFiniteSample { .. })
    ));
    doc.channels[0].keyframes[1].time_seconds = 0.0;
    assert!(matches!(
        evaluate_document_at_time(&doc, &c.fingerprint, &c.catalog, 1.0),
        Err(EvaluationError::InvalidDocument(_))
    ));
}
