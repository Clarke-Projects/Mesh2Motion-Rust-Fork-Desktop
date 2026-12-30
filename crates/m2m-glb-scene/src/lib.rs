//! Strict contained GLB -> immutable scene. Uses the sole m2m-glb decoder;
//! no I/O, renderer, application ownership, or claim of byte-identical export.
mod geometry;
mod material;
mod motion;
mod topology;
mod distal_append;

pub use distal_append::{preview_distal_append, ConfirmedRegion, DistalAppendPreview, DistalAppendRequest, DistalJoint, VertexTransfer};

pub use material::project_gltf_dielectric;
pub use topology::{TopologyError, TriangleTopology};

use m2m_glb::{parse_glb_strict, read_accessor, Accessor, Glb, StrictGlbError, StrictLimits};
use m2m_scene::*;
use serde_json::Value;

#[derive(Debug)]
pub enum ImportError {
    Decode(StrictGlbError),
    Accessor(m2m_glb::GlbError),
    Malformed { at: String, reason: &'static str },
    Unsupported { at: String, reason: &'static str },
    ResourceLimit { at: String },
    Scene(SceneError),
}
impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Decode(e) => write!(f, "{e}"),
            Self::Accessor(e) => write!(f, "{e}"),
            Self::Malformed { at, reason } => write!(f, "malformed at {at}: {reason}"),
            Self::Unsupported { at, reason } => write!(f, "unsupported at {at}: {reason}"),
            Self::ResourceLimit { at } => write!(f, "resource limit at {at}"),
            Self::Scene(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ImportError {}
impl From<m2m_glb::GlbError> for ImportError {
    fn from(value: m2m_glb::GlbError) -> Self {
        Self::Accessor(value)
    }
}
type Result<T> = std::result::Result<T, ImportError>;
fn bad(at: &str, reason: &'static str) -> ImportError {
    ImportError::Malformed {
        at: at.into(),
        reason,
    }
}
fn unsupported(at: &str, reason: &'static str) -> ImportError {
    ImportError::Unsupported {
        at: at.into(),
        reason,
    }
}
fn limit(at: &str) -> ImportError {
    ImportError::ResourceLimit { at: at.into() }
}

/// Codec strictness and aggregate domain allocation budget are independent.
#[derive(Debug, Clone, Default)]
pub struct ImportLimits {
    pub codec: StrictLimits,
    pub scene: Limits,
}
#[derive(Default)]
struct Budget {
    records: usize,
    refs: usize,
    positions: usize,
    corners: usize,
    triangles: usize,
    attributes: usize,
    rows: usize,
    influences: usize,
    keys: usize,
    morph_targets: usize,
    morph_values: usize,
    encoded: usize,
    pixels: usize,
}
fn reserve(used: &mut usize, amount: usize, cap: usize, at: &str) -> Result<()> {
    *used = used
        .checked_add(amount)
        .filter(|n| *n <= cap)
        .ok_or_else(|| limit(at))?;
    Ok(())
}
pub fn decode(bytes: &[u8], limits: &ImportLimits) -> Result<ValidatedScene> {
    let glb = parse_glb_strict(bytes, &limits.codec).map_err(ImportError::Decode)?;
    let json = glb.json();
    if !array(json, "cameras", "/")?.is_empty() {
        return Err(unsupported(
            "/cameras",
            "camera objects are not represented",
        ));
    }
    let mut scene = Scene {
        source: SourceIdentity {
            format: "glTF".into(),
            version: "2.0".into(),
            content_sha256: None,
            space: Some(SourceSpace {
                right: Axis::PosX,
                up: Axis::PosY,
                forward: Axis::PosZ,
                unit_meters: 1.,
                frame_rate: None,
            }),
        },
        ..Scene::default()
    };
    let mut budget = Budget::default();
    let lim = &limits.scene;
    for key in [
        "scenes",
        "nodes",
        "meshes",
        "skins",
        "materials",
        "textures",
        "images",
        "samplers",
        "animations",
    ] {
        reserve(
            &mut budget.records,
            array(json, key, "/")?.len(),
            lim.records,
            key,
        )?;
    }
    if array(json, "nodes", "/")?.len() > lim.nodes {
        return Err(limit("/nodes"));
    }
    let assignments = nodes_and_roots(json, &mut scene, &mut budget, lim)?;
    material::map_materials(&glb, &mut scene, &mut budget, lim)?;
    motion::map_skins(&glb, &mut scene, &mut budget, lim)?;
    geometry::map_geometry(&glb, &mut scene, &assignments, &mut budget, lim)?;
    motion::map_animation(&glb, &mut scene, &mut budget, lim)?;
    scene.validate(lim).map_err(ImportError::Scene)
}

fn array<'a>(obj: &'a Value, key: &str, at: &str) -> Result<&'a [Value]> {
    match obj.get(key) {
        None => Ok(&[]),
        Some(v) => v
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| bad(at, "expected array")),
    }
}
fn object<'a>(v: &'a Value, at: &str) -> Result<&'a serde_json::Map<String, Value>> {
    v.as_object().ok_or_else(|| bad(at, "expected object"))
}
fn known(v: &Value, fields: &[&str], at: &str) -> Result<()> {
    for k in object(v, at)?.keys() {
        // extras is deliberately nonsemantic metadata, not imported scene data.
        if k != "extras" && !fields.contains(&k.as_str()) {
            return Err(unsupported(
                &format!("{at}/{k}"),
                "field not represented by this adapter profile",
            ));
        }
    }
    Ok(())
}
fn integer(v: &Value, at: &str) -> Result<usize> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| bad(at, "expected nonnegative integer"))
}
fn required_index(v: &Value, key: &str, at: &str) -> Result<usize> {
    integer(
        v.get(key)
            .ok_or_else(|| bad(at, "missing required index"))?,
        at,
    )
}
fn opt_index(v: &Value, key: &str, at: &str) -> Result<Option<usize>> {
    v.get(key).map(|v| integer(v, at)).transpose()
}
fn id(i: usize, count: usize, at: &str) -> Result<u32> {
    if i >= count {
        return Err(bad(at, "index outside referenced table"));
    }
    u32::try_from(i).map_err(|_| limit(at))
}
fn number(v: &Value, at: &str) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| bad(at, "expected finite number"))
}
fn optional_number(v: &Value, key: &str, at: &str) -> Result<Option<f64>> {
    v.get(key).map(|v| number(v, at)).transpose()
}
fn vecn<const N: usize>(v: &Value, at: &str) -> Result<[f64; N]> {
    let a = v
        .as_array()
        .filter(|a| a.len() == N)
        .ok_or_else(|| bad(at, "wrong vector shape"))?;
    let mut out = [0.; N];
    for (o, v) in out.iter_mut().zip(a) {
        *o = number(v, at)?;
    }
    Ok(out)
}
fn default_vector<const N: usize>(
    v: &Value,
    key: &str,
    default: [f64; N],
    at: &str,
) -> Result<[f64; N]> {
    v.get(key)
        .map(|v| vecn(v, at))
        .transpose()
        .map(|v| v.unwrap_or(default))
}
fn optional_bool(v: &Value, key: &str, at: &str) -> Result<bool> {
    v.get(key)
        .map(|v| v.as_bool().ok_or_else(|| bad(at, "expected boolean")))
        .transpose()
        .map(|v| v.unwrap_or(false))
}
fn name(v: &Value, at: &str) -> Result<String> {
    v.get("name")
        .map(|v| v.as_str().ok_or_else(|| bad(at, "expected name string")))
        .transpose()
        .map(|v| v.unwrap_or("").into())
}
fn affine(a: [f64; 16], at: &str) -> Result<Affine64> {
    if a[3] != 0. || a[7] != 0. || a[11] != 0. || a[15] != 1. {
        return Err(unsupported(at, "non-affine matrix"));
    }
    Ok(Affine64([
        a[0], a[1], a[2], a[4], a[5], a[6], a[8], a[9], a[10], a[12], a[13], a[14],
    ]))
}
fn trs(node: &Value, at: &str) -> Result<Affine64> {
    if let Some(matrix) = node.get("matrix") {
        if ["translation", "rotation", "scale"]
            .iter()
            .any(|k| node.get(k).is_some())
        {
            return Err(bad(at, "matrix and TRS both supplied"));
        }
        return affine(vecn(matrix, at)?, at);
    }
    let [x, y, z, w] = default_vector(node, "rotation", [0., 0., 0., 1.], at)?;
    let norm = x * x + y * y + z * z + w * w;
    if (norm - 1.).abs() > 1e-4 {
        return Err(bad(at, "nonunit node quaternion"));
    }
    let [sx, sy, sz] = default_vector(node, "scale", [1.; 3], at)?;
    let [tx, ty, tz] = default_vector(node, "translation", [0.; 3], at)?;
    // Exact authored xyzw -> column-vector R*S plus translation. No transform
    // flattening, unit conversion, axis flip or sign/scale normalization.
    Ok(Affine64([
        sx * (1. - 2. * (y * y + z * z)),
        sx * 2. * (x * y + z * w),
        sx * 2. * (x * z - y * w),
        sy * 2. * (x * y - z * w),
        sy * (1. - 2. * (x * x + z * z)),
        sy * 2. * (y * z + x * w),
        sz * 2. * (x * z + y * w),
        sz * 2. * (y * z - x * w),
        sz * (1. - 2. * (x * x + y * y)),
        tx,
        ty,
        tz,
    ]))
}

fn morph_weights(
    obj: &Value,
    budget: &mut Budget,
    lim: &Limits,
    at: &str,
) -> Result<Option<Vec<f64>>> {
    if let Some(value) = obj.get("weights") {
        let values = value
            .as_array()
            .ok_or_else(|| bad(at, "morph weights must be an array"))?;
        if values.is_empty() {
            return Err(bad(at, "explicit morph weights must be nonempty"));
        }
        reserve(&mut budget.morph_values, values.len(), lim.morph_values, at)?;
        Ok(Some(
            values
                .iter()
                .map(|v| number(v, at))
                .collect::<Result<_>>()?,
        ))
    } else {
        Ok(None)
    }
}

#[derive(Clone)]
struct Assignment {
    mesh: Option<MeshId>,
    skin: Option<SkinId>,
    morph_weights: Option<Vec<f64>>,
}
fn nodes_and_roots(
    json: &Value,
    scene: &mut Scene,
    budget: &mut Budget,
    lim: &Limits,
) -> Result<Vec<Assignment>> {
    let nodes = array(json, "nodes", "/")?;
    let mut parents = vec![None; nodes.len()];
    let mut assignments = Vec::with_capacity(nodes.len());
    let meshes = array(json, "meshes", "/")?.len();
    let skins = array(json, "skins", "/")?.len();
    for (i, node) in nodes.iter().enumerate() {
        let at = format!("/nodes/{i}");
        known(
            node,
            &[
                "name",
                "children",
                "matrix",
                "translation",
                "rotation",
                "scale",
                "mesh",
                "skin",
                "weights",
            ],
            &at,
        )?;
        let children = array(node, "children", &at)?;
        reserve(&mut budget.refs, children.len(), lim.references, &at)?;
        for child in children {
            let child = id(integer(child, &at)?, nodes.len(), &at)? as usize;
            if child == i
                || parents[child]
                    .replace(NodeId::new(id(i, nodes.len(), &at)?))
                    .is_some()
            {
                return Err(bad(&at, "duplicate/multiple/self parent"));
            }
        }
        let mesh = opt_index(node, "mesh", &at)?
            .map(|i| id(i, meshes, &at).map(MeshId::new))
            .transpose()?;
        let skin = opt_index(node, "skin", &at)?
            .map(|i| id(i, skins, &at).map(SkinId::new))
            .transpose()?;
        if skin.is_some() && mesh.is_none() {
            return Err(unsupported(&at, "node skin without mesh instance"));
        }
        let morph_weights = morph_weights(node, budget, lim, &at)?;
        if mesh.is_none() && morph_weights.is_some() {
            return Err(bad(&at, "morph weights require a mesh instance"));
        }
        assignments.push(Assignment {
            mesh,
            skin,
            morph_weights,
        });
        scene.nodes.push(Node {
            name: name(node, &at)?,
            source_id: Some(i.to_string()),
            parent: None,
            local: trs(node, &at)?,
            instance: None,
        });
    }
    for (n, parent) in scene.nodes.iter_mut().zip(parents) {
        n.parent = parent;
    }
    let scenes = array(json, "scenes", "/")?;
    for (i, root) in scenes.iter().enumerate() {
        let at = format!("/scenes/{i}");
        known(root, &["name", "nodes"], &at)?;
        let ids = array(root, "nodes", &at)?;
        reserve(&mut budget.refs, ids.len(), lim.references, &at)?;
        scene.roots.push(RootSet {
            name: name(root, &at)?,
            roots: ids
                .iter()
                .map(|v| id(integer(v, &at)?, nodes.len(), &at).map(NodeId::new))
                .collect::<Result<_>>()?,
        });
    }
    scene.default_root_set = opt_index(json, "scene", "/scene")?
        .map(|i| id(i, scenes.len(), "/scene").map(RootSetId::new))
        .transpose()?;
    Ok(assignments)
}

#[derive(Clone, Copy)]
struct AccessMeta {
    index: usize,
    count: usize,
    component: usize,
    normalized: bool,
}
fn accessor(glb: &Glb, index: usize, shape: &str, at: &str) -> Result<AccessMeta> {
    let a = array(glb.json(), "accessors", "/")?
        .get(index)
        .ok_or_else(|| bad(at, "missing accessor"))?;
    if a.get("type").and_then(Value::as_str) != Some(shape) {
        return Err(bad(at, "unexpected accessor shape"));
    }
    Ok(AccessMeta {
        index,
        count: required_index(a, "count", at)?,
        component: required_index(a, "componentType", at)?,
        normalized: optional_bool(a, "normalized", at)?,
    })
}
fn floats<const N: usize>(
    glb: &Glb,
    a: AccessMeta,
    at: &str,
    allow_quantized: bool,
) -> Result<Vec<[f64; N]>> {
    let valid = (a.component == 5126 && !a.normalized)
        || (allow_quantized && a.normalized && matches!(a.component, 5120..=5123));
    if !valid {
        return Err(unsupported(
            at,
            "component type/normalization not supported for this attribute",
        ));
    }
    let rows = read_accessor(glb, a.index)?;
    let mut out = Vec::with_capacity(a.count);
    match rows {
        Accessor::Float(v) => {
            for row in v.as_chunks::<N>().0 {
                out.push(std::array::from_fn(|i| f64::from(row[i])));
            }
        }
        Accessor::U8(v) => {
            for row in v.as_chunks::<N>().0 {
                out.push(std::array::from_fn(|i| f64::from(row[i]) / 255.));
            }
        }
        Accessor::U16(v) => {
            for row in v.as_chunks::<N>().0 {
                out.push(std::array::from_fn(|i| f64::from(row[i]) / 65535.));
            }
        }
        Accessor::U32(_) => {
            return Err(unsupported(at, "unsigned integer attribute not normalized"))
        }
    }
    if out.len() != a.count || out.iter().flatten().any(|v| !v.is_finite()) {
        return Err(bad(at, "invalid decoded accessor rows"));
    }
    Ok(out)
}

/// Reuse strict contained PNG/JPEG header evidence for native preview decode.
pub fn encoded_image_dimensions(bytes: &[u8], mime: m2m_scene::ImageMime) -> Option<[u32; 2]> {
    material::image_dimensions(bytes, mime)
}
