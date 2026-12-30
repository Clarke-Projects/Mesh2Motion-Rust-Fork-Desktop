//! Corpus fixtures (Blender-generated — regenerate with
//! `tools/spikes/r1-fbx/make-corpus.py`): the single golden fixture cannot
//! cover transformed meshes, non-uniform scale, hard normals, UV seams,
//! instanced (shared) geometry, textured materials, non-24fps metadata or
//! `UnitScaleFactor != 1.0` (M2M-035-R1-FIXES blocker 6, corpus expansion).
//!
//! Each fixture must: load, convert, export, re-import with structural,
//! metadata, node-transform and normal/UV stability. The transformed
//! fixture additionally guards the matrix-convention fix (a[16] stores the
//! TRANSPOSE of the column-vector loader matrix) and the general unit
//! restoration formula (×100/UnitScaleFactor — these files declare 100).
//!
//! Object-only animation (mesh node animated without a skeleton) is NOT in
//! the corpus: the exporter refuses it with a typed error by design
//! (retargeting is bone-based; refusal > silent wrong output).

use mesh2motion_rust_fork_desktop_fbx as fbx;
use mesh2motion_rust_fork_desktop_fbx::export::{export, from_loader_scene};
use std::path::PathBuf;

const FIXTURES: [&str; 4] = [
    "fixture-transformed.fbx",
    "fixture-textured.fbx",
    "fixture-armature-anim.fbx",
    "fixture-oracle-bind.fbx",
];

/// Instanced/shared geometry is REFUSED with a typed error (the loader
/// exposes the geometry once; silent instance loss is forbidden —
/// M2M-035-R1-INDEPENDENT-BIND). The fixture stays in the corpus as the
/// regression test for the refusal.
const INSTANCE_FIXTURE: &str = "fixture-instanced.fbx";

fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap_or_else(|e| panic!("fixture {name} unreadable: {e}"))
}

fn max_abs_diff(a: &[f64], b: &[f64]) -> f64 {
    a.iter()
        .zip(b.iter())
        .map(|(x, y)| (x - y).abs())
        .fold(0.0f64, f64::max)
}

#[test]
fn corpus_fixtures_roundtrip_stable() {
    for name in FIXTURES {
        let bytes = fixture_bytes(name);
        let scene = fbx::load(&bytes).unwrap_or_else(|e| panic!("{name}: load: {e}"));
        assert!(
            !scene.meshes.is_empty(),
            "{name}: fixture must contain meshes"
        );
        let es = from_loader_scene(&scene).unwrap_or_else(|e| panic!("{name}: conversion: {e}"));
        let out = export(&es).unwrap_or_else(|e| panic!("{name}: export: {e}"));
        let re = fbx::load(&out).unwrap_or_else(|e| panic!("{name}: re-import: {e}"));

        assert_eq!(re.meshes.len(), scene.meshes.len(), "{name}: mesh count");
        assert_eq!(re.bones.len(), scene.bones.len(), "{name}: bone count");
        assert_eq!(
            re.source_metadata, scene.source_metadata,
            "{name}: GlobalSettings metadata reproduced exactly"
        );
        assert!(
            re.stack_errors.is_empty(),
            "{name}: no stack errors: {:?}",
            re.stack_errors
        );

        for (mo, mr) in scene.meshes.iter().zip(re.meshes.iter()) {
            // Node-transform evidence + stability (de-indexing changes vertex
            // counts, never the node transform).
            assert_eq!(
                mr.node_transform.is_some(),
                mo.node_transform.is_some(),
                "{name}/{}: node-transform evidence",
                mo.name
            );
            if let (Some(a), Some(b)) = (mo.node_transform, mr.node_transform) {
                let md = max_abs_diff(&a, &b);
                assert!(
                    md < 1e-4,
                    "{name}/{}: node transform stable, max_diff={md}",
                    mo.name
                );
            }
            // Corner normals + UVs: parallel per-corner arrays survive
            // (hard normals from shade-flat shading included).
            assert_eq!(
                mr.corner_normals.len(),
                mo.corner_normals.len(),
                "{name}/{}: corner-normal count",
                mo.name
            );
            if !mo.corner_normals.is_empty() {
                let md = mo
                    .corner_normals
                    .iter()
                    .zip(mr.corner_normals.iter())
                    .map(|(x, y)| {
                        (x[0] - y[0])
                            .abs()
                            .max((x[1] - y[1]).abs())
                            .max((x[2] - y[2]).abs()) as f64
                    })
                    .fold(0.0f64, f64::max);
                assert!(
                    md < 1e-4,
                    "{name}/{}: corner normals stable, max_diff={md}",
                    mo.name
                );
            }
            assert_eq!(mr.uvs.len(), mo.uvs.len(), "{name}/{}: UV count", mo.name);
            assert_eq!(mr.uv_name, mo.uv_name, "{name}/{}: UV set name", mo.name);
        }
    }
}

#[test]
fn corpus_instanced_fixture_refused_explicitly() {
    use mesh2motion_rust_fork_desktop_fbx::export::ExportError;
    let bytes = fixture_bytes(INSTANCE_FIXTURE);
    let scene = fbx::load(&bytes).expect("instanced fixture loads");
    // The loader sees the shared geometry once but counts both nodes.
    assert_eq!(scene.meshes.len(), 1, "geometry exposed once");
    assert_eq!(scene.meshes[0].instance_count, 2, "both instances counted");
    // Export refuses with the typed error — never silently drops an instance.
    match from_loader_scene(&scene) {
        Ok(_) => panic!("instanced geometry must be refused, not deduplicated"),
        Err(ExportError::MeshInstanceUnsupported {
            mesh: 0,
            instances: 2,
        }) => {}
        Err(other) => panic!("expected MeshInstanceUnsupported, got {other}"),
    }
}

/// M2M-035-R1-INDEPENDENT-BIND — animated armature under a TRANSLATED
/// armature object: the ancestor must be preserved AND the bone animation
/// curves must stay parent-relative and unchanged (the exporter keeps the
/// source hierarchy, so world(t) = hierarchy · local(t) composes with no
/// curve re-expression).
#[test]
fn corpus_armature_anim_fixture_preserves_ancestor_and_curves() {
    let bytes = fixture_bytes("fixture-armature-anim.fbx");
    let scene = fbx::load(&bytes).expect("load");
    // The armature object is a non-bone ancestor with a non-identity local.
    let arm = scene
        .ancestor_nodes
        .iter()
        .find(|a| a.name == "AnimRig")
        .expect("armature ancestor collected");
    // USF=100 => fbx-rs loader domain == raw file values: local t=(3,1,-2).
    assert!(
        (arm.local[9] - 3.0).abs() < 1e-9
            && (arm.local[10] - 1.0).abs() < 1e-9
            && (arm.local[11] + 2.0).abs() < 1e-9,
        "armature local translation: {:?}",
        &arm.local[9..12]
    );

    let es = from_loader_scene(&scene).expect("conversion");
    let emitted = es
        .ancestors
        .iter()
        .find(|a| a.name == "AnimRig")
        .expect("ancestor emitted as Null");
    // Unit-restored translation (USF=100 => x1).
    assert!(
        (emitted.local[12] - 3.0).abs() < 1e-9
            && (emitted.local[13] - 1.0).abs() < 1e-9
            && (emitted.local[14] + 2.0).abs() < 1e-9,
        "emitted ancestor translation: {:?}",
        &emitted.local[12..15]
    );

    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    assert!(
        re.ancestor_nodes.iter().any(|a| a.name == "AnimRig"),
        "ancestor survives re-import"
    );
    assert_eq!(re.bones.len(), scene.bones.len(), "bone set preserved");

    // Animation curves unchanged: same (node, property) tracks, same times,
    // same values (quaternion sign-aligned; f32 euler slack like the golden
    // animation round-trip test).
    let src_clip = scene.clips.first().expect("source clip");
    let re_clip = re.clips.first().expect("re-imported clip");
    let key = |t: &fbx::Track| (t.normalized_node.clone(), t.property);
    let mut compared = 0;
    let mut max_diff = 0.0f64;
    for rt in &re_clip.tracks {
        let Some(ot) = src_clip.tracks.iter().find(|t| key(t) == key(rt)) else {
            continue;
        };
        assert_eq!(ot.times.len(), rt.times.len(), "key count preserved");
        let dim = rt.property.dim();
        for ki in 0..ot.times.len() {
            let sign = if dim == 4 {
                let dot: f64 = ot.values[ki * dim..ki * dim + dim]
                    .iter()
                    .zip(&rt.values[ki * dim..ki * dim + dim])
                    .map(|(a, b)| a * b)
                    .sum();
                if dot < 0.0 {
                    -1.0
                } else {
                    1.0
                }
            } else {
                1.0
            };
            for (a, b) in ot.values[ki * dim..ki * dim + dim]
                .iter()
                .zip(&rt.values[ki * dim..ki * dim + dim])
            {
                max_diff = max_diff.max((a - sign * b).abs());
            }
        }
        compared += 1;
    }
    assert!(compared >= 1, "animation track compared, got {compared}");
    assert!(
        max_diff < 5e-3,
        "bone curves survive unchanged under the preserved ancestor, max_diff={max_diff}"
    );
}

/// M2M-035-R1-INDEPENDENT-BIND — HAL's independent bind-deformation oracle
/// scene (generated by coordination/reports/M2M-035-r1-fbx/
/// independent-bind-oracle.py `make`): translated armature, translated mesh,
/// mixed weights. The exporter must preserve the armature ancestor, carry
/// the cluster Transform/TransformLink bind-space matrices, and keep the
/// B_bind*G invariant (from_loader_scene refuses otherwise). Blender
/// world-space acceptance (rest and posed points exact) verified
/// out-of-band — see coordination/reports/M2M-035-r1-fbx/R1-FBX-EXPORTER.md.
#[test]
fn oracle_bind_fixture_preserves_armature_and_cluster_bind_space() {
    let bytes = fixture_bytes("fixture-oracle-bind.fbx");
    let scene = fbx::load(&bytes).expect("load");
    let arm = scene
        .ancestor_nodes
        .iter()
        .find(|a| a.name == "TwoBoneRig")
        .expect("armature ancestor collected");
    assert!(
        (arm.local[9] - 3.0).abs() < 1e-9
            && (arm.local[10] - 1.0).abs() < 1e-9
            && (arm.local[11] + 2.0).abs() < 1e-9,
        "armature local: {:?}",
        &arm.local[9..12]
    );

    // Conversion enforces the B_bind*G invariant (golden deviation 2.9e-15,
    // oracle scene exact — a violation would refuse here).
    let es = from_loader_scene(&scene).expect("conversion (invariant holds)");
    let mesh_clusters = &es.meshes[0].clusters;
    assert_eq!(mesh_clusters.len(), 2, "Root + Child clusters");
    for c in mesh_clusters {
        // TransformLink = B_bind: Root's bind world translation (3,1,-2) in
        // the USF=100 raw domain; Child's (3,1,-3). Match by NAME (cluster
        // order is the source's deformer order, not an API guarantee).
        let bone_name = es.bones[c.bone].name.as_str();
        let t = [
            c.transform_link[12],
            c.transform_link[13],
            c.transform_link[14],
        ];
        match bone_name {
            "Root" => assert!(
                (t[0] - 3.0).abs() < 1e-6 && (t[1] - 1.0).abs() < 1e-6 && (t[2] + 2.0).abs() < 1e-6,
                "Root TransformLink: {t:?}"
            ),
            "Child" => assert!(
                (t[0] - 3.0).abs() < 1e-6 && (t[1] - 1.0).abs() < 1e-6 && (t[2] + 3.0).abs() < 1e-6,
                "Child TransformLink: {t:?}"
            ),
            other => panic!("unexpected cluster bone {other}"),
        }
    }

    let out = export(&es).expect("export");
    let re = fbx::load(&out).expect("re-import");
    // Cluster bind-space matrices survive the round-trip (raw domain, USF=100).
    let src_mesh = &scene.meshes[0];
    let re_mesh = &re.meshes[0];
    let src_clusters = src_mesh.skin.as_ref().expect("source skin");
    let re_clusters = re_mesh.skin.as_ref().expect("re-imported skin");
    assert_eq!(src_clusters.clusters.len(), re_clusters.clusters.len());
    for (sc, rc) in src_clusters
        .clusters
        .iter()
        .zip(re_clusters.clusters.iter())
    {
        assert_eq!(sc.normalized_bone_name, rc.normalized_bone_name);
        for k in 0..12 {
            assert!(
                (sc.geometry_to_bone[k] - rc.geometry_to_bone[k]).abs() < 1e-6,
                "geometry_to_bone stable"
            );
            assert!(
                (sc.bind_to_world[k] - rc.bind_to_world[k]).abs() < 1e-6,
                "bind_to_world stable"
            );
        }
    }
    // Bone bind worlds survive (Root (3,1,-2), Child (3,1,-3) raw domain).
    for b in &re.bones {
        let ob = scene.bones.iter().find(|x| x.normalized_name == b.name);
        let Some(ob) = ob else { continue };
        let ow = scene
            .bind_poses
            .iter()
            .find(|p| ob.node_indices.contains(&p.bone_node));
        let rw = re
            .bind_poses
            .iter()
            .find(|p| b.node_indices.contains(&p.bone_node));
        let (Some(ow), Some(rw)) = (ow, rw) else {
            continue;
        };
        for k in 0..12 {
            assert!(
                (ow.to_world[k] - rw.to_world[k]).abs() < 1e-6,
                "bone {} to_world stable",
                b.name
            );
        }
    }
}

#[test]
fn corpus_transformed_fixture_declares_nondefault_units_and_fps() {
    // Guards the corpus itself: the transformed fixture must actually carry
    // the non-24fps + UnitScaleFactor=100 metadata (otherwise the round-trip
    // test above would silently stop covering those paths).
    let scene = fbx::load(&fixture_bytes("fixture-transformed.fbx")).expect("load");
    let md = scene
        .source_metadata
        .as_ref()
        .expect("transformed fixture metadata readable");
    assert_eq!(md.time_mode, 6, "Blender 30 fps scene rate");
    assert!((md.custom_frame_rate - 30.0).abs() < 1e-9);
    assert!(
        (md.unit_scale_factor - 100.0).abs() < 1e-9,
        "Blender exports UnitScaleFactor=100 — exercises the general \
         restoration formula (x100/USF = x1), got {}",
        md.unit_scale_factor
    );
}

/// M2M-035-R1-MATERIAL-INTEGRATION fidelity gate: the textured fixture's
/// material → texture → video graph must survive the Rust export exactly —
/// names, shading model, the map→texture link, the attachment property name
/// and the embedded image bytes (silent texture loss is forbidden; the gate
/// failure HAL found was Texture=1/Video=1 before, 0/0 after). Verified by
/// re-importing the EXPORT bytes — the export must read back with the same
/// graph the source had.
#[test]
fn corpus_textured_material_fidelity() {
    let bytes = fixture_bytes("fixture-textured.fbx");
    let scene = fbx::load(&bytes).expect("load source");
    // Source facts (Blender-written fixture).
    assert_eq!(scene.materials.len(), 1, "source Material=1");
    assert_eq!(scene.textures.len(), 1, "source Texture=1");
    assert_eq!(scene.meshes[0].material_slots, vec![0], "source assignment");
    let src_content = scene.textures[0].content.clone();
    assert!(
        !src_content.is_empty(),
        "fixture must carry embedded image bytes (regenerated with a real \
         PNG backing — generated images export as dangling references)"
    );
    assert!(src_content.starts_with(b"\x89PNG"));

    let out = export(&from_loader_scene(&scene).expect("convert")).expect("export");
    // Re-import the EXPORT bytes: the graph must come back intact.
    let re = fbx::load(&out).expect("re-import export");
    assert_eq!(re.materials.len(), 1, "Material=1 after Rust export");
    assert_eq!(re.textures.len(), 1, "Texture=1 after Rust export");
    assert_eq!(re.meshes[0].material_slots, vec![0], "assignment preserved");
    let m = &re.materials[0];
    assert_eq!(m.name, "fixture_mat", "material name preserved");
    assert_eq!(
        m.shading_model.to_lowercase(),
        "phong",
        "shading model preserved"
    );
    // The diffuse_color map must still link texture 0 and be enabled — this
    // only holds if the OP(texture→material, "DiffuseColor") edge was
    // written correctly (fbx-rs derives map.texture from connections).
    let dc = m
        .maps
        .iter()
        .find(|mp| mp.name == "diffuse_color")
        .expect("diffuse_color map present");
    assert_eq!(dc.texture, Some(0), "map→texture link preserved");
    assert!(dc.texture_enabled, "texture stays enabled");
    // Attachment + embedded bytes verbatim.
    assert_eq!(m.textures.len(), 1, "attachment preserved");
    assert_eq!(m.textures[0].material_prop, "DiffuseColor");
    assert_eq!(m.textures[0].texture, 0);
    assert_eq!(
        re.textures[0].content, src_content,
        "embedded image bytes preserved verbatim"
    );
    assert!(re.textures[0].content.starts_with(b"\x89PNG"));
    // Raw-graph evidence: the OP property name is present in the bytes.
    assert!(
        out.windows(12).any(|w| w == b"DiffuseColor"),
        "OP connection property present in raw bytes"
    );
}

/// M2M-035-R1 material VARIANTS (HAL handoff: "richer multi-texture/
/// alpha/normal/UV variants after the basic gate passes"): one Blender-
/// authored fixture stressing a multi-texture material (diffuse + normal
/// map), an alpha material (transparency factor + opacity texture),
/// per-face assignment across two quads sharing an edge, a UV seam on the
/// shared control points, a transformed object, and three fully embedded
/// images. Export→re-import must preserve the whole graph verbatim.
#[test]
fn corpus_material_variants_fidelity() {
    let bytes = fixture_bytes("fixture-material-variants.fbx");
    let scene = fbx::load(&bytes).expect("load source");
    // Source facts (Blender-written variant fixture).
    assert_eq!(scene.materials.len(), 2, "source Material=2");
    assert_eq!(scene.textures.len(), 3, "source Texture=3");
    assert_eq!(
        scene.meshes[0].material_slots,
        vec![0, 1],
        "two material slots"
    );
    assert_eq!(
        scene.meshes[0].face_material,
        vec![0, 0, 1, 1],
        "per-triangle assignment (two quads -> four triangles)"
    );
    // Multi-texture material: diffuse + normal-map attachments.
    let dn = &scene.materials[0];
    assert_eq!(dn.name, "MatDiffuseNormal");
    let mut props: Vec<&str> = dn
        .textures
        .iter()
        .map(|a| a.material_prop.as_str())
        .collect();
    props.sort();
    assert_eq!(
        props,
        vec!["DiffuseColor", "NormalMap"],
        "diffuse + normal-map attachments"
    );
    // Alpha material: transparency factor 0.5 + opacity texture attachment.
    let alpha = &scene.materials[1];
    assert_eq!(alpha.name, "MatAlpha");
    let tf = alpha
        .maps
        .iter()
        .find(|m| m.name == "transparency_factor")
        .expect("transparency_factor map");
    assert!(
        tf.has_value && (tf.value[0] - 0.5).abs() < 1e-9,
        "transparency factor 0.5"
    );
    assert_eq!(tf.texture, Some(2), "opacity texture link");
    assert_eq!(alpha.textures[0].material_prop, "TransparencyFactor");
    // All three images embedded (Blender COPY+embed; loose PNGs removed).
    for (ti, expected) in [(0usize, 119usize), (1, 96), (2, 126)] {
        assert_eq!(
            scene.textures[ti].content.len(),
            expected,
            "texture {ti} embedded byte count"
        );
        assert!(scene.textures[ti].content.starts_with(b"\x89PNG"));
    }

    let out = export(&from_loader_scene(&scene).expect("convert")).expect("export");
    let re = fbx::load(&out).expect("re-import export");
    assert_eq!(re.materials.len(), 2, "Material=2 after Rust export");
    assert_eq!(re.textures.len(), 3, "Texture=3 after Rust export");
    assert_eq!(re.meshes[0].material_slots, vec![0, 1]);
    assert_eq!(re.meshes[0].face_material, vec![0, 0, 1, 1]);
    // Textures: names, references and embedded bytes verbatim.
    for (ti, src) in scene.textures.iter().enumerate() {
        assert_eq!(re.textures[ti].name, src.name, "texture {ti} name");
        assert_eq!(
            re.textures[ti].filename, src.filename,
            "texture {ti} file ref"
        );
        assert_eq!(
            re.textures[ti].content, src.content,
            "texture {ti} bytes verbatim"
        );
    }
    // Materials: names, shading, attachments (byte-exact props + texture
    // index) and every map→texture link/enabled flag.
    for (mi, src) in scene.materials.iter().enumerate() {
        let m = &re.materials[mi];
        assert_eq!(m.name, src.name, "material {mi} name");
        assert_eq!(
            m.shading_model.to_lowercase(),
            src.shading_model.to_lowercase(),
            "material {mi} shading"
        );
        let src_props: Vec<(&str, usize)> = src
            .textures
            .iter()
            .map(|a| (a.material_prop.as_str(), a.texture))
            .collect();
        let re_props: Vec<(&str, usize)> = m
            .textures
            .iter()
            .map(|a| (a.material_prop.as_str(), a.texture))
            .collect();
        assert_eq!(re_props, src_props, "material {mi} attachments preserved");
        for sm in src.maps.iter().filter(|mp| mp.texture.is_some()) {
            let rm = m
                .maps
                .iter()
                .find(|mp| mp.name == sm.name)
                .unwrap_or_else(|| panic!("map {} present after export", sm.name));
            assert_eq!(rm.texture, sm.texture, "map {} texture link", sm.name);
            assert_eq!(
                rm.texture_enabled, sm.texture_enabled,
                "map {} enabled",
                sm.name
            );
        }
    }
    // Raw-graph evidence: the normal-map + transparency OP properties are
    // present in the exported bytes.
    assert!(
        out.windows(9).any(|w| w == b"NormalMap"),
        "NormalMap in raw bytes"
    );
    assert!(
        out.windows(18).any(|w| w == b"TransparencyFactor"),
        "TransparencyFactor in raw bytes"
    );
}

/// M2M-035-R1 EXTENDED texture scene (HAL gate 20123a2, fixture
/// `fixture-extended-texture-transform-shared.fbx`): two textures with
/// different non-default Mappings sharing ONE Video. The exporter must
/// preserve the raw Mapping values verbatim and keep ONE stable Video
/// identity (the baseline zeroed the Mappings and duplicated the Video —
/// 3/8 at HAL's oracle; now 8/8).
#[test]
fn corpus_extended_texture_transform_shared_fidelity() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-extended-texture-transform-shared.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL extended fixture (committed, SHA-recorded)");
    let scene = fbx::load(&bytes).expect("load source");
    assert_eq!(scene.materials.len(), 2);
    assert_eq!(scene.textures.len(), 2);
    // Source Mapping facts (HAL's table): base_color T=(0.125,-0.25,0)
    // S=(0.5,2,1) R=(0,0,-0.25); specular T=(-0.25,0.125,0) S=(2,0.5,1)
    // R=(0,0,0.125).
    let m0 = scene.textures[0].mapping.as_ref().expect("tex0 mapping");
    assert_eq!(m0.translation, Some([0.125, -0.25, 0.0]));
    assert_eq!(m0.scaling, Some([0.5, 2.0, 1.0]));
    let m1 = scene.textures[1].mapping.as_ref().expect("tex1 mapping");
    assert_eq!(m1.translation, Some([-0.25, 0.125, 0.0]));
    assert_eq!(m1.scaling, Some([2.0, 0.5, 1.0]));
    // One shared Video in the source (raw scan — the fixture collapses the
    // equal declared reference into a single Video).
    let src_scan = fbx::raw_settings::read_video_graph(&bytes);
    assert_eq!(src_scan.videos.len(), 1, "source shares one Video");

    let out = export(&from_loader_scene(&scene).expect("convert")).expect("export");
    // Raw scan of the EXPORT (independent of fbx-rs, which does not expose
    // the Mapping): values verbatim + ONE stable Video identity.
    let out_scan = fbx::raw_settings::read_video_graph(&out);
    assert_eq!(
        out_scan.videos.len(),
        1,
        "shared Video identity preserved (no duplicate)"
    );
    assert_eq!(out_scan.textures.len(), 2);
    for (ti, src) in scene.textures.iter().enumerate() {
        let osm = src.mapping.as_ref().expect("source mapping");
        let ots = &out_scan.textures[ti];
        assert_eq!(
            ots.translation, osm.translation,
            "tex{ti} translation verbatim"
        );
        assert_eq!(ots.rotation, osm.rotation, "tex{ti} rotation verbatim");
        assert_eq!(ots.scaling, osm.scaling, "tex{ti} scaling verbatim");
        assert_eq!(
            ots.uv_set.as_deref(),
            Some(src.uv_set.as_str()),
            "tex{ti} UVSet"
        );
    }
    // fbx-rs re-import: graph + embedded bytes intact.
    let re = fbx::load(&out).expect("re-import");
    assert_eq!(re.materials.len(), 2);
    assert_eq!(re.textures.len(), 2);
    for (ti, src) in scene.textures.iter().enumerate() {
        assert_eq!(
            re.textures[ti].content, src.content,
            "tex{ti} bytes verbatim"
        );
        assert_eq!(re.textures[ti].uv_set, src.uv_set, "tex{ti} uv_set");
    }
    for (mi, src) in scene.materials.iter().enumerate() {
        let m = &re.materials[mi];
        assert_eq!(m.name, src.name);
        let src_props: Vec<(&str, usize)> = src
            .textures
            .iter()
            .map(|a| (a.material_prop.as_str(), a.texture))
            .collect();
        let re_props: Vec<(&str, usize)> = m
            .textures
            .iter()
            .map(|a| (a.material_prop.as_str(), a.texture))
            .collect();
        assert_eq!(re_props, src_props, "material {mi} attachments preserved");
    }
}

/// M2M-035-R1 extended texture scene (HAL gate): ACTUAL LayeredTexture
/// preservation — the composite survives exactly: ordered child layers
/// (underlying texture refs), BlendModes [0, 4] and Alphas [1.0, 0.35]
/// verbatim, the material's OP binding, and the shared Video identity (the
/// interim typed refusal is replaced by real preservation; the baseline
/// silently destroyed the layer graph: 2/8 at HAL's oracle).
#[test]
fn corpus_extended_layered_preserved() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-extended-texture-layered.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL layered fixture");
    let scene = fbx::load(&bytes).expect("load source");
    // Source ground truth: ColorLayer composite over the two file textures.
    let src_layered = scene
        .textures
        .iter()
        .find(|t| t.layered)
        .expect("layered fixture carries a LayeredTexture");
    assert_eq!(src_layered.name, "ColorLayer");
    assert_eq!(src_layered.layered_layers.len(), 2, "two child layers");
    assert_eq!(
        (
            src_layered.layered_layers[0].texture,
            src_layered.layered_layers[0].blend_mode,
            src_layered.layered_layers[0].alpha
        ),
        (0, 0, 1.0),
        "layer 0 = base_color, blend 0, alpha 1.0"
    );
    assert_eq!(
        (
            src_layered.layered_layers[1].texture,
            src_layered.layered_layers[1].blend_mode,
            src_layered.layered_layers[1].alpha
        ),
        (1, 4, 0.35),
        "layer 1 = specular, blend 4, alpha 0.35"
    );
    // A LayeredTexture carries no source video edge of its own.
    assert_eq!(src_layered.video_edge_count, 0);

    let out = export(&from_loader_scene(&scene).expect("convert"))
        .expect("layered export (actual preservation, not refusal)");
    let re = fbx::load(&out).expect("re-import");
    // The composite survives: name, order, texture refs, modes, alphas.
    let re_layered = re
        .textures
        .iter()
        .find(|t| t.layered)
        .expect("LayeredTexture survives re-import");
    assert_eq!(re_layered.name, src_layered.name);
    assert_eq!(
        re_layered.layered_layers.len(),
        src_layered.layered_layers.len(),
        "child layer count"
    );
    for (i, (a, b)) in re_layered
        .layered_layers
        .iter()
        .zip(src_layered.layered_layers.iter())
        .enumerate()
    {
        assert_eq!(a.texture, b.texture, "layer {i} texture ref");
        assert_eq!(a.blend_mode, b.blend_mode, "layer {i} blend mode");
        assert!(
            (a.alpha - b.alpha).abs() < 1e-12,
            "layer {i} alpha verbatim ({} vs {})",
            a.alpha,
            b.alpha
        );
    }
    // File textures + shared Video identity intact (no fabricated Videos).
    let re_files: Vec<_> = re.textures.iter().filter(|t| !t.layered).collect();
    assert_eq!(re_files.len(), 2, "two file textures remain");
    let out_scan = fbx::raw_settings::read_video_graph(&out);
    assert_eq!(out_scan.videos.len(), 1, "one shared Video (no duplicates)");
}

/// M2M-035-R1 extended texture scene (HAL gate): ACTUAL multi-UV support —
/// every UV layer's corner-space values, layer index/ordering and the
/// explicit bound names survive (owner-requested; the interim typed refusal
/// is replaced by real preservation). ColorPanel binds DetailUV, PlainBlue
/// binds PanelUV; all DetailUV corner coords differ from PanelUV.
#[test]
fn corpus_extended_multi_uv_preserved() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-extended-texture-multi-uv.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL multi-uv fixture");
    let scene = fbx::load(&bytes).expect("load source");
    // Source: two UV layers in file order; DetailUV coords differ.
    assert_eq!(scene.meshes[0].uv_sets.len(), 2, "two UV layers");
    assert_eq!(scene.meshes[0].uv_sets[0].name, "PanelUV");
    assert_eq!(scene.meshes[0].uv_sets[1].name, "DetailUV");
    assert_ne!(
        scene.meshes[0].uv_sets[0].uvs, scene.meshes[0].uv_sets[1].uvs,
        "DetailUV corner coords differ from PanelUV"
    );
    // Named bindings: one texture samples DetailUV (the refusal bait).
    assert!(
        scene.textures.iter().any(|t| t.uv_set == "DetailUV"),
        "a texture binds the second UV layer"
    );

    let out = export(&from_loader_scene(&scene).expect("convert"))
        .expect("multi-UV export (actual support, not refusal)");
    let re = fbx::load(&out).expect("re-import");
    // Both layers survive: names, order, per-corner values.
    assert_eq!(re.meshes[0].uv_sets.len(), 2, "both UV layers survive");
    assert_eq!(
        re.meshes[0].uv_sets[0].name, "PanelUV",
        "layer order/name 0"
    );
    assert_eq!(
        re.meshes[0].uv_sets[1].name, "DetailUV",
        "layer order/name 1"
    );
    assert_eq!(
        re.meshes[0].uv_sets[0].uvs, scene.meshes[0].uv_sets[0].uvs,
        "PanelUV corner values verbatim"
    );
    assert_eq!(
        re.meshes[0].uv_sets[1].uvs, scene.meshes[0].uv_sets[1].uvs,
        "DetailUV corner values verbatim"
    );
    // Named bindings preserved.
    for (ti, src) in scene.textures.iter().enumerate() {
        assert_eq!(
            re.textures[ti].uv_set, src.uv_set,
            "tex {ti} UVSet binding preserved"
        );
    }
}

/// HAL identity gate (3cb1596, `fixture-extended-texture-distinct-video-identity.fbx`):
/// two DISTINCT source Video objects with identical name/reference/payload
/// must remain distinct emitted objects — identity is the source object id,
/// never a (name, reference, payload) heuristic (the b52b62f baseline merged
/// them into one Video and mis-declared the Definitions count).
#[test]
fn corpus_extended_distinct_video_identity_preserved() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-extended-texture-distinct-video-identity.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL distinct-video fixture");
    let scene = fbx::load(&bytes).expect("load source");
    assert_eq!(scene.textures.len(), 2);
    // Source: two distinct Video object ids with identical tuples (the
    // adversarial part — same name, same reference, same 623 B payload).
    let src_scan = fbx::raw_settings::read_video_graph(&bytes);
    assert_eq!(
        src_scan.videos.len(),
        2,
        "source has two distinct Video objects"
    );
    assert_ne!(
        src_scan.videos[0].0, src_scan.videos[1].0,
        "distinct source ids"
    );
    let n0 = src_scan.videos[0].1.split('\x00').next().unwrap();
    let n1 = src_scan.videos[1].1.split('\x00').next().unwrap();
    assert_eq!(n0, n1, "identical video names (adversarial)");
    let v0 = scene.textures[0].video_id.expect("tex0 video link");
    let v1 = scene.textures[1].video_id.expect("tex1 video link");
    assert_ne!(v0, v1, "each texture links a distinct source video");
    assert_eq!(scene.textures[0].video_edge_count, 1);
    assert_eq!(scene.textures[1].video_edge_count, 1);

    let out = export(&from_loader_scene(&scene).expect("convert")).expect("export");
    let out_scan = fbx::raw_settings::read_video_graph(&out);
    assert_eq!(
        out_scan.videos.len(),
        2,
        "distinct source Videos stay distinct (no content/name merge)"
    );
    // Partition: each emitted texture has exactly one incoming video edge,
    // and the two edges come from two distinct video identities.
    let mut linked_videos: std::collections::HashSet<i64> = Default::default();
    for t in &out_scan.textures {
        let incoming: Vec<i64> = out_scan
            .oo_edges
            .iter()
            .filter(|(_v, d)| *d == t.id)
            .map(|(v, _)| *v)
            .collect();
        assert_eq!(incoming.len(), 1, "tex {} has exactly one video edge", t.id);
        linked_videos.extend(incoming);
    }
    assert_eq!(
        linked_videos.len(),
        2,
        "two distinct video identities in the partition"
    );
    // Payloads verbatim per texture (byte storage may be shared internally;
    // the graph nodes stay distinct).
    let re = fbx::load(&out).expect("re-import");
    assert_eq!(re.textures.len(), 2);
    assert_eq!(re.textures[0].content, scene.textures[0].content);
    assert_eq!(re.textures[1].content, scene.textures[1].content);
}

/// HAL video-link gate (`fixture-video-shared-alias.fbx`): the Video
/// record's OWN reference metadata is preserved independently from
/// per-Texture aliases — the emitted Video keeps its authored
/// RelativeFilename; the first Texture's distinct alias never overwrites
/// it (the 073a073 baseline did exactly that), and each Texture keeps its
/// own alias.
#[test]
fn corpus_video_shared_alias_metadata_preserved() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-video-shared-alias.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL alias fixture");
    let scene = fbx::load(&bytes).expect("load source");
    // Source: one shared Video whose OWN metadata differs from a Texture alias.
    let src_scan = fbx::raw_settings::read_video_graph(&bytes);
    assert_eq!(src_scan.videos.len(), 1, "one shared Video");
    let vid = src_scan.videos[0].0;
    let meta = src_scan
        .video_meta
        .get(&vid)
        .expect("Video record metadata");
    let authored_rel = meta.relative_filename.clone().expect("Video relative");
    // The adversarial part: a Texture declares a DIFFERENT alias.
    assert!(
        scene
            .textures
            .iter()
            .any(|t| t.relative_filename != authored_rel),
        "a Texture alias differs from the Video's own metadata"
    );

    let out = export(&from_loader_scene(&scene).expect("convert")).expect("alias export");
    let out_scan = fbx::raw_settings::read_video_graph(&out);
    assert_eq!(out_scan.videos.len(), 1, "one Video");
    let out_meta = out_scan
        .video_meta
        .get(&out_scan.videos[0].0)
        .expect("emitted Video record metadata");
    assert_eq!(
        out_meta.relative_filename.as_deref(),
        Some(authored_rel.as_str()),
        "the Video's OWN relative metadata survives"
    );
    for t in &scene.textures {
        if t.relative_filename != authored_rel {
            assert_ne!(
                out_meta.relative_filename.as_deref(),
                Some(t.relative_filename.as_str()),
                "Texture alias {:?} must not overwrite the Video record",
                t.relative_filename
            );
        }
    }
    // Each Texture keeps its OWN alias.
    let re = fbx::load(&out).expect("re-import");
    assert_eq!(re.textures.len(), scene.textures.len());
    for (rt, st) in re.textures.iter().zip(scene.textures.iter()) {
        assert_eq!(
            rt.relative_filename, st.relative_filename,
            "Texture own alias preserved"
        );
    }
}

/// HAL video-link gate (`fixture-video-missing-link.fbx`): a real missing
/// Video OO edge is a typed refusal before emission (no output file).
#[test]
fn corpus_video_missing_link_refused() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-video-missing-link.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL missing-link fixture");
    let scene = fbx::load(&bytes).expect("load source");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(fbx::export::ExportError::TextureVideoLinkMissing { .. }) => {}
        other => panic!("missing video link must be refused, got {other:?}"),
    }
}

/// HAL video-link gate (`fixture-video-ambiguous-link.fbx`): two distinct
/// real Video OO edges naming one texture — ambiguous identity, typed
/// refusal before emission.
#[test]
fn corpus_video_ambiguous_link_refused() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-video-ambiguous-link.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL ambiguous-link fixture");
    let scene = fbx::load(&bytes).expect("load source");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(fbx::export::ExportError::TextureVideoLinkAmbiguous { .. }) => {}
        other => panic!("ambiguous video link must be refused, got {other:?}"),
    }
}

/// HAL video-link gate (`fixture-video-nonvideo-link.fbx`): the incoming OO
/// edge comes from a Material, not a Video — the raw link count filters
/// against actual Video object ids, so the texture has no Video link: typed
/// refusal, never a fabricated Video (the 073a073 baseline emitted one).
#[test]
fn corpus_video_nonvideo_link_refused() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/fixture-video-nonvideo-link.fbx"
    );
    let bytes = std::fs::read(path).expect("HAL nonvideo-link fixture");
    let scene = fbx::load(&bytes).expect("load source");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(fbx::export::ExportError::TextureVideoLinkMissing { .. }) => {}
        other => panic!("non-Video OO link must be refused, got {other:?}"),
    }
}

#[test]
fn exact_texture_sampling_and_named_uv_preserved_or_refused() {
    use fbx::export::ExportError;
    let bytes = fixture_bytes("fixture-texture-sampling.fbx");
    let source = fbx::load(&bytes).expect("authored fixture");
    assert_eq!(source.meshes[0].uv_name, "PanelUV");
    assert_eq!(source.textures[0].uv_set, "PanelUV");
    assert_eq!(source.textures[0].wrap, [1, 0]);
    let mut scene = from_loader_scene(&source).expect("convert");
    let out = export(&scene).expect("valid texture sample");
    let re = fbx::load(&out).expect("roundtrip");
    assert_eq!(re.textures[0].uv_set, "PanelUV");
    assert_eq!(re.textures[0].wrap, [1, 0]);
    assert_eq!(re.textures[0].content, source.textures[0].content);
    scene.textures[0].uv_set = "not-the-exported-layer".into();
    assert!(matches!(
        export(&scene),
        Err(ExportError::TextureUvSetUnsupported { .. })
    ));
    scene.textures[0].uv_set = "PanelUV".into();
    scene.textures[0].wrap = [42, 0];
    assert!(matches!(
        export(&scene),
        Err(ExportError::TextureWrapModeUnsupported { .. })
    ));
}

// ---------------------------------------------------------------------------
// HAL raw-array gate corpus (INDEPENDENT_LAYERED_ARRAY_ORACLE.md, 65d6703):
// the authoritative raw BlendModes/Alphas arrays — bounded exact-extent
// decode BEFORE third-party parsing, semantic validation in the exporter.
// ---------------------------------------------------------------------------

fn r1_fixture(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(path).unwrap_or_else(|e| panic!("fixture {name}: {e}"))
}

/// compressed-valid: both arrays encoding 1 (zlib), exact values [0,4] and
/// [1,.35] — export + re-import must preserve modes/alphas/child order.
#[test]
fn corpus_layer_array_compressed_valid_preserved() {
    let bytes = r1_fixture("fixture-layer-array-compressed-valid.fbx");
    let scene = fbx::load(&bytes).expect("compressed-valid loads");
    let out = export(&from_loader_scene(&scene).expect("convert"))
        .expect("compressed-valid exports (raw gate passes)");
    let re = fbx::load(&out).expect("re-import");
    let layered = re
        .textures
        .iter()
        .find(|t| t.layered)
        .expect("LayeredTexture survives");
    assert_eq!(layered.layered_layers.len(), 2);
    assert_eq!(layered.layered_layers[0].blend_mode, 0);
    assert_eq!(layered.layered_layers[1].blend_mode, 4);
    assert!((layered.layered_layers[0].alpha - 1.0).abs() < 1e-12);
    assert!((layered.layered_layers[1].alpha - 0.35).abs() < 1e-12);
}

/// The 8 structurally malformed compressed fixtures: the PRE-PARSE raw gate
/// refuses them with a typed FbxError::Malformed BEFORE fbx-rs/ufbx ever
/// see the arrays (no unbounded decode, no untrusted-count allocation, no
/// hang/OOM — HAL safety execution gate).
#[test]
fn corpus_layer_array_structural_refusals_pre_parse() {
    for name in [
        "fixture-layer-array-compressed-truncated.fbx",
        "fixture-layer-array-compressed-trailing.fbx",
        "fixture-layer-array-compressed-extra-decoded.fbx",
        "fixture-layer-array-compressed-output-overrun.fbx",
        "fixture-layer-array-compressed-count-overflow.fbx",
        "fixture-layer-array-compressed-count-over-cap.fbx",
        "fixture-layer-array-compressed-length-overrun.fbx",
        "fixture-layer-array-unsupported-encoding.fbx",
    ] {
        let bytes = r1_fixture(name);
        match fbx::load(&bytes) {
            Err(fbx::FbxError::Malformed(detail)) => {
                assert!(
                    detail.contains("LayeredTexture"),
                    "{name}: diagnostic must name the gate: {detail}"
                );
            }
            other => panic!("{name} must be refused pre-parse with typed Malformed, got {other:?}"),
        }
    }
}

/// short/extra-child-count: arrays decode exactly but disagree with the
/// actual child link count — the exporter refuses (typed, no output).
#[test]
fn corpus_layer_array_child_count_refusals() {
    use fbx::export::ExportError;
    for name in [
        "fixture-layer-array-short-child-count.fbx",
        "fixture-layer-array-extra-child-count.fbx",
    ] {
        let bytes = r1_fixture(name);
        let scene = fbx::load(&bytes).expect("structurally valid source loads");
        match export(&from_loader_scene(&scene).expect("convert")) {
            Err(ExportError::LayeredRawArrayMismatch { .. }) => {}
            other => panic!("{name} must be refused with LayeredRawArrayMismatch, got {other:?}"),
        }
    }
}

/// invalid-blend-mode (raw source mode 999): fbx-rs coerces/normalizes it,
/// so the typed layers cannot see the source truth — the RAW gate refuses.
/// This is the case that motivated the authoritative raw arrays.
#[test]
fn corpus_layered_raw_invalid_blend_mode_refused() {
    use fbx::export::ExportError;
    let bytes = r1_fixture("fixture-layered-invalid-blend-mode.fbx");
    let scene = fbx::load(&bytes).expect("structurally valid source loads");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(ExportError::LayeredBlendModeUnsupported { mode, .. }) => {
            assert_eq!(mode, 999, "raw mode 999 must be named exactly");
        }
        Err(ExportError::LayeredTextureMalformed { .. }) => {
            // Acceptable alternative: if the pinned parser preserves 999
            // typed, the typed-range check refuses first — still typed.
        }
        other => panic!("raw blend mode 999 must be refused, got {other:?}"),
    }
}

/// missing-child-uv (raw source): a layered child binds a UV layer the mesh
/// does not author — typed refusal before any output is written.
#[test]
fn corpus_layered_raw_missing_child_uv_refused() {
    use fbx::export::ExportError;
    let bytes = r1_fixture("fixture-layered-missing-child-uv.fbx");
    let scene = fbx::load(&bytes).expect("structurally valid source loads");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(ExportError::TextureUvSetUnsupported { requested, .. }) => {
            assert_eq!(requested, "MissingLayer");
        }
        other => panic!("missing child UV binding must be refused, got {other:?}"),
    }
}

/// nonfinite-alpha (raw source): a raw Alphas component is NaN — typed
/// refusal before any output is written.
#[test]
fn corpus_layered_raw_nonfinite_alpha_refused() {
    use fbx::export::ExportError;
    let bytes = r1_fixture("fixture-layered-nonfinite-alpha.fbx");
    let scene = fbx::load(&bytes).expect("structurally valid source loads");
    match export(&from_loader_scene(&scene).expect("convert")) {
        Err(ExportError::NonFinite(_)) => {}
        Err(ExportError::LayeredAlphaNonFinite { .. }) => {}
        other => panic!("nonfinite raw alpha must be refused, got {other:?}"),
    }
}
