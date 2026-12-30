use m2m_observation_geometry::{
    canonical_root_index, infer_rig_frame, observed_bone_bounds, observed_descendant_indices,
    Bounds, GeometryError, RigFrame, RootRotations, Vec3,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Oracle {
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    names: Vec<Vec<u16>>,
    parents: Vec<i32>,
    positions: Vec<Vec3>,
    canonical: i32,
    bind: Option<[f64; 4]>,
    world: Option<[f64; 4]>,
    frame: RigFrame,
    bounds: Vec<BoundsCase>,
    groups: Vec<GroupCase>,
}
#[derive(Deserialize)]
struct BoundsCase {
    indices: Option<Vec<f64>>,
    #[serde(rename = "box")]
    bounds: Option<Bounds>,
}
#[derive(Deserialize)]
struct GroupCase {
    index: i32,
    descendants: Vec<usize>,
}
fn close(a: Vec3, b: Vec3, name: &str) {
    for (a, b) in a.into_iter().zip(b) {
        assert!(
            (a - b).abs() <= 2e-10 * (1. + a.abs().max(b.abs())),
            "{name} {a} != {b}"
        );
    }
}
fn index(value: f64) -> Option<usize> {
    (value.is_finite() && value >= 0. && value.fract() == 0. && value <= 9_007_199_254_740_991.)
        .then_some(value as usize)
}
#[test]
fn actual_legacy_rig_frame_bounds_and_descendants() {
    let oracle: Oracle =
        serde_json::from_str(include_str!("fixtures/three-rig-frame.json")).unwrap();
    assert_eq!(oracle.cases.len(), 18);
    let mut bone_count = 0;
    let mut bounds_count = 0;
    let mut group_count = 0;
    for c in oracle.cases {
        let canonical = (c.canonical >= 0).then_some(c.canonical as usize);
        assert_eq!(
            canonical_root_index(&c.names),
            canonical,
            "{} canonical",
            c.name
        );
        let rotations = canonical.map(|i| RootRotations {
            index: i,
            bind: c.bind,
            world: c.world.unwrap(),
        });
        let frame = infer_rig_frame(&c.names, &c.positions, rotations)
            .unwrap_or_else(|e| panic!("{} {e:?}", c.name));
        close(frame.up, c.frame.up, &c.name);
        close(frame.right, c.frame.right, &c.name);
        close(frame.forward, c.frame.forward, &c.name);
        for b in c.bounds {
            let focus = b
                .indices
                .as_ref()
                .map(|list| list.iter().copied().map(index).collect::<Vec<_>>());
            let rec = observed_bone_bounds(&c.positions, focus.as_deref()).unwrap();
            match (rec, b.bounds) {
                (Some(a), Some(b)) => {
                    close(a.min, b.min, &c.name);
                    close(a.max, b.max, &c.name);
                }
                (None, None) => {}
                _ => panic!("{} bounds shape mismatch", c.name),
            }
            bounds_count += 1;
        }
        let parents = c
            .parents
            .iter()
            .map(|&i| (i >= 0).then_some(i as usize))
            .collect::<Vec<_>>();
        for g in c.groups {
            assert_eq!(
                observed_descendant_indices(&parents, (g.index >= 0).then_some(g.index as usize))
                    .unwrap(),
                g.descendants,
                "{} group {}",
                c.name,
                g.index
            );
            group_count += 1;
        }
        bone_count += c.names.len();
    }
    assert_eq!((bone_count, bounds_count, group_count), (539, 126, 575));
}
#[test]
fn malformed_scene_parent_cycle_is_refused_and_missing_root_is_empty() {
    assert_eq!(
        observed_descendant_indices(&[Some(1), Some(0)], Some(0)),
        Err(GeometryError::InvalidParentTopology)
    );
    assert_eq!(observed_descendant_indices(&[], None), Ok(vec![]));
}
