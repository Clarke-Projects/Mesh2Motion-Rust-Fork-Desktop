use m2m_fbx_scene::{inspect, inspect_known_bind_fixture, IssueKind, KnownBindError};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::collections::BTreeMap;

const FIXTURE: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");

fn blender_space(p: [f64; 3]) -> [f64; 3] {
    // This fixture was authored by independent-bind-oracle.py in Blender and
    // exported axis_forward=-Z, axis_up=Y, UnitScaleFactor=100. This mapping
    // pertains ONLY to this known fixture, not a generic FBX convention.
    [p[0], -p[2], p[1]]
}
fn sorted_points(points: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
    let mut result: Vec<_> = points.into_iter().map(blender_space).collect();
    result.sort_by(|a, b| {
        a[0].total_cmp(&b[0])
            .then(a[1].total_cmp(&b[1]))
            .then(a[2].total_cmp(&b[2]))
    });
    result
}
fn close_unordered(mut actual: Vec<[f64; 3]>, mut expected: Vec<[f64; 3]>) {
    assert_eq!(actual.len(), expected.len());
    // Stable sort and rounding cope with tiny source numeric perturbations at tied axes.
    for p in &mut actual {
        for v in p {
            *v = (*v * 1e4).round() / 1e4;
        }
    }
    for p in &mut expected {
        for v in p {
            *v = (*v * 1e4).round() / 1e4;
        }
    }
    let cmp = |a: &[f64; 3], b: &[f64; 3]| {
        a[0].total_cmp(&b[0])
            .then(a[1].total_cmp(&b[1]))
            .then(a[2].total_cmp(&b[2]))
    };
    actual.sort_by(cmp);
    expected.sort_by(cmp);
    for (a, b) in actual.iter().zip(expected) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-4, "{a:?} != {b:?}");
        }
    }
}

#[test]
fn actual_bind_fixture_has_weighted_diagnostic_but_no_full_scene() {
    let audit = inspect_known_bind_fixture(FIXTURE).expect("pinned source fixture load");
    assert!(!audit.full_scene_supported());
    assert!(audit
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::MissingMeshAttachmentIdentity));
    assert!(audit
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::MissingClusterTargetIdentity));
    assert!(audit
        .issues
        .iter()
        .any(|i| i.kind == IssueKind::MissingClusterBlendSemantics));
    assert_eq!(audit.mesh_bind_diagnostics.len(), 1, "{:?}", audit.issues);
    let d = &audit.mesh_bind_diagnostics[0];
    assert!(d.cluster_max_difference < 1e-6);
    assert!(d.rest_weighted_max_difference < 1e-6);
    let by_name = |name| {
        audit
            .bones
            .iter()
            .find(|b| b.raw_name == name)
            .expect("exact source bone")
    };
    let root = by_name("Root");
    let child = by_name("Child");
    assert_eq!(child.parent_node, Some(root.source_node));
    let arm = audit
        .ancestors
        .iter()
        .find(|a| a.raw_name == "TwoBoneRig")
        .expect("source armature ancestor");
    assert_eq!(root.parent_node, Some(arm.source_node));
    let root_world = root.bind_world.expect("root bind");
    let child_world = child.bind_world.expect("child bind");
    close_unordered(
        vec![
            blender_space(root_world.0[9..].try_into().unwrap()),
            blender_space(child_world.0[9..].try_into().unwrap()),
        ],
        vec![[3., 2., 1.], [3., 3., 1.]],
    );
    let mut worlds = BTreeMap::from([
        (root.source_node, root_world),
        (child.source_node, child_world),
    ]);
    let rest = d.weighted_points(&worlds).expect("rest diagnostic");
    close_unordered(
        sorted_points(rest),
        vec![[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]],
    );
    // Independent Blender oracle rotates the child around its local +Z by 90°;
    // here the fixture's known world +Z becomes source +Y. Supply this known
    // external pose, don't infer the editor's animation from bind data.
    let pivot: [f64; 3] = child_world.0[9..].try_into().unwrap();
    let rotation = Affine64([0., 0., -1., 0., 1., 0., 1., 0., 0., 0., 0., 0.]);
    let around_pivot = Affine64::translation(pivot)
        .compose(rotation)
        .compose(Affine64::translation(pivot.map(|v| -v)));
    worlds.insert(child.source_node, around_pivot.compose(child_world));
    let posed = d
        .weighted_points(&worlds)
        .expect("supplied pose diagnostic");
    close_unordered(
        sorted_points(posed),
        vec![[2., 3., 1.], [3., 3., 1.], [3., 4., 1.]],
    );
    worlds.remove(&child.source_node);
    assert_eq!(
        d.weighted_points(&worlds),
        Err(IssueKind::UnresolvedCluster)
    );
}

const MUTATED: &[u8] = include_bytes!(
    "../../fbx-loader/tests/fixtures/fixture-associate-matrix-mutated.fbx"
);
const ABSENT: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-associate-absent.fbx");

#[test]
fn generic_dto_never_qualifies_associate_semantics_and_exact_gate_refuses_other_bytes() {
    let source = fbx::load(FIXTURE).expect("original");
    let changed = fbx::load(MUTATED).expect("mutated authored associate source");
    let absent = fbx::load(ABSENT).expect("absent authored associate source");
    let clusters = |s: &fbx::Scene| {
        s.meshes[0]
            .skin
            .as_ref()
            .unwrap()
            .clusters
            .iter()
            .map(|c| c.transform_associate_model.as_ref().map(|m| m.values))
            .collect::<Vec<_>>()
    };
    assert_ne!(clusters(&source), clusters(&changed));
    assert!(clusters(&source).iter().all(Option::is_some));
    assert!(clusters(&absent).iter().all(Option::is_none));
    // Exact independently demonstrated defect: projected geometry/bind
    // matrices remain identical while Blender source world points differ.
    for (a, b) in source.meshes[0]
        .skin
        .as_ref()
        .unwrap()
        .clusters
        .iter()
        .zip(&changed.meshes[0].skin.as_ref().unwrap().clusters)
    {
        assert_eq!(a.geometry_to_bone, b.geometry_to_bone);
        assert_eq!(a.bind_to_world, b.bind_to_world);
    }
    for dto in [&source, &changed, &absent] {
        let r = inspect(dto);
        assert!(!r.full_scene_supported());
        assert!(r.mesh_bind_diagnostics.is_empty());
        assert!(r
            .issues
            .iter()
            .any(|i| i.kind == IssueKind::UnqualifiedAssociateSemantics));
    }
    for bytes in [MUTATED, ABSENT, &FIXTURE[..FIXTURE.len() - 1]] {
        assert!(matches!(
            inspect_known_bind_fixture(bytes),
            Err(KnownBindError::UnapprovedSource)
        ));
    }
}
