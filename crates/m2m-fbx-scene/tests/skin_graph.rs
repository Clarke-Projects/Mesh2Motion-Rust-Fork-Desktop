use m2m_fbx_scene::node_graph::{GraphError, KnownGraphFixture, ModelKind};
use m2m_fbx_scene::skin_graph::project_known_skin_graph;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::SourceId;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn raw_binary_oracle_exact_skin_cluster_target_edges_and_matrix_bytes() {
    let mut rows = Vec::new();
    for fixture in [
        KnownGraphFixture::Transformed,
        KnownGraphFixture::Instanced,
        KnownGraphFixture::Bind,
        KnownGraphFixture::Animated,
    ] {
        let p = project_known_skin_graph(fixture, fixture.bytes()).expect("exact known skin graph");
        assert!(!p.full_scene_supported());
        assert!(!p.blend_semantics_supported());
        rows.push(format!("F {} {}", fixture.name(), p.skins().len()));
        for s in p.skins() {
            assert!(s.authored_skin_types.is_empty());
            let mesh = p
                .graph()
                .meshes()
                .iter()
                .find(|m| m.source == s.geometry_source)
                .unwrap();
            assert_eq!(mesh.effective_index, s.geometry_effective_index);
            assert_eq!(mesh.instances.len(), 1);
            rows.push(format!(
                "S {} {} {} {} {}",
                s.source.0,
                s.source_record_offset,
                hex(&s.raw_label),
                s.geometry_source.0,
                s.geometry_edge_offset
            ));
            for c in &s.clusters {
                assert!(c.authored_link_modes.is_empty());
                let n = p
                    .graph()
                    .nodes()
                    .iter()
                    .find(|n| n.source == c.target_source)
                    .unwrap();
                assert_eq!(n.kind, ModelKind::Limb);
                assert_eq!(n.effective_index, c.target_effective_index);
                rows.push(format!(
                    "C {} {} {} {} {} {}",
                    c.source.0,
                    c.source_record_offset,
                    hex(&c.raw_label),
                    c.skin_edge_offset,
                    c.target_source.0,
                    c.target_edge_offset
                ));
                for m in &c.authored_matrices {
                    let bytes = m
                        .f64_bits
                        .iter()
                        .flat_map(|b| b.to_le_bytes())
                        .collect::<Vec<_>>();
                    rows.push(format!(
                        "M {} {} {} {}",
                        c.source.0,
                        std::str::from_utf8(&m.name).unwrap(),
                        m.record_offset,
                        hex(&bytes)
                    ));
                }
            }
        }
    }
    assert_eq!(
        rows.join("\n") + "\n",
        include_str!("fixtures/source-skin-oracle.tsv")
    );
}

#[test]
fn raw_model_ids_join_actual_bind_matrix_origins_to_independent_blender_fixture() {
    let fixture = KnownGraphFixture::Bind;
    let p = project_known_skin_graph(fixture, fixture.bytes()).unwrap();
    let [skin] = p.skins() else {
        panic!("exactly one skin")
    };
    assert_eq!(skin.source, SourceId(219070635));
    assert_eq!(skin.geometry_source, SourceId(374986469));
    let expected = [
        (SourceId(979982577), SourceId(454296414), [3., 2., 1.]),
        (SourceId(434915850), SourceId(211297845), [3., 3., 1.]),
    ];
    assert_eq!(skin.clusters.len(), expected.len());
    for (c, (cid, target, blender)) in skin.clusters.iter().zip(expected) {
        assert_eq!((c.source, c.target_source), (cid, target));
        let m = c.codec_bind_to_world.0;
        let observed = [m[9], -m[11], m[10]];
        assert!(observed
            .iter()
            .zip(blender)
            .all(|(a, b)| (a - b).abs() < 1e-4));
    }
}

#[test]
fn modified_or_wrong_fixture_bytes_never_reach_skin_acquisition() {
    let f = KnownGraphFixture::Bind;
    let mut changed = f.bytes().to_vec();
    changed[0] ^= 1;
    for bytes in [
        &changed[..],
        KnownGraphFixture::Animated.bytes(),
        &f.bytes()[..f.bytes().len() - 1],
    ] {
        assert!(matches!(
            project_known_skin_graph(f, bytes),
            Err(GraphError::UnapprovedBytes)
        ));
    }
}
