use m2m_fbx_scene::node_graph::{GraphError, KnownGraphFixture};
use m2m_fbx_scene::skin_weights::project_known_weights;
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::SourceId;
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
#[test]
fn exact_raw_control_points_polygon_and_sparse_weights_from_independent_binary_oracle() {
    let mut rows = Vec::new();
    for f in [
        KnownGraphFixture::Transformed,
        KnownGraphFixture::Instanced,
        KnownGraphFixture::Bind,
        KnownGraphFixture::Animated,
    ] {
        let p = project_known_weights(f, f.bytes()).unwrap();
        assert!(!p.full_scene_supported() && !p.blend_semantics_supported());
        rows.push(format!("F {} {}", f.name(), p.weights().len()));
        for w in p.weights() {
            assert!(w.dq_arrays_absent);
            rows.push(format!("S {} {}", w.skin_source.0, w.geometry_source.0));
            let points = w
                .control_points
                .iter()
                .flat_map(|p| p.source_position_bits)
                .flat_map(u64::to_le_bytes)
                .collect::<Vec<_>>();
            rows.push(format!(
                "A {} Vertices {} {}",
                w.geometry_source.0,
                w.source_position_record_offset,
                hex(&points)
            ));
            let polygon = w
                .source_polygon_indices
                .iter()
                .copied()
                .flat_map(i32::to_le_bytes)
                .collect::<Vec<_>>();
            rows.push(format!(
                "A {} PolygonVertexIndex {} {}",
                w.geometry_source.0,
                w.source_polygon_record_offset,
                hex(&polygon)
            ));
            assert_eq!(w.codec_corner_to_control_point, [0, 1, 2]);
            assert_eq!(w.codec_max_influences, 2);
            for c in &w.sparse_weights {
                let indices = c
                    .source_control_points
                    .iter()
                    .copied()
                    .flat_map(u32::to_le_bytes)
                    .collect::<Vec<_>>();
                let weights = c
                    .source_weight_bits
                    .iter()
                    .copied()
                    .flat_map(u64::to_le_bytes)
                    .collect::<Vec<_>>();
                rows.push(format!(
                    "A {} Indexes {} {}",
                    c.cluster_source.0,
                    c.source_index_record_offset,
                    hex(&indices)
                ));
                rows.push(format!(
                    "A {} Weights {} {}",
                    c.cluster_source.0,
                    c.source_weight_record_offset,
                    hex(&weights)
                ));
            }
        }
    }
    assert_eq!(
        rows.join("\n") + "\n",
        include_str!("fixtures/source-weight-oracle.tsv")
    );
}
#[test]
fn actual_mapped_source_id_rows_match_independent_blender_bind_and_pose_control() {
    let f = KnownGraphFixture::Bind;
    let p = project_known_weights(f, f.bytes()).unwrap();
    let w = &p.weights()[0];
    let geometry = p
        .skin_graph()
        .graph()
        .meshes()
        .iter()
        .find(|m| m.source == w.geometry_source)
        .unwrap();
    let world = geometry.instances[0].geometry_world;
    let rest = [[3., 3., 1.], [3., 4., 1.], [4., 4., 1.]];
    let posed = [[3., 3., 1.], [2., 3., 1.], [3., 4., 1.]];
    let expected_targets = [
        vec![(SourceId(454296414), 1.)],
        vec![(SourceId(211297845), 1.)],
        vec![(SourceId(454296414), 0.5), (SourceId(211297845), 0.5)],
    ];
    let expected_spans = [0, 1, 2];
    let close = |a: [f64; 3], b: [f64; 3]| {
        assert!(
            a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4),
            "{a:?} vs {b:?}"
        )
    };
    for (i, row) in w.control_points.iter().enumerate() {
        assert_eq!(row.source_control_point, i);
        assert_eq!(row.effective_weight_begin, expected_spans[i]);
        assert_eq!(
            row.influences
                .iter()
                .map(|w| (w.target_source, f64::from_bits(w.weight_bits)))
                .collect::<Vec<_>>(),
            expected_targets[i]
        );
        let [x, y, z] = world.transform_point(row.codec_effective_position);
        let point = [x, -z, y]; // independent known fixture basis, already qualified
        close(point, rest[i]);
        // Only this independent Blender test's externally supplied child
        // +90-degree pose around actual [3,3,1]; no general skin evaluation API.
        let mut result = [0.; 3];
        for influence in &row.influences {
            let v = match influence.target_source {
                SourceId(454296414) => point,
                SourceId(211297845) => [3. - (point[1] - 3.), 3. + (point[0] - 3.), point[2]],
                _ => panic!("unrecognized exact limb"),
            };
            for k in 0..3 {
                result[k] += v[k] * f64::from_bits(influence.weight_bits);
            }
        }
        close(result, posed[i]);
    }
}
#[test]
fn changed_and_wrong_source_refuse() {
    let f = KnownGraphFixture::Animated;
    assert!(matches!(
        project_known_weights(f, KnownGraphFixture::Bind.bytes()),
        Err(GraphError::UnapprovedBytes)
    ));
    assert!(matches!(
        project_known_weights(f, &f.bytes()[..f.bytes().len() - 1]),
        Err(GraphError::UnapprovedBytes)
    ));
}
