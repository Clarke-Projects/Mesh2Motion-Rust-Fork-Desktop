mod support;
use m2m_glb_animation_export::write_animation_glb;
use support::*;

#[test]
fn actual_shared_ts_skeleton_only_glb_semantics_and_exact_prepared_channel_bytes() {
    let expected = reference(REF_004Z);
    assert_eq!(
        (
            expected.bones.len(),
            expected.channels.len(),
            expected.mesh_count,
            expected.skin_count
        ),
        (66, 67, 0, 0)
    );
    let rig = trusted(&expected);
    let clip = prepared_004z(&expected);
    let glb = write_animation_glb(&rig, std::slice::from_ref(&clip)).unwrap();
    verify_projection(&glb, &expected);
    assert_eq!(write_animation_glb(&rig, &[clip]).unwrap(), glb);
}
#[test]
fn actual_c4_full_export_bone_projection_and_raw_channel_digests_without_mesh_claim() {
    let expected = reference(REF_C4);
    assert_eq!(
        (
            expected.bones.len(),
            expected.channels.len(),
            expected.mesh_count,
            expected.skin_count
        ),
        (66, 68, 1, 1)
    );
    let rig = trusted(&expected);
    let clip = prepared_c4(&expected);
    let glb = write_animation_glb(&rig, &[clip]).unwrap();
    verify_projection(&glb, &expected);
    assert!(expected
        .channels
        .iter()
        .any(|c| c.bone_id == "human:bone:000" && c.path == "translation"));
}
