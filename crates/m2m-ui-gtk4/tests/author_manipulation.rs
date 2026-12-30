//! NATIVE-AUTHOR-DIRECT-MANIPULATION — integration tests for the
//! `author_manipulation` interaction kernel (G1/G2/G3), rewired (step 3) onto the
//! verified CTC drag-plane ray-cast + TRS kernel.
//!
//! Exact 1:1 parity with the installed `CustomTransformControls.ts` @137b697 is
//! proven by the fixture oracles (`author_manipulation_trs_oracle` 60-move TRS,
//! `author_manipulation_ray_oracle` 72-point drag plane, `affine_extraction_oracle`
//! native-data extraction, and the evolution-parity oracle). THESE tests verify the
//! DRIVER integration on top of that verified kernel: the gesture state machine, the
//! one-validated-commit-per-gesture protocol, picking/geometry, typed refusals,
//! pointer arbitration, undo, and the ABSOLUTE-`TrsEdit` output contract.
//!
//! Gesture tests use PERSPECTIVE cameras: the drag ray (`drag_point_from_vp`) is the
//! perspective branch, and the native authoring viewport is perspective-only
//! (`author_view.rs` `orthographic: false`). Pure projection / picking / geometry
//! tests (T1–T5) keep the deterministic orthographic cameras — they never ray-cast.
//!
//! Compiles through cargo (`cargo test --test author_manipulation`); the module pulls
//! in `trs`/`picking`/`ray`, which depend on `m2m-retarget-map`, so it is no longer
//! standalone-`rustc` compilable.

use m2m_ui_gtk4::author_manipulation;

use author_manipulation::*;
use std::cell::Cell;

const EPS: f64 = 1e-9;

fn approx(a: f64, b: f64, eps: f64) -> bool {
    (a - b).abs() <= eps
}

fn approx3(a: [f64; 3], b: [f64; 3], eps: f64) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| approx(*x, *y, eps))
}

fn approx4(a: [f64; 4], b: [f64; 4], eps: f64) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| approx(*x, *y, eps))
}

fn all_finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}

// ---------------------------------------------------------------------------
// Deterministic test cameras
// ---------------------------------------------------------------------------

/// Front ortho box VP (column-major, w = 1). Used ONLY by the pure
/// projection/picking/geometry tests (T1–T5), which never ray-cast.
fn ortho_box_vp(min: [f32; 3], max: [f32; 3]) -> [f32; 16] {
    let sx = 2.0 / (max[0] - min[0]);
    let sy = 2.0 / (max[1] - min[1]);
    let sz = -2.0 / (max[2] - min[2]);
    let tx = -(max[0] + min[0]) / (max[0] - min[0]);
    let ty = -(max[1] + min[1]) / (max[1] - min[1]);
    let tz = -(max[2] + min[2]) / (max[2] - min[2]);
    [
        sx, 0.0, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0, sz, 0.0, tx, ty, tz, 1.0,
    ]
}

fn front_cam(w: u32, h: u32, ext: f32) -> CameraFrame {
    CameraFrame {
        view_projection: ortho_box_vp([-ext, -ext, -ext], [ext, ext, ext]),
        dimensions: [w, h],
        camera: [0.0, 0.0, ext * 2.0],
        camera_target: [0.0, 0.0, 0.0],
    }
}

/// Side ortho: world z→screen right, y→screen up, x→depth (axis-mapped).
fn side_cam(w: u32, h: u32, ext: f32) -> CameraFrame {
    let a = 2.0 / (2.0 * ext); // z scale
    let c = 2.0 / (2.0 * ext); // y scale
    let e = -2.0 / (2.0 * ext); // x depth
    CameraFrame {
        view_projection: [
            0.0, 0.0, e, 0.0, 0.0, c, 0.0, 0.0, a, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        dimensions: [w, h],
        camera: [ext * 2.0, 0.0, 0.0],
        camera_target: [0.0, 0.0, 0.0],
    }
}

/// Perspective VP for a camera at `[0,0,dist]` looking at the origin, up +Y: the
/// standard OpenGL perspective (fov_y, aspect, near, far) composed with the view
/// translation `T(0,0,-dist)`, column-major. Derived as `VP = P * V` (the pure-z
/// view leaves cols 0..2 of P intact and maps col3 to `(0,0,B-dist*A,dist)`).
fn persp_vp(dist: f32, fov_y: f32, aspect: f32, near: f32, far: f32) -> [f32; 16] {
    let f = 1.0 / (fov_y * 0.5).tan();
    let a = (far + near) / (near - far);
    let b = (2.0 * far * near) / (near - far);
    let mut vp = [0.0f32; 16];
    vp[0] = f / aspect;
    vp[5] = f;
    vp[10] = a;
    vp[11] = -1.0;
    vp[14] = b - dist * a;
    vp[15] = dist;
    vp
}

/// Perspective test camera matching the native authoring viewport (camera on +Z,
/// looking at the origin, up +Y => camera world rotation is the identity, so the
/// driver's derived `camera_quaternion` is the identity too).
fn persp_cam(w: u32, h: u32, dist: f32) -> CameraFrame {
    let aspect = w as f32 / h as f32;
    CameraFrame {
        view_projection: persp_vp(dist, std::f32::consts::FRAC_PI_4, aspect, 0.1, dist * 3.0),
        dimensions: [w, h],
        camera: [0.0, 0.0, dist],
        camera_target: [0.0, 0.0, 0.0],
    }
}

fn bone_at(p: [f64; 3]) -> BoneFrame {
    BoneFrame {
        world: Affine12::translation(p),
        parent_world: None,
        local_position: p,
        local_rotation: [1.0, 0.0, 0.0, 0.0],
        local_scale: [1.0, 1.0, 1.0],
    }
}

#[derive(Default)]
struct MockHost {
    validates: Cell<usize>,
    commits: Vec<Transaction>,
    store: Vec<Option<TrsEdit>>,
    undos: usize,
    fail_validate: bool,
}

impl DocumentHost for MockHost {
    fn bone_count(&self) -> usize {
        8
    }
    fn validate_transaction(&self, _tx: &Transaction) -> Result<(), String> {
        self.validates.set(self.validates.get() + 1);
        if self.fail_validate {
            Err("mock validation failure".to_string())
        } else {
            Ok(())
        }
    }
    fn commit_transaction(&mut self, tx: &Transaction) -> Result<(), String> {
        self.commits.push(*tx);
        if self.store.len() <= tx.bone_id {
            self.store.resize(tx.bone_id + 1, None);
        }
        self.store[tx.bone_id] = Some(tx.edit);
        Ok(())
    }
    fn undo(&mut self) -> bool {
        self.undos += 1;
        if let Some(last) = self.store.last_mut() {
            *last = None;
            true
        } else {
            false
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_ev<'a>(
    selected: usize,
    screen: [f64; 2],
    gen: u64,
    bones: &'a [BoneFrame],
    cam: &'a CameraFrame,
    mode: GizmoMode,
    space: Space,
    size: f64,
) -> GestureEvent<'a> {
    GestureEvent::Begin {
        selected_bone: selected,
        screen,
        generation: gen,
        bones,
        cam,
        mode,
        space,
        size,
        handle_radius_px: None,
    }
}

// ---------------------------------------------------------------------------
// T1 — affine math + viewport.rs mat4 index map + inverse/compose
// ---------------------------------------------------------------------------

#[test]
fn affine_math_sanity() {
    assert!(approx3(
        Affine12::IDENTITY.transform_point([1.0, 2.0, 3.0]),
        [1.0, 2.0, 3.0],
        EPS
    ));
    // viewport.rs affine() index map [0,1,2,4,5,6,8,9,10,12,13,14]
    let m: [f32; 16] = [
        1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0,
    ];
    let a = Affine12::from_mat4_col_major(m);
    assert_eq!(
        a.0,
        [1.0, 2.0, 3.0, 5.0, 6.0, 7.0, 9.0, 10.0, 11.0, 13.0, 14.0, 15.0]
    );
    // inverse round-trip
    let t = Affine12::translation([1.0, 2.0, 3.0]);
    let inv = t.inverse().unwrap();
    let prod = compose_affine(t, inv);
    assert!(approx3(
        [prod.0[9], prod.0[10], prod.0[11]],
        [0.0, 0.0, 0.0],
        1e-9
    ));
    assert!(approx3(prod.transform_point([5.0; 3]), [5.0; 3], 1e-9));
    // scale factors + singular refusal (zero-scale parents: not invented)
    let s2 = Affine12([2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0]);
    assert!(approx3(s2.scale_factors(), [2.0, 2.0, 2.0], EPS));
    let zero = Affine12([0.0; 12]);
    assert!(zero.is_singular());
    assert!(zero.inverse().is_none());
    // affine12_to_mat4 bridge: column-major 3x4 -> 4x4 (col3 = [0,0,0,1]).
    let mm = affine12_to_mat4(t);
    assert!(approx(mm[12], 1.0, EPS) && approx(mm[13], 2.0, EPS) && approx(mm[14], 3.0, EPS));
    assert!(approx(mm[3], 0.0, EPS) && approx(mm[15], 1.0, EPS));
}

// ---------------------------------------------------------------------------
// T2 — projection conventions (y-down screen, px mapping, nonfinite refusal)
// ---------------------------------------------------------------------------

#[test]
fn project_screen_conventions() {
    let cam = front_cam(800, 600, 4.0);
    let c = project_to_screen([0.0, 0.0, 0.0], &cam).unwrap();
    assert!(
        approx(c[0], 400.0, 1e-6) && approx(c[1], 300.0, 1e-6),
        "center {:?}",
        c
    );
    let c1 = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    assert!(approx(c1[0], 500.0, 1e-6), "+x right 100px/unit: {:?}", c1);
    let cy = project_to_screen([0.0, 1.0, 0.0], &cam).unwrap();
    assert!(
        approx(cy[1], 225.0, 1e-6),
        "+y world = UP on y-down screen: {:?}",
        cy
    );
    assert!(project_to_screen([f64::NAN, 0.0, 0.0], &cam).is_none());
    let mut bad = cam;
    bad.view_projection[0] = f32::NAN;
    assert!(project_to_screen([0.0, 0.0, 0.0], &bad).is_none());
    let mut zero_dims = cam;
    zero_dims.dimensions = [0, 600];
    assert!(project_to_screen([0.0, 0.0, 0.0], &zero_dims).is_none());
}

// ---------------------------------------------------------------------------
// T3 — G2 projected hit tests across camera views + off-axis misses
// ---------------------------------------------------------------------------

#[test]
fn pick_bone_multiple_cameras_and_miss() {
    let front_bones = vec![
        bone_at([0.0, 0.0, 0.0]),
        bone_at([1.0, 0.0, 0.0]),
        bone_at([0.0, 1.0, 0.0]),
        bone_at([1.0, 1.0, 0.0]),
    ];
    for cam in [front_cam(800, 600, 4.0), front_cam(400, 300, 2.0)] {
        for (i, b) in front_bones.iter().enumerate() {
            let sp = project_to_screen(b.origin_world(), &cam).unwrap();
            assert_eq!(
                pick_bone(&front_bones, &cam, sp, DEFAULT_BONE_RADIUS_PX),
                Some(i),
                "front view cam {:?} bone {}",
                cam.dimensions,
                i
            );
        }
        assert_eq!(pick_bone(&front_bones, &cam, [5.0, 5.0], 14.0), None);
        let sp0 = project_to_screen([0.0, 0.0, 0.0], &cam).unwrap();
        assert_eq!(
            pick_bone(&front_bones, &cam, [sp0[0] + 20.0, sp0[1]], 14.0),
            None
        );
    }
    let side_bones = vec![
        bone_at([0.0, 0.0, 0.0]),
        bone_at([0.0, 0.0, 1.0]),
        bone_at([0.0, 1.0, 0.0]),
        bone_at([0.0, 1.0, 1.0]),
    ];
    let cam = side_cam(800, 600, 4.0);
    for (i, b) in side_bones.iter().enumerate() {
        let sp = project_to_screen(b.origin_world(), &cam).unwrap();
        assert_eq!(
            pick_bone(&side_bones, &cam, sp, DEFAULT_BONE_RADIUS_PX),
            Some(i),
            "side view bone {}",
            i
        );
    }
    assert_eq!(pick_bone(&side_bones, &cam, [790.0, 590.0], 14.0), None);
}

// ---------------------------------------------------------------------------
// T4 — G1 gizmo geometry: all 6 axes (±X/±Y/±Z) for Translate and Scale
// ---------------------------------------------------------------------------

#[test]
fn all_six_axes_geometry() {
    let bone = bone_at([0.0, 0.0, 0.0]);
    for mode in [GizmoMode::Translate, GizmoMode::Scale] {
        let pts = gizmo_world_points(&bone, mode, 1.0);
        assert_eq!(pts.len(), 6, "{:?}: 3 axes x 2 signs", mode);
        for p in &pts {
            let u = p.handle.axis.unit();
            let s = p.handle.sign as f64;
            assert!(
                approx3(p.world, [u[0] * s, u[1] * s, u[2] * s], 1e-9),
                "{:?} {:?} sign {} at {:?}",
                p.handle.mode,
                p.handle.axis,
                p.handle.sign,
                p.world
            );
        }
        for p in &pts {
            assert_eq!(p.color, p.handle.axis.color());
        }
    }
}

#[test]
fn handle_picking_per_camera() {
    let bone = bone_at([0.0, 0.0, 0.0]);
    let front = front_cam(800, 600, 4.0);
    let side = side_cam(800, 600, 4.0);
    for mode in [GizmoMode::Translate, GizmoMode::Scale] {
        let pts = gizmo_world_points(&bone, mode, 1.0);
        let proj_f = gizmo_screen_points(&pts, &front);
        for p in pts.iter().filter(|p| p.handle.axis != GizmoAxis::Z) {
            let sp = project_to_screen(p.world, &front).unwrap();
            assert_eq!(
                pick_handle(&proj_f, sp, 6.0),
                Some(p.handle),
                "{:?} front",
                p.handle
            );
        }
        let proj_s = gizmo_screen_points(&pts, &side);
        for p in pts.iter().filter(|p| p.handle.axis == GizmoAxis::Z) {
            let sp = project_to_screen(p.world, &side).unwrap();
            assert_eq!(
                pick_handle(&proj_s, sp, 6.0),
                Some(p.handle),
                "{:?} side",
                p.handle
            );
        }
    }
    let pts = gizmo_world_points(&bone, GizmoMode::Translate, 1.0);
    let proj = gizmo_screen_points(&pts, &front);
    assert_eq!(pick_handle(&proj, [100.0, 100.0], 6.0), None);
}

// ---------------------------------------------------------------------------
// T5 — G1 rotate rings: 3 x 24 points at ring radius, pickable per axis
// ---------------------------------------------------------------------------

#[test]
fn rotate_rings_geometry_and_pick() {
    let bone = bone_at([0.0, 0.0, 0.0]);
    let pts = gizmo_world_points(&bone, GizmoMode::Rotate, 1.0);
    assert_eq!(pts.len(), 72, "3 rings x 24 steps");
    let origin = bone.origin_world();
    for p in &pts {
        let d = ((p.world[0] - origin[0]).powi(2)
            + (p.world[1] - origin[1]).powi(2)
            + (p.world[2] - origin[2]).powi(2))
        .sqrt();
        assert!(approx(d, 1.0, 1e-6), "ring point distance {}", d);
        assert_eq!(p.handle.sign, 0);
        assert_eq!(p.handle.mode, GizmoMode::Rotate);
    }
    let cam = front_cam(800, 600, 4.0);
    let proj = gizmo_screen_points(&pts, &cam);
    for (axis, start) in [
        (GizmoAxis::X, 0usize),
        (GizmoAxis::Y, 24),
        (GizmoAxis::Z, 48),
    ] {
        let p = &pts[start + 3];
        assert_eq!(p.handle.axis, axis);
        let sp = project_to_screen(p.world, &cam).unwrap();
        let hit = pick_handle(&proj, sp, 6.0).unwrap();
        assert_eq!(hit.axis, axis, "ring pick {}", axis == GizmoAxis::X);
        assert_eq!(hit.mode, GizmoMode::Rotate);
        assert_eq!(hit.sign, 0);
    }
}

// ---------------------------------------------------------------------------
// T6 — rotate gesture drives the verified kernel end-to-end (replaces the removed
// screen-space RotateAccumulator test; exact rotate parity is the trs oracle's job)
// ---------------------------------------------------------------------------

#[test]
fn rotate_gesture_produces_unit_quaternion_and_commits() {
    let cam = persp_cam(800, 600, 8.0);
    let bone = bone_at([0.0, 0.0, 0.0]);
    let bones = [bone];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        // Grab an X-ring point (radius 1) and drag across the ring plane.
        let pts = gizmo_world_points(&bone, GizmoMode::Rotate, 1.0);
        let ring_sp = project_to_screen(pts[0].world, &cam).unwrap();
        drv.feed(begin_ev(
            0,
            ring_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Rotate,
            Space::World,
            1.0,
        ))
        .unwrap();
        let out = drv
            .feed(GestureEvent::Update {
                screen: [ring_sp[0] + 30.0, ring_sp[1] + 18.0],
                generation: 1,
            })
            .unwrap();
        let edit = out.pending.unwrap();
        assert!(
            all_finite(&edit.position) && all_finite(&edit.scale),
            "finite {:?}",
            edit
        );
        // Position/scale hold the frozen start (rotate changes only the quaternion).
        assert!(approx3(edit.position, [0.0, 0.0, 0.0], EPS));
        assert!(approx3(edit.scale, [1.0, 1.0, 1.0], EPS));
        let n: f64 = edit.quaternion.iter().map(|v| v * v).sum::<f64>().sqrt();
        assert!(
            (n - 1.0).abs() < 1e-6,
            "unit quaternion glTF [w,x,y,z], norm {n}"
        );
        drv.feed(GestureEvent::End { generation: 1 }).unwrap();
    }
    assert_eq!(host.commits.len(), 1);
    assert!(host.store[0].is_some());
}

// ---------------------------------------------------------------------------
// T7 — scaled parent completes + commits; zero-scale parent refused (not invented)
// ---------------------------------------------------------------------------

#[test]
fn parent_scale_completes_and_zero_refusal() {
    let cam = persp_cam(800, 600, 8.0);
    // Uniform 2x parent: the gesture runs through the kernel and commits a finite
    // absolute edit (exact parent-scale parity is the trs oracle's `parent_scale`).
    let parent2 = Affine12([2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0]);
    let bone = BoneFrame {
        world: Affine12::translation([2.0, 0.0, 0.0]),
        parent_world: Some(parent2),
        local_position: [1.0, 0.0, 0.0],
        local_rotation: [1.0, 0.0, 0.0, 0.0],
        local_scale: [1.0, 1.0, 1.0],
    };
    let bones = [bone];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        // +X handle of the bone (world (2,0,0), arm 1) sits at world (3,0,0).
        let handle_sp = project_to_screen([3.0, 0.0, 0.0], &cam).unwrap();
        drv.feed(begin_ev(
            0,
            handle_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
        let out = drv
            .feed(GestureEvent::Update {
                screen: [handle_sp[0] + 40.0, handle_sp[1]],
                generation: 1,
            })
            .unwrap();
        let edit = out.pending.unwrap();
        assert!(
            all_finite(&edit.position) && all_finite(&edit.quaternion) && all_finite(&edit.scale)
        );
        drv.feed(GestureEvent::End { generation: 1 }).unwrap();
    }
    assert_eq!(host.commits.len(), 1);

    // Zero-scale parent: refused at Begin, never invented (seq2642).
    let zero_parent = Affine12([0.0; 12]);
    let bone_z = BoneFrame {
        world: Affine12::translation([1.0, 0.0, 0.0]),
        parent_world: Some(zero_parent),
        local_position: [1.0, 0.0, 0.0],
        local_rotation: [1.0, 0.0, 0.0, 0.0],
        local_scale: [1.0, 1.0, 1.0],
    };
    let mut host2 = MockHost::default();
    let mut drv2 = GestureDriver::new(&mut host2);
    let sp = project_to_screen([2.0, 0.0, 0.0], &cam).unwrap();
    let r = drv2.feed(begin_ev(
        0,
        sp,
        1,
        &[bone_z],
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ));
    assert_eq!(r, Err(ManipError::SingularParent));
    assert!(host2.commits.is_empty());
}

// ---------------------------------------------------------------------------
// T8 — cancellation mutates nothing; a new gesture can start after cancel
// ---------------------------------------------------------------------------

#[test]
fn cancel_mutates_nothing() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
        drv.feed(begin_ev(
            0,
            handle_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
        drv.feed(GestureEvent::Update {
            screen: [handle_sp[0] + 40.0, handle_sp[1]],
            generation: 1,
        })
        .unwrap();
        let out = drv.feed(GestureEvent::Cancel).unwrap();
        assert_eq!(out.owner, PointerOwner::None);
        assert!(!out.committed);
        assert_eq!(drv.arbiter(), PointerOwner::None);
    }
    assert!(host.commits.is_empty(), "cancel mutated nothing");
    assert_eq!(host.validates.get(), 0);
    // After cancel the driver is idle again and a new gesture works.
    {
        let mut drv = GestureDriver::new(&mut host);
        let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
        drv.feed(begin_ev(
            0,
            handle_sp,
            2,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
        drv.feed(GestureEvent::End { generation: 2 }).unwrap();
    }
    assert_eq!(host.commits.len(), 1);
}

// ---------------------------------------------------------------------------
// T9 — End commits exactly ONE validated transaction with the absolute edit
// ---------------------------------------------------------------------------

#[test]
fn end_commits_exactly_one_validated_transaction() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
        drv.feed(begin_ev(
            0,
            handle_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
        let out = drv
            .feed(GestureEvent::Update {
                screen: [handle_sp[0] + 50.0, handle_sp[1]],
                generation: 1,
            })
            .unwrap();
        assert_eq!(out.owner, PointerOwner::Gizmo);
        let edit = out.pending.unwrap();
        assert!(
            all_finite(&edit.position) && all_finite(&edit.quaternion) && all_finite(&edit.scale)
        );
        let out2 = drv.feed(GestureEvent::End { generation: 1 }).unwrap();
        assert!(out2.committed);
    }
    assert_eq!(host.validates.get(), 1, "exactly one validation");
    assert_eq!(host.commits.len(), 1, "exactly one commit");
    let tx = &host.commits[0];
    assert_eq!(tx.bone_id, 0);
    assert_eq!(tx.mode, GizmoMode::Translate);
    assert_eq!(tx.axis, GizmoAxis::X);
    assert_eq!(tx.generation, 1);
    // The committed edit is the ABSOLUTE local TRS (root bone => quaternion is the
    // frozen identity, scale the frozen unit, position moved off the origin).
    assert!(
        approx4(tx.edit.quaternion, [1.0, 0.0, 0.0, 0.0], EPS),
        "glTF identity {:?}",
        tx.edit.quaternion
    );
    assert!(approx3(tx.edit.scale, [1.0, 1.0, 1.0], EPS));
    assert!(all_finite(&tx.edit.position));
    assert!(host.store[0].is_some());
    // Gesture over: no further updates.
    let mut host2 = MockHost::default();
    let mut drv2 = GestureDriver::new(&mut host2);
    let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    drv2.feed(begin_ev(
        0,
        handle_sp,
        1,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ))
    .unwrap();
    drv2.feed(GestureEvent::End { generation: 1 }).unwrap();
    let r = drv2.feed(GestureEvent::Update {
        screen: [handle_sp[0], handle_sp[1]],
        generation: 1,
    });
    assert_eq!(r, Err(ManipError::NotActive));
}

// ---------------------------------------------------------------------------
// T10 — undo path (host bridge)
// ---------------------------------------------------------------------------

#[test]
fn undo_restores_through_host() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
        drv.feed(begin_ev(
            0,
            handle_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
        drv.feed(GestureEvent::End { generation: 1 }).unwrap();
    }
    assert!(host.store[0].is_some());
    assert!(host.undo());
    assert_eq!(host.undos, 1);
    assert!(host.store[0].is_none(), "undo cleared the committed edit");
}

// ---------------------------------------------------------------------------
// T11 — stale generation refused (Update and End)
// ---------------------------------------------------------------------------

#[test]
fn stale_generation_refused() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    let mut drv = GestureDriver::new(&mut host);
    let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    drv.feed(begin_ev(
        0,
        handle_sp,
        5,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ))
    .unwrap();
    let r = drv.feed(GestureEvent::Update {
        screen: [handle_sp[0] + 10.0, handle_sp[1]],
        generation: 4,
    });
    assert_eq!(r, Err(ManipError::StaleGeneration { have: 4, want: 5 }));
    let r2 = drv.feed(GestureEvent::End { generation: 4 });
    assert_eq!(r2, Err(ManipError::StaleGeneration { have: 4, want: 5 }));
    // Current generation still works.
    drv.feed(GestureEvent::End { generation: 5 }).unwrap();
    assert_eq!(host.commits.len(), 1);
}

// ---------------------------------------------------------------------------
// T12 — nonfinite inputs refused (bone, screen at Begin and Update)
// ---------------------------------------------------------------------------

#[test]
fn nonfinite_refused() {
    let cam = persp_cam(800, 600, 8.0);
    let mut host = MockHost::default();
    let mut drv = GestureDriver::new(&mut host);
    // NaN bone world
    let mut bad_bone = bone_at([0.0, 0.0, 0.0]);
    bad_bone.world = Affine12([
        f64::NAN,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
    ]);
    let bones = [bad_bone];
    let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    let r = drv.feed(begin_ev(
        0,
        handle_sp,
        1,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ));
    assert_eq!(r, Err(ManipError::NonFinite));
    // NaN screen at Begin
    let bones_ok = [bone_at([0.0, 0.0, 0.0])];
    let r2 = drv.feed(begin_ev(
        0,
        [f64::NAN, 0.0],
        1,
        &bones_ok,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ));
    assert_eq!(r2, Err(ManipError::NonFinite));
    // NaN screen at Update (after a valid Begin)
    drv.feed(begin_ev(
        0,
        handle_sp,
        2,
        &bones_ok,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ))
    .unwrap();
    let r3 = drv.feed(GestureEvent::Update {
        screen: [f64::NAN, 0.0],
        generation: 2,
    });
    assert_eq!(r3, Err(ManipError::NonFinite));
    assert!(host.commits.is_empty());
}

// ---------------------------------------------------------------------------
// T13 — pointer arbitration: gizmo drag NEVER orbits; exclusive + sticky
// ---------------------------------------------------------------------------

#[test]
fn arbiter_gizmo_never_orbits() {
    let mut a = PointerArbiter::default();
    assert_eq!(a.begin(true), PointerOwner::Gizmo);
    assert_eq!(a.update(), PointerOwner::Gizmo);
    assert_eq!(a.update(), PointerOwner::Gizmo);
    assert_eq!(a.end(), PointerOwner::Gizmo);
    assert_eq!(a.begin(false), PointerOwner::Orbit);
    assert_eq!(a.update(), PointerOwner::Orbit);
    a.cancel();
    // Full gesture: owner stays Gizmo from Begin through End.
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    let mut drv = GestureDriver::new(&mut host);
    let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    let o1 = drv
        .feed(begin_ev(
            0,
            handle_sp,
            1,
            &bones,
            &cam,
            GizmoMode::Translate,
            Space::World,
            1.0,
        ))
        .unwrap();
    assert_eq!(o1.owner, PointerOwner::Gizmo);
    let o2 = drv
        .feed(GestureEvent::Update {
            screen: [handle_sp[0] + 10.0, handle_sp[1]],
            generation: 1,
        })
        .unwrap();
    assert_eq!(o2.owner, PointerOwner::Gizmo);
    let o3 = drv.feed(GestureEvent::End { generation: 1 }).unwrap();
    assert_eq!(o3.owner, PointerOwner::Gizmo);
}

// ---------------------------------------------------------------------------
// T14 — translate is cursor-locked: drag moves off the origin, dragging back to the
// Begin pointer returns EXACTLY to the start TRS (absolute kernel: zero offset => no
// change). Exact world mapping is the ray/trs oracles' job.
// ---------------------------------------------------------------------------

#[test]
fn translate_moves_and_returns_to_start() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    let mut drv = GestureDriver::new(&mut host);
    let handle_sp = project_to_screen([1.0, 0.0, 0.0], &cam).unwrap();
    drv.feed(begin_ev(
        0,
        handle_sp,
        1,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ))
    .unwrap();
    // Drag +X on screen => the bone moves off the origin along +X (front camera:
    // screen right == world +X on the camera-facing drag plane).
    let out = drv
        .feed(GestureEvent::Update {
            screen: [handle_sp[0] + 60.0, handle_sp[1]],
            generation: 1,
        })
        .unwrap();
    let edit = out.pending.unwrap();
    assert!(
        edit.position[0] > 1e-6,
        "dragged +X moves the bone +X: {:?}",
        edit.position
    );
    // Drag back to the exact Begin pointer => pointEnd == pointStart => the absolute
    // result is the frozen start TRS (no invented drift).
    let out2 = drv
        .feed(GestureEvent::Update {
            screen: handle_sp,
            generation: 1,
        })
        .unwrap();
    let edit2 = out2.pending.unwrap();
    assert!(
        approx3(edit2.position, [0.0, 0.0, 0.0], 1e-9),
        "back to start {:?}",
        edit2.position
    );
    assert!(approx4(edit2.quaternion, [1.0, 0.0, 0.0, 0.0], EPS));
    assert!(approx3(edit2.scale, [1.0, 1.0, 1.0], EPS));
}

// ---------------------------------------------------------------------------
// T15 — Begin refusals: no handle under pointer, stale bone ID
// ---------------------------------------------------------------------------

#[test]
fn begin_refusals_no_handle_and_stale_id() {
    let cam = persp_cam(800, 600, 8.0);
    let bones = [bone_at([0.0, 0.0, 0.0])];
    let mut host = MockHost::default();
    let mut drv = GestureDriver::new(&mut host);
    // Far from every handle -> NoHandlePicked (host falls back to select/orbit).
    let r = drv.feed(begin_ev(
        0,
        [100.0, 100.0],
        1,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ));
    assert_eq!(r, Err(ManipError::NoHandlePicked));
    // Stable-ID validation: selection beyond the frame's bone list.
    let r2 = drv.feed(begin_ev(
        99,
        [100.0, 100.0],
        1,
        &bones,
        &cam,
        GizmoMode::Translate,
        Space::World,
        1.0,
    ));
    assert!(
        matches!(r2, Err(ManipError::StaleBoneId { bone: 99, count: 1 })),
        "{:?}",
        r2
    );
    assert!(host.commits.is_empty());
}
// ---------------------------------------------------------------------------
// Production externally picked route — exact split-camera source witness.
// ---------------------------------------------------------------------------

fn fixture_array<const N: usize>(value: &serde_json::Value) -> [f64; N] {
    let arr = value.as_array().expect("fixture numeric array");
    assert_eq!(arr.len(), N);
    std::array::from_fn(|i| arr[i].as_f64().expect("fixture number"))
}

fn fixture_affine(value: &serde_json::Value) -> Affine12 {
    let m = fixture_array::<16>(value);
    Affine12([0, 1, 2, 4, 5, 6, 8, 9, 10, 12, 13, 14].map(|i| m[i]))
}

fn fixture_screen(pointer: &serde_json::Value, dims: [u32; 2]) -> [f64; 2] {
    let x = pointer["x"].as_f64().unwrap();
    let y = pointer["y"].as_f64().unwrap();
    [
        (x + 1.) * 0.5 * f64::from(dims[0]),
        (1. - y) * 0.5 * f64::from(dims[1]),
    ]
}

fn fixture_axis(value: &serde_json::Value) -> GizmoAxis {
    match value.as_str().unwrap() {
        "X" => GizmoAxis::X,
        "Y" => GizmoAxis::Y,
        "Z" => GizmoAxis::Z,
        "XY" => GizmoAxis::XY,
        "YZ" => GizmoAxis::YZ,
        "XZ" => GizmoAxis::XZ,
        "XYZ" => GizmoAxis::XYZ,
        "E" => GizmoAxis::E,
        "XYZE" => GizmoAxis::XYZE,
        other => panic!("unexpected axis {other}"),
    }
}

fn fixture_mode(value: &serde_json::Value) -> GizmoMode {
    match value.as_str().unwrap() {
        "translate" => GizmoMode::Translate,
        "rotate" => GizmoMode::Rotate,
        "scale" => GizmoMode::Scale,
        other => panic!("unexpected mode {other}"),
    }
}

/// All twelve installed frozen cases use the exact source's picked axis,
/// down pointer, five moves, mode-specific snap and optional limits.
/// This qualifies the new DRIVER route, not the separate geometry picker.
#[test]
fn picked_driver_matches_installed_gesture_oracle() {
    use mesh2motion_rust_fork_desktop_wgpu_renderer::Mat4;
    let text = installed_source_oracle::read();
    let witness: serde_json::Value = serde_json::from_str(text).unwrap();
    let dims = [840, 600];
    let mut total = 0;
    for case in witness["cases"].as_array().unwrap() {
        let cfg = &case["config"];
        // Frozen source capture writes snap at the config top level, and
        // explicitly records only its changed clamp axes. All other limits
        // remain at installed defaults (±Infinity).
        let snap = cfg["snap"].as_f64();
        let bounds = &cfg["limits"];
        let limits = if bounds.is_null() {
            None
        } else {
            Some(trs::TranslateLimits {
                min_x: bounds["minX"].as_f64().unwrap_or(f64::NEG_INFINITY),
                max_x: bounds["maxX"].as_f64().unwrap_or(f64::INFINITY),
                min_y: bounds["minY"].as_f64().unwrap_or(f64::NEG_INFINITY),
                max_y: bounds["maxY"].as_f64().unwrap_or(f64::INFINITY),
                min_z: bounds["minZ"].as_f64().unwrap_or(f64::NEG_INFINITY),
                max_z: bounds["maxZ"].as_f64().unwrap_or(f64::INFINITY),
            })
        };
        let axis = fixture_axis(&cfg["axis"]);
        let mode = fixture_mode(&cfg["mode"]);
        let space = match cfg["space"].as_str().unwrap() {
            "local" => Space::Local,
            "world" => Space::World,
            other => panic!("unexpected space {other}"),
        };
        let perspective = cfg["projection"].as_str().unwrap() == "perspective";
        let camera_world = fixture_array::<16>(&cfg["camera"]["matrixWorld"]);
        let view = ray::mat4_invert(camera_world);
        let projection = fixture_array::<16>(&cfg["camera"]["projectionMatrix"]);
        let split = ray_camera_from_view(view, projection, perspective).unwrap();
        let cam = CameraFrame {
            view_projection: Mat4::from_array(projection.map(|v| v as f32))
                .multiply(Mat4::from_array(view.map(|v| v as f32)))
                .to_array(),
            dimensions: dims,
            camera: fixture_array::<3>(&cfg["camera"]["position"]).map(|v| v as f32),
            camera_target: [0.3, 0.4, 0.1],
        };
        let down = &case["downState"];
        let bones = [BoneFrame {
            world: fixture_affine(&down["worldMatrix"]),
            parent_world: Some(fixture_affine(&cfg["parent"]["matrixWorld"])),
            local_position: fixture_array(&down["position"]),
            local_rotation: ray::three_to_gltf(fixture_array(&down["quaternion"])),
            local_scale: fixture_array(&down["scale"]),
        }];
        let mut host = MockHost::default();
        let mut last = None;
        {
            let mut driver = GestureDriver::new(&mut host);
            let accepted = driver
                .begin_picked(PickedBegin {
                    selected_bone: 0,
                    screen: fixture_screen(&case["down"], dims),
                    generation: 42,
                    bones: &bones,
                    cam: &cam,
                    ray_camera: &split,
                    mode,
                    space,
                    axis,
                    snap,
                    limits,
                })
                .unwrap_or_else(|e| panic!("case {} begin failed: {e:?}", case["id"]));
            assert_eq!(accepted.owner, PointerOwner::Gizmo);
            for (i, movement) in case["moves"].as_array().unwrap().iter().enumerate() {
                let edit = driver
                    .feed(GestureEvent::Update {
                        screen: fixture_screen(&movement["pointer"], dims),
                        generation: 42,
                    })
                    .unwrap_or_else(|e| panic!("case {} move {i}: {e:?}", case["id"]))
                    .pending
                    .unwrap();
                let state = &movement["state"];
                let expected_position = fixture_array(&state["position"]);
                let expected_scale = fixture_array(&state["scale"]);
                let expected_q = ray::three_to_gltf(fixture_array(&state["quaternion"]));
                assert!(
                    approx3(edit.position, expected_position, 1e-8),
                    "case {} move {i} position {:?} != {expected_position:?}",
                    case["id"],
                    edit.position
                );
                assert!(
                    approx3(edit.scale, expected_scale, 1e-8),
                    "case {} move {i} scale {:?} != {expected_scale:?}",
                    case["id"],
                    edit.scale
                );
                assert!(
                    approx4(edit.quaternion, expected_q, 1e-8)
                        || approx4(edit.quaternion, expected_q.map(|v| -v), 1e-8),
                    "case {} move {i} quaternion {:?} != {expected_q:?}",
                    case["id"],
                    edit.quaternion
                );
                assert!(
                    (edit.quaternion.iter().map(|q| q * q).sum::<f64>().sqrt() - 1.).abs() < 1e-8
                );
                last = Some(edit);
                total += 1;
            }
            assert!(
                driver
                    .feed(GestureEvent::End { generation: 42 })
                    .unwrap()
                    .committed
            );
            assert_eq!(
                driver.feed(GestureEvent::End { generation: 42 }),
                Err(ManipError::NotActive)
            );
        }
        assert_eq!(host.validates.get(), 1);
        assert_eq!(host.commits.len(), 1);
        assert_eq!(host.commits[0].axis, axis);
        assert_eq!(Some(host.commits[0].edit), last);
    }
    assert_eq!(total, 60, "twelve source cases, five moves each");
}

#[test]
fn picked_driver_exact_generation_cancel_and_typed_refusals() {
    let cam = persp_cam(800, 600, 8.);
    let split = ray::Camera {
        perspective: true,
        matrix_world: [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 8., 1.,
        ],
        projection_matrix: [
            2., 0., 0., 0., 0., 2., 0., 0., 0., 0., -1.02, -1., 0., 0., -0.2, 0.,
        ],
    };
    let mut bone = bone_at([0.; 3]);
    bone.parent_world = Some(Affine12::IDENTITY);
    let bones = [bone];
    let missing_parent = [bone_at([0.; 3])];
    let mut singular = bone;
    singular.parent_world = Some(Affine12([0.; 12]));
    let singular_parent = [singular];
    let mut bad_camera = split;
    bad_camera.projection_matrix = [0.; 16];
    let mut host = MockHost::default();
    {
        let mut drv = GestureDriver::new(&mut host);
        let start = PickedBegin {
            selected_bone: 0,
            screen: [420., 280.],
            generation: 7,
            bones: &bones,
            cam: &cam,
            ray_camera: &split,
            mode: GizmoMode::Translate,
            space: Space::World,
            axis: GizmoAxis::XY,
            snap: None,
            limits: None,
        };
        assert_eq!(
            drv.begin_picked(PickedBegin {
                axis: GizmoAxis::E,
                ..start
            }),
            Err(ManipError::InvalidAxisMode {
                axis: GizmoAxis::E,
                mode: GizmoMode::Translate
            })
        );
        assert_eq!(
            drv.begin_picked(PickedBegin {
                bones: &missing_parent,
                ..start
            }),
            Err(ManipError::MissingParent)
        );
        assert_eq!(
            drv.begin_picked(PickedBegin {
                bones: &singular_parent,
                ..start
            }),
            Err(ManipError::SingularParent)
        );
        assert_eq!(
            drv.begin_picked(PickedBegin {
                ray_camera: &bad_camera,
                ..start
            }),
            Err(ManipError::InvalidCamera)
        );
        assert_eq!(
            drv.begin_picked(PickedBegin {
                snap: Some(f64::NAN),
                ..start
            }),
            Err(ManipError::InvalidSnap)
        );
        assert_eq!(
            drv.begin_picked(PickedBegin {
                limits: Some(trs::TranslateLimits {
                    min_x: 1.,
                    max_x: 0.,
                    min_y: f64::NEG_INFINITY,
                    max_y: f64::INFINITY,
                    min_z: f64::NEG_INFINITY,
                    max_z: f64::INFINITY,
                }),
                ..start
            }),
            Err(ManipError::InvalidLimits)
        );
        assert_eq!(drv.arbiter(), PointerOwner::None);
        drv.begin_picked(start).unwrap();
        // Production differs from historical Begin: both old and *newer*
        // generations are stale. A subsequent cancel leaves no transaction.
        for generation in [6, 8] {
            assert_eq!(
                drv.feed(GestureEvent::Update {
                    screen: [450., 300.],
                    generation
                }),
                Err(ManipError::StaleGeneration {
                    have: generation,
                    want: 7
                })
            );
            assert_eq!(
                drv.feed(GestureEvent::End { generation }),
                Err(ManipError::StaleGeneration {
                    have: generation,
                    want: 7
                })
            );
        }
        drv.feed(GestureEvent::Update {
            screen: [450., 300.],
            generation: 7,
        })
        .unwrap();
        drv.feed(GestureEvent::Cancel).unwrap();
        assert_eq!(drv.arbiter(), PointerOwner::None);
    }
    assert_eq!(host.validates.get(), 0);
    assert!(host.commits.is_empty());
    assert!(ray_camera_from_view([0.; 16], split.projection_matrix, true).is_err());
    // Complete typed picker axis inventory including the supported free trackball.
    for axis in [GizmoAxis::X, GizmoAxis::Y, GizmoAxis::Z] {
        assert!(
            axis.valid_for(GizmoMode::Translate)
                && axis.valid_for(GizmoMode::Rotate)
                && axis.valid_for(GizmoMode::Scale)
        );
    }
    for axis in [GizmoAxis::XY, GizmoAxis::YZ, GizmoAxis::XZ, GizmoAxis::XYZ] {
        assert!(
            axis.valid_for(GizmoMode::Translate)
                && !axis.valid_for(GizmoMode::Rotate)
                && axis.valid_for(GizmoMode::Scale)
        );
    }
    for axis in [GizmoAxis::E, GizmoAxis::XYZE] {
        assert!(
            !axis.valid_for(GizmoMode::Translate)
                && axis.valid_for(GizmoMode::Rotate)
                && !axis.valid_for(GizmoMode::Scale)
        );
    }
}

#[path = "support/installed_source_oracle.rs"]
mod installed_source_oracle;
