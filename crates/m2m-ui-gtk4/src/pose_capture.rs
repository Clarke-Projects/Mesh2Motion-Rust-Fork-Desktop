//! Hidden six-camera geometry is a private snapshot of the actual native
//! authoring document. No visible viewport or animation clock is mutated.
use crate::{author::AuthorDraft, viewport::apply_document_pose};
use m2m_document::{AnimationBone, AnimationProperty, EvaluatedValue};
use m2m_observation_geometry::CameraMetadata;
use m2m_observation_geometry::{
    canonical_root_index, compute_framing, create_observation_camera, infer_rig_frame,
    observed_descendant_indices, Camera, Projection, RigFrame, RootRotations, Vec3, View,
};
use m2m_scene::Affine64;
use mesh2motion_rust_fork_desktop_wgpu_renderer::{NativeRenderer, RendererConfig, SkinnedRig};
use serde_json::{json, Value};

pub struct PreparedPose {
    pub rig: SkinnedRig,
    pub matrices: Vec<[f32; 16]>,
    pub world: Vec<Vec3>,
    pub parents: Vec<Option<usize>>,
    pub frame: RigFrame,
    pub bones: Vec<AnimationBone>,
    pub pose_digest: String,
}

fn affine(m: [f32; 16]) -> Affine64 {
    Affine64([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| f64::from(m[i])))
}
fn world_rotation(m: Affine64) -> Result<[f64; 4], String> {
    let a = m.0;
    let det = a[0] * (a[4] * a[8] - a[7] * a[5]) - a[3] * (a[1] * a[8] - a[7] * a[2])
        + a[6] * (a[1] * a[5] - a[4] * a[2]);
    let mut basis = [0.; 9];
    for c in 0..3 {
        let v = &a[c * 3..c * 3 + 3];
        let mut length = v.iter().map(|x| x * x).sum::<f64>().sqrt();
        if c == 0 && det < 0. {
            length = -length;
        }
        if !length.is_finite() || length.abs() <= 1e-12 {
            return Err("Singular actual root rotation basis".into());
        }
        for r in 0..3 {
            basis[c * 3 + r] = v[r] / length;
        }
    }
    // Existing verified quaternion extraction operates on the same contiguous
    // column vectors; normalization mirrors the original Three frame policy.
    let q = m2m_retarget_map::retarget_quat::from_mat3(basis);
    m2m_document::normalize_quaternion(&q).map_err(|e| format!("{e:?}"))
}
impl PreparedPose {
    pub fn from_draft(draft: &AuthorDraft, time: f64) -> Result<Self, String> {
        let document = draft.document();
        let model = crate::display_export::bounded(&draft.model)?;
        let mut rig = SkinnedRig::load_bytes(&model, None).map_err(|e| e.to_string())?;
        if rig.joint_nodes.len() != document.bones.len()
            || rig.inverse_bind.len() != document.bones.len()
        {
            return Err("Hidden camera source rig does not match document".into());
        }
        for (i, b) in document.bones.iter().enumerate() {
            if usize::from(b.index) != i || rig.joint_names[i] != b.display_name {
                return Err("Hidden camera joint order differs from document".into());
            }
        }
        if let Some(rest) = &document.rest_transforms {
            if rest.len() != rig.joint_nodes.len()
                || rest.iter().zip(&rig.joint_nodes).any(|(r, &i)| {
                    let n = &rig.nodes[i];
                    r.position != n.translation.map(f64::from)
                        || r.quaternion != n.rotation.map(f64::from)
                        || r.scale != n.scale.map(f64::from)
                })
            {
                return Err(
                    "Actual hidden camera source rest changed since the document was created"
                        .into(),
                );
            }
        }
        let values = draft.sample(time)?;
        let pose_digest = pose_digest(&values)?;
        apply_document_pose(&mut rig, &values)?;
        let matrices = rig.skin_matrices(0.);
        let bind = rig
            .inverse_bind
            .iter()
            .map(|m| {
                affine(m.to_array())
                    .inverse()
                    .ok_or("Singular actual bind transform")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let world_matrices: Vec<_> = matrices
            .iter()
            .zip(&bind)
            .map(|(skin, bind)| affine(*skin).compose(*bind))
            .collect();
        let world: Vec<_> = world_matrices
            .iter()
            .map(|m| m.transform_point([0.; 3]))
            .collect();
        let names = rig
            .joint_names
            .iter()
            .map(|n| n.encode_utf16().collect())
            .collect::<Vec<_>>();
        let rotations = canonical_root_index(&names)
            .map(|i| {
                Ok::<_, String>(RootRotations {
                    index: i,
                    bind: Some(world_rotation(bind[i])?),
                    world: world_rotation(world_matrices[i])?,
                })
            })
            .transpose()?;
        let frame = infer_rig_frame(&names, &world, rotations).map_err(|e| format!("{e:?}"))?;
        let parents = document
            .bones
            .iter()
            .map(|b| {
                b.parent_id
                    .as_ref()
                    .map(|p| {
                        document
                            .bones
                            .iter()
                            .position(|candidate| candidate.id == *p)
                            .ok_or("Unknown actual parent bone")
                    })
                    .transpose()
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            rig,
            matrices,
            world,
            parents,
            frame,
            bones: document.bones.clone(),
            pose_digest,
        })
    }
    pub fn camera(
        &self,
        view: View,
        projection: Projection,
        width: u32,
        height: u32,
        focus: Option<usize>,
    ) -> Result<Camera, String> {
        let selected = focus
            .map(|i| observed_descendant_indices(&self.parents, Some(i)))
            .transpose()
            .map_err(|e| format!("{e:?}"))?;
        let framing = compute_framing(&self.world, self.frame, width, height, selected.as_deref())
            .map_err(|e| format!("{e:?}"))?;
        create_observation_camera(view, framing, width, height, projection)
            .map_err(|e| format!("{e:?}"))
    }
}

fn property(p: AnimationProperty) -> &'static str {
    match p {
        AnimationProperty::Position => "position",
        AnimationProperty::Quaternion => "quaternion",
        AnimationProperty::Scale => "scale",
    }
}

fn pose_digest(values: &[EvaluatedValue]) -> Result<String, String> {
    let mut sorted = values.iter().collect::<Vec<_>>();
    sorted.sort_by_key(|row| (row.index, property(row.property)));
    let mut canonical = Vec::with_capacity(sorted.len());
    for row in sorted {
        let mut parts = vec![
            row.index.to_string(),
            row.bone_id.clone(),
            property(row.property).to_owned(),
        ];
        for &v in &row.values {
            parts.push(
                m2m_numeric::fixed_six(v)
                    .ok_or("Pose value outside canonical fixed-six domain")?
                    .to_string(),
            );
        }
        canonical.push(parts.join(":"));
    }
    Ok(crate::display_adjustment::sha(
        canonical.join("|").as_bytes(),
    ))
}

pub struct CapturedView {
    pub view: View,
    pub camera: CameraMetadata,
    pub joints: Vec<Value>,
    pub image: Vec<u8>,
    pub mime: String,
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn ray_hit(origin: Vec3, dir: Vec3, limit: f64, tri: [Vec3; 3], double_sided: bool) -> bool {
    let e1 = sub(tri[1], tri[0]);
    let e2 = sub(tri[2], tri[0]);
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if if double_sided {
        det.abs() < 1e-12
    } else {
        det < 1e-12
    } {
        return false;
    }
    let a = sub(origin, tri[0]);
    let u = dot(a, p) / det;
    if !(0. ..=1.).contains(&u) {
        return false;
    }
    let q = cross(a, e1);
    let v = dot(dir, q) / det;
    if v < 0. || u + v > 1. {
        return false;
    }
    let t = dot(e2, q) / det;
    t >= 0. && t <= limit
}

fn gpu_view_projection(m: &CameraMetadata) -> Result<[f32; 16], String> {
    let mut a: [f64; 16] = std::array::from_fn(|i| {
        let r = i % 4;
        let c = i / 4;
        (0..4)
            .map(|k| m.projection_matrix[k * 4 + r] * m.view_matrix[c * 4 + k])
            .sum()
    });
    for c in 0..4 {
        a[c * 4 + 2] = 0.5 * (a[c * 4 + 2] + a[c * 4 + 3]);
    }
    let out = a.map(|v| v as f32);
    if out.iter().all(|v| v.is_finite()) {
        Ok(out)
    } else {
        Err("Nonfinite native camera projection".into())
    }
}

fn encoded_matte(
    frame: mesh2motion_rust_fork_desktop_wgpu_renderer::Frame,
    mime: &str,
) -> Result<Vec<u8>, String> {
    use gtk::{
        gdk_pixbuf::{Colorspace, Pixbuf},
        glib,
    };
    if !frame.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0) {
        return Err("Hidden camera rendered no actual foreground".into());
    }
    let mut rgb = Vec::with_capacity(frame.rgba.len() / 4 * 3);
    for p in frame.rgba.as_chunks::<4>().0 {
        let a = u32::from(p[3]);
        for (c, bg) in [108u32, 116, 128].into_iter().enumerate() {
            rgb.push(((u32::from(p[c]) * a + bg * (255 - a) + 127) / 255) as u8);
        }
    }
    let img = Pixbuf::from_bytes(
        &glib::Bytes::from_owned(rgb),
        Colorspace::Rgb,
        false,
        8,
        frame.info.width as i32,
        frame.info.height as i32,
        frame.info.width as i32 * 3,
    );
    let limit = m2m_document::observation_contract::absolute_image_limit(mime)
        .ok_or("Unsupported image MIME")?;
    let encoded = match mime {
        "image/png" => img.save_to_bufferv("png", &[]).map_err(|e| e.to_string())?,
        "image/jpeg" => {
            let mut selected = None;
            for quality in ["90", "75", "60", "45", "30"] {
                let b = img
                    .save_to_bufferv("jpeg", &[("quality", quality)])
                    .map_err(|e| e.to_string())?;
                if b.len() <= limit {
                    selected = Some(b);
                    break;
                }
            }
            selected.ok_or("JPEG exceeds capture image budget")?
        }
        _ => return Err("Unsupported image MIME".into()),
    };
    if encoded.is_empty() || encoded.len() > limit {
        return Err("Encoded image exceeds capture budget".into());
    }
    Ok(encoded)
}

impl PreparedPose {
    fn skinned_vertices(&self) -> Result<Vec<Vec3>, String> {
        self.rig
            .vertices
            .iter()
            .map(|v| {
                let mut p = [0.; 3];
                let mut sum = 0.;
                for lane in 0..4 {
                    let weight = v.weights[lane];
                    if weight <= 0. {
                        continue;
                    }
                    let m = self
                        .matrices
                        .get(usize::from(v.joints[lane]))
                        .ok_or("Invalid actual vertex joint")?;
                    let q = affine(*m).transform_point(v.position.map(f64::from));
                    for k in 0..3 {
                        p[k] += q[k] * f64::from(weight);
                    }
                    sum += weight;
                }
                if sum <= f32::EPSILON {
                    p = v.position.map(f64::from);
                }
                if p.iter().all(|v| v.is_finite()) {
                    Ok(p)
                } else {
                    Err("Nonfinite actual skinned vertex".into())
                }
            })
            .collect()
    }
    fn occlusion(
        &self,
        vertices: &[Vec3],
        origin: Vec3,
        target: Vec3,
    ) -> Result<&'static str, String> {
        let delta = sub(target, origin);
        let distance = dot(delta, delta).sqrt();
        if distance < 1e-6 {
            return Ok("none");
        }
        let direction = delta.map(|v| v / distance);
        let limit = (distance - 1e-3).max(0.);
        let mut ranges = self
            .rig
            .material_parts
            .iter()
            .map(|p| (p.indices.clone(), p.material.double_sided))
            .collect::<Vec<_>>();
        if ranges.is_empty() {
            ranges.push((0..self.rig.indices.len(), self.rig.material.double_sided));
        }
        for (range, double_sided) in ranges {
            let indices = self
                .rig
                .indices
                .get(range)
                .ok_or("Invalid actual material range")?;
            for tri in indices.as_chunks::<3>().0 {
                let pts = [
                    *vertices.get(tri[0] as usize).ok_or("Bad triangle")?,
                    *vertices.get(tri[1] as usize).ok_or("Bad triangle")?,
                    *vertices.get(tri[2] as usize).ok_or("Bad triangle")?,
                ];
                if ray_hit(origin, direction, limit, pts, double_sided) {
                    return Ok("self");
                }
            }
        }
        Ok("none")
    }
    /// Real private Vulkan frame readback, synchronized six-view geometry and
    /// CPU triangle-ray visibility using the same actual posed source mesh.
    /// No GUI state or shared render target can be mutated by these cameras.
    pub fn capture_views(
        &self,
        views: &[View],
        projection: Projection,
        width: u32,
        height: u32,
        focus: Option<usize>,
        mime: &str,
    ) -> Result<Vec<CapturedView>, String> {
        if views.is_empty()
            || views.len() > 6
            || views
                .iter()
                .enumerate()
                .any(|(i, v)| views[..i].contains(v))
        {
            return Err("Expected one to six unique views".into());
        }
        let mut renderer = NativeRenderer::new(RendererConfig {
            width,
            height,
            max_frames: 1,
        })
        .map_err(|e| e.to_string())?;
        renderer
            .load_rig(self.rig.clone())
            .map_err(|e| e.to_string())?;
        renderer
            .set_pose(self.matrices.clone())
            .map_err(|e| e.to_string())?;
        let vertices = self.skinned_vertices()?;
        let mut out = Vec::with_capacity(views.len());
        let mut total = 0usize;
        for &view in views {
            let camera = self.camera(view, projection, width, height, focus)?;
            let meta = *camera.metadata();
            renderer.set_view_proj(gpu_view_projection(&meta)?);
            renderer
                .set_camera_position(meta.position.map(|v| v as f32))
                .map_err(|e| e.to_string())?;
            let image = encoded_matte(renderer.capture_frame().map_err(|e| e.to_string())?, mime)?;
            total = total
                .checked_add(image.len())
                .ok_or("Capture size overflow")?;
            if total > 8 * 1024 * 1024 {
                return Err("Capture exceeds aggregate image budget".into());
            }
            let mut joints = Vec::with_capacity(self.bones.len());
            for (i, bone) in self.bones.iter().enumerate() {
                let p = self.world[i];
                let local = &self.rig.nodes[self.rig.joint_nodes[i]];
                let projected = camera.project_joint(p).map_err(|e| format!("{e:?}"))?;
                let occlusion = self.occlusion(&vertices, meta.position, p)?;
                let q = m2m_document::normalize_quaternion(&local.rotation.map(f64::from))
                    .map_err(|e| format!("{e:?}"))?;
                joints.push(json!({"bone_id":bone.id,"display_name":bone.display_name,"parent_id":bone.parent_id,
                    "world_position":p,"local_position":local.translation,"local_quaternion":q,"local_scale":local.scale,
                    "projected":{"u":projected.u,"v":projected.v,"depth":projected.depth,
                        "in_frame":projected.in_frame,"visible":projected.in_frame&&occlusion=="none","occlusion":occlusion}}));
            }
            out.push(CapturedView {
                view,
                camera: meta,
                joints,
                image,
                mime: mime.to_owned(),
            });
        }
        renderer.dispose();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Assets;
    use m2m_document::AnimationProperty;
    use std::path::Path;

    #[test]
    fn exact_triangle_visibility_front_and_backface() {
        let tri = [[-1., -1., 0.], [1., -1., 0.], [0., 1., 0.]];
        assert!(ray_hit([0., 0., 1.], [0., 0., -1.], 2., tri, false));
        assert!(!ray_hit([0., 0., -1.], [0., 0., 1.], 2., tri, false));
        assert!(ray_hit([0., 0., -1.], [0., 0., 1.], 2., tri, true));
        assert!(!ray_hit([0., 0., 1.], [0., 0., -1.], 0.5, tri, true));
    }

    #[test]
    #[ignore = "actual six hidden cameras require a GPU"]
    fn actual_hidden_native_images_and_triangle_visibility() {
        let assets = Assets::open(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"),
        )
        .unwrap();
        let draft = AuthorDraft::create(
            &assets,
            m2m_rig_catalog::SkeletonType::Human,
            "native_capture",
            1.,
        )
        .unwrap();
        let document = draft.document().clone();
        let pose = PreparedPose::from_draft(&draft, 0.5).unwrap();
        let captures = pose
            .capture_views(
                &View::ALL,
                Projection::Orthographic,
                256,
                256,
                None,
                "image/png",
            )
            .unwrap();
        assert_eq!(captures.len(), 6);
        let mut hashes = std::collections::BTreeSet::new();
        let mut occluded = 0;
        for capture in captures {
            assert!(capture.image.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(capture.joints.len(), document.bones.len());
            assert!(capture.image.len() <= 1024 * 1024);
            hashes.insert(crate::display_adjustment::sha(&capture.image));
            occluded += capture
                .joints
                .iter()
                .filter(|j| j["projected"]["occlusion"] == "self")
                .count();
        }
        assert!(hashes.len() >= 4, "hidden views must actually differ");
        assert!(occluded > 0, "actual posed mesh must occlude some joints");
        let jpg = pose
            .capture_views(
                &[View::Front],
                Projection::Perspective,
                256,
                256,
                None,
                "image/jpeg",
            )
            .unwrap();
        assert_eq!(jpg.len(), 1);
        assert!(jpg[0].image.starts_with(&[0xff, 0xd8]));
        assert!(jpg[0].image.len() <= 256 * 1024);
        assert_eq!(*draft.document(), document);
    }

    #[test]
    fn actual_author_pose_and_six_camera_geometry_all_reference_rigs() {
        let assets = Assets::open(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets"),
        )
        .unwrap();
        let mut views = 0;
        for entry in &assets.catalog.entries {
            let mut draft =
                AuthorDraft::create(&assets, entry.skeleton_type, "native_hidden_camera", 1.)
                    .unwrap();
            let root = draft
                .document()
                .bones
                .iter()
                .position(|b| b.parent_id.is_none())
                .unwrap();
            let id = draft.document().bones[root].id.clone();
            let start = draft.document().rest_transforms.as_ref().unwrap()[root].position;
            let mut target = start;
            target[0] += 0.125;
            draft
                .upsert(&id, AnimationProperty::Position, 0., start.to_vec(), None)
                .unwrap();
            draft
                .upsert(&id, AnimationProperty::Position, 1., target.to_vec(), None)
                .unwrap();
            let snapshot = draft.document().clone();
            let rest = PreparedPose::from_draft(&draft, 0.).unwrap();
            let posed = PreparedPose::from_draft(&draft, 0.5).unwrap();
            assert_eq!(
                snapshot,
                *draft.document(),
                "capture must not mutate document"
            );
            assert_eq!(posed.world.len(), draft.document().bones.len());
            assert!(posed.world.iter().flatten().all(|v| v.is_finite()));
            assert_ne!(rest.world[root], posed.world[root]);
            for projection in [Projection::Orthographic, Projection::Perspective] {
                for view in View::ALL {
                    let camera = posed.camera(view, projection, 512, 512, None).unwrap();
                    assert_ne!(camera.metadata().position, camera.metadata().target);
                    assert!(camera.metadata().view_matrix.iter().all(|v| v.is_finite()));
                    for &position in &posed.world {
                        let j = camera.project_joint(position).unwrap();
                        assert!(j.u.is_finite() && j.v.is_finite() && j.depth.is_finite());
                    }
                    views += 1;
                }
            }
        }
        assert_eq!(views, 9 * 6 * 2);
    }
}
