//! Detached pure export-hierarchy selection (M2M-035 row 202).
//!
//! Mirrors `ExportHierarchyService.collect_objects_to_export` exactly: skeleton root
//! bones (parent null or parent outside the bone set), climb-to-highest-ancestor-below-
//! scene, identity dedup (first occurrence order), then removal of any object having an
//! ancestor inside the deduped set — so no returned object is a descendant of another.
//!
//! The TS scene adapter observes the Three graph and feeds an indexed node list
//! (`ObservedNode`); this module owns the SELECTION only. Adapter contract: every
//! ancestor chain up to and including each scene container must be observed (climb stops
//! BELOW the scene; `has_ancestor_in` cannot match nodes above a scene because no
//! candidate is ever above one). Null/undefined bone entries in a skeleton are filtered
//! by the adapter before indexing (broken files) — this module receives valid indices only.
//!
//! Frozen oracle: 25 cases captured from the ACTUAL service + Three via vitest
//! (FROZEN_ORACLE_HIERARCHY_20261227.json), replayed exactly by the tests below.
//! Malformed cyclic parent chains are explicitly refused before traversing;
//! the old scene-side implementation could loop indefinitely on them.

use std::collections::BTreeSet;

/// One observed node of the export hierarchy. `parent` indexes the node list;
/// `None` means no parent. `is_scene` marks scene containers (climb stops below them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObservedNode {
    pub parent: Option<usize>,
    pub is_scene: bool,
}

/// One skinned mesh being exported: its skeleton's bone indices (skeleton order,
/// adapter-filtered of nulls) and the mesh's own node index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshExportSpec<'a> {
    pub skeleton_bones: &'a [usize],
    pub mesh: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportHierarchyError {
    /// A bone/mesh index does not reference the observed node list.
    NodeIndexOutOfRange(usize),
    /// A parent link does not reference the observed node list (adapter must
    /// observe the full chain up to and including each scene container).
    ParentIndexOutOfRange(usize),
    /// A malformed parent cycle would make ancestor traversal unbounded.
    ParentCycle(usize),
}

/// TS `collect_objects_to_export`: per mesh, skeleton root bones (root itself when
/// `skeleton_only`, else its highest ancestor below the scene), then — when not
/// `skeleton_only` — the mesh's own highest ancestor below the scene; dedup by
/// identity (first occurrence order); drop objects having an ancestor in the set.
pub fn collect_export_objects(
    specs: &[MeshExportSpec<'_>],
    nodes: &[ObservedNode],
    skeleton_only: bool,
) -> Result<Vec<usize>, ExportHierarchyError> {
    for spec in specs {
        for &bone in spec.skeleton_bones {
            if bone >= nodes.len() {
                return Err(ExportHierarchyError::NodeIndexOutOfRange(bone));
            }
        }
        if spec.mesh >= nodes.len() {
            return Err(ExportHierarchyError::NodeIndexOutOfRange(spec.mesh));
        }
    }
    for node in nodes {
        if let Some(parent) = node.parent {
            if parent >= nodes.len() {
                return Err(ExportHierarchyError::ParentIndexOutOfRange(parent));
            }
        }
    }

    // Parent links were checked above. A bounded color walk rejects all
    // malformed cycles before the selection/climb operations use them.
    let mut visit = vec![0u8; nodes.len()];
    for start in 0..nodes.len() {
        let mut current = Some(start);
        while let Some(index) = current {
            match visit[index] {
                1 => return Err(ExportHierarchyError::ParentCycle(index)),
                2 => break,
                _ => visit[index] = 1,
            }
            current = nodes[index].parent;
        }
        let mut current = Some(start);
        while let Some(index) = current {
            if visit[index] != 1 {
                break;
            }
            visit[index] = 2;
            current = nodes[index].parent;
        }
    }

    let mut collected: Vec<usize> = Vec::new();
    for spec in specs {
        // Membership is per skeleton (identity = index), matching `new Set(skeleton.bones)`.
        let in_skeleton: BTreeSet<usize> = spec.skeleton_bones.iter().copied().collect();
        for &bone in spec.skeleton_bones {
            let is_root = match nodes[bone].parent {
                None => true,
                Some(parent) => !in_skeleton.contains(&parent),
            };
            if !is_root {
                continue;
            }
            collected.push(if skeleton_only {
                bone
            } else {
                climb(bone, nodes)
            });
        }
        if !skeleton_only {
            collected.push(climb(spec.mesh, nodes));
        }
    }

    // `Array.from(new Set(collected))` — first-occurrence order.
    let mut unique: Vec<usize> = Vec::new();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    for object in &collected {
        if seen.insert(*object) {
            unique.push(*object);
        }
    }

    // `filter(object => !has_ancestor_in(object, unique_objects))` — membership is
    // checked against the DEDUPED set (pre-filter), walking the full parent chain.
    let unique_set: BTreeSet<usize> = unique.iter().copied().collect();
    Ok(unique
        .into_iter()
        .filter(|object| !has_ancestor_in(*object, &unique_set, nodes))
        .collect())
}

/// TS `highest_ancestor_below_scene`: climb while a parent exists and that parent
/// is not a scene container.
fn climb(mut current: usize, nodes: &[ObservedNode]) -> usize {
    while let Some(parent) = nodes[current].parent {
        if nodes[parent].is_scene {
            break;
        }
        current = parent;
    }
    current
}

/// TS `has_ancestor_in`: walk parent links; true when any ancestor is a candidate.
fn has_ancestor_in(object: usize, candidates: &BTreeSet<usize>, nodes: &[ObservedNode]) -> bool {
    let mut ancestor = nodes[object].parent;
    while let Some(current) = ancestor {
        if candidates.contains(&current) {
            return true;
        }
        ancestor = nodes[current].parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_cyclic_parent_links_before_selection() {
        for nodes in [
            vec![ObservedNode {
                parent: Some(0),
                is_scene: false,
            }],
            vec![
                ObservedNode {
                    parent: Some(1),
                    is_scene: false,
                },
                ObservedNode {
                    parent: Some(0),
                    is_scene: true,
                },
            ],
        ] {
            assert!(matches!(
                collect_export_objects(&[], &nodes, false),
                Err(ExportHierarchyError::ParentCycle(_))
            ));
        }
    }

    /// Build (nodes, per-spec bone index lists, mesh indices) from name-based
    /// descriptions: (name, parent name or None, is_scene) and (mesh, [bones]).
    fn build(
        node_desc: &[(&str, Option<&str>, bool)],
        spec_desc: &[(&str, &[&str])],
    ) -> (Vec<ObservedNode>, Vec<Vec<usize>>, Vec<usize>) {
        let index_of = |name: &str| {
            node_desc
                .iter()
                .position(|(n, _, _)| *n == name)
                .expect("node described")
        };
        let nodes = node_desc
            .iter()
            .map(|(_, parent, is_scene)| ObservedNode {
                parent: parent.map(index_of),
                is_scene: *is_scene,
            })
            .collect();
        let bones = spec_desc
            .iter()
            .map(|(_, bs)| bs.iter().map(|b| index_of(b)).collect())
            .collect();
        let meshes = spec_desc.iter().map(|(m, _)| index_of(m)).collect();
        (nodes, bones, meshes)
    }

    fn selected(
        node_desc: &[(&str, Option<&str>, bool)],
        spec_desc: &[(&str, &[&str])],
        skeleton_only: bool,
    ) -> Vec<usize> {
        let (nodes, bones, meshes) = build(node_desc, spec_desc);
        let specs: Vec<MeshExportSpec> = bones
            .iter()
            .zip(meshes.iter())
            .map(|(bs, mesh)| MeshExportSpec {
                skeleton_bones: bs,
                mesh: *mesh,
            })
            .collect();
        collect_export_objects(&specs, &nodes, skeleton_only).expect("valid graph")
    }

    fn names_selected<'a>(
        node_desc: &'a [(&'a str, Option<&'a str>, bool)],
        spec_desc: &[(&str, &[&str])],
        skeleton_only: bool,
    ) -> Vec<&'a str> {
        selected(node_desc, spec_desc, skeleton_only)
            .iter()
            .map(|&i| node_desc[i].0)
            .collect()
    }

    const SCENE: (&str, Option<&str>, bool) = ("scene", None, true);

    /// Frozen-oracle replay: every captured case (names mapped back to the
    /// fixture rig structure) must select exactly the frozen object names.
    #[test]
    fn frozen_hierarchy_corpus_replays_exactly() {
        // 1. Mesh2Motion rig: proper bone chain under the mesh, mesh under scene.
        let m2m = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
            ("spine", Some("hips"), false),
        ];
        let specs = [("meshA", &["hips", "spine"][..])];
        assert_eq!(names_selected(&m2m, &specs, false), vec!["meshA"]);
        assert_eq!(names_selected(&m2m, &specs, true), vec!["hips"]);

        // 2. Imported FBX rig: sibling bone chain + mesh under one container.
        let imported = [
            SCENE,
            ("Root", Some("scene"), false),
            ("hips", Some("Root"), false),
            ("spine", Some("hips"), false),
            ("meshA", Some("Root"), false),
        ];
        assert_eq!(names_selected(&imported, &specs, false), vec!["Root"]);
        assert_eq!(names_selected(&imported, &specs, true), vec!["hips"]);

        // 3. Mesh directly under the scene.
        let scene_rooted = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
        ];
        assert_eq!(
            names_selected(&scene_rooted, &[("meshA", &["hips"][..])], false),
            vec!["meshA"]
        );

        // 4. Multiple skeleton roots; mesh unparented (adapter-visible chain ends at None).
        let multi = [
            SCENE,
            ("Root", Some("scene"), false),
            ("Root2", Some("scene"), false),
            ("boneA", Some("Root"), false),
            ("boneB", Some("Root2"), false),
            ("meshA", None, false),
        ];
        let multi_specs = [("meshA", &["boneA", "boneB"][..])];
        assert_eq!(
            names_selected(&multi, &multi_specs, true),
            vec!["boneA", "boneB"]
        );
        assert_eq!(
            names_selected(&multi, &multi_specs, false),
            vec!["Root", "Root2", "meshA"]
        );

        // 5. Bone whose parent is the scene + unparented mesh.
        let at_scene = [
            SCENE,
            ("boneA", Some("scene"), false),
            ("meshA", Some("scene"), false),
        ];
        let at_scene_specs = [("meshA", &["boneA"][..])];
        assert_eq!(
            names_selected(&at_scene, &at_scene_specs, false),
            vec!["boneA", "meshA"]
        );
        assert_eq!(
            names_selected(&at_scene, &at_scene_specs, true),
            vec!["boneA"]
        );

        // 6. Bone with no parent at all.
        let no_parent = [("boneA", None, false), ("meshA", None, false)];
        assert_eq!(
            names_selected(&no_parent, &[("meshA", &["boneA"][..])], true),
            vec!["boneA"]
        );

        // 7. Ancestor filter: bone container is a descendant of the mesh container.
        let ancestor = [
            SCENE,
            ("RootB", Some("scene"), false),
            ("RootA", Some("RootB"), false),
            ("boneA", Some("RootA"), false),
            ("meshA", Some("RootB"), false),
        ];
        assert_eq!(
            names_selected(&ancestor, &[("meshA", &["boneA"][..])], false),
            vec!["RootB"]
        );

        // 8. Two meshes sharing one container, bones inside the container.
        let shared = [
            SCENE,
            ("Container", Some("scene"), false),
            ("a1", Some("Container"), false),
            ("b1", Some("Container"), false),
            ("meshA", Some("Container"), false),
            ("meshB", Some("Container"), false),
        ];
        let shared_specs = [("meshA", &["a1"][..]), ("meshB", &["b1"][..])];
        assert_eq!(
            names_selected(&shared, &shared_specs, false),
            vec!["Container"]
        );

        // 9. Duplicate bone entries (identity dedup downstream).
        let dup = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
            ("spine", Some("hips"), false),
        ];
        assert_eq!(
            names_selected(&dup, &[("meshA", &["hips", "spine", "hips"][..])], true),
            vec!["hips"]
        );

        // 10. Empty inputs.
        assert_eq!(selected(&[SCENE], &[], false), Vec::<usize>::new());
        assert_eq!(selected(&[SCENE], &[], true), Vec::<usize>::new());

        // 11. Mesh with empty skeleton.
        let empty_skeleton = [SCENE, ("meshA", Some("scene"), false)];
        assert_eq!(
            names_selected(&empty_skeleton, &[("meshA", &[][..])], false),
            vec!["meshA"]
        );
        assert_eq!(
            names_selected(&empty_skeleton, &[("meshA", &[][..])], true),
            Vec::<&str>::new()
        );

        // 12. Deep container chain: bones and mesh both climb to P2.
        let deep = [
            SCENE,
            ("P2", Some("scene"), false),
            ("P1", Some("P2"), false),
            ("boneA", Some("P2"), false),
            ("meshA", Some("P1"), false),
        ];
        assert_eq!(
            names_selected(&deep, &[("meshA", &["boneA"][..])], false),
            vec!["P2"]
        );

        // 14. Degenerate: the skinned mesh is itself in its skeleton bones.
        let mesh_bone = [SCENE, ("meshA", Some("scene"), false)];
        assert_eq!(
            names_selected(&mesh_bone, &[("meshA", &["meshA"][..])], false),
            vec!["meshA"]
        );

        // 15. Ordering contract: per-mesh bone block then mesh, mesh order preserved.
        let ordering = [
            SCENE,
            ("CA", Some("scene"), false),
            ("CB", Some("scene"), false),
            ("a1", Some("CA"), false),
            ("b1", Some("CB"), false),
            ("meshA", Some("CA"), false),
            ("meshB", Some("CB"), false),
        ];
        let ordering_specs = [("meshA", &["a1"][..]), ("meshB", &["b1"][..])];
        assert_eq!(
            names_selected(&ordering, &ordering_specs, false),
            vec!["CA", "CB"]
        );

        // 16. Stray bone (parent null) alongside a proper chain.
        let stray = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
            ("spine", Some("hips"), false),
            ("stray", None, false),
        ];
        let stray_specs = [("meshA", &["hips", "spine", "stray"][..])];
        assert_eq!(
            names_selected(&stray, &stray_specs, false),
            vec!["meshA", "stray"]
        );
        assert_eq!(
            names_selected(&stray, &stray_specs, true),
            vec!["hips", "stray"]
        );

        // 17. Deep proper bone chain under the mesh.
        let chain = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
            ("spine", Some("hips"), false),
            ("knee", Some("spine"), false),
        ];
        let chain_specs = [("meshA", &["hips", "spine", "knee"][..])];
        assert_eq!(names_selected(&chain, &chain_specs, false), vec!["meshA"]);
        assert_eq!(names_selected(&chain, &chain_specs, true), vec!["hips"]);
    }

    /// Frozen null-gap case: the adapter filters null entries before indexing;
    /// the proper-chain selection is identical.
    #[test]
    fn null_gap_is_adapter_filtered() {
        let gap = [
            SCENE,
            ("meshA", Some("scene"), false),
            ("hips", Some("meshA"), false),
            ("spine", Some("hips"), false),
        ];
        assert_eq!(
            names_selected(&gap, &[("meshA", &["hips", "spine"][..])], true),
            vec!["hips"]
        );
    }

    #[test]
    fn out_of_range_indices_are_typed_errors() {
        let nodes = vec![ObservedNode {
            parent: None,
            is_scene: true,
        }];
        let bad_bone = [MeshExportSpec {
            skeleton_bones: &[7],
            mesh: 0,
        }];
        assert_eq!(
            collect_export_objects(&bad_bone, &nodes, false),
            Err(ExportHierarchyError::NodeIndexOutOfRange(7))
        );
        let bad_mesh = [MeshExportSpec {
            skeleton_bones: &[],
            mesh: 3,
        }];
        assert_eq!(
            collect_export_objects(&bad_mesh, &nodes, false),
            Err(ExportHierarchyError::NodeIndexOutOfRange(3))
        );
        let cyclic_parent = [ObservedNode {
            parent: Some(9),
            is_scene: false,
        }];
        assert_eq!(
            collect_export_objects(&[], &cyclic_parent, false),
            Err(ExportHierarchyError::ParentIndexOutOfRange(9))
        );
    }

    /// Contract invariant across the corpus: no selected object is a descendant
    /// of another selected object (the service's documented guarantee).
    #[test]
    fn no_descendant_pair_in_any_selection() {
        type GraphCase = (
            &'static [(&'static str, Option<&'static str>, bool)],
            Vec<(&'static str, Vec<usize>)>,
        );
        let graphs: Vec<GraphCase> = vec![
            (
                &[
                    SCENE,
                    ("meshA", Some("scene"), false),
                    ("hips", Some("meshA"), false),
                    ("spine", Some("hips"), false),
                ],
                vec![("meshA", vec![1, 2])],
            ),
            (
                &[
                    SCENE,
                    ("Root", Some("scene"), false),
                    ("hips", Some("Root"), false),
                    ("spine", Some("hips"), false),
                    ("meshA", Some("Root"), false),
                ],
                vec![("meshA", vec![1, 2])],
            ),
            (
                &[
                    SCENE,
                    ("RootB", Some("scene"), false),
                    ("RootA", Some("RootB"), false),
                    ("boneA", Some("RootA"), false),
                    ("meshA", Some("RootB"), false),
                ],
                vec![("meshA", vec![2])],
            ),
        ];
        for (node_desc, spec_desc) in &graphs {
            let index_of = |name: &str| node_desc.iter().position(|(n, _, _)| *n == name).unwrap();
            let nodes: Vec<ObservedNode> = node_desc
                .iter()
                .map(|(_, parent, is_scene)| ObservedNode {
                    parent: parent.map(index_of),
                    is_scene: *is_scene,
                })
                .collect();
            let specs: Vec<MeshExportSpec> = spec_desc
                .iter()
                .map(|(mesh, bones)| MeshExportSpec {
                    skeleton_bones: bones,
                    mesh: index_of(mesh),
                })
                .collect();
            for skeleton_only in [false, true] {
                let selected =
                    collect_export_objects(&specs, &nodes, skeleton_only).expect("valid");
                for &a in &selected {
                    let mut parent = nodes[a].parent;
                    while let Some(p) = parent {
                        assert!(
                            !selected.contains(&p),
                            "descendant pair selected: {} under {}",
                            a,
                            p
                        );
                        parent = nodes[p].parent;
                    }
                }
            }
        }
    }
}
