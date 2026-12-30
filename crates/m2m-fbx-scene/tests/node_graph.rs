use m2m_fbx_scene::node_graph::{
    project_known_graph, GraphAdmission, GraphError, GraphProjection, KnownGraphFixture, ModelKind,
};
use m2m_fbx_scene::{inspect, inspect_known_bind_fixture, IssueKind};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_fbx as fbx;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{
    self as raw, Property, Scalar, SourceId,
};
use std::collections::{BTreeMap, BTreeSet};

const FIXTURES: [KnownGraphFixture; 4] = [
    KnownGraphFixture::Transformed,
    KnownGraphFixture::Instanced,
    KnownGraphFixture::Bind,
    KnownGraphFixture::Animated,
];

fn hex(v: &[u8]) -> String {
    if v.is_empty() {
        return "-".into();
    }
    v.iter().map(|b| format!("{b:02x}")).collect()
}
fn value(v: &Scalar) -> String {
    let (tag, bytes) = match v {
        Scalar::I32(v) => ('I', v.to_le_bytes().to_vec()),
        Scalar::I64(v) => ('L', v.to_le_bytes().to_vec()),
        Scalar::F32(v) => ('F', v.to_le_bytes().to_vec()),
        Scalar::F64(v) => ('D', v.to_le_bytes().to_vec()),
    };
    format!("{tag}:{}", hex(&bytes))
}
fn property(p: &Property) -> String {
    format!(
        "{} {} {} {}",
        hex(&p.name),
        p.record_offset,
        p.descriptors
            .iter()
            .map(|d| hex(d))
            .collect::<Vec<_>>()
            .join(" "),
        p.values.iter().map(value).collect::<Vec<_>>().join(" ")
    )
}
fn oracle_lines(g: &GraphProjection) -> Vec<String> {
    let mut rows = vec![format!(
        "F {} {} {} {}",
        g.fixture().name(),
        hex(g.source_sha256()),
        g.nodes().len(),
        g.meshes().len()
    )];
    for id in g.authored_model_order() {
        let n = g.nodes().iter().find(|n| n.source == *id).unwrap();
        rows.push(format!(
            "N {} {} {} {} {} {}",
            id.0,
            n.authored_parent.0,
            n.source_record_offset,
            n.parent_edge_offset,
            hex(&n.raw_label),
            hex(&n.raw_subtype)
        ));
        for p in &n.authored_properties {
            rows.push(format!("P {} {}", id.0, property(p)));
        }
    }
    for m in g.meshes() {
        rows.push(format!(
            "M {} {} {} {}",
            m.source.0,
            m.source_record_offset,
            hex(&m.raw_label),
            m.instances
                .iter()
                .map(|a| format!("{}:{}", a.source_node.0, a.source_edge_offset))
                .collect::<Vec<_>>()
                .join(" ")
        ));
    }
    for p in &g.source_profile().authored_settings {
        rows.push(format!("S {}", property(p)));
    }
    rows
}
fn pinned(f: KnownGraphFixture) -> GraphProjection {
    let out = project_known_graph(f, f.bytes()).expect("exact graph candidate");
    assert_eq!(out.admission(), GraphAdmission::ExactKnownGraphOnly);
    assert!(!out.full_scene_supported());
    assert_eq!(out.source_version(), 7400);
    out
}

#[test]
fn independent_raw_binary_graph_oracle_is_exact_for_all_four_fixtures() {
    let actual = FIXTURES
        .into_iter()
        .flat_map(|f| oracle_lines(&pinned(f)))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert_eq!(actual, include_str!("fixtures/source-graph-oracle.tsv"));
}
#[test]
fn exact_gate_and_existing_whole_scene_refusal_are_preserved() {
    for fixture in FIXTURES {
        let mut changed = fixture.bytes().to_vec();
        let last = changed.len() - 1;
        changed[last] ^= 1;
        assert!(matches!(
            project_known_graph(fixture, &changed),
            Err(GraphError::UnapprovedBytes)
        ));
        assert!(matches!(
            project_known_graph(fixture, &[]),
            Err(GraphError::UnapprovedBytes)
        ));
        let wrong = if fixture == KnownGraphFixture::Bind {
            KnownGraphFixture::Animated
        } else {
            KnownGraphFixture::Bind
        };
        assert!(matches!(
            project_known_graph(fixture, wrong.bytes()),
            Err(GraphError::UnapprovedBytes)
        ));
    }
    let old = inspect_known_bind_fixture(KnownGraphFixture::Bind.bytes()).unwrap();
    assert!(!old.full_scene_supported());
    for kind in [
        IssueKind::MissingCompleteNodeGraph,
        IssueKind::MissingMeshAttachmentIdentity,
        IssueKind::MissingClusterTargetIdentity,
        IssueKind::MissingClusterBlendSemantics,
    ] {
        assert!(old.issues.iter().any(|i| i.kind == kind));
    }
    let ordinary = fbx::load(KnownGraphFixture::Animated.bytes()).unwrap();
    assert!(!inspect(&ordinary).full_scene_supported());
}

#[test]
fn source_roots_and_exact_effective_direct_hierarchy_include_skinned_and_animated_nodes() {
    for (fixture, roots, limbs) in [
        (KnownGraphFixture::Transformed, vec![596316756], vec![]),
        (
            KnownGraphFixture::Instanced,
            vec![720813097, 239805124],
            vec![],
        ),
        (
            KnownGraphFixture::Bind,
            vec![140909645, 437821014],
            vec![(454296414, 437821014), (211297845, 454296414)],
        ),
        (
            KnownGraphFixture::Animated,
            vec![842179095, 534640731],
            vec![(280898689, 534640731), (423223171, 280898689)],
        ),
    ] {
        let p = pinned(fixture);
        let roots = roots.into_iter().map(SourceId).collect::<Vec<_>>();
        assert_eq!(p.authored_roots(), roots);
        assert_eq!(
            p.effective_roots().iter().copied().collect::<BTreeSet<_>>(),
            roots.iter().copied().collect()
        );
        let by_id = p
            .nodes()
            .iter()
            .map(|n| (n.source, n))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(p.nodes().len(), roots.len() + limbs.len());
        for (child, parent) in limbs {
            let n = by_id[&SourceId(child)];
            assert_eq!(n.kind, ModelKind::Limb);
            assert_eq!(n.authored_parent, SourceId(parent));
            assert_eq!(n.effective_parent, Some(SourceId(parent)));
            let parent = by_id[&SourceId(parent)];
            assert_eq!(n.effective_parent_index, parent.effective_index);
            assert!(
                parent.authored_children.contains(&n.source)
                    && parent.effective_children.contains(&n.source)
            );
            assert!(
                parent
                    .effective_world
                    .compose(n.effective_local)
                    .max_abs_difference(n.effective_world)
                    < 1e-6
            );
        }
        // Actual converter matrix values are retained exactly, not derived
        // from bind pose or inferred absent raw TRS.
        let raw = raw::acquire(fixture.bytes()).unwrap();
        for n in p.nodes() {
            let actual = &raw.scene.nodes()[n.effective_index];
            assert_eq!(n.effective_local, Affine64(actual.node_to_parent().0));
            assert_eq!(n.effective_world, Affine64(actual.node_to_world().0));
            assert_eq!(n.geometry_to_node, Affine64(actual.geometry_to_node().0));
            assert_eq!(n.geometry_world, Affine64(actual.geometry_to_world().0));
            assert!(
                n.effective_world
                    .compose(n.geometry_to_node)
                    .max_abs_difference(n.geometry_world)
                    < 1e-6
            );
        }
    }
}
fn blender(v: [f64; 3]) -> [f64; 3] {
    [v[0], -v[2], v[1]]
}
fn quantize(p: [f64; 3]) -> [i64; 3] {
    p.map(|v| (v * 1e4).round() as i64)
}
fn blender_static_points() -> BTreeMap<(String, String), BTreeSet<[i64; 3]>> {
    let mut result = BTreeMap::new();
    let mut lines = include_str!("fixtures/static-world-corners.txt").lines();
    while let Some(header) = lines.next() {
        let fields = header.split_whitespace().collect::<Vec<_>>();
        let count = fields[4]
            .split(',')
            .map(|x| x.parse::<usize>().unwrap())
            .sum::<usize>();
        let mut points = BTreeSet::new();
        for _ in 0..count {
            let row = lines
                .next()
                .unwrap()
                .split_whitespace()
                .take(3)
                .map(|x| x.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            points.insert(quantize(row.try_into().unwrap()));
        }
        result.insert((fields[0].to_owned(), fields[1].to_owned()), points);
    }
    result
}
#[test]
fn exact_graph_attachments_match_independent_blender_world_geometry_for_transformed_and_instances()
{
    let oracle = blender_static_points();
    for fixture in [KnownGraphFixture::Transformed, KnownGraphFixture::Instanced] {
        let p = pinned(fixture);
        let source = raw::acquire(fixture.bytes()).unwrap();
        let m = &p.meshes()[0];
        let expected = if fixture == KnownGraphFixture::Instanced {
            vec![720813097, 239805124]
        } else {
            vec![596316756]
        };
        assert_eq!(
            m.instances
                .iter()
                .map(|a| a.source_node.0)
                .collect::<Vec<_>>(),
            expected
        );
        let positions = source.scene.meshes()[m.effective_index]
            .positions()
            .values();
        for a in &m.instances {
            let n = p
                .nodes()
                .iter()
                .find(|n| n.source == a.source_node)
                .unwrap();
            assert_eq!(n.mesh, Some(m.source));
            assert_eq!(a.geometry_to_node, n.geometry_to_node);
            let actual = positions
                .iter()
                .map(|&v| quantize(blender(a.geometry_world.transform_point(v))))
                .collect::<BTreeSet<_>>();
            assert_eq!(
                actual,
                oracle[&(fixture.name().to_owned(), n.effective_name.clone())]
            );
        }
    }
}
#[test]
fn bind_fixture_scene_node_and_bone_world_origins_agree_with_separate_blender_bind_oracle() {
    let p = pinned(KnownGraphFixture::Bind);
    // Independent Blender authored/imported source oracle:
    // independent-bind-oracle.py and existing bind_audit.rs / projection.rs.
    // These are world origins only, not a skin/associate evaluation or a
    // proof that bind and scene-node matrices are interchangeable.
    let world: BTreeMap<_, _> = p
        .nodes()
        .iter()
        .map(|n| {
            (
                n.source.0,
                quantize(blender(n.effective_world.0[9..].try_into().unwrap())),
            )
        })
        .collect();
    assert_eq!(world[&140909645], quantize([3., 3., 1.]));
    assert_eq!(world[&437821014], quantize([3., 2., 1.]));
    assert_eq!(world[&454296414], quantize([3., 2., 1.]));
    assert_eq!(world[&211297845], quantize([3., 3., 1.]));
    assert_eq!(p.meshes()[0].source, SourceId(374986469));
    assert_eq!(p.meshes()[0].instances[0].source_node, SourceId(140909645));
}
