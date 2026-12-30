//! Bound Create weight authority. Numeric exact-vertex dabs are shared by
//! GTK and MCP. Pointer hit/brush depth and composited heat overlay are not
//! qualified in this tranche; never imply that the textured preview is heat.
use m2m_skin_core::{
    normalize_paint_flat_weights_with_report,
    paint_controls::{paint_control_plan, PaintControlBone, PaintControlStage},
    paint_influence::{paint_influence_plan, PaintInfluence, PaintMode},
    paint_mirror::{paint_mirror, PaintMirror, PaintMirrorBudget},
    paint_names::{paint_name_plan, PaintName, PaintNamePlan, PaintSide},
    paint_slots::project_paint_slots,
    paint_smooth::{paint_smooth_plan, PaintSmoothTarget},
    vertex_adjacency, AdjacencyBudget, FlatJointValidation, Triangles,
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::collections::{BTreeMap, HashMap, HashSet};
type Skin = ([u16; 4], [f32; 4]);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Add,
    Subtract,
    Smooth,
}
#[derive(Clone, Copy, Debug)]
pub struct Dab {
    pub vertex: usize,
    pub falloff: f64,
}
#[derive(Clone)]
struct Row {
    index: usize,
    skin: Skin,
    raw: Option<Vec<PaintInfluence>>,
}
#[derive(Clone)]
struct Stroke {
    before: Vec<Row>,
    after: Vec<Row>,
}
/// The installed brush publishes one history record per physical stroke, not
/// per pointer motion. Keep the first before-row and latest after-row for
/// every touched vertex, including normalization and mirrored changes.
#[derive(Clone)]
struct PendingStroke {
    before: BTreeMap<usize, Row>,
    after: BTreeMap<usize, Row>,
    selected: usize,
    last_touched: usize,
    /// Only true after a full row validation and proven stable f32 result.
    fully_validated: bool,
}
#[derive(Clone)]
pub struct WeightEditor {
    pub options: Vec<usize>,
    pub selected: usize,
    pub last_touched: usize,
    initial: Vec<Skin>,
    overrides: BTreeMap<usize, Vec<PaintInfluence>>,
    undo: Vec<Stroke>,
    redo: Vec<Stroke>,
    pending: Option<PendingStroke>,
}
fn skin(rig: &SkinnedRig, i: usize) -> Skin {
    let v = &rig.vertices[i];
    (v.joints, v.weights)
}
fn union(rows: &mut Vec<Dab>, indices: &mut HashMap<usize, usize>, index: usize, falloff: f64) {
    if let Some(&row) = indices.get(&index) {
        rows[row].falloff = rows[row].falloff.max(falloff);
    } else {
        indices.insert(index, rows.len());
        rows.push(Dab {
            vertex: index,
            falloff,
        });
    }
}
/// Geometry, names and topology cannot change during one locked physical
/// weight stroke. Build their plans once, but evaluate the mutable influence
/// rows and their exact normalization separately for every approved dab.
pub(crate) struct PaintContext {
    joint: usize,
    mode: Mode,
    positions: Vec<[f64; 3]>,
    mirrored: Option<PaintMirror>,
    name: PaintNamePlan,
    adjacency: Option<Vec<Vec<u32>>>,
}
impl PaintContext {
    pub(crate) fn new(
        rig: &SkinnedRig,
        joint: usize,
        mode: Mode,
        mirror: bool,
    ) -> Result<Self, String> {
        let count = rig.vertices.len();
        if count == 0 || count > 100_000 || joint >= rig.joint_count() {
            return Err("Invalid paint geometry or joint".into());
        }
        let (original, lower) = catalog_names(rig);
        let parent = rig
            .nodes
            .iter()
            .enumerate()
            .flat_map(|(i, n)| n.children.iter().map(move |&c| (c, i)))
            .collect::<HashMap<_, _>>();
        let node_joint = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| (n, i))
            .collect::<HashMap<_, _>>();
        let names = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| PaintName {
                original: &original[i],
                lower: &lower[i],
                parent: parent.get(&n).and_then(|p| node_joint.get(p).copied()),
            })
            .collect::<Vec<_>>();
        let name = paint_name_plan(
            *names.get(joint).ok_or("Paint joint outside bound rig")?,
            &names,
        )
        .map_err(|e| format!("Paint name plan: {e:?}"))?;
        let positions = rig
            .vertices
            .iter()
            .map(|v| v.position.map(f64::from))
            .collect::<Vec<_>>();
        let bounds =
            positions
                .iter()
                .fold([[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]], |mut b, p| {
                    for i in 0..3 {
                        b[0][i] = b[0][i].min(p[i]);
                        b[1][i] = b[1][i].max(p[i]);
                    }
                    b
                });
        let mirrored = if mirror {
            Some(
                paint_mirror(
                    &positions,
                    bounds[0],
                    bounds[1],
                    PaintMirrorBudget {
                        max_vertices: 100_000,
                        max_operations: 12_000_000,
                    },
                )
                .map_err(|e| format!("Paint mirror: {e:?}"))?,
            )
        } else {
            None
        };
        let adjacency = if mode == Mode::Smooth {
            Some(
                vertex_adjacency(
                    count,
                    Triangles::Indexed(&rig.indices),
                    AdjacencyBudget {
                        max_vertices: 100_000,
                        max_triangles: 400_000,
                        max_directed_edges: 1_200_000,
                    },
                )
                .map_err(|e| format!("Paint adjacency: {e:?}"))?,
            )
        } else {
            None
        };
        Ok(Self {
            joint,
            mode,
            positions,
            mirrored,
            name,
            adjacency,
        })
    }
}

/// Reuse the installed Paint's exact selected/mirrored weight ramp in a
/// disposable display rig. The current bind result and its original textures,
/// materials, UVs and exported attributes are never modified.
pub(crate) fn heat_preview(
    rig: &SkinnedRig,
    selected: usize,
    mirror: bool,
) -> Result<SkinnedRig, String> {
    use m2m_skin_core::weight_paint_kernels::{observed_heat_color, HeatSelection, HeatSide};
    if rig.vertices.is_empty() || rig.vertices.len() > 100_000 || selected >= rig.joint_count() {
        return Err("Invalid weight heat preview geometry or joint".into());
    }
    let names = catalog_names(rig);
    let paint_names = names
        .0
        .iter()
        .zip(&names.1)
        .map(|(original, lower)| PaintName {
            original,
            lower,
            parent: None,
        })
        .collect::<Vec<_>>();
    let name = paint_name_plan(paint_names[selected], &paint_names)
        .map_err(|e| format!("Paint heat selection: {e:?}"))?;
    let side = match name.side {
        Some(PaintSide::Left) => HeatSide::Left,
        Some(PaintSide::Right) => HeatSide::Right,
        None => HeatSide::None,
    };
    // Bound Create has a flattened expanded geometry. Its actual positions
    // are the weight authority; retain separate primitive draw ranges and
    // use each actual bound geometry's X center for mirrored paint display.
    let mut centers = vec![None; rig.vertices.len()];
    let ranges = if rig.material_parts.is_empty() {
        std::iter::once(0..rig.indices.len()).collect()
    } else {
        rig.material_parts
            .iter()
            .map(|p| p.indices.clone())
            .collect::<Vec<_>>()
    };
    for range in ranges {
        let indices = rig
            .indices
            .get(range)
            .ok_or("Paint heat primitive index range")?;
        if indices.is_empty() {
            continue;
        }
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for &idx in indices {
            let v = rig
                .vertices
                .get(idx as usize)
                .ok_or("Paint heat vertex index")?;
            let x = f64::from(v.position[0]);
            if !x.is_finite() {
                return Err("Nonfinite paint heat position".into());
            }
            min = min.min(x);
            max = max.max(x);
        }
        let center = (min + max) * 0.5;
        for &idx in indices {
            let slot = &mut centers[idx as usize];
            if slot.is_some_and(|old| old != center) && mirror && name.side.is_some() {
                return Err(
                    "Paint heat shared vertex has ambiguous mirrored primitive center".into(),
                );
            }
            *slot = Some(center);
        }
    }
    let heat = weight_preview_material(false);
    let mut preview = rig.clone();
    for (i, v) in preview.vertices.iter_mut().enumerate() {
        if v.joints
            .iter()
            .any(|&j| usize::from(j) >= rig.joint_count())
            || v.weights
                .iter()
                .any(|&x| !x.is_finite() || !(0. ..=1.).contains(&x))
        {
            return Err("Invalid bound weight heat row".into());
        }
        let selection = HeatSelection {
            center: centers[i].unwrap_or(0.),
            side,
            mirror,
            selected: selected as f64,
            mirrored: name.mirror.unwrap_or(selected) as f64,
        };
        v.color = observed_heat_color(
            f64::from(v.position[0]),
            selection,
            &v.joints.map(f64::from),
            &v.weights.map(f64::from),
        )
        .map(|x| x as f32);
    }
    preview.material = heat.clone();
    for part in &mut preview.material_parts {
        part.material = heat.clone();
    }
    Ok(preview)
}

fn weight_preview_material(index: bool) -> mesh2motion_rust_fork_desktop_wgpu_renderer::Material {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::{Material, PbrMaterial};
    Material {
        phong: None,
        opaque_layers: vec![],
        base_color_factor: [1.; 4],
        base_color_texture: None,
        pbr_maps: std::array::from_fn(|_| None),
        pbr: Some(PbrMaterial {
            metallic: 0.,
            roughness: 1.,
            emissive: [0.; 3],
            alpha: m2m_scene::AlphaMode::Opaque,
            unlit: true,
            weight_heat_preview: !index,
            weight_index_preview: index,
            normal_scale: 1.,
            occlusion_strength: 1.,
            dielectric_specular: [0.04, 0.04, 0.04, 1.],
            dielectric_source: [0.; 4],
            source_specular_maps: [false; 2],
            clearcoat: [0.; 2],
        }),
        double_sided: false,
    }
}

/// Exact pre-bind deterministic palette from installed Generators.ts.
/// JS remainder here is on positive numbers and each iterative f64 operation
/// is preserved before Float32 upload. Out-of-palette bone slots stay white.
pub(crate) fn dominant_preview(rig: &SkinnedRig) -> Result<SkinnedRig, String> {
    if rig.vertices.is_empty() || rig.vertices.len() > 100_000 {
        return Err("Invalid pre-bind preview extent".into());
    }
    let mut rgb = [0.2f64, 0.5, 0.8];
    let step = [-0.1, 0.1, 0.3];
    let colors = (0..120)
        .map(|_| {
            for i in 0..3 {
                rgb[i] = (rgb[i] + step[i] + 1.) % 1.;
            }
            [
                (rgb[0] * 0.8) as f32,
                (rgb[1] * 0.8) as f32,
                (rgb[2] * 0.8) as f32,
                1.,
            ]
        })
        .collect::<Vec<_>>();
    let material = weight_preview_material(true);
    let mut display = rig.clone();
    for v in &mut display.vertices {
        if v.joints
            .iter()
            .any(|&i| usize::from(i) >= rig.joint_count())
        {
            return Err("Invalid pre-bind joint slot".into());
        }
        v.color = colors.get(v.joints[0] as usize).copied().unwrap_or([1.; 4]);
    }
    display.material = material.clone();
    for part in &mut display.material_parts {
        part.material = material.clone();
    }
    Ok(display)
}

/// Source-derived path bookkeeping around the existing Rust brush kernels.
/// A staged dab carries absolute falloffs separately from incremental changes,
/// so a refused paint operation cannot advance the accepted drag path.
/// Actual bound positions evaluated from the same skin palette as the static
/// renderer. Keep source corner indices; adjacency is shared with the
/// existing exact paint smoother.
pub(crate) struct BrushSurface {
    positions: Vec<[f64; 3]>,
    neighbors: Vec<Vec<usize>>,
    sorted_x: Vec<usize>,
}
impl BrushSurface {
    pub(crate) fn position_rows(&self)->&[[f64;3]]{&self.positions}
    pub(crate) fn from_bound(rig: &SkinnedRig) -> Result<Self, String> {
        use mesh2motion_rust_fork_desktop_wgpu_renderer::Mat4;
        if rig.vertices.is_empty() || rig.vertices.len() > 100_000 || rig.animation.is_some() {
            return Err("Physical weight brush requires an unanimated, bounded source rig".into());
        }
        let palette = rig
            .skin_matrices(0.)
            .into_iter()
            .map(Mat4::from_array)
            .collect::<Vec<_>>();
        let mut positions = Vec::with_capacity(rig.vertices.len());
        for v in &rig.vertices {
            let mut p = [0.; 3];
            for (&joint, weight) in v.joints.iter().zip(v.weights) {
                if weight > 0. {
                    let transformed = palette
                        .get(joint as usize)
                        .ok_or("Brush joint outside accepted palette")?
                        .transform_point(v.position);
                    for i in 0..3 {
                        p[i] += f64::from(transformed[i]) * f64::from(weight);
                    }
                }
            }
            if !p.iter().all(|v| v.is_finite()) {
                return Err("Nonfinite brush surface position".into());
            }
            positions.push(p);
        }
        let neighbors = vertex_adjacency(
            positions.len(),
            Triangles::Indexed(&rig.indices),
            AdjacencyBudget {
                max_vertices: 100_000,
                max_triangles: 400_000,
                max_directed_edges: 1_200_000,
            },
        )
        .map_err(|e| format!("Brush adjacency: {e:?}"))?
        .into_iter()
        .map(|n| n.into_iter().map(|v| v as usize).collect())
        .collect();
        let mut sorted_x = (0..positions.len()).collect::<Vec<_>>();
        sorted_x
            .sort_unstable_by(|&a, &b| positions[a][0].total_cmp(&positions[b][0]).then(a.cmp(&b)));
        Ok(Self {
            positions,
            neighbors,
            sorted_x,
        })
    }
    pub(crate) fn plan_pointer(
        &self,
        path: &mut BrushPath,
        frame: &crate::app_state::PageObservation,
        rig: &SkinnedRig,
        pointer: [f64; 2],
        css_height: f64,
        radius_px: f64,
    ) -> Result<Option<PlannedBrushDab>, String> {
        use m2m_skeleton_edit::math::Vec3;
        let Some((triangle, center)) =
            crate::rigging_view::rigging_drag::brush_hit(frame, &self.positions, rig, pointer)
        else {
            path.reset_gap();
            return Ok(None);
        };
        let receipt = frame
            .render
            .editor_frame
            .ok_or("Missing accepted brush camera")?;
        let camera = frame.render.camera.map(f64::from);
        let forward = (Vec3(frame.render.camera_target.map(f64::from)) - Vec3(camera))
            .normalize()
            .ok_or("Invalid brush camera direction")?;
        let scale = f64::from(receipt.projection_matrix[5]).abs();
        if !scale.is_finite()
            || scale <= 0.
            || !css_height.is_finite()
            || css_height <= 0.
            || !radius_px.is_finite()
            || radius_px <= 0.
        {
            return Err("Invalid brush projection scale".into());
        }
        let radius = if receipt.requested.orthographic {
            radius_px * 2. / (scale * css_height)
        } else {
            m2m_skin_core::paint_brush::world_radius(
                camera,
                center,
                forward.0,
                1. / scale,
                css_height,
                radius_px,
            )
            .map_err(|e| format!("Brush radius: {e:?}"))?
        };
        if radius <= 0. {
            path.reset_gap();
            return Ok(None);
        }
        let neighbors = triangle.map(|i| self.neighbors[i].as_slice());
        path.plan_impl(
            &self.positions,
            triangle,
            neighbors,
            center,
            camera,
            radius,
            Some(&self.sorted_x),
        )
        .map(Some)
    }
}
#[derive(Clone, Default)]
pub struct BrushPath {
    previous: Option<[f64; 3]>,
    prior: BTreeMap<usize, f64>,
}
pub struct PlannedBrushDab {
    center: [f64; 3],
    pub dabs: Vec<Dab>,
    absolute: Vec<(usize, f64)>,
}
impl BrushPath {
    pub fn reset_gap(&mut self) {
        self.previous = None;
    }
    pub fn plan(
        &self,
        positions: &[[f64; 3]],
        triangle: [usize; 3],
        neighbors: [&[usize]; 3],
        center: [f64; 3],
        camera: [f64; 3],
        radius: f64,
    ) -> Result<PlannedBrushDab, String> {
        self.plan_impl(positions, triangle, neighbors, center, camera, radius, None)
    }
    /// The indexed route is private to BrushSurface, constructed once from
    /// finite actual skin-transformed positions and immutable during a stroke.
    /// The generic public route still validates each supplied vertex.
    #[allow(clippy::too_many_arguments)]
    fn plan_impl(
        &self,
        positions: &[[f64; 3]],
        triangle: [usize; 3],
        neighbors: [&[usize]; 3],
        center: [f64; 3],
        camera: [f64; 3],
        radius: f64,
        sorted_x: Option<&[usize]>,
    ) -> Result<PlannedBrushDab, String> {
        use m2m_skin_core::paint_brush::{surface_falloffs, BrushFacing, BrushFrame};
        if positions.is_empty()
            || positions.len() > 100_000
            || triangle.iter().any(|&i| i >= positions.len())
        {
            return Err("Invalid physical brush geometry".into());
        }
        let surface = surface_falloffs(
            positions.len(),
            triangle,
            triangle.map(|i| positions[i]),
            center,
            neighbors,
        )
        .map_err(|e| format!("Brush surface: {e:?}"))?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
        let frame = BrushFrame::new(
            center,
            self.previous,
            camera,
            radius,
            BrushFacing::SkinnedDepth,
        )
        .map_err(|e| format!("Brush frame: {e:?}"))?;
        // Every point with positive swept-sphere falloff lies inside a
        // padded AABB of the two accepted centers. Surface barycentric
        // seeds can be outside that box and must be included explicitly.
        // Padding conservatively absorbs roundoff at the exact boundary;
        // the original BrushFrame still decides every actual falloff.
        let previous = self.previous.unwrap_or(center);
        let bounds = std::array::from_fn::<_, 3, _>(|axis| {
            let lo = center[axis].min(previous[axis]) - radius;
            let hi = center[axis].max(previous[axis]) + radius;
            let pad = 1e-12 * (lo.abs() + hi.abs() + radius + 1.);
            [lo - pad, hi + pad]
        });
        let candidates = if let Some(sorted) =
            sorted_x.filter(|_| bounds.iter().flatten().all(|v| v.is_finite()))
        {
            let begin = sorted.partition_point(|&i| positions[i][0] < bounds[0][0]);
            let end = sorted.partition_point(|&i| positions[i][0] <= bounds[0][1]);
            let mut ids = sorted[begin..end]
                .iter()
                .copied()
                .filter(|&i| {
                    (1..3).all(|axis| {
                        positions[i][axis] >= bounds[axis][0]
                            && positions[i][axis] <= bounds[axis][1]
                    })
                })
                .chain(surface.keys().copied())
                .collect::<Vec<_>>();
            ids.sort_unstable();
            ids.dedup();
            ids
        } else {
            (0..positions.len()).collect()
        };
        let mut dabs = Vec::new();
        let mut absolute = Vec::new();
        for i in candidates {
            let point = positions[i];
            if let Some(value) = frame
                .increment(
                    point,
                    [0.; 3],
                    surface.get(&i).copied().unwrap_or(0.),
                    self.prior.get(&i).copied().unwrap_or(0.),
                )
                .map_err(|e| format!("Brush increment: {e:?}"))?
            {
                dabs.push(Dab {
                    vertex: i,
                    falloff: value.delta,
                });
                absolute.push((i, value.absolute));
            }
        }
        Ok(PlannedBrushDab {
            center,
            dabs,
            absolute,
        })
    }
    pub fn accept(&mut self, plan: PlannedBrushDab) {
        // Original only moves the last accepted dab center when a nonempty
        // increment exists, even if the manager changed zero vertices.
        if !plan.dabs.is_empty() {
            self.prior.extend(plan.absolute);
            self.previous = Some(plan.center);
        }
    }
}
fn catalog_names(rig: &SkinnedRig) -> (Vec<Vec<u16>>, Vec<Vec<u16>>) {
    (
        rig.joint_names
            .iter()
            .map(|n| n.encode_utf16().collect())
            .collect(),
        rig.joint_names
            .iter()
            .map(|n| n.to_lowercase().encode_utf16().collect())
            .collect(),
    )
}
impl WeightEditor {
    pub fn new(rig: &SkinnedRig, tracking: &str) -> Result<Self, String> {
        if rig.vertices.is_empty() || rig.vertices.len() > 100_000 {
            return Err("Bound weight editor requires 1–100000 actual vertices".into());
        }
        if rig.joint_names.iter().collect::<HashSet<_>>().len() != rig.joint_names.len() {
            return Err("Ambiguous joint names cannot be weight edited".into());
        }
        let (original, lower) = catalog_names(rig);
        let bones = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| PaintControlBone {
                original: &original[i],
                lower: &lower[i],
                child_count: rig.nodes[n].children.len(),
            })
            .collect::<Vec<_>>();
        let tracking = tracking.encode_utf16().collect::<Vec<_>>();
        let plan = paint_control_plan(&bones, None, Some(&tracking), PaintControlStage::Bound)
            .map_err(|e| format!("Paint palette: {e:?}"))?;
        let selected = plan.selected_bone.ok_or("No paintable bound joint")?;
        Ok(Self {
            options: plan.options,
            selected,
            last_touched: 0,
            initial: (0..rig.vertices.len()).map(|i| skin(rig, i)).collect(),
            overrides: BTreeMap::new(),
            undo: vec![],
            redo: vec![],
            pending: None,
        })
    }
    /// Reapply existing raw manual influences and their before/after history
    /// onto a freshly fitted automatic binding of the same indexed geometry.
    /// Resolve every influence by exact old/new bone name; no stale numeric
    /// joint slot survives a graph change. Untouched rows use the new solver
    /// baseline, including when a previous stroke is undone.
    pub(crate) fn rebase_onto(
        &self,
        old_rig: &SkinnedRig,
        new_rig: &mut SkinnedRig,
        tracking: &str,
    ) -> Result<Self, String> {
        if self.active_stroke()
            || old_rig.vertices.len() != new_rig.vertices.len()
            || old_rig.indices != new_rig.indices
            || self.initial.len() != old_rig.vertices.len()
        {
            return Err(
                "Manual weights require the same indexed source geometry and idle stroke".into(),
            );
        }
        let mut editor = Self::new(new_rig, tracking)?;
        let names = new_rig
            .joint_names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i))
            .collect::<HashMap<_, _>>();
        if names.len() != new_rig.joint_names.len() {
            return Err("Ambiguous new paint bone names".into());
        }
        let remap = |id: u32| -> Result<u32, String> {
            let old = old_rig
                .joint_names
                .get(id as usize)
                .ok_or("Old paint joint outside catalog")?;
            names.get(old.as_str()).map(|&i| i as u32).ok_or_else(|| {
                format!("Manual weight bone {old} is missing in the new fitted skeleton")
            })
        };
        let raw_map = |raw: &[PaintInfluence]| -> Result<Vec<PaintInfluence>, String> {
            raw.iter()
                .map(|r| {
                    Ok(PaintInfluence {
                        id: remap(r.id)?,
                        weight: r.weight,
                    })
                })
                .collect()
        };
        let catalog = (0..new_rig.joint_count() as u32).collect::<Vec<_>>();
        let count = new_rig.joint_count();
        let initial = &editor.initial;
        let row = |index: usize, raw: Option<&[PaintInfluence]>| -> Result<Row, String> {
            let baseline = *initial
                .get(index)
                .ok_or("Manual weight vertex outside new source")?;
            let Some(raw) = raw else {
                return Ok(Row {
                    index,
                    skin: baseline,
                    raw: None,
                });
            };
            let raw = raw_map(raw)?;
            let projected = project_paint_slots(&catalog, count, std::slice::from_ref(&raw))
                .map_err(|e| format!("Rebased manual slots: {e:?}"))?;
            let p = &projected[0];
            let j = p.joints.map(|id| id as u16);
            let mut weights = p.weights.map(|w| f64::from(w as f32));
            let jf = j.map(f64::from);
            normalize_paint_flat_weights_with_report(
                Some(1.),
                &mut weights,
                FlatJointValidation {
                    indices: &jf,
                    count: count as f64,
                },
            )
            .map_err(|e| format!("Rebased manual normalization: {e:?}"))?;
            Ok(Row {
                index,
                skin: (j, weights.map(|w| w as f32)),
                raw: Some(raw),
            })
        };
        let strokes = |stack: &[Stroke]| -> Result<Vec<Stroke>, String> {
            stack
                .iter()
                .map(|s| {
                    Ok(Stroke {
                        before: s
                            .before
                            .iter()
                            .map(|r| row(r.index, r.raw.as_deref()))
                            .collect::<Result<_, _>>()?,
                        after: s
                            .after
                            .iter()
                            .map(|r| row(r.index, r.raw.as_deref()))
                            .collect::<Result<_, _>>()?,
                    })
                })
                .collect()
        };
        let current = self
            .overrides
            .iter()
            .map(|(&i, r)| row(i, Some(r)))
            .collect::<Result<Vec<_>, _>>()?;
        let undo = strokes(&self.undo)?;
        let redo = strokes(&self.redo)?;
        if let Ok(selected) = remap(self.selected as u32) {
            if editor.options.contains(&(selected as usize)) {
                editor.selected = selected as usize;
            }
        }
        editor.last_touched = self.last_touched;
        editor.undo = undo;
        editor.redo = redo;
        editor.restore(new_rig, &current);
        Self::validate(new_rig)?;
        Ok(editor)
    }
    pub fn active_stroke(&self) -> bool {
        self.pending.is_some()
    }
    pub fn begin_stroke(&mut self) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("A physical weight stroke is already active".into());
        }
        self.pending = Some(PendingStroke {
            before: BTreeMap::new(),
            after: BTreeMap::new(),
            selected: self.selected,
            last_touched: self.last_touched,
            fully_validated: false,
        });
        Ok(())
    }
    pub fn cancel_stroke(&mut self, rig: &mut SkinnedRig) {
        if let Some(pending) = self.pending.take() {
            let before = pending.before.into_values().collect::<Vec<_>>();
            self.restore(rig, &before);
            self.selected = pending.selected;
            self.last_touched = pending.last_touched;
        }
    }
    pub fn finish_stroke(&mut self, rig: &mut SkinnedRig) -> Result<usize, String> {
        if self.pending.is_none() {
            return Err("No active physical weight stroke".into());
        }
        if let Err(e) = Self::validate(rig) {
            self.cancel_stroke(rig);
            return Err(e);
        }
        let pending = self.pending.take().expect("checked active stroke");
        let touched = pending.before.len();
        if touched > 0 {
            self.record(Stroke {
                before: pending.before.into_values().collect(),
                after: pending.after.into_values().collect(),
            });
        }
        Ok(touched)
    }
    fn record(&mut self, stroke: Stroke) {
        self.undo.push(stroke);
        if self.undo.len() > 20 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn painted(&self, i: usize) -> bool {
        self.overrides.contains_key(&i)
    }
    pub fn painted_count(&self) -> usize {
        self.overrides.len()
    }
    pub fn select(&mut self, j: usize) -> Result<(), String> {
        if !self.options.contains(&j) {
            return Err("Exact paintable bone required".into());
        }
        self.selected = j;
        Ok(())
    }
    fn current(&self, rig: &SkinnedRig, i: usize) -> Vec<PaintInfluence> {
        if let Some(raw) = self.overrides.get(&i) {
            return raw.clone();
        }
        let (j, w) = skin(rig, i);
        let mut rows = Vec::<PaintInfluence>::new();
        for (id, weight) in j.into_iter().zip(w) {
            if weight <= 0. {
                continue;
            }
            if let Some(r) = rows.iter_mut().find(|r| r.id == u32::from(id)) {
                r.weight += f64::from(weight);
            } else {
                rows.push(PaintInfluence {
                    id: u32::from(id),
                    weight: f64::from(weight),
                });
            }
        }
        rows
    }
    fn capture(&self, rig: &SkinnedRig, i: usize) -> Row {
        Row {
            index: i,
            skin: skin(rig, i),
            raw: self.overrides.get(&i).cloned(),
        }
    }
    fn restore(&mut self, rig: &mut SkinnedRig, rows: &[Row]) {
        for r in rows {
            let v = &mut rig.vertices[r.index];
            v.joints = r.skin.0;
            v.weights = r.skin.1;
            if let Some(raw) = &r.raw {
                self.overrides.insert(r.index, raw.clone());
            } else {
                self.overrides.remove(&r.index);
            }
        }
    }
    pub fn undo(&mut self, rig: &mut SkinnedRig, redo: bool) -> Result<(), String> {
        if self.active_stroke() {
            return Err("Finish or cancel the physical weight stroke first".into());
        }
        if redo {
            let r = self.redo.pop().ok_or("No weight redo history")?;
            self.restore(rig, &r.after);
            self.undo.push(r);
        } else {
            let r = self.undo.pop().ok_or("No weight undo history")?;
            self.restore(rig, &r.before);
            self.redo.push(r);
        }
        Ok(())
    }
    pub fn reset(&mut self, rig: &mut SkinnedRig) -> Result<(), String> {
        if self.active_stroke() {
            return Err("Finish or cancel the physical weight stroke first".into());
        }
        if self.initial.len() != rig.vertices.len() {
            return Err("Bound weight source changed".into());
        }
        for (v, &(j, w)) in rig.vertices.iter_mut().zip(&self.initial) {
            v.joints = j;
            v.weights = w;
        }
        self.overrides.clear();
        self.undo.clear();
        self.redo.clear();
        Ok(())
    }
    pub fn validate(rig: &SkinnedRig) -> Result<(), String> {
        let mut weights = rig
            .vertices
            .iter()
            .flat_map(|v| v.weights.map(f64::from))
            .collect::<Vec<_>>();
        let joints = rig
            .vertices
            .iter()
            .flat_map(|v| v.joints.map(f64::from))
            .collect::<Vec<_>>();
        normalize_paint_flat_weights_with_report(
            Some(rig.vertices.len() as f64),
            &mut weights,
            FlatJointValidation {
                indices: &joints,
                count: rig.joint_count() as f64,
            },
        )
        .map_err(|e| format!("Bound weights: {e:?}"))?;
        if weights
            .iter()
            .zip(rig.vertices.iter().flat_map(|v| v.weights.map(f64::from)))
            .any(|(a, b)| (*a - b).abs() > 1e-6)
        {
            return Err("Bound weights require normalization before finish".into());
        }
        Ok(())
    }
    pub fn paint(
        &mut self,
        rig: &mut SkinnedRig,
        joint: usize,
        dabs: &[Dab],
        strength: f64,
        mode: Mode,
        mirror: bool,
    ) -> Result<usize, String> {
        let context = PaintContext::new(rig, joint, mode, mirror)?;
        self.paint_impl(rig, dabs, strength, &context, false)
    }
    /// Only used by the locked worker candidate. No caller can mutate its
    /// mesh between dabs. The public exact-vertex path still validates the
    /// whole mesh on every call.
    pub(crate) fn paint_prepared(
        &mut self,
        rig: &mut SkinnedRig,
        dabs: &[Dab],
        strength: f64,
        context: &PaintContext,
    ) -> Result<usize, String> {
        self.paint_impl(rig, dabs, strength, context, true)
    }
    fn paint_impl(
        &mut self,
        rig: &mut SkinnedRig,
        dabs: &[Dab],
        strength: f64,
        context: &PaintContext,
        locked: bool,
    ) -> Result<usize, String> {
        let joint = context.joint;
        let mode = context.mode;
        let count = rig.vertices.len();
        let bone_count = rig.joint_count();
        if count > 100_000
            || count != self.initial.len()
            || count != context.positions.len()
            || !self.options.contains(&joint)
            || dabs.is_empty()
            || dabs.len() > if self.active_stroke() { count } else { 256 }
            || !strength.is_finite()
            || !(0. < strength && strength <= 1.)
        {
            return Err("Invalid bounded exact vertex stroke".into());
        }
        let mut seen = HashSet::new();
        if dabs.iter().any(|d| {
            d.vertex >= count
                || !seen.insert(d.vertex)
                || !d.falloff.is_finite()
                || !(0. < d.falloff && d.falloff <= 1.)
        }) {
            return Err("Invalid or duplicate exact paint vertex".into());
        }
        let positions = &context.positions;
        let mirrored = &context.mirrored;
        let name = context.name;
        let mut direct = Vec::new();
        let mut other = Vec::new();
        let mut direct_index = HashMap::new();
        let mut other_index = HashMap::new();
        for d in dabs {
            let eligible = mirrored.as_ref().is_none_or(|m| {
                mode == Mode::Smooth
                    || name.side.is_none()
                    || match name.side {
                        Some(PaintSide::Left) => positions[d.vertex][0] > m.center_x,
                        Some(PaintSide::Right) => positions[d.vertex][0] < m.center_x,
                        None => true,
                    }
            });
            if !eligible {
                continue;
            }
            union(&mut direct, &mut direct_index, d.vertex, d.falloff);
            if let Some(i) = mirrored.as_ref().and_then(|m| m.counterparts[d.vertex]) {
                if mode == Mode::Smooth || name.side.is_none() {
                    union(&mut direct, &mut direct_index, i as usize, d.falloff);
                } else {
                    union(&mut other, &mut other_index, i as usize, d.falloff);
                }
            }
        }
        let mut plan = Vec::<(usize, Vec<PaintInfluence>)>::new();
        if mode == Mode::Smooth && !direct.is_empty() {
            let adjacency = context
                .adjacency
                .as_ref()
                .ok_or("Missing paint adjacency")?;
            let mut rows = Vec::new();
            let mut seen = HashMap::<usize, usize>::new();
            let mut row_at = |i: usize| {
                *seen.entry(i).or_insert_with(|| {
                    let r = rows.len();
                    rows.push(self.current(rig, i));
                    r
                })
            };
            let mut neighbors = Vec::new();
            let mut targets = Vec::new();
            for d in &direct {
                let row = row_at(d.vertex);
                let start = neighbors.len();
                for &n in &adjacency[d.vertex] {
                    neighbors.push(row_at(n as usize));
                }
                targets.push(PaintSmoothTarget {
                    row,
                    falloff: d.falloff,
                    start,
                    count: neighbors.len() - start,
                });
            }
            let result = paint_smooth_plan(&rows, &targets, &neighbors, strength, bone_count)
                .map_err(|e| format!("Paint smooth: {e:?}"))?;
            plan.extend(
                direct
                    .iter()
                    .zip(result)
                    .filter_map(|(d, r)| (!r.is_empty()).then_some((d.vertex, r))),
            );
        } else if mode != Mode::Smooth {
            let mode = if mode == Mode::Add {
                PaintMode::Add
            } else {
                PaintMode::Subtract
            };
            for (rows, target, fallback) in [
                (direct, joint, name.fallback),
                (other, name.mirror.unwrap_or(joint), name.mirror_fallback),
            ] {
                for d in rows {
                    let r = paint_influence_plan(
                        &self.current(rig, d.vertex),
                        target as u32,
                        fallback.map(|i| i as u32),
                        strength,
                        d.falloff,
                        mode,
                        bone_count,
                    )
                    .map_err(|e| format!("Paint influence: {e:?}"))?;
                    plan.push((d.vertex, r));
                }
            }
        }
        let touched = plan.len();
        let catalog = (0..bone_count as u32).collect::<Vec<_>>();
        let projected = project_paint_slots(
            &catalog,
            bone_count,
            &plan.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>(),
        )
        .map_err(|e| format!("Paint slots: {e:?}"))?;
        let sparse = locked && self.pending.as_ref().is_some_and(|p| p.fully_validated);
        // Keep the original last-write ordering if direct and mirrored rows
        // ever select the same vertex. Sparse mode changes only allocation,
        // never the ordered per-row normalization authority.
        let mut changed = plan
            .iter()
            .map(|(i, _)| *i)
            .collect::<std::collections::BTreeSet<_>>();
        let mut staged = if sparse {
            plan.iter()
                .zip(projected)
                .map(|((i, _), p)| {
                    (
                        *i,
                        (p.joints.map(|j| j as u16), p.weights.map(|w| w as f32)),
                    )
                })
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect::<Vec<_>>()
        } else {
            let mut rows = (0..count).map(|i| (i, skin(rig, i))).collect::<Vec<_>>();
            for ((i, _), p) in plan.iter().zip(projected) {
                rows[*i].1 = (p.joints.map(|j| j as u16), p.weights.map(|w| w as f32));
            }
            rows
        };
        let row_index = |rows: &[(usize, Skin)], vertex: usize| {
            if sparse {
                rows.binary_search_by_key(&vertex, |(id, _)| *id)
                    .expect("staged row")
            } else {
                vertex
            }
        };
        let joints = staged
            .iter()
            .flat_map(|(_, s)| s.0.map(f64::from))
            .collect::<Vec<_>>();
        let mut weights = staged
            .iter()
            .flat_map(|(_, s)| s.1.map(f64::from))
            .collect::<Vec<_>>();
        let normalized = normalize_paint_flat_weights_with_report(
            Some(staged.len() as f64),
            &mut weights,
            FlatJointValidation {
                indices: &joints,
                count: bone_count as f64,
            },
        )
        .map_err(|e| format!("Paint normalization: {e:?}"))?;
        changed.extend(normalized.into_iter().map(|row| staged[row].0));
        for &i in &changed {
            let row = row_index(&staged, i);
            staged[row].1 .1 = std::array::from_fn(|s| weights[row * 4 + s] as f32);
        }
        // Even a f64-normalized row has to remain normalized after Float32
        // projection. Check this explicitly before carrying the proof into
        // the next locked dab. All unchanged rows already passed the previous
        // complete normalization and cannot be changed outside this worker.
        let stable = locked
            && changed.iter().all(|i| {
                let (j, w) = staged[row_index(&staged, *i)].1;
                j.iter().all(|&id| usize::from(id) < bone_count)
                    && w.iter().all(|&x| x.is_finite() && (0. ..=1.).contains(&x))
                    && (w.into_iter().map(f64::from).sum::<f64>() - 1.).abs() <= 1e-6
            });
        // Exact per-stroke before/after attributes and raw override rows.
        // No empty stroke invalidates redo, and no failed plan publishes.
        let raw = plan.into_iter().collect::<BTreeMap<_, _>>();
        let before = changed
            .iter()
            .map(|&i| self.capture(rig, i))
            .collect::<Vec<_>>();
        let after = changed
            .iter()
            .map(|&i| Row {
                index: i,
                skin: staged[row_index(&staged, i)].1,
                raw: raw
                    .get(&i)
                    .cloned()
                    .or_else(|| self.overrides.get(&i).cloned()),
            })
            .collect::<Vec<_>>();
        self.selected = joint;
        self.last_touched = touched;
        if !before.is_empty() {
            self.restore(rig, &after);
            if let Some(pending) = self.pending.as_mut() {
                pending.fully_validated = stable;
                for row in before {
                    pending.before.entry(row.index).or_insert(row);
                }
                for row in after {
                    pending.after.insert(row.index, row);
                }
            } else {
                self.record(Stroke { before, after });
            }
        }
        Ok(touched)
    }
}

#[cfg(test)]
mod brush_path_tests {
    use super::*;
    #[test]
    fn rejected_plan_does_not_consume_falloff_and_gap_does_not_sweep() {
        let points = [
            [0., 0., 0.],
            [0.2, 0., 0.],
            [0., 0.2, 0.],
            [1., 0., 0.],
            [2., 0., 0.],
            [2.2, 0., 0.],
            [2., 0.2, 0.],
        ];
        let mut path = BrushPath::default();
        let candidate = |path: &BrushPath, center, triangle| {
            path.plan(
                &points,
                triangle,
                [&[], &[], &[]],
                center,
                [0., 0., 5.],
                0.25,
            )
            .unwrap()
        };
        let a = candidate(&path, [0., 0., 0.], [0, 1, 2]);
        assert!(a.dabs.iter().any(|d| d.vertex == 0 && d.falloff == 1.));
        let retry = candidate(&path, [0., 0., 0.], [0, 1, 2]);
        assert_eq!(a.dabs.len(), retry.dabs.len());
        assert_eq!(a.dabs[0].falloff, retry.dabs[0].falloff);
        path.accept(a);
        assert!(candidate(&path, [0., 0., 0.], [0, 1, 2]).dabs.is_empty());
        let swept = candidate(&path, [2., 0., 0.], [4, 5, 6]);
        assert!(swept.dabs.iter().any(|d| d.vertex == 3));
        path.reset_gap();
        let separated = candidate(&path, [2., 0., 0.], [4, 5, 6]);
        assert!(!separated.dabs.iter().any(|d| d.vertex == 3));
        path.accept(separated);
        assert!(candidate(&path, [2., 0., 0.], [4, 5, 6]).dabs.is_empty());
    }
    #[test]
    fn prepared_stroke_matches_fresh_geometry_plans_exactly() {
        use crate::{catalog::Assets, import_scene::ImportedModel, rigging::RiggingDraft};
        use m2m_rig_catalog::SkeletonType;
        use std::path::Path;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let fixture =
            repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx");
        let make = || {
            let source = ImportedModel::open(&fixture).unwrap();
            let mut draft = RiggingDraft::prepare(&assets, source, SkeletonType::Human).unwrap();
            draft.begin_edit().unwrap();
            draft.bind_with_weights(true).unwrap();
            draft
        };
        let rows = |r: &SkinnedRig| {
            (0..r.vertices.len())
                .map(|i| skin(r, i))
                .collect::<Vec<_>>()
        };
        for mode in [Mode::Add, Mode::Subtract, Mode::Smooth] {
            for mirror in [false, true] {
                let mut a = make();
                let mut b = make();
                a.preview.vertices[2].weights = [0.2, 0.2, 0., 0.];
                b.preview.vertices[2].weights = [0.2, 0.2, 0., 0.];
                let ea = a.weight_editor.as_mut().unwrap();
                let eb = b.weight_editor.as_mut().unwrap();
                let joint = ea.selected;
                let context = PaintContext::new(&b.preview, joint, mode, mirror).unwrap();
                ea.begin_stroke().unwrap();
                eb.begin_stroke().unwrap();
                for dabs in [
                    vec![Dab {
                        vertex: 0,
                        falloff: 0.3,
                    }],
                    vec![
                        Dab {
                            vertex: 0,
                            falloff: 0.7,
                        },
                        Dab {
                            vertex: 1,
                            falloff: 0.5,
                        },
                    ],
                ] {
                    let fresh = ea
                        .paint(&mut a.preview, joint, &dabs, 0.5, mode, mirror)
                        .unwrap();
                    let cached = eb
                        .paint_prepared(&mut b.preview, &dabs, 0.5, &context)
                        .unwrap();
                    assert_eq!(fresh, cached);
                    assert_eq!(rows(&a.preview), rows(&b.preview));
                    assert_eq!(ea.overrides, eb.overrides);
                }
                assert_eq!(
                    ea.finish_stroke(&mut a.preview).unwrap(),
                    eb.finish_stroke(&mut b.preview).unwrap()
                );
                assert_eq!(ea.can_undo(), eb.can_undo());
                if ea.can_undo() {
                    ea.undo(&mut a.preview, false).unwrap();
                    eb.undo(&mut b.preview, false).unwrap();
                    assert_eq!(rows(&a.preview), rows(&b.preview));
                    ea.undo(&mut a.preview, true).unwrap();
                    eb.undo(&mut b.preview, true).unwrap();
                    assert_eq!(rows(&a.preview), rows(&b.preview));
                    assert_eq!(ea.overrides, eb.overrides);
                }
            }
        }
    }
    #[test]
    fn indexed_surface_candidates_preserve_exact_swept_and_seed_falloffs() {
        let points = (0..3000)
            .map(|i| {
                [
                    (i % 37) as f64 * 0.031 - 0.58,
                    ((i / 37) % 23) as f64 * 0.043 - 0.47,
                    (i / 851) as f64 * 0.039 - 0.06,
                ]
            })
            .collect::<Vec<_>>();
        let mut sorted = (0..points.len()).collect::<Vec<_>>();
        sorted.sort_unstable_by(|&a, &b| points[a][0].total_cmp(&points[b][0]).then(a.cmp(&b)));
        let mut a = BrushPath::default();
        let mut b = BrushPath::default();
        for (k, center) in [
            [-0.3, 0.1, 0.1],
            [0.2, 0.27, 0.],
            [0.4, -0.1, 0.],
            [0.4, -0.1, 0.],
            [0., 0., 0.],
        ]
        .into_iter()
        .enumerate()
        {
            if k == 4 {
                a.reset_gap();
                b.reset_gap();
            }
            let triangle = [0, 1, 37];
            let neighbors = [&[38, 66][..], &[39][..], &[1000, 2000][..]];
            let fresh = a
                .plan(&points, triangle, neighbors, center, [0., 0., 2.], 0.13)
                .unwrap();
            let indexed = b
                .plan_impl(
                    &points,
                    triangle,
                    neighbors,
                    center,
                    [0., 0., 2.],
                    0.13,
                    Some(&sorted),
                )
                .unwrap();
            assert_eq!(fresh.absolute, indexed.absolute);
            assert_eq!(
                fresh
                    .dabs
                    .iter()
                    .map(|d| (d.vertex, d.falloff))
                    .collect::<Vec<_>>(),
                indexed
                    .dabs
                    .iter()
                    .map(|d| (d.vertex, d.falloff))
                    .collect::<Vec<_>>()
            );
            a.accept(fresh);
            b.accept(indexed);
        }
    }
    #[test]
    fn heat_preview_preserves_authored_rig_and_uses_exact_weight_ramp() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human/variations/base.glb");
        let mut rig = SkinnedRig::load_bytes(&std::fs::read(path).unwrap(), None).unwrap();
        let selected = rig.joint_names.iter().position(|n| n == "pelvis").unwrap();
        let old_color = rig.vertices[0].color;
        rig.vertices[0].joints = [selected as u16, 0, 0, 0];
        rig.vertices[0].weights = [0.5, 0.5, 0., 0.];
        let heat = heat_preview(&rig, selected, true).unwrap();
        assert_eq!(rig.vertices[0].color, old_color);
        assert_eq!(heat.vertices[0].color, [0., 1., 0., 0.9]);
        assert_eq!(heat.indices, rig.indices);
        assert_eq!(heat.joint_names, rig.joint_names);
        assert!(heat.material.pbr.unwrap().weight_heat_preview);
        assert!(heat.material.base_color_texture.is_none());
        for (original, display) in rig.vertices.iter().zip(&heat.vertices) {
            assert_eq!(original.position, display.position);
            assert_eq!(original.normal, display.normal);
            assert_eq!(original.tex_coord, display.tex_coord);
            assert_eq!(original.weights, display.weights);
            assert_eq!(original.joints, display.joints);
        }
    }

    #[test]
    #[ignore = "actual Vulkan required"]
    fn actual_native_weight_heat_pixels_and_optional_wire_overlay() {
        use mesh2motion_rust_fork_desktop_wgpu_renderer::{
            FloorGridSettings, Mat4, NativeRenderer, RendererConfig,
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets/human/variations/base.glb");
        let mut rig = SkinnedRig::load_bytes(&std::fs::read(path).unwrap(), None).unwrap();
        let selected = rig.joint_names.iter().position(|n| n == "pelvis").unwrap();
        for v in &mut rig.vertices {
            v.joints = [selected as u16, 0, 0, 0];
            v.weights = [1., 0., 0., 0.];
        }
        let heat = heat_preview(&rig, selected, false).unwrap();
        let pose = heat.skin_matrices(0.);
        let eye = [0., 0.9, 3.8];
        let center = [0., 0.9, 0.];
        let view = Mat4::perspective(0.65, 1., 0.01, 100.)
            .unwrap()
            .multiply(Mat4::look_at(eye, center, [0., 1., 0.]).unwrap())
            .to_array();
        let mut renderer = NativeRenderer::new(RendererConfig {
            width: 256,
            height: 256,
            max_frames: 1,
        })
        .unwrap();
        renderer.load_rig(heat).unwrap();
        renderer.set_pose(pose).unwrap();
        renderer.set_view_proj(view);
        renderer.set_camera_position(eye).unwrap();
        renderer.set_shadow_strength(0.).unwrap();
        renderer
            .set_floor_grid(FloorGridSettings {
                visible: false,
                ..Default::default()
            })
            .unwrap();
        let frame = renderer.capture_frame().unwrap();
        let red = |r: &[u8]| {
            r.as_chunks::<4>()
                .0
                .iter()
                .filter(|p| (228..=231).contains(&p[0]) && p[1] <= 2 && p[2] <= 2 && p[3] == 255)
                .count()
        };
        let plain = red(&frame.rgba);
        assert!(plain > 1000, "actual opaque heat red pixels {plain}");
        renderer.set_wireframe(true);
        let wire = renderer.capture_frame().unwrap();
        let mixed = wire
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(frame.rgba.as_chunks::<4>().0.iter())
            .filter(|(p, q)| {
                (228..=231).contains(&q[0])
                    && q[1] <= 2
                    && q[2] <= 2
                    && p[1] > 5
                    && p[2] > 5
                    && p[3] == 255
            })
            .count();
        assert!(
            mixed > 20 && red(&wire.rgba) > 100,
            "actual mixed wire {mixed}, remaining red {}",
            red(&wire.rgba)
        );
        eprintln!(
            "GPU heat pixels {plain}; wire effect pixels {mixed}; remaining red {}",
            red(&wire.rgba)
        );
    }
    #[test]
    fn prebind_palette_and_manual_history_rebase_keep_exact_source_identity() {
        use crate::{catalog::Assets, import_scene::ImportedModel, rigging::RiggingDraft};
        use m2m_rig_catalog::SkeletonType;
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let assets = Assets::open(&repo.join("native-assets")).unwrap();
        let model = ImportedModel::open(
            &repo.join("crates/m2m-fbx-transfer/tests/fixtures/generic-static-textured.fbx"),
        )
        .unwrap();
        let mut d = RiggingDraft::prepare(&assets, model, SkeletonType::Human).unwrap();
        d.begin_edit().unwrap();
        d.bind_with_weights(true).unwrap();
        let mut original = d.preview.clone();
        let tracking = d.tracking_name.clone();
        let old = d.weight_editor.as_mut().unwrap();
        let joint = *old
            .options
            .iter()
            .find(|&&j| {
                !original.vertices[0]
                    .joints
                    .iter()
                    .zip(original.vertices[0].weights)
                    .any(|(&id, w)| usize::from(id) == j && w > 0.)
            })
            .unwrap();
        old.paint(
            &mut d.preview,
            joint,
            &[Dab {
                vertex: 0,
                falloff: 1.,
            }],
            0.5,
            Mode::Add,
            false,
        )
        .unwrap();
        let old_manual = old.overrides[&0].clone();
        // Make a distinct new automatic row, then ensure undo reveals that
        // new baseline, not the stale original bone-slot table.
        original.vertices[0].joints = [0; 4];
        original.vertices[0].weights = [1., 0., 0., 0.];
        let baseline = skin(&original, 0);
        let mut rebased = old
            .rebase_onto(&d.preview, &mut original, &tracking)
            .unwrap();
        assert_eq!(rebased.overrides[&0], old_manual);
        let painted = skin(&original, 0);
        rebased.undo(&mut original, false).unwrap();
        assert_eq!(skin(&original, 0), baseline);
        rebased.undo(&mut original, true).unwrap();
        assert_eq!(skin(&original, 0), painted);
        let source_col = original.vertices[0].color;
        original.vertices[0].joints[0] = 0;
        let display = dominant_preview(&original).unwrap();
        assert_eq!(original.vertices[0].color, source_col);
        assert!(display.material.pbr.unwrap().weight_index_preview);
        assert_eq!(display.vertices[0].color, [0.08, 0.48, 0.08, 1.]);
        let mut broken = original.clone();
        broken.joint_names[joint] = "missing-original-id".into();
        assert!(old
            .rebase_onto(&d.preview, &mut broken, &tracking)
            .err()
            .unwrap()
            .contains(&d.preview.joint_names[joint]));
    }
}
