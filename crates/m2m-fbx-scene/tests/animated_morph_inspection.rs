use m2m_fbx_scene::{morph_animation::project_morph_track, morph_projection::project_mesh_morphs};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw;
#[test]
fn actual_animated_shape_source_exact_identity_and_geometry() {
    for raw in [
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/static-animated-morph.fbx")
            .as_slice(),
        include_bytes!("../../m2m-fbx-transfer/tests/fixtures/skinned-animated-morph.fbx")
            .as_slice(),
    ] {
        let d = editor_raw::acquire(raw).unwrap();
        let m = &d.scene.meshes()[0];
        let morph = project_mesh_morphs(&d, m, &mut 0, 1).unwrap();
        let track = project_morph_track(&d, 0, 0).unwrap().unwrap();
        assert_eq!(track.interpolation, m2m_scene::Interpolation::Linear);
        assert_eq!(track.keys.len(), 25);
        let source_order = ["BendCorner", "WidenEdge"].map(|name| {
            morph
                .slots
                .iter()
                .position(|v| v.name.as_deref() == Some(name))
                .unwrap()
        });
        for (frame, key) in track.keys.iter().enumerate() {
            let t = frame as f64 / 24.;
            let bend = 0.25 + 0.5 * (1. - (2. * t - 1.).abs());
            let widen = 1. - bend;
            assert!((key.time - t).abs() < 1e-10);
            assert!((key.weights[source_order[0]] - bend).abs() < 1e-6);
            assert!((key.weights[source_order[1]] - widen).abs() < 1e-6);
            let actual = m
                .positions()
                .values()
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    m2m_scene::evaluate_morph_deltas(
                        p,
                        key.weights
                            .iter()
                            .zip(&morph.targets)
                            .map(|(&w, t)| (w, t.position_deltas.as_ref().map(|d| d[i]))),
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>();
            let expected = [
                [0., 0., 0.],
                [1. + 0.125 * widen, 0., 0.],
                [1. + 0.125 * widen, 1., 0.25 * bend],
                [0., 1., 0.125 * bend],
            ];
            assert!(actual.iter().all(|p| expected
                .iter()
                .any(|q| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-6))));
            assert!(expected.iter().all(|p| actual
                .iter()
                .any(|q| p.iter().zip(q).all(|(a, b)| (a - b).abs() < 2e-6))));
        }
    }
}

#[test]
fn actual_geometry_morph_alias_requires_exact_raw_curve_edge() {
    let raw = include_bytes!("../../m2m-fbx-transfer/tests/fixtures/skinned-animated-morph.fbx");
    let mut d = editor_raw::acquire(raw).unwrap();
    let aliases =
        m2m_fbx_scene::morph_animation::redundant_geometry_morph_bindings(&d, 0, 0).unwrap();
    assert_eq!(aliases.len(), 2);
    let track = d
        .tracks
        .iter()
        .find(|t| aliases.contains(&(t.target.0, t.property.clone())))
        .unwrap();
    let source = track.value;
    let property = [b"d|".as_slice(), track.property.as_slice()].concat();
    let index = d
        .evidence
        .edges
        .iter()
        .position(|e| {
            e.to == source && matches!(&e.kind,editor_raw::EdgeKind::Property(p) if p==&property)
        })
        .unwrap();
    d.evidence.edges.remove(index);
    assert!(m2m_fbx_scene::morph_animation::redundant_geometry_morph_bindings(&d, 0, 0).is_err());
}
