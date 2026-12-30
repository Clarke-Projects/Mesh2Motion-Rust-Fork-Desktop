//! Native preview attachment of the original bundled game prop assets. The
//! existing Rust catalog and hand resolver own identities. The actual source
//! static geometry/materials are mounted in the actual skeleton bind space;
//! the same GPU skin matrices drive every posed frame. No renderer fallback.
use crate::{catalog::Assets, import_scene::ImportedModel, native_materials::SurfacePlan};
use m2m_retarget_map::{resolve_hand_bone, HandSide};
use m2m_rig_catalog::{
    props::{self, PropDefinition, PropSide},
    SkeletonType,
};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_wgpu_renderer::{Mat4, MaterialPart, SkinnedRig, Vertex};
use std::path::PathBuf;
#[derive(Clone, Debug, PartialEq)]
pub struct PropRequest {
    pub family: SkeletonType,
    pub side: PropSide,
    pub definition: PropDefinition,
    pub asset: PathBuf,
}
impl PropRequest {
    pub fn from_catalog(
        assets: &Assets,
        family: SkeletonType,
        side: PropSide,
        id: &str,
    ) -> Result<Self, String> {
        if !props::is_supported_skeleton(family) {
            return Err("This rig does not have a supported prop mount".into());
        }
        let d = props::shipped_props_catalog()
            .map_err(|e| e.to_string())?
            .definitions
            .iter()
            .find(|d| d.id == id)
            .ok_or("Unknown exact bundled prop ID")?
            .clone();
        let asset = assets.path(&d.asset_path)?;
        Ok(Self {
            family,
            side,
            definition: d,
            asset,
        })
    }
}
fn affine(m: Mat4) -> Affine64 {
    let a = m.to_array();
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(a[i])))
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(v: [f64; 3]) -> Result<[f64; 3], String> {
    let n = dot(v, v).sqrt();
    if !n.is_finite() || n < 1e-8 {
        return Err("Degenerate prop mount vector".into());
    }
    Ok(v.map(|x| x / n))
}
fn world(rig: &SkinnedRig, index: usize) -> Result<Affine64, String> {
    let mut parents = vec![None; rig.nodes.len()];
    for (p, node) in rig.nodes.iter().enumerate() {
        for &c in &node.children {
            let slot = parents.get_mut(c).ok_or("Prop rig parent out of bounds")?;
            if slot.replace(p).is_some() {
                return Err("Prop rig has multiple parents".into());
            }
        }
    }
    let mut chain = Vec::new();
    let mut node = Some(index);
    while let Some(i) = node {
        if chain.len() >= rig.nodes.len() || i >= rig.nodes.len() {
            return Err("Prop rig parent cycle".into());
        }
        chain.push(i);
        node = parents[i];
    }
    let mut w = Affine64::IDENTITY;
    for i in chain.into_iter().rev() {
        let n = &rig.nodes[i];
        w = w.compose(affine(Mat4::from_trs(n.translation, n.rotation, n.scale)));
    }
    if !w.finite() {
        return Err("Nonfinite prop hand transform".into());
    }
    Ok(w)
}
fn euler_xyz(r: [f64; 3]) -> Affine64 {
    let (sx, cx) = (r[0] * 0.5).sin_cos();
    let (sy, cy) = (r[1] * 0.5).sin_cos();
    let (sz, cz) = (r[2] * 0.5).sin_cos();
    let q = [
        sx * cy * cz + cx * sy * sz,
        cx * sy * cz - sx * cy * sz,
        cx * cy * sz + sx * sy * cz,
        cx * cy * cz - sx * sy * sz,
    ];
    affine(Mat4::from_trs([0.; 3], q.map(|x| x as f32), [1.; 3]))
}
/// Exact source grip frame: palms down, forward +Z in the actual rest-world
/// rotation, mirrored X on the left, source along-hand/below-palm offsets.
/// `local` is also the transform for the original static GLB child in export.
pub fn mount(rig: &SkinnedRig, request: &PropRequest) -> Result<(usize, Affine64), String> {
    let names = rig
        .joint_names
        .iter()
        .map(|n| Some(n.as_str()))
        .collect::<Vec<_>>();
    let side = match request.side {
        PropSide::Left => HandSide::Left,
        PropSide::Right => HandSide::Right,
    };
    let bone =
        resolve_hand_bone(&names, side).ok_or("Selected model does not expose that hand bone")?;
    let hand = *rig
        .joint_nodes
        .get(bone)
        .ok_or("Missing actual hand node")?;
    let w = world(rig, hand)?;
    let mut cols = [
        [w.0[0], w.0[1], w.0[2]],
        [w.0[3], w.0[4], w.0[5]],
        [w.0[6], w.0[7], w.0[8]],
    ];
    let scales = cols.map(|c| dot(c, c).sqrt());
    if scales.iter().any(|s| !s.is_finite() || *s < 1e-8) {
        return Err("Degenerate actual hand scale".into());
    }
    for i in 0..3 {
        cols[i] = cols[i].map(|v| v / scales[i]);
    }
    if dot(cols[0], cols[1]).abs() > 1e-4
        || dot(cols[0], cols[2]).abs() > 1e-4
        || dot(cols[1], cols[2]).abs() > 1e-4
    {
        return Err("Sheared hand transform is not a valid native prop mount".into());
    }
    if dot(cross(cols[0], cols[1]), cols[2]) < 0. {
        cols[0] = cols[0].map(|v| -v);
    }
    let local_down = cols.map(|c| -c[1]);
    let local_forward = cols.map(|c| c[2]);
    let local_up = local_down.map(|v| -v);
    let local_right = cross(local_forward, local_up);
    let offset = props::mount_offset(&request.definition, request.family, request.side)
        .ok_or("Missing exact prop mount offsets")?;
    // Explore's canonical reference skeleton scale is 1.0; divide by actual
    // hand world scale, as the original PropsManager does.
    let factor = 1. / scales[0].max(1e-6);
    let t = std::array::from_fn::<_, 3, _>(|i| {
        factor * ((if i == 1 { offset.along_hand } else { 0. }) + offset.below_palm * local_down[i])
    });
    let basis = Affine64([
        local_right[0],
        local_right[1],
        local_right[2],
        local_forward[0],
        local_forward[1],
        local_forward[2],
        local_up[0],
        local_up[1],
        local_up[2],
        t[0],
        t[1],
        t[2],
    ]);
    let mirror = if request.side == PropSide::Left {
        -factor
    } else {
        factor
    };
    let scale = Affine64([mirror, 0., 0., 0., factor, 0., 0., 0., factor, 0., 0., 0.]);
    let local = basis.compose(euler_xyz(offset.rotation)).compose(scale);
    if !local.finite() {
        return Err("Nonfinite prop mount".into());
    }
    Ok((bone, local))
}
fn f32_checked(v: [f64; 3]) -> Result<[f32; 3], String> {
    let p = v.map(|v| v as f32);
    if p.iter().all(|v| v.is_finite()) {
        Ok(p)
    } else {
        Err("Prop geometry exceeds display range".into())
    }
}
fn normal(t: Affine64, n: [f64; 3]) -> Result<[f32; 3], String> {
    let a = t.inverse().ok_or("Singular prop transform")?.0;
    f32_checked(unit([
        a[0] * n[0] + a[1] * n[1] + a[2] * n[2],
        a[3] * n[0] + a[4] * n[1] + a[5] * n[2],
        a[6] * n[0] + a[7] * n[1] + a[8] * n[2],
    ])?)
}
/// Rigidly mount source primitives to one actual joint, maintaining base color,
/// texture sampler, UV and normal data. Root geometry and all skin nodes and
/// inverse bind matrices are untouched. Extra material parts use real draws.
pub fn append(rig: &mut SkinnedRig, requests: &[PropRequest]) -> Result<(), String> {
    if requests.len() > 2 {
        return Err("At most one prop per hand".into());
    }
    let mut parts = vec![];
    let mut side_seen = [false; 2];
    for req in requests {
        let side = usize::from(req.side == PropSide::Right);
        if side_seen[side] {
            return Err("Repeated prop side".into());
        }
        side_seen[side] = true;
        let (bone, local) = mount(rig, req)?;
        let bind = affine(
            *rig.inverse_bind
                .get(bone)
                .ok_or("Missing actual inverse bind")?,
        )
        .inverse()
        .ok_or("Singular actual hand bind")?;
        let transform = bind.compose(local).compose(Affine64::translation([
            0.,
            req.definition.model_offset_y,
            0.,
        ]));
        let model = ImportedModel::open(&req.asset)?;
        if model.stats.skins != 0 || model.stats.animations != 0 {
            return Err("Bundled prop must be static".into());
        }
        let geometry = model.geometry_preview()?;
        let material = SurfacePlan::from_static_prop(&model)?;
        let joint = u16::try_from(bone).map_err(|_| "Hand joint extent")?;
        let mut vertices = Vec::with_capacity(geometry.positions.len());
        for (p, n) in geometry.positions.iter().zip(&geometry.normals) {
            vertices.push(Vertex {
                position: f32_checked(transform.transform_point(*p))?,
                normal: normal(transform, *n)?,
                joints: [joint, 0, 0, 0],
                weights: [1., 0., 0., 0.],
                tex_coord: [0.; 2],
                pbr_uv: [[0.; 2]; 6],
                tangent: [0.; 4],
                color: [1.; 4],
            });
        }
        let mut indices = geometry.triangles.into_iter().flatten().collect::<Vec<_>>();
        let mut temp = SkinnedRig {
            vertices,
            indices: indices.clone(),
            primitive_count: 0,
            mesh_count: model.stats.meshes,
            material: rig.material.clone(),
            material_parts: vec![],
            joint_names: vec![],
            joint_nodes: vec![],
            inverse_bind: vec![],
            nodes: vec![],
            animation: None,
        };
        material.apply(&mut temp)?;
        // Negative determinant reverses triangle winding; preserve front-facing
        // surfaces after the original left-hand mirror, not a double-sided hack.
        let c = transform.0;
        let determinant = dot(
            cross([c[0], c[1], c[2]], [c[3], c[4], c[5]]),
            [c[6], c[7], c[8]],
        );
        for vertex in &mut temp.vertices {
            if vertex.tangent[3] != 0. {
                let [x, y, z, w] = vertex.tangent;
                let t = transform.transform_vector([x as f64, y as f64, z as f64]);
                let len = dot(t, t).sqrt();
                if !len.is_finite() || len <= 1e-12 {
                    return Err("Invalid transformed source prop tangent".into());
                }
                let t = f32_checked(t.map(|v| v / len))?;
                vertex.tangent = [t[0], t[1], t[2], if determinant < 0. { -w } else { w }];
            }
        }
        if determinant < 0. {
            for tri in indices.as_chunks_mut::<3>().0 {
                tri.swap(1, 2);
            }
        }
        temp.indices = indices;
        parts.push(temp);
    }
    if parts.is_empty() {
        return Ok(());
    }
    let total = parts
        .iter()
        .try_fold(rig.vertices.len(), |n, p| n.checked_add(p.vertices.len()))
        .ok_or("Prop vertex overflow")?;
    if total > 1_000_000 {
        return Err("Prop vertex budget".into());
    }
    if rig.material_parts.is_empty() {
        rig.material_parts.push(MaterialPart {
            indices: 0..rig.indices.len(),
            material: rig.material.clone(),
        });
    }
    for prop in parts {
        let vbase = u32::try_from(rig.vertices.len()).map_err(|_| "Prop vertex base")?;
        let ibase = rig.indices.len();
        if rig
            .vertices
            .len()
            .checked_add(prop.vertices.len())
            .is_none_or(|n| n > 1_000_000)
        {
            return Err("Prop vertex budget".into());
        }
        rig.vertices.extend(prop.vertices);
        for i in prop.indices {
            rig.indices
                .push(vbase.checked_add(i).ok_or("Prop index overflow")?);
        }
        for p in prop.material_parts {
            rig.material_parts.push(MaterialPart {
                indices: (ibase + p.indices.start)..(ibase + p.indices.end),
                material: p.material,
            });
        }
        rig.primitive_count += prop.primitive_count;
        rig.mesh_count += prop.mesh_count;
    }
    Ok(())
}

// Full model GLB retains the actual prop GLB graph under the resolved hand bone.
// This is distinct from the renderer's rigid single-joint preview adapter.
// Preserve static morph targets, material factors, encoded images and exact
// source accessor bytes; do not flatten them into the character skin.
fn glb_index(v: &serde_json::Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or("Invalid prop GLB index".into())
}
fn remap(v: &mut serde_json::Value, base: usize) -> Result<(), String> {
    *v = serde_json::json!(base
        .checked_add(glb_index(v)?)
        .ok_or("Prop GLB index overflow")?);
    Ok(())
}
fn optional_index(v: &mut serde_json::Value, key: &str, base: usize) -> Result<(), String> {
    if let Some(v) = v.get_mut(key) {
        remap(v, base)?;
    }
    Ok(())
}
// Source accessors have already passed canonical strict scene decode. Keep
// their original storage and rebase every view reference (including sparse
// indices and values); never expand or reinterpret normalized source bytes.
fn remap_accessor_views(
    accessor: &mut serde_json::Value,
    view_base: usize,
    source_view_count: usize,
) -> Result<(), String> {
    let checked = |v: &mut serde_json::Value| -> Result<(), String> {
        if glb_index(v)? >= source_view_count {
            return Err("Prop accessor references missing source bufferView".into());
        }
        remap(v, view_base)
    };
    if let Some(v) = accessor.get_mut("bufferView") {
        checked(v)?;
    }
    if let Some(sparse) = accessor.get_mut("sparse") {
        for key in ["indices", "values"] {
            let view = sparse
                .get_mut(key)
                .and_then(|part| part.get_mut("bufferView"))
                .ok_or("Prop sparse accessor is missing a source bufferView")?;
            checked(view)?;
        }
    }
    Ok(())
}
fn arr_len(doc: &serde_json::Value, key: &str) -> usize {
    doc[key].as_array().map_or(0, Vec::len)
}
fn append_rows(
    doc: &mut serde_json::Value,
    key: &str,
    rows: Vec<serde_json::Value>,
) -> Result<(), String> {
    if rows.is_empty() {
        return Ok(());
    }
    if doc.get(key).is_none() {
        doc[key] = serde_json::json!([]);
    }
    doc[key]
        .as_array_mut()
        .ok_or("Invalid model GLB array")?
        .extend(rows);
    Ok(())
}
fn rows(doc: &serde_json::Value, key: &str) -> Vec<serde_json::Value> {
    doc[key].as_array().cloned().unwrap_or_default()
}
fn matrix16(m: Affine64) -> [f64; 16] {
    let a = m.0;
    [
        a[0], a[1], a[2], 0., a[3], a[4], a[5], 0., a[6], a[7], a[8], 0., a[9], a[10], a[11], 1.,
    ]
}
pub fn append_to_export(model: &[u8], requests: &[PropRequest]) -> Result<Vec<u8>, String> {
    use serde_json::{json, Value};
    if requests.is_empty() {
        return Ok(model.to_vec());
    }
    if requests.len() > 2 {
        return Err("At most one export prop per hand".into());
    }
    let actual = SkinnedRig::load_bytes(model, None).map_err(|e| e.to_string())?;
    let (mut target, mut bin) =
        m2m_glb::materialize_contained_glb(model, 64 * 1024 * 1024).map_err(|e| e.to_string())?;
    let before = m2m_glb_scene::decode(model, &m2m_glb_scene::ImportLimits::default())
        .map_err(|e| e.to_string())?;
    let mut added_meshes = 0usize;
    let mut used = [false; 2];
    for req in requests {
        let side = usize::from(req.side == PropSide::Right);
        if used[side] {
            return Err("Duplicate export prop side".into());
        }
        used[side] = true;
        let (joint, local) = mount(&actual, req)?;
        let name = actual
            .joint_names
            .get(joint)
            .ok_or("Missing actual hand identity")?;
        let candidates = target["skins"]
            .as_array()
            .ok_or("Model skin missing")?
            .iter()
            .flat_map(|s| s["joints"].as_array().into_iter().flatten())
            .map(glb_index)
            .collect::<Result<std::collections::BTreeSet<_>, _>>()?;
        let found = candidates
            .into_iter()
            .filter(|i| target["nodes"][*i]["name"].as_str() == Some(name))
            .collect::<Vec<_>>();
        if found.len() != 1 {
            return Err("Ambiguous exported prop parent hand".into());
        }
        let hand = found[0];
        let source_bytes = crate::display_export::bounded(&req.asset)?;
        let (source, bytes) = m2m_glb::materialize_contained_glb(&source_bytes, 64 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        let src = &source;
        let checked = m2m_glb_scene::decode(&source_bytes, &m2m_glb_scene::ImportLimits::default())
            .map_err(|e| e.to_string())?;
        if !checked.scene().skins.is_empty()
            || !checked.scene().clips.is_empty()
            || src.get("extensionsUsed").is_some()
            || src.get("extensionsRequired").is_some()
        {
            return Err("Prop source requires unsupported extra runtime graph features".into());
        }
        let scenes = src["scenes"].as_array().ok_or("Missing prop scenes")?;
        let active = src.get("scene").map(glb_index).transpose()?.unwrap_or(0);
        if scenes.get(active).is_none()
            || scenes.iter().enumerate().any(|(i, s)| {
                i != active && s["nodes"].as_array().is_some_and(|roots| !roots.is_empty())
            })
        {
            return Err("Prop source has ambiguous nonempty alternate scene".into());
        }
        // Every actual bundled prop has an explicit active scene 1 and empty
        // thumbnail scene 0. Preserve the active root graph, not the empty
        // thumbnail placeholder or an assumed scene-zero root.
        let view_base = arr_len(&target, "bufferViews");
        let acc_base = arr_len(&target, "accessors");
        let image_base = arr_len(&target, "images");
        let sampler_base = arr_len(&target, "samplers");
        let tex_base = arr_len(&target, "textures");
        let mat_base = arr_len(&target, "materials");
        let mesh_base = arr_len(&target, "meshes");
        let node_base = arr_len(&target, "nodes");
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        let byte_base = bin.len();
        if byte_base
            .checked_add(bytes.len())
            .is_none_or(|n| n > 64 * 1024 * 1024)
        {
            return Err("Prop export exceeds binary budget".into());
        }
        bin.extend_from_slice(&bytes);
        let mut views = rows(src, "bufferViews");
        for v in &mut views {
            if v["buffer"] != 0 {
                return Err("Prop source uses external buffer".into());
            }
            let off = v.get("byteOffset").map(glb_index).transpose()?.unwrap_or(0);
            v["byteOffset"] = json!(byte_base
                .checked_add(off)
                .ok_or("Prop view offset overflow")?);
        }
        let mut accessors = rows(src, "accessors");
        for a in &mut accessors {
            remap_accessor_views(a, view_base, views.len())?;
        }
        let mut images = rows(src, "images");
        for i in &mut images {
            if i.get("uri").is_some() {
                return Err("Prop image is not contained".into());
            }
            optional_index(i, "bufferView", view_base)?;
        }
        let mut textures = rows(src, "textures");
        for t in &mut textures {
            optional_index(t, "source", image_base)?;
            optional_index(t, "sampler", sampler_base)?;
        }
        let mut materials = rows(src, "materials");
        for m in &mut materials {
            for k in ["normalTexture", "occlusionTexture", "emissiveTexture"] {
                if let Some(t) = m.get_mut(k) {
                    optional_index(t, "index", tex_base)?;
                }
            }
            if let Some(pbr) = m.get_mut("pbrMetallicRoughness") {
                for k in ["baseColorTexture", "metallicRoughnessTexture"] {
                    if let Some(t) = pbr.get_mut(k) {
                        optional_index(t, "index", tex_base)?;
                    }
                }
            }
        }
        let mut meshes = rows(src, "meshes");
        for m in &mut meshes {
            for primitive in m["primitives"]
                .as_array_mut()
                .ok_or("Missing prop primitives")?
            {
                for v in primitive["attributes"]
                    .as_object_mut()
                    .ok_or("Missing prop attributes")?
                    .values_mut()
                {
                    remap(v, acc_base)?;
                }
                optional_index(primitive, "indices", acc_base)?;
                optional_index(primitive, "material", mat_base)?;
                if let Some(targets) = primitive.get_mut("targets") {
                    for target in targets.as_array_mut().ok_or("Invalid prop morph targets")? {
                        for v in target
                            .as_object_mut()
                            .ok_or("Invalid prop morph target")?
                            .values_mut()
                        {
                            remap(v, acc_base)?;
                        }
                    }
                }
            }
        }
        let mut nodes = rows(src, "nodes");
        for n in &mut nodes {
            if n.get("skin").is_some() || n.get("camera").is_some() {
                return Err("Nonstatic prop node refused".into());
            }
            optional_index(n, "mesh", mesh_base)?;
            if let Some(children) = n.get_mut("children") {
                for c in children.as_array_mut().ok_or("Invalid prop children")? {
                    remap(c, node_base)?;
                }
            }
        }
        let roots = src["scenes"][active]["nodes"]
            .as_array()
            .ok_or("Prop scene has no roots")?
            .iter()
            .map(|n| {
                Ok(json!(node_base
                    .checked_add(glb_index(n)?)
                    .ok_or("Prop root index overflow")?))
            })
            .collect::<Result<Vec<Value>, String>>()?;
        let wrapper = node_base + nodes.len();
        let model_offset = wrapper + 1;
        nodes.push(json!({"name":format!("prop_{}_{:?}",req.definition.id,req.side),"matrix":matrix16(local),"children":[model_offset],"extras":{"is_mesh2motion_prop":true}}));
        nodes.push(json!({"name":"Prop model offset","translation":[0.,req.definition.model_offset_y,0.],"children":roots}));
        added_meshes += meshes.len();
        for (k, v) in [
            ("bufferViews", views),
            ("accessors", accessors),
            ("samplers", rows(src, "samplers")),
            ("images", images),
            ("textures", textures),
            ("materials", materials),
            ("meshes", meshes),
            ("nodes", nodes),
        ] {
            append_rows(&mut target, k, v)?;
        }
        if target["nodes"][hand].get("children").is_none() {
            target["nodes"][hand]["children"] = json!([]);
        }
        target["nodes"][hand]["children"]
            .as_array_mut()
            .ok_or("Invalid actual hand child array")?
            .push(json!(wrapper));
    }
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    target["buffers"][0]["byteLength"] = json!(bin.len());
    let result = crate::full_glb_export::encode(&target, &bin)?;
    let after = m2m_glb_scene::decode(&result, &m2m_glb_scene::ImportLimits::default())
        .map_err(|e| format!("Full prop export verification: {e}"))?;
    if after.scene().skins.len() != before.scene().skins.len()
        || after.scene().clips.len() != before.scene().clips.len()
        || after.scene().meshes.len() != before.scene().meshes.len() + added_meshes
    {
        return Err("Prop export changed original skin or animation inventory".into());
    }
    Ok(result)
}
