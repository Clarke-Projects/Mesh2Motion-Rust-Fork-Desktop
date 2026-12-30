//! Native Create mesh-volume placement, derived from installed 137b697
//! MeshDragBonePlacement.ts and Utility.raycast_closest_bone_test. Use the
//! accepted renderer camera/pose and actual flattened model, never widget guesses.
use crate::{app_state::PageObservation, import_scene::MeshData, viewport::EditorBoneFrame};
use m2m_skeleton_edit::math::{world_target_to_local, Mat4, Vec3};
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;

pub(super) fn pick(frame: &PageObservation, x: f64, y: f64) -> Option<usize> {
    let receipt = frame.render.editor_frame?;
    let bones = frame.render.editor_bones.as_ref()?;
    let view = receipt.view_matrix.map(f64::from);
    let projection = receipt.projection_matrix.map(f64::from);
    let mut best = f64::INFINITY;
    let mut selected = None;
    for (i, b) in bones.iter().enumerate() {
        let Ok(p) = m2m_observation_geometry::project_observed_joint(
            b.world.transform_point([0.; 3]),
            &view,
            &projection,
            f64::from(receipt.near),
            f64::from(receipt.far),
        ) else {
            continue;
        };
        // Installed nearest-joint test operates in NDC (not physical pixels),
        // strict < keeps the first joint on ties, no extra clip-depth filter.
        let dist = ((2. * (p.u - x)).powi(2) + (2. * (p.v - y)).powi(2)).sqrt();
        if dist < best {
            best = dist;
            selected = Some(i);
        }
    }
    if best <= 0.02 {
        selected
    } else {
        None
    }
}
#[derive(Clone, Copy)]
struct Ray {
    origin: Vec3,
    direction: Vec3,
}
fn ray(frame: &PageObservation, x: f64, y: f64) -> Option<Ray> {
    let r = frame.render.editor_frame?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let v = Mat4(r.view_matrix.map(f64::from));
    let p = Mat4(r.projection_matrix.map(f64::from));
    let inverse = p.multiply(v).inverse()?;
    let screen = |z| inverse.transform_point(Vec3::new(2. * x - 1., 1. - 2. * y, z));
    // Raw accepted perspective uses GL [-1,1], orthographic [0,1].
    // Two interior depths establish the world direction in either convention.
    let a = screen(0.25);
    let b = screen(0.75);
    let direction = (b - a).normalize()?;
    let origin = if r.requested.orthographic {
        screen(0.) - direction.scale(f64::from(r.near))
    } else {
        Vec3(frame.render.camera.map(f64::from))
    };
    (origin.finite() && direction.finite()).then_some(Ray { origin, direction })
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    Vec3([
        a.y() * b.z() - a.z() * b.y(),
        a.z() * b.x() - a.x() * b.z(),
        a.x() * b.y() - a.y() * b.x(),
    ])
}
fn triangle_hit(ray: Ray, a: Vec3, b: Vec3, c: Vec3, double: bool) -> Option<f64> {
    triangle_hit_detail(ray,a,b,c,double).map(|p|p.0)
}
fn triangle_hit_detail(ray: Ray, a: Vec3, b: Vec3, c: Vec3, double: bool) -> Option<(f64,f64,f64)> {
    let e1 = b - a;
    let e2 = c - a;
    let p = cross(ray.direction, e2);
    let det = e1.dot(p);
    if !det.is_finite()
        || (if double {
            det.abs() <= 1e-14
        } else {
            det <= 1e-14
        })
    {
        return None;
    }
    let inv = 1. / det;
    let t = ray.origin - a;
    let u = t.dot(p) * inv;
    if !(0. ..=1.).contains(&u) {
        return None;
    }
    let q = cross(t, e1);
    let v = ray.direction.dot(q) * inv;
    if v < 0. || u + v > 1. {
        return None;
    }
    let d = e2.dot(q) * inv;
    (d.is_finite() && d >= 0.).then_some((d,u,v))
}
fn first_hit(mesh: &MeshData, rig: &SkinnedRig, ray: Ray) -> Option<Vec3> {
    let mut best = f64::INFINITY;
    let mut parts = rig.material_parts.iter().peekable();
    let mut part = parts.next();
    for (i, t) in mesh.triangles.iter().enumerate() {
        let index = i * 3;
        while part.is_some_and(|p| index >= p.indices.end) {
            part = parts.next();
        }
        let double = part
            .filter(|p| p.indices.contains(&index))
            .map_or(rig.material.double_sided, |p| p.material.double_sided);
        let [a, b, c] = t.map(|i| mesh.positions.get(i as usize).copied().map(Vec3));
        if let [Some(a), Some(b), Some(c)] = [a, b, c] {
            if let Some(d) = triangle_hit(ray, a, b, c, double) {
                best = best.min(d);
            }
        }
    }
    best.is_finite()
        .then(|| ray.origin + ray.direction.scale(best))
}
/// Paint only the closest actual displayed triangle, preserving material
/// culling and original face order on ties. The accepted camera is the same
/// source used by bone dragging; posed vertices come from the bound rig.
pub(crate) fn brush_hit(
    frame: &PageObservation,
    positions: &[[f64; 3]],
    rig: &SkinnedRig,
    pointer: [f64; 2],
) -> Option<([usize; 3], [f64; 3])> {
    let ray = ray(frame, pointer[0], pointer[1])?;
    closest_brush_face(ray, positions, rig).map(|h|(h.ids,h.point))
}
#[derive(Clone,Copy)]
struct BrushFaceHit { ordinal:usize,ids:[usize;3],point:[f64;3],distance:f64,second_distance:f64,edge_margin:f64 }
fn closest_brush_face(
    ray: Ray,
    positions: &[[f64; 3]],
    rig: &SkinnedRig,
) -> Option<BrushFaceHit> {
    let mut best = f64::INFINITY;
    let mut second = f64::INFINITY;
    let mut face = None;
    let mut parts = rig.material_parts.iter();
    let mut part = parts.next();
    for (i, triple) in rig.indices.as_chunks::<3>().0.iter().enumerate() {
        let start = i * 3;
        while part.is_some_and(|p| start >= p.indices.end) {
            part = parts.next();
        }
        let double = part
            .filter(|p| p.indices.contains(&start))
            .map_or(rig.material.double_sided, |p| p.material.double_sided);
        let ids = [triple[0] as usize, triple[1] as usize, triple[2] as usize];
        let [Some(a), Some(b), Some(c)] = ids.map(|id| positions.get(id).copied().map(Vec3)) else {
            return None;
        };
        if let Some((distance,u,v)) = triangle_hit_detail(ray, a, b, c, double) {
            if distance < best {
                second=best;
                best = distance;
                face = Some((i,ids,u.min(v).min(1.-u-v)));
            } else if distance<second {second=distance;}
        }
    }
    face.map(|(ordinal,ids,edge_margin)| BrushFaceHit{ordinal,ids,point:(ray.origin + ray.direction.scale(best)).0,distance:best,second_distance:second,edge_margin})
}
/// Exact existing posed-ray geometry candidate with native triangle ordinal.
/// Near shared edges/overlapping depth or clip ambiguity is refused. This is
/// NOT a GPU raster primitive ID and requires explicit highlight confirmation.
/// Call only after the actual static frame's receipt is matched to current
/// owner camera/serial and unsupported masking/overlays have been excluded.
pub(crate) fn source_face_candidate(frame:&PageObservation,positions:&[[f64;3]],rig:&SkinnedRig,pointer:[f64;2])->Option<(usize,[f64;3])>{
    if pointer.iter().any(|x|!(0. ..=1.).contains(x)){return None;}
    let receipt=frame.render.editor_frame?;
    let ray=ray(frame,pointer[0],pointer[1])?;
    let hit=closest_brush_face(ray,positions,rig)?;
    if hit.edge_margin<=1e-5 || (hit.second_distance-hit.distance)<=1e-6*hit.distance.abs().max(1.){return None;}
    let projected=m2m_observation_geometry::project_observed_joint(hit.point,&receipt.view_matrix.map(f64::from),&receipt.projection_matrix.map(f64::from),f64::from(receipt.near),f64::from(receipt.far)).ok()?;
    projected.in_frame.then_some((hit.ordinal,hit.point))
}
/// Installed forward surface then reverse surface from the bounded far offset;
/// for open or off-mesh geometry use one-hit position or a camera-normal plane.
pub(super) fn target(
    frame: &PageObservation,
    mesh: &MeshData,
    rig: &SkinnedRig,
    bounds: [[f64; 3]; 2],
    joint: &EditorBoneFrame,
    last: Vec3,
    pointer: [f64; 2],
) -> Option<(Vec3, [f64; 3])> {
    let ray = ray(frame, pointer[0], pointer[1])?;
    let world = if let Some(first) = first_hit(mesh, rig, ray) {
        let diagonal = (Vec3(bounds[1]) - Vec3(bounds[0])).length();
        let reverse = Ray {
            origin: first + ray.direction.scale((2. * diagonal).max(1.)),
            direction: ray.direction.scale(-1.),
        };
        let last = first_hit(mesh, rig, reverse).unwrap_or(first);
        (first + last).scale(0.5)
    } else {
        let normal = (Vec3(frame.render.camera_target.map(f64::from))
            - Vec3(frame.render.camera.map(f64::from)))
        .normalize()?;
        let denom = normal.dot(ray.direction);
        if denom.abs() <= f64::EPSILON {
            return None;
        }
        let dist = normal.dot(last - ray.origin) / denom;
        if !dist.is_finite() || dist < 0. {
            return None;
        }
        ray.origin + ray.direction.scale(dist)
    };
    let a = joint.parent_world?;
    let m = a.0;
    let parent = Mat4([
        m[0], m[1], m[2], 0., m[3], m[4], m[5], 0., m[6], m[7], m[8], 0., m[9], m[10], m[11], 1.,
    ]);
    let local = world_target_to_local(parent, world)?;
    Some((world, local.0))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_forward_reverse_culling_and_open_surface_math() {
        let ray = Ray {
            origin: Vec3([0., 0., 5.]),
            direction: Vec3([0., 0., -1.]),
        };
        let points = [
            Vec3([-1., -1., 1.]),
            Vec3([1., -1., 1.]),
            Vec3([0., 1., 1.]),
        ];
        assert_eq!(
            triangle_hit(ray, points[0], points[1], points[2], false),
            Some(4.)
        );
        assert_eq!(
            triangle_hit(ray, points[0], points[2], points[1], false),
            None
        );
        assert_eq!(
            triangle_hit(ray, points[0], points[2], points[1], true),
            Some(4.)
        );
        let reverse = Ray {
            origin: Vec3([0., 0., -5.]),
            direction: Vec3([0., 0., 1.]),
        };
        let [a, b, c] = points.map(|v| Vec3([v.x(), v.y(), -1.]));
        assert_eq!(triangle_hit(reverse, a, c, b, false), Some(4.));
        let middle = (Vec3([0., 0., 1.]) + Vec3([0., 0., -1.])).scale(0.5);
        assert_eq!(middle, Vec3::ZERO);
    }
}
