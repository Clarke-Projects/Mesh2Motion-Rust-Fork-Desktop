use m2m_fbx_scene::static_editor::*;
use m2m_scene::{MeshId, NodeId, PrimitiveId, RootSetId};
use mesh2motion_rust_fork_desktop_fbx::raw_settings::editor_raw::{self as raw, SourceId};
use std::collections::BTreeMap;

const TRANSFORMED: &[u8] =
    include_bytes!("../../fbx-loader/tests/fixtures/fixture-transformed.fbx");
const INSTANCED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-instanced.fbx");
const SKINNED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-oracle-bind.fbx");
const ANIMATED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-armature-anim.fbx");
const TEXTURED: &[u8] = include_bytes!("../../fbx-loader/tests/fixtures/fixture-textured.fbx");

fn blender(v: [f64; 3]) -> [f64; 3] {
    [v[0], -v[2], v[1]]
}
fn normal_world(world: m2m_scene::Affine64, n: [f64; 3]) -> [f64; 3] {
    let inv = world.inverse().unwrap().0;
    let v: [f64; 3] =
        std::array::from_fn(|i| inv[3 * i] * n[0] + inv[3 * i + 1] * n[1] + inv[3 * i + 2] * n[2]);
    let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    blender(v.map(|x| x / len))
}
fn quantize(v: [f64; 8]) -> [i64; 8] {
    v.map(|x| (x * 1e4).round() as i64)
}
#[derive(Debug)]
struct BlenderObject {
    uv: String,
    materials: usize,
    polygons: Vec<u32>,
    corners: Vec<[i64; 8]>,
}
fn blender_oracle() -> BTreeMap<(String, String), BlenderObject> {
    let mut result = BTreeMap::new();
    let mut lines = include_str!("fixtures/static-world-corners.txt").lines();
    while let Some(header) = lines.next() {
        let fields = header.split_whitespace().collect::<Vec<_>>();
        let polygons = fields[4]
            .split(',')
            .map(|s| s.parse::<u32>().unwrap())
            .collect::<Vec<_>>();
        let n = polygons.iter().sum::<u32>();
        let mut corners = Vec::new();
        for _ in 0..n {
            let values = lines
                .next()
                .unwrap()
                .split_whitespace()
                .map(|s| s.parse::<f64>().unwrap())
                .collect::<Vec<_>>();
            corners.push(quantize(values.try_into().unwrap()));
        }
        corners.sort();
        result.insert(
            (fields[0].to_owned(), fields[1].to_owned()),
            BlenderObject {
                uv: fields[2].to_owned(),
                materials: fields[3].parse().unwrap(),
                polygons,
                corners,
            },
        );
    }
    result
}
fn validate_fixture(filename: &str, bytes: &[u8]) {
    let candidate = import_fixture(bytes).expect("exact source validated scene");
    let valid = candidate.validated();
    let s = valid.scene();
    assert_eq!(s.source.format, "FBX");
    assert_eq!(s.source.version, "7400");
    assert_eq!(s.default_root_set, Some(RootSetId::new(0)));
    let expected_hash = if bytes == TRANSFORMED {
        "6809472ab6aaa314400d12724ed04b84b1589fbc302564e4b75c076dda64f350"
    } else {
        "528bd00a953579e113075a656ed0b59ac60723f8ac657c43f8640dd8adee52d2"
    };
    assert_eq!(
        s.source
            .content_sha256
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
        expected_hash
    );
    assert_eq!(s.source.space.as_ref().unwrap().unit_meters, 1.0);
    assert!(
        s.materials.is_empty()
            && s.textures.is_empty()
            && s.skins.is_empty()
            && s.bindings.is_empty()
            && s.clips.is_empty()
    );
    assert_eq!(s.meshes.len(), 1);
    assert_eq!(s.primitives.len(), 1);
    let p = &s.primitives[0];
    assert_eq!(p.positions.len(), 8);
    assert_eq!(p.corner_to_position.len(), 24);
    assert_eq!(p.triangles.len(), 12);
    assert!(p.material.is_none() && p.corner_tangents.is_none());
    let provenance = &candidate.mesh_provenance()[0];
    assert_eq!(provenance.material, MaterialEvidence::NoAuthoredMaterial);
    assert_eq!(provenance.mesh, MeshId::new(0));
    assert_eq!(provenance.primitive, PrimitiveId::new(0));
    assert!(!provenance.normals_generated);
    assert_eq!(
        provenance.polygon_ranges,
        vec![(0, 4), (4, 4), (8, 4), (12, 4), (16, 4), (20, 4)]
    );
    // Exact triangle-corner and f64 indexed attribute preservation against the
    // canonical checked acquisition (separate comparison only in regression).
    let source = raw::acquire(bytes).unwrap();
    let mesh = &source.scene.meshes()[0];
    assert_eq!(provenance.source, source.meshes[0].source);
    assert_eq!(p.positions, mesh.positions().values());
    assert_eq!(p.corner_to_position, mesh.positions().indices());
    assert_eq!(p.triangles, mesh.triangles().as_chunks::<3>().0);
    assert_eq!(
        provenance.normals.as_ref().unwrap().values,
        mesh.normals().unwrap().values()
    );
    assert_eq!(
        provenance.normals.as_ref().unwrap().corner_indices,
        mesh.normals().unwrap().indices()
    );
    assert_eq!(
        provenance.uvs[0].indexed.values,
        mesh.uv_sets()[0].uv().values()
    );
    assert_eq!(
        provenance.uvs[0].indexed.corner_indices,
        mesh.uv_sets()[0].uv().indices()
    );
    for (i, &corner_index) in provenance
        .normals
        .as_ref()
        .unwrap()
        .corner_indices
        .iter()
        .enumerate()
    {
        assert_eq!(
            p.corner_normals.as_ref().unwrap()[i],
            provenance.normals.as_ref().unwrap().values[corner_index as usize]
        );
    }
    for (i, &corner_index) in provenance.uvs[0].indexed.corner_indices.iter().enumerate() {
        assert_eq!(
            p.uv_sets[0].corners[i],
            provenance.uvs[0].indexed.values[corner_index as usize]
        );
    }
    // Independent Blender import of exact source bytes: compare every
    // world-space polygon corner's position, normal, UV tuple as multiset.
    let oracle = blender_oracle();
    for provenance_node in candidate.node_provenance() {
        let n = &s.nodes[provenance_node.id.index()];
        assert_eq!(
            n.source_id.as_deref(),
            Some(provenance_node.source.0.to_string().as_str())
        );
        assert!(n.parent.is_none());
        assert_eq!(provenance_node.authored_parent, SourceId(0));
        assert_eq!(n.instance.as_ref().unwrap().mesh, MeshId::new(0));
        assert!(n.instance.as_ref().unwrap().binding.is_none());
        let oracle = &oracle[&(filename.to_owned(), n.name.clone())];
        assert_eq!(oracle.uv, p.uv_sets[0].name);
        assert_eq!(oracle.materials, 0);
        assert_eq!(
            oracle.polygons,
            provenance
                .polygon_ranges
                .iter()
                .map(|r| r.1)
                .collect::<Vec<_>>()
        );
        let world = valid.geometry_world(provenance_node.id).unwrap();
        let mut corners = Vec::new();
        for (c, &index) in p.corner_to_position.iter().enumerate() {
            let point = blender(world.transform_point(p.positions[index as usize]));
            let norm = normal_world(world, p.corner_normals.as_ref().unwrap()[c]);
            let uv = p.uv_sets[0].corners[c];
            corners.push(quantize([
                point[0], point[1], point[2], norm[0], norm[1], norm[2], uv[0], uv[1],
            ]));
        }
        corners.sort();
        assert_eq!(
            corners, oracle.corners,
            "actual world corner position/normal/UV multiset differs"
        );
    }
}
#[test]
fn actual_transformed_static_fixture_domain_scene() {
    validate_fixture("fixture-transformed.fbx", TRANSFORMED);
    let c = import_fixture(TRANSFORMED).unwrap();
    assert_eq!(c.node_provenance()[0].source, SourceId(596316756));
    assert_eq!(c.mesh_provenance()[0].source, SourceId(878918880));
}
#[test]
fn actual_shared_mesh_static_fixture_domain_scene() {
    validate_fixture("fixture-instanced.fbx", INSTANCED);
    let c = import_fixture(INSTANCED).unwrap();
    assert_eq!(
        c.node_provenance()
            .iter()
            .map(|n| n.source)
            .collect::<Vec<_>>(),
        [SourceId(720813097), SourceId(239805124)]
    );
    assert_eq!(c.mesh_provenance()[0].source, SourceId(478877939));
    assert_eq!(
        c.mesh_provenance()[0].source_instances,
        [NodeId::new(0), NodeId::new(1)]
    );
    assert_eq!(
        c.validated().scene().roots[0].roots,
        [NodeId::new(0), NodeId::new(1)]
    );
    assert_eq!(
        c.validated().geometry_world(NodeId::new(0)).unwrap().0[9],
        -1.
    );
    assert_eq!(
        c.validated().geometry_world(NodeId::new(1)).unwrap().0[9],
        1.
    );
}
#[test]
fn exact_gate_and_real_unsupported_source_capabilities() {
    let mut changed = TRANSFORMED.to_vec();
    changed[0] ^= 1;
    assert!(matches!(
        import_fixture(&changed),
        Err(ImportError::UnapprovedSource)
    ));
    assert!(matches!(
        import_fixture(&[]),
        Err(ImportError::UnapprovedSource)
    ));
    assert!(
        matches!(import_fixture(SKINNED),Err(ImportError::Unsupported(ref u)) if u.contains(&Unsupported::SkinAndAssociateSemantics))
    );
    assert!(
        matches!(import_fixture(ANIMATED),Err(ImportError::Unsupported(ref u)) if u.contains(&Unsupported::SkinAndAssociateSemantics)&&u.contains(&Unsupported::Animation))
    );
    assert!(
        matches!(import_fixture(TEXTURED),Err(ImportError::Unsupported(ref u)) if u.contains(&Unsupported::MaterialOrTexture))
    );
}
