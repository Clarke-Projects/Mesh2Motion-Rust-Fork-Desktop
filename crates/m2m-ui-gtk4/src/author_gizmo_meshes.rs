//! Verified default-option installed-source Three r187 baked gizmo meshes.
//! One immutable source of triangle/line topology for rendering and exact
//! picker hits. No runtime Three, generated surrogate shapes or screen-radius
//! heuristics. The fixture is the actual constructor output of CTC 137b697,
//! including Float32 setupGizmo geometry baking and source child order.

use crate::author_manipulation::{picking, ray};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

const SOURCE: &str = include_str!("../data/author-gizmo-meshes-v1.json");
pub const FIXTURE_SHA256: &str = "cb5f6d7ec84bdbdfd4c3adba3eed567e144de162871d03974ae939a467a368a7";
pub const SOURCE_REVISION: &str = "137b69788a8b4a7e348a3051d2497110e97f4256";
const SOURCE_SHA256: &str = "952acc5377986c35447c1c936fc93f0055e36e392a31cbb8806edc97d05d1fcc";
const OPTIONS_SHA256: &str = "ccb9c2b1af8a2674483581859327f8db5617c9f342e94d8e0fd9c78b9b830f45";
const ENGINE_SHA256: &str = "3dd8ac6571a16c1b8b36e9a52f347ac227014ff537be6fc0bf5315336845e04b";
const CTC_PATH: &str = "mesh2motion-app/src/lib/components/CustomTransformControls.ts";
const OPTIONS_PATH: &str =
    "mesh2motion-app/src/lib/components/interfaces/CustomTransformControlsOptions.ts";
const ENGINE_PATH: &str = "mesh2motion-app/src/Mesh2MotionEngine.ts";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GizmoMode {
    Translate,
    Rotate,
    Scale,
}
impl GizmoMode {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "translate" => Some(Self::Translate),
            "rotate" => Some(Self::Rotate),
            "scale" => Some(Self::Scale),
            _ => None,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Translate => "translate",
            Self::Rotate => "rotate",
            Self::Scale => "scale",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Translate => 0,
            Self::Rotate => 1,
            Self::Scale => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GizmoGroup {
    Picker,
    Gizmo,
    Helper,
}
impl GizmoGroup {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "picker" => Some(Self::Picker),
            "gizmo" => Some(Self::Gizmo),
            "helper" => Some(Self::Helper),
            _ => None,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Self::Picker => "picker",
            Self::Gizmo => "gizmo",
            Self::Helper => "helper",
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Picker => 0,
            Self::Gizmo => 1,
            Self::Helper => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoTopology {
    Triangles,
    Lines,
}
impl GizmoTopology {
    const fn indices_per_primitive(self) -> usize {
        match self {
            Self::Triangles => 3,
            Self::Lines => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GizmoMaterial {
    /// Source linear RGB — encode into sRGB exactly once in the renderer.
    pub color: [f64; 3],
    pub opacity: f64,
    /// Three FrontSide = 0 for every fixture handle.
    pub side: u8,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GizmoMesh {
    pub mode: GizmoMode,
    pub group: GizmoGroup,
    /// Exact children[] order within source group. Do not sort by name.
    pub ordinal: usize,
    /// Relative actual Three Object3D.id order for transparent render ties.
    pub stable_ordinal: usize,
    pub name: String,
    pub tag: Option<String>,
    pub topology: GizmoTopology,
    /// Actual geometry.position Float32Array; definition TRS already baked.
    pub positions: Vec<[f32; 3]>,
    pub indices: Option<Vec<u32>>,
    pub material: GizmoMaterial,
}
impl GizmoMesh {
    pub fn index_count(&self) -> usize {
        self.indices.as_ref().map_or(self.positions.len(), Vec::len)
    }

    pub fn vertex_index(&self, n: usize) -> Option<usize> {
        let i = match &self.indices {
            Some(indices) => *indices.get(n)? as usize,
            None => n,
        };
        (i < self.positions.len()).then_some(i)
    }

    pub fn vertex(&self, n: usize) -> Option<[f32; 3]> {
        self.positions.get(self.vertex_index(n)?).copied()
    }
}

#[derive(Clone, Debug)]
pub struct GizmoCatalog {
    groups: [Vec<GizmoMesh>; 9],
}
impl GizmoCatalog {
    pub fn meshes(&self, mode: GizmoMode, group: GizmoGroup) -> &[GizmoMesh] {
        &self.groups[mode.index() * 3 + group.index()]
    }

    pub fn mesh(&self, mode: GizmoMode, group: GizmoGroup, ordinal: usize) -> Option<&GizmoMesh> {
        self.meshes(mode, group).get(ordinal)
    }

    pub fn all(&self) -> impl Iterator<Item = &GizmoMesh> {
        self.groups.iter().flatten()
    }
}

static CATALOG: OnceLock<Result<GizmoCatalog, String>> = OnceLock::new();
/// Decode and validate the immutable compiled fixture only once per process.
pub fn catalog() -> Result<&'static GizmoCatalog, String> {
    CATALOG
        .get_or_init(|| decode(SOURCE))
        .as_ref()
        .map_err(Clone::clone)
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Missing gizmo fixture string {key}"))
}
fn expected(v: &Value, key: &str, value: &str) -> Result<(), String> {
    if text(v, key)? == value {
        Ok(())
    } else {
        Err(format!("Gizmo fixture {key} differs from installed source"))
    }
}
fn natural(v: &Value, key: &str) -> Result<usize, String> {
    v.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| format!("Invalid gizmo fixture integer {key}"))
}
fn flag(v: &Value, key: &str, wanted: bool) -> Result<(), String> {
    if v.get(key).and_then(Value::as_bool) == Some(wanted) {
        Ok(())
    } else {
        Err(format!("Gizmo fixture {key} flag mismatch"))
    }
}
fn finite(value: &Value) -> Result<f64, String> {
    value
        .as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "Nonfinite or nonnumeric gizmo data".into())
}
fn unit(value: &Value) -> Result<f64, String> {
    finite(value).and_then(|x| {
        if (0. ..=1.).contains(&x) {
            Ok(x)
        } else {
            Err("Gizmo color/opacity outside [0,1]".into())
        }
    })
}
fn array<'a>(v: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    v.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Missing gizmo fixture array {key}"))
}

const NAMES: [&[&str]; 9] = [
    &["X", "X", "Y", "Y", "Z", "Z", "XYZ", "XY", "YZ", "XZ"],
    &[
        "X", "X", "X", "Y", "Y", "Y", "Z", "Z", "Z", "XYZ", "XY", "YZ", "XZ",
    ],
    &["START", "END", "DELTA", "X", "Y", "Z"],
    &["XYZE", "X", "Y", "Z", "E"],
    &["XYZE", "X", "Y", "Z", "E"],
    &["AXIS"],
    &["X", "X", "Y", "Y", "Z", "Z", "XY", "YZ", "XZ", "XYZ"],
    &[
        "X", "X", "X", "Y", "Y", "Y", "Z", "Z", "Z", "XY", "YZ", "XZ", "XYZ",
    ],
    &["X", "Y", "Z"],
];
const STABLE_BASE: [usize; 9] = [31, 0, 56, 41, 13, 62, 46, 18, 63];

fn decode(source: &str) -> Result<GizmoCatalog, String> {
    if sha(source.as_bytes()) != FIXTURE_SHA256 {
        return Err("Gizmo fixture SHA-256 differs from sealed installed-source capture".into());
    }
    let doc: Value =
        serde_json::from_str(source).map_err(|e| format!("Gizmo fixture JSON: {e}"))?;
    for (key, wanted) in [
        ("schema", "m2m-author-gizmo-meshes/v1"),
        ("git_revision", SOURCE_REVISION),
        ("source_path", CTC_PATH),
        ("source_sha256", SOURCE_SHA256),
        ("options_source_path", OPTIONS_PATH),
        ("options_source_sha256", OPTIONS_SHA256),
        ("engine_source_path", ENGINE_PATH),
        ("engine_source_sha256", ENGINE_SHA256),
        ("three_revision", "187"),
        ("typescript_version", "6.0.3"),
    ] {
        expected(&doc, key, wanted)?;
    }
    if doc["options"].as_object().is_none_or(|o| !o.is_empty())
        || text(&doc, "options_sha256")? != sha(b"{}")
        || text(&doc, "observation_boundary")?.is_empty()
        || natural(&doc, "mesh_count")? != 66
    {
        return Err("Non-default or incomplete gizmo source options".into());
    }
    let groups = array(&doc, "groups")?;
    if groups.len() != 9 {
        return Err("Gizmo source group count differs".into());
    }
    let mut result = GizmoCatalog {
        groups: std::array::from_fn(|_| Vec::new()),
    };
    let modes = [GizmoMode::Translate, GizmoMode::Rotate, GizmoMode::Scale];
    let kinds = [GizmoGroup::Picker, GizmoGroup::Gizmo, GizmoGroup::Helper];
    for (i, group) in groups.iter().enumerate() {
        let mode = modes[i / 3];
        let kind = kinds[i % 3];
        expected(group, "mode", mode.key())?;
        expected(group, "group", kind.key())?;
        flag(group, "visible", kind != GizmoGroup::Picker)?;
        let children = array(group, "children")?;
        if children.len() != NAMES[i].len() {
            return Err("Gizmo source child count differs".into());
        }
        for (ordinal, item) in children.iter().enumerate() {
            expected(item, "name", NAMES[i][ordinal])?;
            if natural(item, "ordinal")? != ordinal
                || natural(item, "stable_ordinal")? != STABLE_BASE[i] + ordinal
            {
                return Err("Gizmo source traversal/id order differs".into());
            }
            flag(item, "visible", true)?;
            let tag = if kind == GizmoGroup::Helper {
                expected(item, "tag", "helper")?;
                Some("helper".into())
            } else {
                if item.get("tag") != Some(&Value::Null) {
                    return Err("Unexpected gizmo helper tag".into());
                }
                None
            };
            let topology = match text(item, "topology")? {
                "triangle-list" => {
                    expected(item, "object_type", "Mesh")?;
                    if !matches!(
                        text(item, "geometry_type")?,
                        "CylinderGeometry"
                            | "BoxGeometry"
                            | "OctahedronGeometry"
                            | "TorusGeometry"
                            | "SphereGeometry"
                    ) {
                        return Err("Unexpected source mesh geometry".into());
                    }
                    GizmoTopology::Triangles
                }
                "line-list" if kind == GizmoGroup::Helper => {
                    expected(item, "object_type", "Line")?;
                    expected(item, "geometry_type", "BufferGeometry")?;
                    GizmoTopology::Lines
                }
                _ => return Err("Unexpected source gizmo topology".into()),
            };
            let raw = array(item, "positions")?;
            let n = natural(item, "position_count")?;
            if n == 0 || n > 1024 || raw.len() != n * 3 {
                return Err("Invalid source gizmo position count".into());
            }
            let mut raw_bytes = Vec::with_capacity(n * 12);
            let mut positions = Vec::with_capacity(n);
            for row in raw.as_chunks::<3>().0 {
                let p = [
                    finite(&row[0])? as f32,
                    finite(&row[1])? as f32,
                    finite(&row[2])? as f32,
                ];
                if p.iter().any(|v| !v.is_finite()) {
                    return Err("Unrepresentable source gizmo vertex".into());
                }
                for v in p {
                    raw_bytes.extend(v.to_le_bytes());
                }
                positions.push(p);
            }
            if text(item, "position_sha256")? != sha(&raw_bytes) {
                return Err("Float32 gizmo source position bits differ".into());
            }
            let indices = if item.get("indices") == Some(&Value::Null) {
                if natural(item, "index_count")? != 0
                    || item.get("index_component_type") != Some(&Value::Null)
                    || item.get("index_sha256") != Some(&Value::Null)
                {
                    return Err("Unexpected index metadata on unindexed gizmo".into());
                }
                None
            } else {
                let raw = array(item, "indices")?;
                if raw.is_empty() || raw.len() > 4096 || raw.len() != natural(item, "index_count")?
                {
                    return Err("Invalid gizmo index count".into());
                }
                let format = text(item, "index_component_type")?;
                if !matches!(format, "Uint16Array" | "Uint32Array") {
                    return Err("Unsupported installed gizmo index format".into());
                }
                let mut bytes = Vec::with_capacity(raw.len() * 4);
                let mut indices = Vec::with_capacity(raw.len());
                for index in raw {
                    let idx = index
                        .as_u64()
                        .and_then(|x| u32::try_from(x).ok())
                        .filter(|x| (*x as usize) < n)
                        .ok_or("Gizmo source index outside vertex array")?;
                    if format == "Uint16Array" {
                        bytes.extend(
                            u16::try_from(idx)
                                .map_err(|_| "Gizmo index exceeds u16")?
                                .to_le_bytes(),
                        );
                    } else {
                        bytes.extend(idx.to_le_bytes());
                    }
                    indices.push(idx);
                }
                if text(item, "index_sha256")? != sha(&bytes) {
                    return Err("Gizmo source index bits differ".into());
                }
                Some(indices)
            };
            let count = indices.as_ref().map_or(n, Vec::len);
            if !count.is_multiple_of(topology.indices_per_primitive())
                || (topology == GizmoTopology::Lines && (count != 2 || indices.is_some()))
            {
                return Err("Incomplete installed gizmo primitives".into());
            }
            let material = &item["material"];
            expected(
                material,
                "type",
                if kind == GizmoGroup::Helper {
                    "LineBasicMaterial"
                } else {
                    "MeshBasicMaterial"
                },
            )?;
            expected(material, "render_order", "Infinity")?;
            for key in ["depth_test", "depth_write", "tone_mapped", "fog"] {
                flag(material, key, false)?;
            }
            flag(material, "transparent", true)?;
            if natural(material, "side")? != 0 || natural(material, "blending")? != 1 {
                return Err("Installed gizmo FrontSide/NormalBlending mismatch".into());
            }
            let colors = array(material, "linear_color")?;
            if colors.len() != 3 {
                return Err("Invalid gizmo linear color".into());
            }
            result.groups[i].push(GizmoMesh {
                mode,
                group: kind,
                ordinal,
                stable_ordinal: STABLE_BASE[i] + ordinal,
                name: NAMES[i][ordinal].into(),
                tag,
                topology,
                positions,
                indices,
                material: GizmoMaterial {
                    color: [unit(&colors[0])?, unit(&colors[1])?, unit(&colors[2])?],
                    opacity: unit(&material["opacity"])?,
                    side: 0,
                },
            });
        }
    }
    if result.all().count() != 66
        || result.all().map(|m| m.positions.len()).sum::<usize>() != 3491
        || result
            .all()
            .filter_map(|m| m.indices.as_ref())
            .map(Vec::len)
            .sum::<usize>()
            != 9852
        || result
            .all()
            .filter(|m| m.topology == GizmoTopology::Triangles)
            .map(|m| m.index_count() / 3)
            .sum::<usize>()
            != 3444
        || result
            .all()
            .filter(|m| m.topology == GizmoTopology::Lines)
            .map(|m| m.index_count() / 2)
            .sum::<usize>()
            != 8
    {
        return Err("Installed gizmo geometry primitive totals differ".into());
    }
    Ok(result)
}

/// Renderer-neutral instance of the source baked mesh. matrix is the
/// *placement-only* column-major affine from the same authoritative layout
/// that determines visibility and hover color. Do not bake definitions twice.
#[derive(Clone, Copy, Debug)]
pub struct PlacedGizmoMesh<'a> {
    pub mesh: &'a GizmoMesh,
    pub matrix: [f64; 16],
    pub visible: bool,
    pub color: [f64; 3],
    pub opacity: f64,
}
impl<'a> PlacedGizmoMesh<'a> {
    pub fn new(
        mesh: &'a GizmoMesh,
        matrix: [f64; 16],
        visible: bool,
        color: [f64; 3],
        opacity: f64,
    ) -> Result<Self, String> {
        let placed = Self {
            mesh,
            matrix,
            visible,
            color,
            opacity,
        };
        placed.validate()?;
        Ok(placed)
    }

    fn validate(&self) -> Result<(), String> {
        if self.matrix.iter().any(|v| !v.is_finite())
            || self.matrix[3] != 0.
            || self.matrix[7] != 0.
            || self.matrix[11] != 0.
            || self.matrix[15] != 1.
            || self.color.iter().any(|v| !(0. ..=1.).contains(v))
            || !(0. ..=1.).contains(&self.opacity)
        {
            return Err("Invalid placed author gizmo affine/material".into());
        }
        Ok(())
    }

    pub fn world_vertex(&self, index: usize) -> Option<[f64; 3]> {
        let p = picking::apply_matrix4(self.matrix, self.mesh.vertex(index)?.map(f64::from));
        p.iter().all(|v| v.is_finite()).then_some(p)
    }
}

/// Non-rendering picker group is never included in the visual batch.
pub fn visible_meshes<'a, 'm>(
    instances: &'a [PlacedGizmoMesh<'m>],
) -> impl Iterator<Item = &'a PlacedGizmoMesh<'m>> + 'a
where
    'm: 'a,
{
    instances
        .iter()
        .filter(|i| i.visible && i.mesh.group != GizmoGroup::Picker)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GizmoHit<'a> {
    pub mesh: &'a GizmoMesh,
    pub distance: f64,
    pub point: [f64; 3],
    pub face_index: usize,
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn len(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}
fn at(origin: [f64; 3], direction: [f64; 3], t: f64) -> [f64; 3] {
    [
        origin[0] + direction[0] * t,
        origin[1] + direction[1] * t,
        origin[2] + direction[2] * t,
    ]
}

/// Three r187 Ray.intersectTriangle (Ray.js:538–670), actual installed
/// watertight projected-edge algorithm with FrontSide backface culling.
/// Keep the dominant-axis tie order, signed edge inequalities and exact
/// coplanar/behind-origin boundaries. Do not substitute Möller–Trumbore
/// or the older pre-r187 cross/dot test, both differ on shared edges.
fn intersect_triangle(
    origin: [f64; 3],
    direction: [f64; 3],
    a: [f64; 3],
    b: [f64; 3],
    c: [f64; 3],
) -> Option<[f64; 3]> {
    let a = sub(a, origin);
    let b = sub(b, origin);
    let c = sub(c, origin);
    let [adx, ady, adz] = direction.map(f64::abs);
    let kz = if adx >= ady && adx >= adz {
        0
    } else if ady >= adz {
        1
    } else {
        2
    };
    let (mut kx, mut ky) = ((kz + 1) % 3, (kz + 2) % 3);
    let dkz = direction[kz];
    if dkz == 0. {
        return None;
    }
    if dkz < 0. {
        std::mem::swap(&mut kx, &mut ky);
    }
    let sx = direction[kx] / dkz;
    let sy = direction[ky] / dkz;
    let sz = 1. / dkz;
    let ax = a[kx] - sx * a[kz];
    let ay = a[ky] - sy * a[kz];
    let bx = b[kx] - sx * b[kz];
    let by = b[ky] - sy * b[kz];
    let cx = c[kx] - sx * c[kz];
    let cy = c[ky] - sy * c[kz];
    let u = cx * by - cy * bx;
    let v = ax * cy - ay * cx;
    let w = bx * ay - by * ax;
    if u < 0. || v < 0. || w < 0. {
        return None;
    }
    let det = u + v + w;
    if det == 0. {
        return None;
    }
    let t_scaled = sz * (u * a[kz] + v * b[kz] + w * c[kz]);
    if if det > 0. {
        t_scaled < 0.
    } else {
        t_scaled > 0.
    } {
        return None;
    }
    let point = at(origin, direction, t_scaled / det);
    point.iter().all(|v| v.is_finite()).then_some(point)
}

/// Pick nearest visible source picker child. The picker *parent* is
/// hidden for rendering, but CTC's actual pointerHover recursively
/// intersects these children and filters each child's own visible flag.
/// Three Mesh.raycast inverse-transforms the world ray to baked mesh
/// local coordinates, normalizes the inverse-transformed direction,
/// FrontSide-tests original triangles, transforms hit back to world,
/// then compares world distance. Preserve original child and triangle
/// traversal order for exact-distance ties, independent of input order.
pub fn pick<'a>(
    ray_origin: [f64; 3],
    ray_direction: [f64; 3],
    instances: &[PlacedGizmoMesh<'a>],
) -> Result<Option<GizmoHit<'a>>, String> {
    let magnitude = len(ray_direction);
    if ray_origin
        .iter()
        .chain(&ray_direction)
        .any(|v| !v.is_finite())
        || !magnitude.is_finite()
        || magnitude <= 0.
    {
        return Err("Invalid author gizmo pick ray".into());
    }
    // Real Raycaster supplies a unit direction. Do not gratuitously
    // renormalize it before Three's own transformDirection, since that
    // would introduce extra rounding at exact shared edges.
    if (magnitude - 1.).abs() > 1e-8 {
        return Err("Author gizmo pick direction is not normalized".into());
    }
    let mut picker = instances
        .iter()
        .filter(|i| i.mesh.group == GizmoGroup::Picker && i.visible)
        .collect::<Vec<_>>();
    picker.sort_by_key(|i| i.mesh.ordinal);
    if picker
        .windows(2)
        .any(|w| w[0].mesh.ordinal == w[1].mesh.ordinal || w[0].mesh.mode != w[1].mesh.mode)
    {
        return Err("Duplicate or mixed-mode author gizmo picker instances".into());
    }
    let mut best: Option<GizmoHit<'a>> = None;
    for instance in picker {
        instance.validate()?;
        let mesh = instance.mesh;
        if mesh.topology != GizmoTopology::Triangles || mesh.material.side != 0 {
            return Err("Invalid author gizmo pick topology or side".into());
        }
        let inverse = ray::mat4_invert(instance.matrix);
        if inverse == [0.; 16] || inverse.iter().any(|v| !v.is_finite()) {
            return Err("Singular author gizmo picker placement".into());
        }
        let local_origin = picking::apply_matrix4(inverse, ray_origin);
        let local_direction = ray::transform_direction(inverse, ray_direction);
        if local_origin
            .iter()
            .chain(&local_direction)
            .any(|v| !v.is_finite())
            || len(local_direction) == 0.
        {
            return Err("Invalid transformed author gizmo pick ray".into());
        }
        for index in (0..mesh.index_count()).step_by(3) {
            let a = mesh
                .vertex(index)
                .ok_or("Missing source picker vertex")?
                .map(f64::from);
            let b = mesh
                .vertex(index + 1)
                .ok_or("Missing source picker vertex")?
                .map(f64::from);
            let c = mesh
                .vertex(index + 2)
                .ok_or("Missing source picker vertex")?
                .map(f64::from);
            let Some(point_local) = intersect_triangle(local_origin, local_direction, a, b, c)
            else {
                continue;
            };
            let point = picking::apply_matrix4(instance.matrix, point_local);
            let distance = len(sub(ray_origin, point));
            if distance.is_finite()
                && distance > 0.
                && best.as_ref().is_none_or(|hit| distance < hit.distance)
            {
                best = Some(GizmoHit {
                    mesh,
                    distance,
                    point,
                    face_index: index / 3,
                });
            }
        }
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_fixture_geometry_and_binary_digests() {
        assert_eq!(sha(SOURCE.as_bytes()), FIXTURE_SHA256);
        let c = catalog().unwrap();
        assert_eq!(c.all().count(), 66);
        assert!(std::ptr::eq(c, catalog().unwrap()));
        assert_eq!(c.meshes(GizmoMode::Translate, GizmoGroup::Picker).len(), 10);
        assert_eq!(c.meshes(GizmoMode::Rotate, GizmoGroup::Gizmo).len(), 5);
        assert_eq!(c.meshes(GizmoMode::Scale, GizmoGroup::Helper).len(), 3);
        assert!(decode("{}").is_err());
    }

    #[test]
    fn watertight_frontside_and_shared_edges() {
        let a = [0., 0., 0.];
        let b = [1., 0., 0.];
        let c = [0., 1., 0.];
        assert_eq!(
            intersect_triangle([0.25, 0.25, 1.], [0., 0., -1.], a, b, c),
            Some([0.25, 0.25, 0.])
        );
        assert_eq!(
            intersect_triangle([0.5, 0.5, 1.], [0., 0., -1.], a, b, c),
            Some([0.5, 0.5, 0.])
        );
        assert_eq!(
            intersect_triangle([0.25, 0.25, -1.], [0., 0., 1.], a, b, c),
            None
        );
        assert_eq!(
            intersect_triangle([0.25, 0.25, -1.], [0., 0., -1.], a, b, c),
            None
        );
    }

    // External source capture: actual CTC 137b697 pointerHover, real
    // Three r187 Raycaster/geometry; each camera ray and picker matrix
    // captured directly, including hidden XZ handles and misses.
    // Oracle SHA-256 43f0824d269e277212c4d92a17aae0b089ebf815e01796c3023b9f91a7cd5f7e.
    const RAY_ORACLE: &str = r#"[{"mode":"translate","children":[{"ordinal":0,"name":"X","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":1,"name":"X","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":2,"name":"Y","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":3,"name":"Y","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":4,"name":"Z","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":5,"name":"Z","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":6,"name":"XYZ","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":7,"name":"XY","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":8,"name":"YZ","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":9,"name":"XZ","visible":false,"matrix":[9.562353505487481e-11,2.91526671899061e-11,2.082130803938873e-12,0,-2.852227486896979e-11,9.463830588578691e-11,-1.5090095525030094e-11,0,-6.379115085109613e-12,1.3833045303553787e-11,9.883035432975747e-11,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]}],"rays":[{"ndc":[0.06375482738167118,-0.3607107977325662],"origin":[3.1,2.2,4.7],"direction":[-0.4775767765258528,-0.36163032104372766,-0.8007146391973775],"hit":{"name":"Z","ordinal":5,"distance":5.407799188931019,"point":[0.5173606952512029,0.24437584316686572,0.36989602358322904],"face_index":6}},{"ndc":[0.0436000322474427,-0.3628398010092185],"origin":[3.1,2.2,4.7],"direction":[-0.47979714034619286,-0.36189779448860715,-0.7992650939831526],"hit":{"name":"X","ordinal":0,"distance":5.468500559212039,"point":[0.47622906970850715,0.22096170846144836,0.32921838659446817],"face_index":0}},{"ndc":[0.10265050734932252,-0.40837903272891574],"origin":[3.1,2.2,4.7],"direction":[-0.4719985470706914,-0.36743836167294003,-0.801377827204036],"hit":{"name":"Y","ordinal":2,"distance":5.450750221316642,"point":[0.5272538150932954,0.19718526879099785,0.33188963100935104],"face_index":0}},{"ndc":[0.10607937630645076,-0.3530379386150155],"origin":[3.1,2.2,4.7],"direction":[-0.47298190327526235,-0.3606680463841895,-0.8038698150145474],"hit":{"name":"XYZ","ordinal":6,"distance":5.4378160606251384,"point":[0.5280114099847328,0.23875350481776222,0.32870380926213527],"face_index":0}},{"ndc":[0.12941873740839827,-0.3340797632571737],"origin":[3.1,2.2,4.7],"direction":[-0.4708018696469011,-0.3583270011339357,-0.8061931280998014],"hit":{"name":"XY","ordinal":7,"distance":5.432832460713972,"point":[0.5422123200174874,0.25326943668926194,0.32008780405486187],"face_index":0}},{"ndc":[0.09691216221389437,-0.33830241053034005],"origin":[3.1,2.2,4.7],"direction":[-0.47438041665063907,-0.35886768431922833,-0.8038514822090713],"hit":{"name":"YZ","ordinal":8,"distance":5.442134260450297,"point":[0.5183580820588705,0.24699388019786567,0.3253323083562606],"face_index":9}},{"ndc":[-0.95,-0.95],"origin":[3.1,2.2,4.7],"direction":[-0.5704931133574931,-0.42897195495196444,-0.7003718080251122],"hit":null}]},{"mode":"rotate","children":[{"ordinal":0,"name":"XYZE","visible":true,"matrix":[0.1321520327162005,0,-0.07777944128703843,0,-0.028144990462092175,0.14295069928291468,-0.04782006194435573,0,0.07250862706473346,0.055487825804164274,0.12319659665210606,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":1,"name":"X","visible":true,"matrix":[0.14663114175341596,0.04470331360119862,0.003192783208509405,0,-0.04246056231552558,0.1420744610199734,-0.03896337512542021,0,-0.014341574508854272,0.03636836133767558,0.14826339746289902,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":2,"name":"Y","visible":true,"matrix":[0.1255045834389872,0.024293627983064416,-0.0845779651226529,0,-0.043736656745034186,0.1451203706041458,-0.023139470160076205,0,0.07635913436934233,0.043106262444596956,0.12572308147348119,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":3,"name":"Z","visible":true,"matrix":[0.13850329108186074,0.06573084944393189,-0.00028275038716579364,0,-0.06499953498365645,0.13686559938217216,-0.02335699030534872,0,-0.009781869366880065,0.02121188288660132,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":4,"name":"E","visible":true,"matrix":[0.1321520327162005,0,-0.07777944128703843,0,-0.028144990462092175,0.14295069928291468,-0.04782006194435573,0,0.07250862706473346,0.055487825804164274,0.12319659665210606,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]}],"rays":[{"ndc":[0.09782422621869004,-0.3321850356581657],"origin":[3.1,2.2,4.7],"direction":[-0.47442666323918803,-0.3581168269000893,-0.8041589889435681],"hit":{"name":"XYZE","ordinal":0,"distance":5.447439522187365,"point":[0.5155894442913721,0.24918024358412277,0.31939254150657553],"face_index":0}},{"ndc":[0.10550079044119044,-0.4728945216450632],"origin":[3.1,2.2,4.7],"direction":[-0.47004740724512956,-0.37529532281288697,-0.7988797504111006],"hit":{"name":"X","ordinal":1,"distance":5.4319396881341735,"point":[0.546730833280615,0.1614184412415533,0.36053337769522037],"face_index":145}},{"ndc":[0.21435213556377847,-0.3525504938969944],"origin":[3.1,2.2,4.7],"direction":[-0.4606939133230391,-0.36050020740069005,-0.8110491469024325],"hit":{"name":"Y","ordinal":2,"distance":5.4434432552746665,"point":[0.5922388247756112,0.2376375774995958,0.28509999159768173],"face_index":0}},{"ndc":[0.13940704387589603,-0.4669937999462666],"origin":[3.1,2.2,4.7],"direction":[-0.4663588190040169,-0.3745511252560996,-0.8013868644459852],"hit":{"name":"Z","ordinal":3,"distance":5.441693547365162,"point":[0.5622182238690033,0.16180755853552176,0.33909827080108185],"face_index":0}},{"ndc":[0.26043824884963523,-0.3506276599292126],"origin":[3.1,2.2,4.7],"direction":[-0.45547969517570214,-0.3601965835659772,-0.8141232513999632],"hit":{"name":"E","ordinal":4,"distance":5.450260808622188,"point":[0.6175168682606905,0.23683467719074797,0.26281594950671255],"face_index":0}},{"ndc":[-0.95,-0.95],"origin":[3.1,2.2,4.7],"direction":[-0.5704931133574931,-0.42897195495196444,-0.7003718080251122],"hit":null}]},{"mode":"scale","children":[{"ordinal":0,"name":"X","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":1,"name":"X","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":2,"name":"Y","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":3,"name":"Y","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":4,"name":"Z","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":5,"name":"Z","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":6,"name":"XY","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":7,"name":"YZ","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":8,"name":"XZ","visible":false,"matrix":[9.562353505487481e-11,2.91526671899061e-11,2.082130803938873e-12,0,-2.852227486896979e-11,9.463830588578691e-11,-1.5090095525030094e-11,0,-6.379115085109613e-12,1.3833045303553787e-11,9.883035432975747e-11,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]},{"ordinal":9,"name":"XYZ","visible":true,"matrix":[0.14663114175341596,0.04470331360119864,0.0031927832085094057,0,-0.04373665674503418,0.14512037060414582,-0.023139470160076194,0,-0.009781869366880063,0.021211882886601318,0.15154854594060757,0,0.5233557790175275,0.22820172604370753,0.3221237160515729,1]}],"rays":[{"ndc":[0.06375482738167118,-0.3607107977325662],"origin":[3.1,2.2,4.7],"direction":[-0.4775767765258528,-0.36163032104372766,-0.8007146391973775],"hit":{"name":"Z","ordinal":5,"distance":5.407799188931019,"point":[0.5173606952512029,0.24437584316686572,0.36989602358322904],"face_index":6}},{"ndc":[0.0436000322474427,-0.3628398010092185],"origin":[3.1,2.2,4.7],"direction":[-0.47979714034619286,-0.36189779448860715,-0.7992650939831526],"hit":{"name":"X","ordinal":0,"distance":5.468500559212039,"point":[0.47622906970850715,0.22096170846144836,0.32921838659446817],"face_index":0}},{"ndc":[0.10265050734932252,-0.40837903272891574],"origin":[3.1,2.2,4.7],"direction":[-0.4719985470706914,-0.36743836167294003,-0.801377827204036],"hit":{"name":"Y","ordinal":2,"distance":5.450750221316642,"point":[0.5272538150932954,0.19718526879099785,0.33188963100935104],"face_index":0}},{"ndc":[0.12941873740839827,-0.3340797632571737],"origin":[3.1,2.2,4.7],"direction":[-0.4708018696469011,-0.3583270011339357,-0.8061931280998014],"hit":{"name":"XY","ordinal":6,"distance":5.432832460713972,"point":[0.5422123200174874,0.25326943668926194,0.32008780405486187],"face_index":0}},{"ndc":[0.09691216221389437,-0.33830241053034005],"origin":[3.1,2.2,4.7],"direction":[-0.47438041665063907,-0.35886768431922833,-0.8038514822090713],"hit":{"name":"YZ","ordinal":7,"distance":5.442134260450297,"point":[0.5183580820588705,0.24699388019786567,0.3253323083562606],"face_index":9}},{"ndc":[0.11307983544654132,-0.3577409017890098],"origin":[3.1,2.2,4.7],"direction":[-0.4720737355425988,-0.36123934632913873,-0.804147077887219],"hit":{"name":"XYZ","ordinal":9,"distance":5.440405961558873,"point":[0.5317272348586788,0.2347113066813236,0.32511344349222704],"face_index":0}},{"ndc":[-0.95,-0.95],"origin":[3.1,2.2,4.7],"direction":[-0.5704931133574931,-0.42897195495196444,-0.7003718080251122],"hit":null}]}]"#;

    fn numbers<const N: usize>(value: &Value) -> [f64; N] {
        let arr = value.as_array().unwrap();
        assert_eq!(arr.len(), N);
        std::array::from_fn(|i| arr[i].as_f64().unwrap())
    }

    #[test]
    fn actual_installed_pointer_hover_oracle() {
        assert_eq!(
            sha(RAY_ORACLE.as_bytes()),
            "43f0824d269e277212c4d92a17aae0b089ebf815e01796c3023b9f91a7cd5f7e"
        );
        let cases: Value = serde_json::from_str(RAY_ORACLE).unwrap();
        let meshes = catalog().unwrap();
        let mut witnessed = 0;
        for case in cases.as_array().unwrap() {
            let mode = GizmoMode::from_key(case["mode"].as_str().unwrap()).unwrap();
            let placed = case["children"]
                .as_array()
                .unwrap()
                .iter()
                .map(|child| {
                    let mesh = meshes
                        .mesh(
                            mode,
                            GizmoGroup::Picker,
                            child["ordinal"].as_u64().unwrap() as usize,
                        )
                        .unwrap();
                    assert_eq!(mesh.name, child["name"].as_str().unwrap());
                    PlacedGizmoMesh::new(
                        mesh,
                        numbers(&child["matrix"]),
                        child["visible"].as_bool().unwrap(),
                        mesh.material.color,
                        mesh.material.opacity,
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>();
            assert_eq!(visible_meshes(&placed).count(), 0);
            for ray in case["rays"].as_array().unwrap() {
                let hit =
                    pick(numbers(&ray["origin"]), numbers(&ray["direction"]), &placed).unwrap();
                let expected = &ray["hit"];
                if expected.is_null() {
                    assert!(hit.is_none(), "unexpected hit {hit:?} for {ray}");
                } else {
                    let h = hit.unwrap_or_else(|| panic!("missing hit for {ray}"));
                    assert_eq!(h.mesh.name, expected["name"].as_str().unwrap(), "{ray}");
                    assert_eq!(
                        h.mesh.ordinal,
                        expected["ordinal"].as_u64().unwrap() as usize,
                        "{ray}"
                    );
                    assert_eq!(
                        h.face_index,
                        expected["face_index"].as_u64().unwrap() as usize,
                        "{ray}"
                    );
                    assert!(
                        (h.distance - expected["distance"].as_f64().unwrap()).abs() < 1e-9,
                        "{ray}"
                    );
                    let p: [f64; 3] = numbers(&expected["point"]);
                    assert!(
                        h.point.iter().zip(p).all(|(x, y)| (x - y).abs() < 1e-9),
                        "{ray}"
                    );
                }
                witnessed += 1;
            }
        }
        assert_eq!(witnessed, 20);
    }
}
