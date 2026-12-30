use super::*;
use std::collections::BTreeMap;

pub(super) fn map_geometry(
    glb: &Glb,
    scene: &mut Scene,
    assignments: &[Assignment],
    budget: &mut Budget,
    lim: &Limits,
) -> Result<()> {
    let json = glb.json();
    // Decode one authored influence table per primitive, clone only when the
    // scene has a real mesh instance requiring that skin binding.
    let mut rows: Vec<Option<Vec<Vec<Influence>>>> = Vec::new();
    for (mesh_i, mesh) in array(json, "meshes", "/")?.iter().enumerate() {
        let at = format!("/meshes/{mesh_i}");
        known(mesh, &["name", "primitives", "weights"], &at)?;
        let primitives = array(mesh, "primitives", &at)?;
        reserve(&mut budget.records, primitives.len(), lim.records, &at)?;
        let mut ids = Vec::with_capacity(primitives.len());
        for (i, p) in primitives.iter().enumerate() {
            let at = format!("{at}/primitives/{i}");
            let (primitive, influences) =
                primitive(glb, p, scene.materials.len(), budget, lim, &at)?;
            ids.push(PrimitiveId::new(
                u32::try_from(scene.primitives.len()).map_err(|_| limit(&at))?,
            ));
            scene.primitives.push(primitive);
            rows.push(influences);
        }
        let slots = ids
            .first()
            .map_or(0, |id| scene.primitives[id.index()].morph_targets.len());
        if ids
            .iter()
            .any(|id| scene.primitives[id.index()].morph_targets.len() != slots)
        {
            return Err(bad(&at, "mesh primitives must share morph slot count"));
        }
        reserve(&mut budget.morph_targets, slots, lim.morph_targets, &at)?;
        let names = match mesh.get("extras").and_then(|v| v.get("targetNames")) {
            Some(value) => {
                let names = value
                    .as_array()
                    .filter(|v| v.len() == slots && slots > 0)
                    .ok_or_else(|| bad(&at, "targetNames count differs from morph target slots"))?;
                names
                    .iter()
                    .map(|name| {
                        name.as_str()
                            .map(|s| MorphSlot {
                                name: Some(s.to_owned()),
                            })
                            .ok_or_else(|| bad(&at, "morph target name must be string"))
                    })
                    .collect::<Result<Vec<_>>>()?
            }
            None => (0..slots).map(|_| MorphSlot { name: None }).collect(),
        };
        let default_morph_weights = morph_weights(mesh, budget, lim, &at)?;
        scene.meshes.push(Mesh {
            name: name(mesh, &at)?,
            primitives: ids,
            morph_slots: names,
            default_morph_weights,
        });
    }
    let mut used = vec![false; scene.primitives.len()];
    for (i, assignment) in assignments.iter().enumerate() {
        let at = format!("/nodes/{i}");
        let Some(mesh) = assignment.mesh else {
            continue;
        };
        let binding = if let Some(skin) = assignment.skin {
            reserve(&mut budget.records, 1, lim.records, &at)?;
            let mesh_data = &scene.meshes[mesh.index()];
            let mut influences = Vec::new();
            for p in &mesh_data.primitives {
                let authored = rows[p.index()]
                    .as_ref()
                    .ok_or_else(|| bad(&at, "skinned primitive has no JOINTS/WEIGHTS"))?;
                reserve(&mut budget.rows, authored.len(), lim.influence_rows, &at)?;
                for row in authored {
                    reserve(&mut budget.influences, row.len(), lim.influences, &at)?;
                }
                // Joint slot range and exact sum are verified by final domain.
                influences.push(PrimitiveInfluences {
                    primitive: *p,
                    rows: authored.clone(),
                });
                used[p.index()] = true;
            }
            let id = BindingId::new(u32::try_from(scene.bindings.len()).map_err(|_| limit(&at))?);
            scene.bindings.push(SkinBinding {
                deformation: Default::default(),
                mesh,
                skin,
                evidence: BindEvidence::SkinInverseBindPalette,
                influences,
            });
            Some(id)
        } else {
            // A mesh shared between skinned and unskinned instances would
            // discard unbound influence semantics in the unskinned instance.
            if scene.meshes[mesh.index()]
                .primitives
                .iter()
                .any(|p| rows[p.index()].is_some())
            {
                return Err(unsupported(
                    &at,
                    "unskinned instance contains skin influence streams",
                ));
            }
            None
        };
        scene.nodes[i].instance = Some(MeshInstance {
            mesh,
            geometry_to_node: Affine64::IDENTITY,
            binding,
            morph_weights: assignment.morph_weights.clone(),
        });
    }
    for (i, row) in rows.iter().enumerate() {
        if row.is_some() && !used[i] {
            return Err(unsupported(
                &format!("/primitives/{i}"),
                "authored influences without binding owner",
            ));
        }
    }
    Ok(())
}

type InfluenceRows = Option<Vec<Vec<Influence>>>;
fn primitive(
    glb: &Glb,
    p: &Value,
    materials: usize,
    budget: &mut Budget,
    lim: &Limits,
    at: &str,
) -> Result<(Primitive, InfluenceRows)> {
    known(
        p,
        &["attributes", "indices", "material", "mode", "targets"],
        at,
    )?;
    let topology =
        TriangleTopology::try_from(opt_index(p, "mode", at)?.unwrap_or(4)).map_err(|_| {
            unsupported(
                at,
                "only TRIANGLES, TRIANGLE_STRIP and TRIANGLE_FAN topology supported",
            )
        })?;
    let topology_error = |e| match e {
        TopologyError::ResourceLimit => limit(at),
        _ => bad(at, "invalid triangle topology indices"),
    };
    let attrs = object(
        p.get("attributes")
            .ok_or_else(|| bad(at, "missing primitive attributes"))?,
        at,
    )?;
    let required = |key| {
        attrs
            .get(key)
            .ok_or_else(|| bad(at, "missing attribute"))
            .and_then(|v| integer(v, at))
    };
    let pos_meta = accessor(glb, required("POSITION")?, "VEC3", at)?;
    reserve(&mut budget.positions, pos_meta.count, lim.positions, at)?;
    if pos_meta.component != 5126 {
        return Err(unsupported(at, "quantized POSITION not supported"));
    }
    let positions = floats::<3>(glb, pos_meta, at, false)?;
    let indices = if let Some(index) = opt_index(p, "indices", at)? {
        let meta = accessor(glb, index, "SCALAR", at)?;
        if meta.normalized || !matches!(meta.component, 5121 | 5123 | 5125) {
            return Err(bad(at, "indices require unnormalized unsigned scalar"));
        }
        let expanded = topology
            .expanded_len(meta.count, lim.corners)
            .map_err(topology_error)?;
        reserve(&mut budget.corners, meta.count, lim.corners, at)?;
        if topology != TriangleTopology::List {
            reserve(&mut budget.corners, expanded, lim.corners, at)?;
        }
        let values = read_accessor(glb, index)?;
        (0..meta.count)
            .map(|i| values.index(i).map_err(ImportError::from))
            .collect::<Result<Vec<_>>>()?
    } else {
        let expanded = topology
            .expanded_len(pos_meta.count, lim.corners)
            .map_err(topology_error)?;
        reserve(&mut budget.corners, pos_meta.count, lim.corners, at)?;
        if topology != TriangleTopology::List {
            reserve(&mut budget.corners, expanded, lim.corners, at)?;
        }
        (0..pos_meta.count)
            .map(|i| u32::try_from(i).map_err(|_| limit(at)))
            .collect::<Result<Vec<_>>>()?
    };
    if indices.iter().any(|i| *i as usize >= positions.len()) {
        return Err(bad(at, "invalid triangle indices"));
    }
    let expanded = topology
        .expanded_len(indices.len(), lim.corners)
        .map_err(topology_error)?;
    reserve(&mut budget.triangles, expanded / 3, lim.triangles, at)?;
    let mut indices = topology
        .expand(indices, lim.corners)
        .map_err(topology_error)?;
    let triangles = (0..indices.len() / 3)
        .map(|i| {
            let first = u32::try_from(i * 3).map_err(|_| limit(at))?;
            Ok([first, first + 1, first + 2])
        })
        .collect::<Result<_>>()?;
    // Preserve unreferenced authored vertices by adding attribute rows that
    // are not referenced by any triangle. This avoids dropping normals,
    // UVs, colors and morph direction deltas, or inventing degenerate faces.
    let mut used = vec![false; positions.len()];
    for &i in &indices {
        used[i as usize] = true;
    }
    let missing = used.iter().filter(|v| !**v).count();
    reserve(&mut budget.corners, missing, lim.corners, at)?;
    indices.reserve(missing);
    for (i, used) in used.into_iter().enumerate() {
        if !used {
            indices.push(u32::try_from(i).map_err(|_| limit(at))?);
        }
    }
    let mut normal = None;
    let mut tangent = None;
    let mut uv = BTreeMap::new();
    let mut colors = BTreeMap::new();
    let mut joints = BTreeMap::new();
    let mut weights = BTreeMap::new();
    for (key, value) in attrs {
        let index = integer(value, at)?;
        match key.as_str() {
            "POSITION" => {}
            "NORMAL" => {
                let quantized = signed_quantized_direction(glb, index, "VEC3", at)?;
                normal = Some(attribute::<3>(
                    glb,
                    index,
                    "VEC3",
                    pos_meta.count,
                    &indices,
                    budget,
                    lim,
                    at,
                    quantized,
                )?)
            }
            "TANGENT" => {
                let quantized = signed_quantized_direction(glb, index, "VEC4", at)?;
                let values = attribute::<4>(
                    glb,
                    index,
                    "VEC4",
                    pos_meta.count,
                    &indices,
                    budget,
                    lim,
                    at,
                    quantized,
                )?;
                if quantized && values.iter().any(|row| row[3].abs() != 1.0) {
                    return Err(bad(at, "quantized tangent handedness must be -1 or +1"));
                }
                tangent = Some(values);
            }
            _ => {
                let (prefix, suffix) = key
                    .rsplit_once('_')
                    .ok_or_else(|| unsupported(at, "unknown vertex attribute"))?;
                let set = suffix
                    .parse::<u16>()
                    .map_err(|_| unsupported(at, "unsupported attribute set index"))?;
                if set.to_string() != suffix {
                    return Err(unsupported(at, "noncanonical attribute set index"));
                }
                match prefix {
                    "TEXCOORD" => {
                        let meta = accessor(glb, index, "VEC2", at)?;
                        if matches!(meta.component, 5120 | 5122) {
                            return Err(unsupported(at, "signed normalized UV unsupported"));
                        }
                        let corners = attribute::<2>(
                            glb,
                            index,
                            "VEC2",
                            pos_meta.count,
                            &indices,
                            budget,
                            lim,
                            at,
                            true,
                        )?;
                        uv.insert(
                            set,
                            UvSet {
                                set,
                                name: key.clone(),
                                corners,
                            },
                        );
                    }
                    "COLOR" => {
                        let a = array(glb.json(), "accessors", "/")?
                            .get(index)
                            .ok_or_else(|| bad(at, "missing color accessor"))?;
                        let shape = a
                            .get("type")
                            .and_then(Value::as_str)
                            .ok_or_else(|| bad(at, "missing color shape"))?;
                        let meta = accessor(glb, index, shape, at)?;
                        if matches!(meta.component, 5120 | 5122) {
                            return Err(unsupported(at, "signed normalized color unsupported"));
                        }
                        let (components, corners) = match shape {
                            "VEC3" => (
                                ColorComponents::Rgb,
                                attribute::<3>(
                                    glb,
                                    index,
                                    shape,
                                    pos_meta.count,
                                    &indices,
                                    budget,
                                    lim,
                                    at,
                                    true,
                                )?
                                .into_iter()
                                .map(|[r, g, b]| [r, g, b, 1.])
                                .collect(),
                            ),
                            "VEC4" => (
                                ColorComponents::Rgba,
                                attribute::<4>(
                                    glb,
                                    index,
                                    shape,
                                    pos_meta.count,
                                    &indices,
                                    budget,
                                    lim,
                                    at,
                                    true,
                                )?,
                            ),
                            _ => return Err(bad(at, "invalid color shape")),
                        };
                        if corners.iter().flatten().any(|v| !(0. ..=1.).contains(v)) {
                            return Err(bad(at, "glTF color outside normalized range"));
                        }
                        colors.insert(
                            set,
                            ColorSet {
                                set,
                                name: key.clone(),
                                components,
                                color_space: ColorSpace::Linear,
                                corners,
                            },
                        );
                    }
                    "JOINTS" => {
                        let meta = accessor(glb, index, "VEC4", at)?;
                        if meta.count != pos_meta.count
                            || meta.normalized
                            || !matches!(meta.component, 5121 | 5123)
                        {
                            return Err(bad(at, "invalid joint index accessor"));
                        }
                        joints.insert(set, meta);
                    }
                    "WEIGHTS" => {
                        let meta = accessor(glb, index, "VEC4", at)?;
                        if meta.count != pos_meta.count || matches!(meta.component, 5120 | 5122) {
                            return Err(bad(at, "invalid weight accessor"));
                        }
                        weights.insert(set, meta);
                    }
                    _ => return Err(unsupported(at, "unsupported vertex attribute")),
                }
            }
        }
    }
    let influences = if joints.is_empty() && weights.is_empty() {
        None
    } else {
        if joints.len() != weights.len()
            || joints.keys().ne(weights.keys())
            || joints
                .keys()
                .copied()
                .ne(0..u16::try_from(joints.len()).map_err(|_| limit(at))?)
        {
            return Err(bad(at, "missing or noncontiguous paired joint/weight sets"));
        }
        // Preflight worst-case rows and lanes before reading/allocating. During
        // binding expansion budget actual sparse rows again (temporary + final).
        reserve(&mut budget.rows, pos_meta.count, lim.influence_rows, at)?;
        let lanes = pos_meta
            .count
            .checked_mul(joints.len())
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| limit(at))?;
        reserve(&mut budget.influences, lanes, lim.influences, at)?;
        let mut rows = vec![Vec::new(); pos_meta.count];
        for (j, w) in joints.values().zip(weights.values()) {
            let joint = read_accessor(glb, j.index)?;
            let weight = floats::<4>(glb, *w, at, true)?;
            for (i, row) in rows.iter_mut().enumerate() {
                for (j, w) in joint.u16_4(i)?.into_iter().zip(weight[i]) {
                    if !w.is_finite() || w < 0. {
                        return Err(bad(at, "nonfinite or negative skin weight"));
                    }
                    if w != 0. {
                        row.push(Influence {
                            joint_slot: u32::from(j),
                            weight: w,
                        });
                    }
                }
            }
        }
        Some(rows)
    };
    let mut morph_targets = Vec::new();
    if p.get("targets").is_some() {
        let targets = array(p, "targets", at)?;
        if targets.is_empty() {
            return Err(bad(at, "empty primitive morph target array"));
        }
        reserve(
            &mut budget.morph_targets,
            targets.len(),
            lim.morph_targets,
            at,
        )?;
        for (i, target) in targets.iter().enumerate() {
            let at = format!("{at}/targets/{i}");
            known(target, &["POSITION", "NORMAL", "TANGENT"], &at)?;
            let position_deltas = morph_delta(
                glb,
                target,
                "POSITION",
                pos_meta.count,
                None,
                budget,
                lim,
                &at,
            )?;
            let corner_normal_deltas = morph_delta(
                glb,
                target,
                "NORMAL",
                pos_meta.count,
                Some(&indices),
                budget,
                lim,
                &at,
            )?;
            let corner_tangent_deltas = morph_delta(
                glb,
                target,
                "TANGENT",
                pos_meta.count,
                Some(&indices),
                budget,
                lim,
                &at,
            )?;
            morph_targets.push(MorphTarget {
                position_deltas,
                corner_normal_deltas,
                corner_tangent_deltas,
            });
        }
    }
    let material = opt_index(p, "material", at)?
        .map(|i| id(i, materials, at).map(MaterialId::new))
        .transpose()?;
    Ok((
        Primitive {
            positions,
            corner_to_position: indices,
            triangles,
            corner_normals: normal,
            corner_tangents: tangent,
            color_sets: colors.into_values().collect(),
            uv_sets: uv.into_values().collect(),
            morph_targets,
            material,
        },
        influences,
    ))
}

#[allow(clippy::too_many_arguments)]
fn morph_delta(
    glb: &Glb,
    target: &Value,
    key: &str,
    positions: usize,
    indices: Option<&[u32]>,
    budget: &mut Budget,
    lim: &Limits,
    at: &str,
) -> Result<Option<Vec<[f64; 3]>>> {
    let Some(index) = opt_index(target, key, at)? else {
        return Ok(None);
    };
    let meta = accessor(glb, index, "VEC3", at)?;
    if meta.count != positions {
        return Err(bad(at, "morph delta count differs from POSITION"));
    }
    let count = indices.map_or(positions, <[u32]>::len);
    reserve(&mut budget.morph_values, count, lim.morph_values, at)?;
    let delta = floats::<3>(glb, meta, at, false)?;
    if let Some(indices) = indices {
        Ok(Some(indices.iter().map(|i| delta[*i as usize]).collect()))
    } else {
        Ok(Some(delta))
    }
}

fn signed_quantized_direction(glb: &Glb, index: usize, shape: &str, at: &str) -> Result<bool> {
    let meta = accessor(glb, index, shape, at)?;
    if meta.component == 5126 && !meta.normalized {
        return Ok(false);
    }
    let required = array(glb.json(), "extensionsRequired", "/")?;
    if meta.normalized
        && matches!(meta.component, 5120 | 5122)
        && required
            .iter()
            .any(|v| v.as_str() == Some("KHR_mesh_quantization"))
    {
        return Ok(true);
    }
    Err(unsupported(at,"NORMAL/TANGENT require FLOAT or declared KHR_mesh_quantization normalized signed BYTE/SHORT"))
}

#[allow(clippy::too_many_arguments)]
fn attribute<const N: usize>(
    glb: &Glb,
    index: usize,
    shape: &str,
    positions: usize,
    indices: &[u32],
    budget: &mut Budget,
    lim: &Limits,
    at: &str,
    quantized: bool,
) -> Result<Vec<[f64; N]>> {
    let meta = accessor(glb, index, shape, at)?;
    if meta.count != positions {
        return Err(bad(at, "attribute count differs from POSITION"));
    }
    reserve(
        &mut budget.attributes,
        indices.len(),
        lim.attribute_values,
        at,
    )?;
    let values = floats::<N>(glb, meta, at, quantized)?;
    Ok(indices.iter().map(|i| values[*i as usize]).collect())
}
