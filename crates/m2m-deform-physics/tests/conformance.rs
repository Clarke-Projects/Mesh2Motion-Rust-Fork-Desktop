use m2m_deform_physics::conformance::{fnv1a64_words, Pack, PackError};
use std::path::Path;
#[test]
fn all_six_upstream_packs_match_their_frozen_fp32_goldens() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo");
    for (id, verts, faces) in [
        ("cloth_hang", 625, 1152),
        ("cloth_sphere", 625, 1152),
        ("jelly_tet", 125, 192),
        ("cloth_capsule", 529, 968),
        ("cloth_pin_drag", 441, 800),
        ("cloth_two_layer", 722, 1296),
    ] {
        let bytes = std::fs::read(root.join("packs").join(format!("{id}.tnpk"))).unwrap();
        let gold = std::fs::read(root.join("goldens").join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&bytes).unwrap();
        let g = Pack::decode(&gold).unwrap();
        assert_eq!(p.record("meta.id").unwrap().text().unwrap(), id);
        assert_eq!(g.record("meta.weights").unwrap().text().unwrap(), "f32");
        assert_eq!(
            g.record("meta.pack_fnv1a64").unwrap().u32s().unwrap(),
            fnv1a64_words(&bytes)
        );
        assert_eq!(
            p.record("m.positions").unwrap().f32s().unwrap().len(),
            verts * 4
        );
        assert_eq!(
            p.record("m.faces").unwrap().u32s().unwrap().len(),
            faces * 4
        );
        assert_eq!(
            g.record("fwd.update").unwrap().f32s().unwrap().len(),
            verts * 4
        );
        assert_eq!(
            g.record("grad.grad").unwrap().f32s().unwrap().len(),
            verts * 4
        );
        let checkpoints = p.record("t.checkpoints").unwrap().u32s().unwrap();
        assert_eq!(
            g.record("traj.checkpoints").unwrap().u32s().unwrap(),
            checkpoints
        );
        assert_eq!(
            g.record("traj.pos").unwrap().f32s().unwrap().len(),
            verts * 3 * checkpoints.len()
        );
        println!("linked {id}: {verts} vertices {faces} faces");
    }
}
#[test]
fn refuses_noncanonical_truncation_and_trailing() {
    let mut b = b"TNPK".to_vec();
    b.extend(1u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    assert!(Pack::decode(&b).is_ok());
    b.push(0);
    assert!(matches!(Pack::decode(&b), Err(PackError::Trailing)));
    assert!(matches!(Pack::decode(&b[..11]), Err(PackError::Extent)));
    b[0] = 0;
    assert!(matches!(Pack::decode(&b), Err(PackError::Header)));
}
