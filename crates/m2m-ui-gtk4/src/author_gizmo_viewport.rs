//! Bridge the source-derived author gizmo layout to the exact baked mesh capture.
//! The accepted worker frame owns both drawing and picking; neither recomputes
//! a later pose or relies on UI dimensions. No source geometry is rebaked.
use crate::{
    author_gizmo_meshes as meshes,
    author_manipulation::{
        affine12_to_mat4, picking, ray, ray_camera_from_view, Affine12, GizmoAxis, GizmoMode, Space,
    },
    author_manipulation_gizmo as layout,
    viewport::{EditorBoneFrame, EditorFrameReceipt, EditorFrameSource},
};
use mesh2motion_rust_fork_desktop_wgpu_renderer::{GizmoPrimitive, GizmoSpan, GizmoVertex};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct AuthorOverlayRequest {
    pub bone: usize,
    pub mode: GizmoMode,
    pub space: Space,
    pub axis: Option<GizmoAxis>,
    pub dragging: bool,
    /// Three-order start position/quaternion from the accepted down frame.
    pub world_position_start: [f64; 3],
    pub world_quaternion_start: [f64; 4],
    pub rotation_axis: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct AuthorOverlayBatch {
    pub request: AuthorOverlayRequest,
    pub receipt: EditorFrameReceipt,
    pub world_position: [f64; 3],
    /// Three [x,y,z,w] world quaternion; same decomposition as drag driver.
    pub world_quaternion: [f64; 4],
    pub ray_camera: ray::Camera,
    pub instances: Arc<[meshes::PlacedGizmoMesh<'static>]>,
}

const IDENTITY: [f64; 16] = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

fn axis_name(axis: GizmoAxis) -> &'static str {
    match axis {
        GizmoAxis::X => "X",
        GizmoAxis::Y => "Y",
        GizmoAxis::Z => "Z",
        GizmoAxis::XY => "XY",
        GizmoAxis::YZ => "YZ",
        GizmoAxis::XZ => "XZ",
        GizmoAxis::XYZ => "XYZ",
        GizmoAxis::E => "E",
        GizmoAxis::XYZE => "XYZE",
    }
}

fn name_axis(name: &str) -> Option<GizmoAxis> {
    match name {
        "X" => Some(GizmoAxis::X),
        "Y" => Some(GizmoAxis::Y),
        "Z" => Some(GizmoAxis::Z),
        "XY" => Some(GizmoAxis::XY),
        "YZ" => Some(GizmoAxis::YZ),
        "XZ" => Some(GizmoAxis::XZ),
        "XYZ" => Some(GizmoAxis::XYZ),
        "E" => Some(GizmoAxis::E),
        "XYZE" => Some(GizmoAxis::XYZE),
        _ => None,
    }
}

/// Exactly one immutable placed batch per accepted evaluated pose/camera.
pub fn build(
    req: &AuthorOverlayRequest,
    bones: &[EditorBoneFrame],
    receipt: EditorFrameReceipt,
    camera: [f32; 3],
    camera_target: [f32; 3],
) -> Result<AuthorOverlayBatch, String> {
    if receipt.source != EditorFrameSource::AuthorDocument
        || receipt.requested.dimensions.contains(&0)
        || !camera.iter().chain(&camera_target).all(|x| x.is_finite())
        || req.axis.is_some_and(|axis| !axis.valid_for(req.mode))
        || (req.dragging && req.axis.is_none())
    {
        return Err("Invalid author overlay request/receipt".into());
    }
    let bone = bones
        .get(req.bone)
        .ok_or("Author overlay bone outside accepted pose")?;
    let world = affine12_to_mat4(Affine12(bone.world.0));
    if !world.iter().all(|v| v.is_finite()) {
        return Err("Invalid author overlay world affine".into());
    }
    let world_position = ray::set_from_matrix_position(world);
    let world_quaternion = ray::affine_rotation_quat(world);
    if req.dragging
        && !req
            .world_position_start
            .iter()
            .chain(&req.world_quaternion_start)
            .chain(&req.rotation_axis)
            .all(|x| x.is_finite())
    {
        return Err("Invalid author gizmo drag start".into());
    }
    let (position_start, quaternion_start) = if req.dragging {
        (req.world_position_start, req.world_quaternion_start)
    } else {
        (world_position, world_quaternion)
    };
    let orthographic = receipt.requested.orthographic;
    let view = receipt.view_matrix.map(f64::from);
    let projection = receipt.projection_matrix.map(f64::from);
    let ray_camera = ray_camera_from_view(view, projection, !orthographic)
        .map_err(|e| format!("Invalid author gizmo camera: {e:?}"))?;
    // The accepted native view matrix is authoritative, also for the driver;
    // do not reconstruct the basis via a second look-at (fails at orbit poles).
    let position = ray::set_from_matrix_position(ray_camera.matrix_world);
    let forward = ray::transform_direction(ray_camera.matrix_world, [0., 0., -1.]);
    // Native ortho uses symmetric ±radius*request.zoom*1.35 extents, baked
    // into projection[5]. Perspective uses the actual 15° lens and changes
    // eye distance for zoom; the original camera.zoom must therefore be 1.
    let top = if orthographic { 1. / projection[5] } else { 0. };
    if orthographic && (!top.is_finite() || top <= 0.) {
        return Err("Invalid author gizmo orthographic extent".into());
    }
    let mode = match req.mode {
        GizmoMode::Translate => layout::Mode::Translate,
        GizmoMode::Rotate => layout::Mode::Rotate,
        GizmoMode::Scale => layout::Mode::Scale,
    };
    let space = match req.space {
        Space::Local => layout::Space::Local,
        Space::World => layout::Space::World,
    };
    let state = layout::LayoutState {
        mode,
        space,
        axis: req.axis.map(axis_name),
        world_position,
        world_quaternion,
        world_position_start: position_start,
        world_quaternion_start: quaternion_start,
        camera: layout::GizmoCamera {
            orthographic,
            top,
            bottom: -top,
            zoom: 1.,
            fov: 15.,
            position,
            forward,
        },
        // Installed NewAnimationEngine: rotate/local/default visibility, size .45.
        size: 0.45,
        show_x: true,
        show_y: true,
        show_z: true,
        dragging: req.dragging,
        enabled: true,
        rotation_axis: req.rotation_axis,
    };
    let catalog_mode =
        meshes::GizmoMode::from_key(mode.key()).ok_or("Author gizmo source mode mismatch")?;
    let catalog = meshes::catalog()?;
    let handles = layout::gizmo_layout(
        &state,
        &layout::GizmoDefaults::default(),
        &layout::MaterialLib::default(),
    );
    let mut ordinals = [0usize; 3];
    let mut instances = Vec::with_capacity(handles.len());
    for handle in &handles {
        let (group, slot) = match handle.group {
            layout::Group::Picker => (meshes::GizmoGroup::Picker, 0),
            layout::Group::Gizmo => (meshes::GizmoGroup::Gizmo, 1),
            layout::Group::Helper => (meshes::GizmoGroup::Helper, 2),
        };
        let ordinal = ordinals[slot];
        ordinals[slot] += 1;
        let mesh = catalog
            .mesh(catalog_mode, group, ordinal)
            .ok_or("Author gizmo layout exceeds source group")?;
        if mesh.name != handle.name || mesh.tag.as_deref() != handle.tag {
            return Err(format!(
                "Author gizmo source/order mismatch {group:?}#{ordinal}: {:?}/{:?} vs {:?}/{:?}",
                mesh.name, mesh.tag, handle.name, handle.tag
            ));
        }
        // Hermes world_matrix composes the layout's actual XYZW TRS. The
        // definition TRS is already present in captured Float32 positions:
        // applying the identity here is deliberately placement-only.
        let matrix = layout::world_matrix(handle, &IDENTITY);
        let m = handle.material;
        instances.push(meshes::PlacedGizmoMesh::new(
            mesh,
            matrix,
            handle.visible,
            [m.r, m.g, m.b],
            m.opacity,
        )?);
    }
    for (group, n) in [
        (meshes::GizmoGroup::Picker, ordinals[0]),
        (meshes::GizmoGroup::Gizmo, ordinals[1]),
        (meshes::GizmoGroup::Helper, ordinals[2]),
    ] {
        if catalog.meshes(catalog_mode, group).len() != n {
            return Err(format!(
                "Author gizmo layout omits source children {group:?}"
            ));
        }
    }
    Ok(AuthorOverlayBatch {
        request: req.clone(),
        receipt,
        world_position,
        world_quaternion,
        ray_camera,
        instances: instances.into(),
    })
}

fn transparent_z(
    instance: &meshes::PlacedGizmoMesh<'_>,
    view: &[f64; 16],
    projection: &[f64; 16],
) -> f64 {
    // Three BufferGeometry.computeBoundingSphere starts with its position
    // bounding box center, and WebGLRenderer sorts transparent items by that
    // geometry center projected through matrixWorld & projectionScreenMatrix.
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for point in &instance.mesh.positions {
        for i in 0..3 {
            min[i] = min[i].min(f64::from(point[i]));
            max[i] = max[i].max(f64::from(point[i]));
        }
    }
    let center = std::array::from_fn(|i| (min[i] + max[i]) * 0.5);
    let placed = picking::apply_matrix4(instance.matrix, center);
    // Three r187 sorts its Vector4.z without dividing by w. WebGPU's
    // raw depth convention is a monotonic affine conversion of WebGL z.
    let vp = layout::mat4_mul(projection, view);
    vp[2] * placed[0] + vp[6] * placed[1] + vp[10] * placed[2] + vp[14]
}

impl AuthorOverlayBatch {
    pub fn gpu_vertices(&self) -> Result<(Vec<GizmoVertex>, Vec<GizmoSpan>), String> {
        let view = self.receipt.view_matrix.map(f64::from);
        let projection = self.receipt.projection_matrix.map(f64::from);
        let mut sorted: Vec<_> = meshes::visible_meshes(&self.instances)
            .map(|x| (transparent_z(x, &view, &projection), x))
            .collect();
        // All captured controls have the same group/renderOrder (Infinity).
        // Three reversePainterSortStable is z DESC, then Object3D.id ASC.
        // On exact equal depths (including signed zero) preserve source IDs.
        if sorted.iter().any(|(z, _)| !z.is_finite()) {
            return Err("Invalid author gizmo transparent sort depth".into());
        }
        sorted.sort_by(|(az, a), (bz, b)| {
            bz.partial_cmp(az)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.mesh.stable_ordinal.cmp(&b.mesh.stable_ordinal))
        });
        let mut vertices = Vec::new();
        let mut spans = Vec::with_capacity(sorted.len());
        for (_, instance) in sorted {
            let first = u32::try_from(vertices.len()).map_err(|_| "Gizmo vertex overflow")?;
            for i in 0..instance.mesh.index_count() {
                let p = instance
                    .world_vertex(i)
                    .ok_or("Invalid gizmo world position")?
                    .map(|x| x as f32);
                if !p.iter().all(|x| x.is_finite()) {
                    return Err("Gizmo GPU position overflow".into());
                }
                let [r, g, b] = instance.color.map(|x| x as f32);
                vertices.push([p[0], p[1], p[2], r, g, b, instance.opacity as f32]);
            }
            spans.push(GizmoSpan {
                primitive: match instance.mesh.topology {
                    meshes::GizmoTopology::Triangles => GizmoPrimitive::Triangles,
                    meshes::GizmoTopology::Lines => GizmoPrimitive::Lines,
                },
                first,
                count: u32::try_from(instance.mesh.index_count())
                    .map_err(|_| "Gizmo span overflow")?,
            });
        }
        Ok((vertices, spans))
    }

    /// Physical pixel coordinates relative to the accepted viewport (not GTK
    /// logical pixels or a later requested camera). Exactly the placed picker.
    pub fn pick(&self, screen: [f64; 2]) -> Result<Option<GizmoAxis>, String> {
        if !screen.iter().all(|x| x.is_finite()) {
            return Err("Nonfinite author pointer".into());
        }
        let [w, h] = self.receipt.requested.dimensions.map(f64::from);
        let ndc = picking::pointer_to_ndc(screen[0], screen[1], 0., 0., w, h)
            .ok_or("Invalid accepted author viewport dimensions")?;
        let (origin, direction) = ray::ray_from_camera(ndc, &self.ray_camera);
        match meshes::pick(origin, direction, &self.instances)? {
            None => Ok(None),
            Some(hit) => name_axis(&hit.mesh.name)
                .filter(|axis| axis.valid_for(self.request.mode))
                .map(Some)
                .ok_or_else(|| format!("Unknown author picker axis {}", hit.mesh.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::EditorFrameView;
    use m2m_scene::Affine64;

    fn sample(
        orthographic: bool,
        mode: GizmoMode,
    ) -> (
        AuthorOverlayRequest,
        Vec<EditorBoneFrame>,
        EditorFrameReceipt,
    ) {
        let request = AuthorOverlayRequest {
            bone: 0,
            mode,
            space: Space::Local,
            axis: None,
            dragging: false,
            world_position_start: [0.; 3],
            world_quaternion_start: [0., 0., 0., 1.],
            rotation_axis: [0.; 3],
        };
        let bones = vec![EditorBoneFrame {
            world: Affine64([1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]),
            parent_world: None,
            local: m2m_document::AnimationRestTransform {
                position: [0.; 3],
                quaternion: [0., 0., 0., 1.],
                scale: [1.; 3],
            },
        }];
        let f = 1. / (15_f32.to_radians() * 0.5).tan();
        let projection_matrix = if orthographic {
            [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., -0.01, 0., 0., 0., -0.001, 1.,
            ]
        } else {
            [
                f, 0., 0., 0., 0., f, 0., 0., 0., 0., -1.001, -1., 0., 0., -0.1001, 0.,
            ]
        };
        let receipt = EditorFrameReceipt {
            serial: 11,
            source: EditorFrameSource::AuthorDocument,
            requested: EditorFrameView {
                generation: 2,
                time: 0.,
                dimensions: [600, 600],
                yaw: 0.,
                pitch: 0.,
                zoom: 1.,
                pan: [0.; 2],
                camera_anchor: None,
                orthographic,
                bones: true,
            },
            view_matrix: [
                1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., -10., 1.,
            ],
            projection_matrix,
            near: 0.1,
            far: 100.,
        };
        (request, bones, receipt)
    }

    #[test]
    fn exact_mode_inventory_and_gpu_spans_for_both_camera_types() {
        for orthographic in [false, true] {
            for (mode, n) in [
                (GizmoMode::Translate, 29),
                (GizmoMode::Rotate, 11),
                (GizmoMode::Scale, 26),
            ] {
                let (req, bones, receipt) = sample(orthographic, mode);
                let b = build(&req, &bones, receipt, [0., 0., 10.], [0.; 3]).unwrap();
                assert_eq!(b.receipt, receipt);
                assert_eq!(b.request, req);
                assert_eq!(b.world_position, [0.; 3]);
                assert_eq!(b.world_quaternion, [0., 0., 0., 1.]);
                assert_eq!(b.instances.len(), n);
                let (vertices, spans) = b.gpu_vertices().unwrap();
                let expected: usize = meshes::visible_meshes(&b.instances)
                    .map(|p| p.mesh.index_count())
                    .sum();
                assert_eq!(vertices.len(), expected);
                assert!(!vertices.is_empty());
                assert_eq!(spans.len(), meshes::visible_meshes(&b.instances).count());
                let mut next = 0;
                for span in spans {
                    assert_eq!(span.first, next);
                    match span.primitive {
                        GizmoPrimitive::Triangles => assert_eq!(span.count % 3, 0),
                        GizmoPrimitive::Lines => assert_eq!(span.count % 2, 0),
                    }
                    next += span.count;
                }
                assert_eq!(next as usize, vertices.len());
                // Both cameras point straight down -Z through the exact
                // center handle. Translate/Scale center is a visible box or
                // octahedron; hidden Z-axis pickers never override it.
                if mode != GizmoMode::Rotate {
                    assert_eq!(b.pick([300., 300.]).unwrap(), Some(GizmoAxis::XYZ));
                }
                assert_eq!(b.pick([0., 0.]).unwrap(), None);
            }
        }
    }

    #[test]
    fn rejects_invalid_selection_and_receipt() {
        let (mut req, bones, mut receipt) = sample(false, GizmoMode::Rotate);
        req.bone = 1;
        assert!(build(&req, &bones, receipt, [0., 0., 10.], [0.; 3]).is_err());
        req.bone = 0;
        receipt.source = EditorFrameSource::StaticPrepared;
        assert!(build(&req, &bones, receipt, [0., 0., 10.], [0.; 3]).is_err());
    }
}
