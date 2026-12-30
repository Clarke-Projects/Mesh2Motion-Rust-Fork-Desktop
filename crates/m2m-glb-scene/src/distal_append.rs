//! Non-destructive, append-only distal joint refinement for one contained GLB skin.
//!
//! The host explicitly selects immutable source vertex IDs, a terminal skin
//! joint and desired offsets in the donor's local coordinates. No geometry
//! inference, automatic weight redistribution, source I/O, or acceptance is
//! performed. New joints have constant translation and identity rotation/scale.
//! If P(t) is the original donor's world and B its inverse bind, a descendant
//! with cumulative translation A satisfies P(t) A A^-1 B = P(t) B for *all*
//! original authored poses, including nonuniform scales. Only donor influence
//! lanes can be reassigned. Existing animation bytes are not touched. The
//! Float32 inverse bind storage is checked against the exact f64 algebra and
//! its local matrix residual reported; actual rendered validation is separate.
//! Internal (non-leaf) insertion deliberately not supported by this adapter.
use super::{array, bad, decode, limit, required_index, unsupported, ImportError, ImportLimits};
use m2m_glb::{parse_glb_strict, read_accessor, Glb};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const AT: &str = "/distal-append";
const MAX_JOINTS: usize = 256;
const MAX_APPEND: usize = 32;
const MAX_SELECTED_ROWS: usize = 200_000;
const MAX_PRIMITIVES: usize = 128;
const MAX_REVIEWED_PRIMITIVE_ROWS: usize = 1_000_000;

#[derive(Clone, Debug)]
pub struct DistalJoint {
    /// Explicit new display name, unique against all original and new nodes.
    pub name: String,
    /// Relative to the preceding joint; first is in original donor local space.
    pub offset: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VertexTransfer {
    /// Source accessor row (not expanded triangle corner).
    pub vertex: u32,
    /// Zero-based index into the explicitly appended joint sequence.
    pub new_joint: usize,
}

#[derive(Clone, Debug)]
pub struct ConfirmedRegion {
    /// Primitive index in the sole selected skinned mesh.
    pub primitive: usize,
    /// Exact explicitly reviewed source vertex rows. May include rows that
    /// stay unchanged. These are selection evidence, not semantic inference.
    pub vertices: Vec<u32>,
    pub transfers: Vec<VertexTransfer>,
}

#[derive(Clone, Debug)]
pub struct DistalAppendRequest {
    pub mesh_node: usize,
    pub leaf_node: usize,
    pub joints: Vec<DistalJoint>,
    pub regions: Vec<ConfirmedRegion>,
}

#[derive(Clone, Debug)]
pub struct DistalAppendPreview {
    pub bytes: Vec<u8>,
    pub donor_slot: usize,
    pub appended_nodes: Vec<usize>,
    pub appended_slots: Vec<usize>,
    pub reassigned_rows: usize,
    /// Maximum absolute donor-local affine translation residual after the
    /// new inverse binds are serialized to f32; not a world-space motion bound.
    pub max_local_matrix_residual: f64,
}

type Result<T> = std::result::Result<T, ImportError>;
fn u32word(data: &[u8], at: usize) -> Result<u32> {
    let v = data
        .get(at..at.checked_add(4).ok_or_else(|| limit(AT))?)
        .ok_or_else(|| bad(AT, "truncated GLB envelope"))?;
    Ok(u32::from_le_bytes(
        v.try_into().map_err(|_| bad(AT, "truncated envelope"))?,
    ))
}
/// Extract only the original raw BIN payload AFTER strict codec validation.
/// Do not use the possibly materialized meshopt buffer as source bytes.
fn raw_bin(data: &[u8]) -> Result<&[u8]> {
    let json_len = u32word(data, 12)? as usize;
    let bin_header = 20usize.checked_add(json_len).ok_or_else(|| limit(AT))?;
    let bin_len = u32word(data, bin_header)? as usize;
    if u32word(data, 16)? != 0x4e4f534a || u32word(data, bin_header + 4)? != 0x004e4942 {
        return Err(unsupported(AT, "strict JSON+BIN GLB required"));
    }
    let start = bin_header.checked_add(8).ok_or_else(|| limit(AT))?;
    let end = start.checked_add(bin_len).ok_or_else(|| limit(AT))?;
    if end != data.len() {
        return Err(bad(AT, "unexpected GLB trailing chunks"));
    }
    data.get(start..end).ok_or_else(|| bad(AT, "truncated BIN"))
}
fn idx(v: &Value) -> Result<usize> {
    v.as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or_else(|| bad(AT, "invalid index"))
}
fn arr_mut<'a>(v: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>> {
    v.get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| bad(AT, "missing array"))
}
fn plain_accessor(
    glb: &Glb,
    index: usize,
    shape: &str,
    components: &[u64],
) -> Result<(usize, u64)> {
    let a = array(glb.json(), "accessors", AT)?
        .get(index)
        .ok_or_else(|| bad(AT, "accessor index"))?;
    if a.get("sparse").is_some()
        || a.get("extensions").is_some()
        || a["type"].as_str() != Some(shape)
        || a["normalized"].as_bool().unwrap_or(false)
    {
        return Err(unsupported(AT, "only dense unnormalized source attributes"));
    }
    let component = a["componentType"]
        .as_u64()
        .filter(|x| components.contains(x))
        .ok_or_else(|| unsupported(AT, "unsupported source accessor component type"))?;
    let view = array(glb.json(), "bufferViews", AT)?
        .get(required_index(a, "bufferView", AT)?)
        .ok_or_else(|| bad(AT, "missing source buffer view"))?;
    if view.get("extensions").is_some() || required_index(view, "buffer", AT)? != 0 {
        return Err(unsupported(AT, "compressed or external source accessor"));
    }
    Ok((required_index(a, "count", AT)?, component))
}
fn append_view(
    doc: &mut Value,
    bin: &mut Vec<u8>,
    raw: &[u8],
    count: usize,
    shape: &str,
    component: u64,
    max: usize,
) -> Result<usize> {
    let padding = (4 - bin.len() % 4) % 4;
    if bin
        .len()
        .checked_add(padding)
        .and_then(|n| n.checked_add(raw.len()))
        .is_none_or(|n| n > max)
    {
        return Err(limit(AT));
    }
    bin.resize(bin.len() + padding, 0);
    let offset = bin.len();
    bin.extend_from_slice(raw);
    let views = arr_mut(doc, "bufferViews")?;
    let view = views.len();
    views.push(json!({"buffer":0,"byteOffset":offset,"byteLength":raw.len()}));
    let accessors = arr_mut(doc, "accessors")?;
    let i = accessors.len();
    accessors.push(json!({"bufferView":view,"componentType":component,"count":count,"type":shape}));
    Ok(i)
}
fn pack(mut doc: Value, mut bin: Vec<u8>, limits: &ImportLimits) -> Result<Vec<u8>> {
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut metadata = serde_json::to_vec(&doc).map_err(|_| bad(AT, "GLB serialization"))?;
    metadata.resize(metadata.len() + (4 - metadata.len() % 4) % 4, b' ');
    bin.resize(bin.len() + (4 - bin.len() % 4) % 4, 0);
    let total = 28usize
        .checked_add(metadata.len())
        .and_then(|x| x.checked_add(bin.len()))
        .filter(|x| *x <= limits.codec.input_bytes && *x <= u32::MAX as usize)
        .ok_or_else(|| limit(AT))?;
    if metadata.len() > limits.codec.json_bytes {
        return Err(limit(AT));
    }
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    for w in [2, total as u32, metadata.len() as u32, 0x4e4f534a] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&metadata);
    for w in [bin.len() as u32, 0x004e4942] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&bin);
    Ok(out)
}
fn invertible_affine(m: [f32; 16]) -> bool {
    if m.iter().any(|v| !v.is_finite()) || [m[3], m[7], m[11], m[15]] != [0., 0., 0., 1.] {
        return false;
    }
    let mut c = [[0.; 3]; 3];
    for i in 0..3 {
        let v = [m[i * 4], m[i * 4 + 1], m[i * 4 + 2]].map(f64::from);
        let s = v.iter().map(|v| v.abs()).fold(0., f64::max);
        if s == 0. {
            return false;
        }
        c[i] = v.map(|v| v / s);
    }
    let d = c[0][0] * (c[1][1] * c[2][2] - c[1][2] * c[2][1])
        - c[0][1] * (c[1][0] * c[2][2] - c[1][2] * c[2][0])
        + c[0][2] * (c[1][0] * c[2][1] - c[1][1] * c[2][0]);
    d.is_finite() && d.abs() > 1e-12
}
struct Rows {
    primitive: usize,
    component: u64,
    original: Vec<[u16; 4]>,
    edited: Vec<[u16; 4]>,
    replaced: usize,
}

/// Stage a new private GLB; the caller must bind the request to its accepted
/// immutable source fingerprint and explicit region review. Nothing is written
/// and no owner/session state is changed by this function.
pub fn preview_distal_append(
    bytes: &[u8],
    request: &DistalAppendRequest,
    limits: &ImportLimits,
) -> Result<DistalAppendPreview> {
    if request.joints.is_empty()
        || request.joints.len() > MAX_APPEND
        || request.regions.is_empty()
        || request.regions.len() > MAX_PRIMITIVES
    {
        return Err(bad(
            AT,
            "explicit bounded joint and region selection required",
        ));
    }
    // Complete canonical source validation also proves ordinary glTF semantics,
    // graph integrity, actual skin references, materials, original clips etc.
    drop(decode(bytes, limits)?);
    let glb = parse_glb_strict(bytes, &limits.codec).map_err(ImportError::Decode)?;
    let source = glb.json();
    let buffers = array(source, "buffers", AT)?;
    if buffers.len() != 1 || buffers[0].get("uri").is_some() {
        return Err(unsupported(AT, "one contained source buffer required"));
    }
    let skins = array(source, "skins", AT)?;
    if skins.len() != 1 {
        return Err(unsupported(AT, "one unambiguous source skin required"));
    }
    let nodes = array(source, "nodes", AT)?;
    let old_count = nodes.len();
    let leaf = nodes
        .get(request.leaf_node)
        .ok_or_else(|| bad(AT, "unknown terminal joint"))?;
    if !array(leaf, "children", AT)?.is_empty()
        || leaf.get("mesh").is_some()
        || leaf.get("skin").is_some()
        || leaf.get("matrix").is_some()
    {
        return Err(unsupported(
            AT,
            "append requires an uninstanced terminal TRS joint",
        ));
    }
    let target = nodes
        .get(request.mesh_node)
        .ok_or_else(|| bad(AT, "unknown mesh instance"))?;
    if required_index(target, "skin", AT)? != 0 {
        return Err(bad(AT, "mesh instance is not bound to sole skin"));
    }
    let mesh = required_index(target, "mesh", AT)?;
    if nodes.iter().enumerate().any(|(i, n)| {
        i != request.mesh_node
            && (n.get("skin").is_some() || n["mesh"].as_u64() == Some(mesh as u64))
    }) {
        return Err(unsupported(
            AT,
            "shared or multiply instanced source mesh/skin",
        ));
    }
    let joints = array(&skins[0], "joints", AT)?
        .iter()
        .map(idx)
        .collect::<Result<Vec<_>>>()?;
    let donor_slot = joints
        .iter()
        .position(|&i| i == request.leaf_node)
        .ok_or_else(|| bad(AT, "terminal node is not a skin joint"))?;
    if joints
        .len()
        .checked_add(request.joints.len())
        .is_none_or(|n| n > MAX_JOINTS)
    {
        return Err(limit(AT));
    }
    let slots = joints
        .iter()
        .enumerate()
        .map(|(i, &n)| (n, i))
        .collect::<BTreeMap<_, _>>();
    let mut parents = BTreeMap::new();
    for (p, node) in nodes.iter().enumerate() {
        for c in array(node, "children", AT)? {
            parents.insert(idx(c)?, p);
        }
    }
    if joints
        .iter()
        .filter(|&&n| parents.get(&n).and_then(|p| slots.get(p)).is_none())
        .count()
        != 1
    {
        return Err(unsupported(
            AT,
            "one directly connected parent-first skin hierarchy required",
        ));
    }
    if joints.iter().enumerate().any(|(i, n)| {
        parents
            .get(n)
            .and_then(|p| slots.get(p))
            .is_some_and(|p| *p >= i)
    }) {
        return Err(unsupported(AT, "source skin must already be parent-first"));
    }
    let mut names = nodes
        .iter()
        .filter_map(|n| n["name"].as_str())
        .collect::<BTreeSet<_>>();
    for j in &request.joints {
        let n = j.name.as_str();
        if n.trim() != n
            || n.is_empty()
            || n.len() > 128
            || n.chars().any(char::is_control)
            || !names.insert(n)
            || j.offset.iter().any(|v| !v.is_finite())
            || j.offset == [0.; 3]
        {
            return Err(bad(
                AT,
                "distinct explicit name and finite nonzero offset required",
            ));
        }
    }
    let ib = required_index(&skins[0], "inverseBindMatrices", AT)?;
    let (ib_count, _) = plain_accessor(&glb, ib, "MAT4", &[5126])?;
    if ib_count != joints.len() {
        return Err(bad(AT, "inverse bind count mismatch"));
    }
    let ib_values = read_accessor(&glb, ib)?;
    let donor = ib_values.mat4(donor_slot)?;
    if !invertible_affine(donor) {
        return Err(unsupported(AT, "singular or nonaffine donor inverse bind"));
    }
    let mut ib_raw = Vec::with_capacity((joints.len() + request.joints.len()) * 64);
    for i in 0..joints.len() {
        for v in ib_values.mat4(i)? {
            ib_raw.extend_from_slice(&v.to_le_bytes());
        }
    }
    let mut cumulative = [0.; 3];
    let mut expected_ib = Vec::new();
    let mut max_residual = 0f64;
    for j in &request.joints {
        for (total, offset) in cumulative.iter_mut().zip(j.offset) {
            *total += f64::from(offset);
        }
        let mut matrix = donor;
        for i in 0..3 {
            matrix[12 + i] = (f64::from(donor[12 + i]) - cumulative[i]) as f32;
            let residual =
                (f64::from(matrix[12 + i]) + cumulative[i] - f64::from(donor[12 + i])).abs();
            let scale = 1f64.max(f64::from(donor[12 + i]).abs());
            if !residual.is_finite() || residual > 1e-6 * scale {
                return Err(unsupported(
                    AT,
                    "append inverse bind f32 residual exceeds donor-local tolerance",
                ));
            }
            max_residual = max_residual.max(residual);
        }
        expected_ib.push(matrix);
        for v in matrix {
            ib_raw.extend_from_slice(&v.to_le_bytes());
        }
    }
    let primitives = array(
        array(source, "meshes", AT)?
            .get(mesh)
            .ok_or_else(|| bad(AT, "unknown mesh"))?,
        "primitives",
        AT,
    )?;
    if primitives.is_empty() || primitives.len() > MAX_PRIMITIVES {
        return Err(limit(AT));
    }
    let mut regions = BTreeMap::new();
    let mut selected_count = 0usize;
    for region in &request.regions {
        selected_count = selected_count
            .checked_add(region.vertices.len())
            .filter(|n| *n <= MAX_SELECTED_ROWS)
            .ok_or_else(|| limit(AT))?;
        if region.vertices.is_empty()
            || region.primitive >= primitives.len()
            || regions.insert(region.primitive, region).is_some()
        {
            return Err(bad(AT, "duplicate or empty confirmed region"));
        }
    }
    let mut edits = Vec::new();
    let mut selected_donor_support = false;
    let mut reviewed_rows = 0usize;
    for (pi, prim) in primitives.iter().enumerate() {
        if prim.get("targets").is_some() {
            return Err(unsupported(AT, "morph skin append profile not qualified"));
        }
        let attrs = prim["attributes"]
            .as_object()
            .ok_or_else(|| bad(AT, "missing attributes"))?;
        if attrs.keys().any(|k| {
            (k.starts_with("JOINTS_") && k != "JOINTS_0")
                || (k.starts_with("WEIGHTS_") && k != "WEIGHTS_0")
        }) {
            return Err(unsupported(
                AT,
                "only an exact four-influence skin set is supported",
            ));
        }
        let ji = required_index(&prim["attributes"], "JOINTS_0", AT)?;
        let wi = required_index(&prim["attributes"], "WEIGHTS_0", AT)?;
        let (count, component) = plain_accessor(&glb, ji, "VEC4", &[5121, 5123])?;
        let (wc, _) = plain_accessor(&glb, wi, "VEC4", &[5126])?;
        if count != wc {
            return Err(bad(AT, "joint/weight row count mismatch"));
        }
        let Some(region) = regions.get(&pi) else {
            continue;
        };
        reviewed_rows = reviewed_rows
            .checked_add(count)
            .filter(|n| *n <= MAX_REVIEWED_PRIMITIVE_ROWS)
            .ok_or_else(|| limit(AT))?;
        let verified = region.vertices.iter().copied().collect::<BTreeSet<_>>();
        if verified.len() != region.vertices.len() || verified.iter().any(|&v| v as usize >= count)
        {
            return Err(bad(AT, "invalid or duplicate confirmed source row"));
        }
        let mut replacements = BTreeMap::new();
        for tr in &region.transfers {
            if !verified.contains(&tr.vertex)
                || tr.new_joint >= request.joints.len()
                || replacements.insert(tr.vertex, tr.new_joint).is_some()
            {
                return Err(bad(
                    AT,
                    "transfer outside confirmed region or duplicate source row",
                ));
            }
        }
        let ja = read_accessor(&glb, ji)?;
        let wa = read_accessor(&glb, wi)?;
        let mut original = Vec::with_capacity(count);
        let mut edited = Vec::with_capacity(count);
        for i in 0..count {
            let row = ja.u16_4(i)?;
            let w = wa.float4(i)?;
            if w.iter().any(|v| !v.is_finite() || *v < 0.)
                || row.iter().any(|&j| j as usize >= joints.len())
            {
                return Err(bad(AT, "invalid source influence row"));
            }
            let mut donor_lanes = (0..4).filter(|&k| row[k] as usize == donor_slot && w[k] > 0.);
            let donor_lane = donor_lanes.next();
            if verified.contains(&(i as u32)) && donor_lane.is_some() {
                selected_donor_support = true;
            }
            let mut next = row;
            if let Some(&j) = replacements.get(&(i as u32)) {
                if donor_lane.is_none() || donor_lanes.next().is_some() {
                    return Err(bad(
                        AT,
                        "selected transfer requires one positive donor lane",
                    ));
                }
                let slot = joints.len() + j;
                if component == 5121 && slot > u8::MAX as usize {
                    return Err(limit(AT));
                }
                next[donor_lane.ok_or_else(|| bad(AT, "missing donor lane"))?] = slot as u16;
            }
            original.push(row);
            edited.push(next);
        }
        if !replacements.is_empty() {
            edits.push(Rows {
                primitive: pi,
                component,
                original,
                edited,
                replaced: replacements.len(),
            });
        }
    }
    if !selected_donor_support {
        return Err(bad(
            AT,
            "confirmed region has no actual positive donor influence",
        ));
    }
    let raw = raw_bin(bytes)?;
    let mut bin = raw.to_vec();
    let mut doc = source.clone();
    let new_ib = append_view(
        &mut doc,
        &mut bin,
        &ib_raw,
        joints.len() + request.joints.len(),
        "MAT4",
        5126,
        limits.codec.input_bytes,
    )?;
    doc["skins"][0]["inverseBindMatrices"] = json!(new_ib);
    let appended_nodes = (old_count..old_count + request.joints.len()).collect::<Vec<_>>();
    let appended_slots = (joints.len()..joints.len() + request.joints.len()).collect::<Vec<_>>();
    for &node in &appended_nodes {
        arr_mut(&mut doc["skins"][0], "joints")?.push(json!(node));
    }
    doc["nodes"][request.leaf_node]["children"] = json!([appended_nodes[0]]);
    for (i, j) in request.joints.iter().enumerate() {
        let mut node = json!({"name":j.name,"translation":j.offset});
        if i + 1 < appended_nodes.len() {
            node["children"] = json!([appended_nodes[i + 1]]);
        }
        arr_mut(&mut doc, "nodes")?.push(node);
    }
    let mut new_attrs = Vec::new();
    let mut reassigned_rows = 0;
    for edit in &edits {
        let mut payload = Vec::new();
        for row in &edit.edited {
            for &slot in row {
                if edit.component == 5121 {
                    payload.push(slot as u8);
                } else {
                    payload.extend_from_slice(&slot.to_le_bytes());
                }
            }
        }
        let a = append_view(
            &mut doc,
            &mut bin,
            &payload,
            edit.edited.len(),
            "VEC4",
            edit.component,
            limits.codec.input_bytes,
        )?;
        doc["meshes"][mesh]["primitives"][edit.primitive]["attributes"]["JOINTS_0"] = json!(a);
        new_attrs.push(a);
        reassigned_rows += edit.replaced;
    }
    let result = pack(doc, bin, limits)?;
    // Complete candidate decode, and verify output actually preserves the raw
    // BIN prefix. Original JSON nodes/clips/materials and all old accessor/view
    // records were copied verbatim except the explicitly described references.
    drop(decode(&result, limits)?);
    if !raw_bin(&result)?.starts_with(raw) {
        return Err(bad(AT, "source BIN preservation failed"));
    }
    let check = parse_glb_strict(&result, &limits.codec).map_err(ImportError::Decode)?;
    let output = check.json();
    for key in [
        "animations",
        "materials",
        "textures",
        "images",
        "samplers",
        "scenes",
        "scene",
    ] {
        if source.get(key) != output.get(key) {
            return Err(bad(AT, "source metadata preservation failed"));
        }
    }
    let original_nodes = array(source, "nodes", AT)?;
    let output_nodes = array(output, "nodes", AT)?;
    for (i, old) in original_nodes.iter().enumerate() {
        let mut expected = old.clone();
        if i == request.leaf_node {
            expected["children"] = json!([appended_nodes[0]]);
        }
        if output_nodes.get(i) != Some(&expected) {
            return Err(bad(AT, "original joint graph changed"));
        }
    }
    for key in ["accessors", "bufferViews"] {
        let old = array(source, key, AT)?;
        if !array(output, key, AT)?.starts_with(old) {
            return Err(bad(AT, "source accession preservation failed"));
        }
    }
    let after = read_accessor(&check, new_ib)?;
    for i in 0..joints.len() {
        if after.mat4(i)?.map(f32::to_bits) != ib_values.mat4(i)?.map(f32::to_bits) {
            return Err(bad(AT, "original inverse binds changed"));
        }
    }
    for (slot, expected) in appended_slots.iter().zip(expected_ib) {
        if after.mat4(*slot)?.map(f32::to_bits) != expected.map(f32::to_bits) {
            return Err(bad(AT, "appended inverse bind readback mismatch"));
        }
    }
    for (edit, &accessor) in edits.iter().zip(&new_attrs) {
        let after = read_accessor(&check, accessor)?;
        let mut differences = 0;
        for (i, expected) in edit.edited.iter().enumerate() {
            let row = after.u16_4(i)?;
            if row != *expected {
                return Err(bad(AT, "edited joint row readback mismatch"));
            }
            if row != edit.original[i] {
                differences += 1;
            }
        }
        if differences != edit.replaced {
            return Err(bad(AT, "nonselected influence row changed"));
        }
    }
    Ok(DistalAppendPreview {
        bytes: result,
        donor_slot,
        appended_nodes,
        appended_slots,
        reassigned_rows,
        max_local_matrix_residual: max_residual,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use m2m_scene::{Affine64, BindingId, NodeId, PrimitiveId};
    fn floats<const N: usize>(
        doc: &mut Value,
        bin: &mut Vec<u8>,
        values: &[[f32; N]],
        ty: &str,
    ) -> usize {
        let raw = values
            .iter()
            .flatten()
            .flat_map(|x| x.to_le_bytes())
            .collect::<Vec<_>>();
        append_view(doc, bin, &raw, values.len(), ty, 5126, 1_000_000).unwrap()
    }
    fn fixture() -> Vec<u8> {
        let mut doc = json!({"asset":{"version":"2.0"},"buffers":[{"byteLength":0}],"bufferViews":[],"accessors":[]});
        let mut bin = Vec::new();
        let pos = floats(
            &mut doc,
            &mut bin,
            &[[0., 1., 0.], [1., 1., 0.], [0., 2., 0.]],
            "VEC3",
        );
        let uv = floats(&mut doc, &mut bin, &[[0., 0.], [1., 0.], [0., 1.]], "VEC2");
        let joints = append_view(
            &mut doc,
            &mut bin,
            &[0, 1, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
            3,
            "VEC4",
            5121,
            1_000_000,
        )
        .unwrap();
        let weights = floats(
            &mut doc,
            &mut bin,
            &[[0.25, 0.75, 0., 0.], [1., 0., 0., 0.], [0.5, 0.5, 0., 0.]],
            "VEC4",
        );
        let ib = floats(
            &mut doc,
            &mut bin,
            &[
                [
                    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
                ],
                [
                    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., -1., 0., 1.,
                ],
            ],
            "MAT4",
        );
        let times = floats(&mut doc, &mut bin, &[[0.], [1.]], "SCALAR");
        let scale = floats(&mut doc, &mut bin, &[[1., 1., 1.], [2., 3., 4.]], "VEC3");
        let rotate = floats(
            &mut doc,
            &mut bin,
            &[[0., 0., 0., 1.], [0., 0., 1., 0.]],
            "VEC4",
        );
        doc["nodes"] = json!([{"name":"root","children":[1]},{"name":"donor","translation":[0.,1.,0.]},{"name":"mesh","mesh":0,"skin":0}]);
        doc["skins"] = json!([{"name":"skin","joints":[0,1],"inverseBindMatrices":ib}]);
        doc["meshes"] = json!([{"primitives":[{"attributes":{"POSITION":pos,"TEXCOORD_0":uv,"JOINTS_0":joints,"WEIGHTS_0":weights},"material":0}]}]);
        doc["materials"] = json!([{"name":"untouched","pbrMetallicRoughness":{"baseColorFactor":[0.2,0.3,0.4,1.]}}]);
        doc["scenes"] = json!([{"nodes":[0,2]}]);
        doc["scene"] = json!(0);
        doc["animations"] = json!([{"name":"authored","samplers":[{"input":times,"output":scale},{"input":times,"output":rotate}],"channels":[{"sampler":0,"target":{"node":0,"path":"scale"}},{"sampler":1,"target":{"node":1,"path":"rotation"}}]}]);
        pack(doc, bin, &ImportLimits::default()).unwrap()
    }
    fn request() -> DistalAppendRequest {
        DistalAppendRequest {
            mesh_node: 2,
            leaf_node: 1,
            joints: vec![
                DistalJoint {
                    name: "extra_1".into(),
                    offset: [0., 0.5, 0.],
                },
                DistalJoint {
                    name: "extra_2".into(),
                    offset: [0., 0.25, 0.],
                },
            ],
            regions: vec![ConfirmedRegion {
                primitive: 0,
                vertices: vec![0, 1, 2],
                transfers: vec![
                    VertexTransfer {
                        vertex: 0,
                        new_joint: 0,
                    },
                    VertexTransfer {
                        vertex: 1,
                        new_joint: 1,
                    },
                ],
            }],
        }
    }
    #[test]
    fn exact_append_and_authorized_weight_transfer_preserve_original_motion() {
        let source = fixture();
        let limits = ImportLimits::default();
        let preview = preview_distal_append(&source, &request(), &limits).unwrap();
        assert_eq!(preview.appended_nodes, [3, 4]);
        assert_eq!(preview.appended_slots, [2, 3]);
        assert_eq!(preview.reassigned_rows, 2);
        assert_eq!(preview.max_local_matrix_residual, 0.);
        let original = decode(&source, &limits).unwrap();
        let changed = decode(&preview.bytes, &limits).unwrap();
        assert!(raw_bin(&preview.bytes)
            .unwrap()
            .starts_with(raw_bin(&source).unwrap()));
        assert_eq!(original.scene().clips.len(), changed.scene().clips.len());
        let g0 = parse_glb_strict(&source, &limits.codec).unwrap();
        let g1 = parse_glb_strict(&preview.bytes, &limits.codec).unwrap();
        assert_eq!(g0.json()["animations"], g1.json()["animations"]);
        assert_eq!(g0.json()["materials"], g1.json()["materials"]);
        assert_eq!(
            g0.json()["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"],
            g1.json()["meshes"][0]["primitives"][0]["attributes"]["WEIGHTS_0"]
        );
        assert_eq!(
            g0.json()["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"],
            g1.json()["meshes"][0]["primitives"][0]["attributes"]["TEXCOORD_0"]
        );
        let adapted_rows = read_accessor(
            &g1,
            idx(&g1.json()["meshes"][0]["primitives"][0]["attributes"]["JOINTS_0"]).unwrap(),
        )
        .unwrap();
        assert_eq!(adapted_rows.u16_4(0).unwrap(), [0, 2, 0, 0]);
        assert_eq!(adapted_rows.u16_4(1).unwrap(), [3, 0, 0, 0]);
        assert_eq!(adapted_rows.u16_4(2).unwrap(), [1, 0, 0, 0]);
        for i in 0..3 {
            assert_eq!(
                original.world(NodeId::new(i)),
                changed.world(NodeId::new(i))
            );
        }
        // Independently sample the two authored channels: nonuniform scale
        // linear on root and slerp from identity to a pi Z rotation on donor.
        for t in [0., 0.1, 0.25, 0.5, 0.75, 0.9, 1.] {
            let root = Affine64([
                1. + t,
                0.,
                0.,
                0.,
                1. + 2. * t,
                0.,
                0.,
                0.,
                1. + 3. * t,
                0.,
                0.,
                0.,
            ]);
            let (sin, cos) = (std::f64::consts::PI * t).sin_cos();
            let local = Affine64([cos, sin, 0., -sin, cos, 0., 0., 0., 1., 0., 1., 0.]);
            let donor = root.compose(local);
            let old = [root, donor, Affine64::IDENTITY];
            let j1 = donor.compose(Affine64::translation([0., 0.5, 0.]));
            let j2 = j1.compose(Affine64::translation([0., 0.25, 0.]));
            let new = [root, donor, Affine64::IDENTITY, j1, j2];
            for v in 0..3 {
                let a = original
                    .deform_point(BindingId::new(0), PrimitiveId::new(0), v, &old)
                    .unwrap();
                let b = changed
                    .deform_point(BindingId::new(0), PrimitiveId::new(0), v, &new)
                    .unwrap();
                for i in 0..3 {
                    assert!((a[i] - b[i]).abs() < 1e-12, "{t} {v} {a:?} {b:?}");
                }
            }
        }
    }
    #[test]
    fn rejects_nonterminal_duplicate_selection_and_non_donor_rows() {
        let source = fixture();
        let limits = ImportLimits::default();
        let mut r = request();
        r.leaf_node = 0;
        assert!(preview_distal_append(&source, &r, &limits).is_err());
        let mut r = request();
        r.joints[1].name = r.joints[0].name.clone();
        assert!(preview_distal_append(&source, &r, &limits).is_err());
        let mut r = request();
        r.regions[0].vertices = vec![0];
        assert!(preview_distal_append(&source, &r, &limits).is_err());
        let mut r = request();
        r.regions[0].transfers.push(VertexTransfer {
            vertex: 0,
            new_joint: 1,
        });
        assert!(preview_distal_append(&source, &r, &limits).is_err());
        let mut r = request();
        r.joints[0].offset = [0.; 3];
        assert!(preview_distal_append(&source, &r, &limits).is_err());
    }
}
