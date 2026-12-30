use m2m_deform_physics::step::{Dispatch, PlanError, StepPlan};
use std::path::Path;
fn plan(s: &str) -> StepPlan {
    let a = s
        .split_whitespace()
        .map(|s| s.parse::<u32>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(a.len(), 12);
    StepPlan {
        verts: a[0],
        faces: a[1],
        hinges: a[2],
        edges: a[3],
        tets: a[4],
        clusters: a[5],
        supers: a[6],
        substeps: a[7],
        iterations: a[8],
        broadphase_every: a[9],
        buckets: a[10],
        enable_ee: a[11] != 0,
    }
}
fn text(p: StepPlan) -> String {
    let mut s = String::new();
    for row in p.encode().unwrap() {
        s.push_str(&match row {
            Dispatch::Direct(name, n) => format!("{name} D {n}\n"),
            Dispatch::PairIndirect(name, off) => format!("{name} P {off}\n"),
            Dispatch::RebuildIndirect(name, off) => format!("{name} R {off}\n"),
            Dispatch::Hook(name) => format!("hook H {name}\n"),
        });
    }
    s
}
#[test]
fn all_qualified_source_scene_dispatches_exactly_match_upstream() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo/dispatch");
    let mut count = 0;
    for id in [
        "cloth_hang",
        "cloth_sphere",
        "jelly_tet",
        "cloth_capsule",
        "cloth_pin_drag",
        "cloth_two_layer",
        "rod-v2",
    ] {
        let p = plan(&std::fs::read_to_string(root.join(format!("{id}.plan"))).unwrap());
        let expected = std::fs::read_to_string(root.join(format!("{id}.steps"))).unwrap();
        let actual = text(p);
        assert_eq!(actual, expected, "{id}");
        count += actual.lines().count();
    }
    assert_eq!(count, 3291);
}
#[test]
fn malformed_plans_are_refused_instead_of_dividing_or_dispatching_unbounded() {
    let p = StepPlan {
        verts: 17,
        faces: 0,
        hinges: 0,
        edges: 16,
        tets: 0,
        clusters: 2,
        supers: 0,
        substeps: 1,
        iterations: 3,
        broadphase_every: 0,
        buckets: 1024,
        enable_ee: false,
    };
    assert!(p.encode().is_ok());
    assert_eq!(
        StepPlan { buckets: 0, ..p }.encode(),
        Err(PlanError::Inventory)
    );
    assert_eq!(
        StepPlan { substeps: 0, ..p }.encode(),
        Err(PlanError::Schedule)
    );
    assert_eq!(
        StepPlan {
            verts: u32::MAX,
            ..p
        }
        .encode(),
        Err(PlanError::Inventory)
    );
}
