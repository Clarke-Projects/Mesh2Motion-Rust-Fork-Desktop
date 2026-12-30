use fbx_rs::Matrix;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::*;

const BIND: &[u8] = include_bytes!("fixtures/fixture-oracle-bind.fbx");
const INSTANCED: &[u8] = include_bytes!("fixtures/fixture-instanced.fbx");
const TRANSFORMED: &[u8] = include_bytes!("fixtures/fixture-transformed.fbx");
const ANIMATED: &[u8] = include_bytes!("fixtures/fixture-armature-anim.fbx");

fn source(bytes: &[u8]) -> Diagnostic {
    let p = acquire(bytes).expect("known binary diagnostic");
    assert!(p.blockers.contains(&Blocker::NoEditorAdapter));
    p
}
fn blender(p: [f64; 3]) -> [f64; 3] {
    [p[0], -p[2], p[1]]
}
fn points_equal(mut a: Vec<[f64; 3]>, mut b: Vec<[f64; 3]>) {
    fn round(p: &mut [f64; 3]) {
        for v in p {
            *v = (*v * 1e4).round() / 1e4;
        }
    }
    for p in &mut a {
        round(p);
    }
    for p in &mut b {
        round(p);
    }
    let cmp = |a: &[f64; 3], b: &[f64; 3]| {
        a[0].total_cmp(&b[0])
            .then(a[1].total_cmp(&b[1]))
            .then(a[2].total_cmp(&b[2]))
    };
    a.sort_by(cmp);
    b.sort_by(cmp);
    assert_eq!(a, b);
}
fn weighted(p: &Diagnostic, matrices: &[Matrix]) -> Vec<[f64; 3]> {
    let m = &p.scene.meshes()[0];
    let skin = &p.scene.skin_deformers()[0];
    m.positions()
        .values()
        .iter()
        .zip(&skin.vertices)
        .map(|(&point, range)| {
            let mut result = [0.0; 3];
            let mut sum = 0.;
            for w in &skin.weights[range.weight_begin..range.weight_begin + range.num_weights] {
                let v = matrices[skin.clusters[w.cluster_index]].transform_point(point);
                for (out, x) in result.iter_mut().zip(v) {
                    *out += x * w.weight;
                }
                sum += w.weight;
            }
            assert!((sum - 1.).abs() < 1e-10);
            blender(result)
        })
        .collect()
}
#[test]
fn single_walk_source_id_matrix_and_blender_bind_oracle() {
    let p = source(BIND);
    assert_eq!(p.nodes[1].source, Some(SourceId(140909645)));
    assert_eq!(p.nodes[2].source, Some(SourceId(437821014)));
    assert_eq!(p.nodes[3].source, Some(SourceId(454296414)));
    assert_eq!(p.nodes[4].source, Some(SourceId(211297845)));
    assert_eq!(p.nodes[4].effective_parent, Some(3));
    assert_eq!(p.nodes[4].authored_parent, Some(SourceId(454296414)));
    assert_eq!(p.meshes[0].source, SourceId(374986469));
    assert_eq!(p.meshes[0].instances, [1]);
    assert_eq!(p.clusters[0].source, SourceId(979982577));
    assert_eq!(p.clusters[1].source, SourceId(434915850));
    for (i, c) in p.clusters.iter().enumerate() {
        assert_eq!(c.target, i + 3);
        assert!(c.transform_authored && c.transform_link_authored);
        let o = p
            .evidence
            .objects
            .iter()
            .find(|o| o.id == c.source)
            .unwrap();
        assert_eq!(
            o.matrices
                .iter()
                .map(|m| m.name.as_slice())
                .collect::<Vec<_>>(),
            [
                b"Transform".as_slice(),
                b"TransformLink",
                b"TransformAssociateModel"
            ]
        );
        assert!(o.link_modes.is_empty());
        assert_eq!(
            &o.matrices[1].f64_bits.map(f64::from_bits)[12..15],
            &[3., 1., -2. - i as f64]
        );
        assert!(o.record_offset < o.matrices[0].record_offset);
    }
    assert!(p.blockers.contains(&Blocker::MissingLinkMode));
    assert!(p.blockers.contains(&Blocker::MissingSkinType));
    assert!(p.blockers.contains(&Blocker::AssociateMatrixNotQualified));
    assert_eq!(p.skins[0].clusters, [0, 1]);
    let mats = p
        .scene
        .skin_clusters()
        .iter()
        .map(|c| c.geometry_to_world)
        .collect::<Vec<_>>();
    points_equal(
        weighted(&p, &mats),
        vec![[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]],
    );
}
#[test]
fn actual_mesh_instances_transformed_coordinates_and_animation_stable_targets() {
    let p = source(INSTANCED);
    assert_eq!(p.meshes[0].source, SourceId(478877939));
    assert_eq!(p.meshes[0].instances, [1, 2]);
    assert_eq!(p.nodes[1].source, Some(SourceId(720813097)));
    assert_eq!(p.nodes[2].source, Some(SourceId(239805124)));
    for (i, x) in [(1, -1.), (2, 1.)] {
        let expected = [-0.5, 0.5]
            .into_iter()
            .flat_map(|dx| {
                [-0.5, 0.5]
                    .into_iter()
                    .flat_map(move |y| [-0.5, 0.5].into_iter().map(move |z| [x + dx, y, z]))
            })
            .collect();
        let actual = p.scene.meshes()[0]
            .positions()
            .values()
            .iter()
            .map(|&v| blender(p.scene.nodes()[i].geometry_to_world().transform_point(v)))
            .collect();
        points_equal(actual, expected);
    }
    let p = source(TRANSFORMED);
    assert_eq!(p.meshes[0].source, SourceId(878918880));
    let m = &p.scene.meshes()[0];
    assert_eq!(
        (m.num_vertices(), m.num_corners(), m.triangles().len()),
        (8, 24, 36)
    );
    let actual = m
        .positions()
        .values()
        .iter()
        .map(|&v| blender(p.scene.nodes()[1].geometry_to_world().transform_point(v)))
        .collect();
    points_equal(
        actual,
        vec![
            [1.146534, -0.987411, -0.094926],
            [1.200792, -1.405366, 1.028626],
            [1.674813, -1.541698, -0.32663],
            [1.729072, -1.959654, 0.796922],
            [2.270928, -0.040346, 0.203078],
            [2.325187, -0.458302, 1.32663],
            [2.799208, -0.594634, -0.028626],
            [2.853466, -1.012589, 1.094926],
        ],
    );
    let p = source(ANIMATED);
    assert!(p.tracks.iter().any(|t| t.target == SourceId(423223171)
        && t.target_node == Some(4)
        && t.property == b"Lcl Rotation"));
    let stack = &p.scene.animation_stacks()[0];
    for (u, expected) in [
        (0., vec![[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]]),
        (
            0.5,
            vec![[2.292893, 3.707107, 1.], [3., 3., 1.], [3.5, 4.207107, 1.]],
        ),
        (1., vec![[2., 3., 1.], [3., 3., 1.], [3., 4., 1.]]),
    ] {
        let time = stack.time_begin + u * (stack.time_end - stack.time_begin);
        let ev = p.scene.evaluate(Some(0), time).unwrap();
        points_equal(weighted(&p, &ev.skin_matrices), expected);
    }
}
#[test]
fn negative_capability_and_raw_extent_controls() {
    assert!(matches!(acquire(b"ASCII"), Err(Error::UnsupportedBinary)));
    let p = source(BIND);
    let cluster = p
        .evidence
        .objects
        .iter()
        .find(|o| o.id == SourceId(979982577))
        .unwrap();
    let link = &cluster.matrices[1];
    let r = link.record_offset;
    // 7400 exact fixture, 13-byte header; the visitor must use the property
    // count and declared extent instead of accepting only the first value.
    let mut multi = BIND.to_vec();
    multi[r + 4..r + 8].copy_from_slice(&2u32.to_le_bytes());
    assert!(matches!(acquire(&multi), Err(Error::Raw(_))));
    let mut type_mismatch = BIND.to_vec();
    let tag = r + 13 + b"TransformLink".len();
    assert_eq!(type_mismatch[tag], b'd');
    type_mismatch[tag] = b'f';
    assert!(matches!(acquire(&type_mismatch), Err(Error::Raw(_))));
    let mut missing = BIND.to_vec();
    missing[r + 13..r + 13 + b"TransformLink".len()].copy_from_slice(b"UnknownMatrix");
    // Upstream may supply a bind fallback, but source-only absence is refusal.
    assert!(matches!(
        acquire(&missing),
        Err(Error::Capability("missing authored bind matrix"))
    ));
    let mut malformed = BIND.to_vec();
    malformed[r..r + 4].copy_from_slice(&(r as u32).to_le_bytes());
    assert!(matches!(acquire(&malformed), Err(Error::Raw(_))));
    let sign = p
        .evidence
        .settings
        .iter()
        .find(|s| s.name == b"UpAxisSign")
        .unwrap();
    let mut bad_axis = BIND.to_vec();
    let q = sign.record_offset;
    let length = u32::from_le_bytes(bad_axis[q + 8..q + 12].try_into().unwrap()) as usize;
    let end = q + 13 + usize::from(bad_axis[q + 12]) + length;
    bad_axis[end - 4..end].copy_from_slice(&0i32.to_le_bytes());
    assert!(matches!(
        acquire(&bad_axis),
        Err(Error::Capability(
            "exact source axes/units missing or invalid"
        ))
    ));
}

fn associate_fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(format!("fixture-associate-{name}.fbx")),
    )
    .unwrap()
}

#[test]
fn shared_acquisition_preserves_associate_evidence_without_false_numeric_admission() {
    // All three source variants independently checked in Blender. In
    // particular changed raw values move the world vertices but not the
    // public effective bind palette. Acquisition preserves source evidence
    // and rejects any general editor numeric qualification.
    for (bytes, expected_present) in [
        (BIND.to_vec(), true),
        (associate_fixture("matrix-mutated"), true),
        (associate_fixture("absent"), false),
    ] {
        let p = source(&bytes);
        let legacy = mesh2motion_rust_fork_desktop_fbx::load(&bytes).unwrap();
        assert!(p
            .blockers
            .contains(&Blocker::AssociateSemanticsNotQualified));
        assert_eq!(
            p.blockers.contains(&Blocker::AssociateMatrixNotQualified),
            expected_present
        );
        for c in &p.clusters {
            let raw = p
                .evidence
                .objects
                .iter()
                .find(|o| o.id == c.source)
                .unwrap()
                .matrices
                .iter()
                .find(|m| m.name == b"TransformAssociateModel");
            let legacy = legacy.meshes[0]
                .skin
                .as_ref()
                .unwrap()
                .clusters
                .iter()
                .find(|l| l.source_id == Some(c.source.0))
                .unwrap();
            assert_eq!(
                raw.map(|m| m.f64_bits),
                legacy
                    .transform_associate_model
                    .as_ref()
                    .map(|m| m.values.map(f64::to_bits))
            );
            assert_eq!(raw.is_some(), expected_present);
        }
    }
    for name in [
        "associate-child",
        "duplicate-matrix",
        "explicit-linkmode-additive",
        "explicit-mode-additive",
        "explicit-mode-normalize",
        "extra-model-link",
        "nonfinite-matrix",
        "short-matrix",
    ] {
        let bytes = associate_fixture(name);
        assert!(
            matches!(
                acquire(&bytes),
                Err(Error::Raw(_) | Error::UnsupportedAssociate { .. } | Error::Capability(_))
            ),
            "{name}"
        );
    }
}
