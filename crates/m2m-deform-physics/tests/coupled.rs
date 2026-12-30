use m2m_deform_physics::{conformance::Pack, coupled::CoupledReference};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
};
struct Tw(thread::Thread);
impl Wake for Tw {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}
fn block_on<F: Future>(f: F) -> F::Output {
    let w = Waker::from(Arc::new(Tw(thread::current())));
    let mut cx = Context::from_waker(&w);
    let mut f = Box::pin(f);
    loop {
        match f.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}
fn read(device: &wgpu::Device, queue: &wgpu::Queue, buf: &wgpu::Buffer) -> Vec<u32> {
    let stage = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: buf.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    encoder.copy_buffer_to_buffer(buf, 0, &stage, 0, buf.size());
    queue.submit(Some(encoder.finish()));
    let sl = stage.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    sl.map_async(wgpu::MapMode::Read, move |r| tx.send(r).unwrap());
    device.poll(wgpu::Maintain::Wait);
    rx.recv().unwrap().unwrap();
    let m = sl.get_mapped_range();
    let result = m
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| u32::from_le_bytes(*p))
        .collect();
    drop(m);
    stage.unmap();
    result
}
fn floats(d: &wgpu::Device, q: &wgpu::Queue, b: &wgpu::Buffer) -> Vec<[f32; 4]> {
    read(d, q, b)
        .as_chunks::<4>()
        .0
        .iter()
        .map(|r| r.map(f32::from_bits))
        .collect()
}
#[test]
#[ignore = "Explicit actual Vulkan whole-step conformance"]
fn all_six_first_frames_on_actual_gpu_match_pinned_reference() {
    let i = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let a = i
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(a.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated native complete reference step"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo");
    for id in [
        "cloth_hang",
        "cloth_sphere",
        "jelly_tet",
        "cloth_capsule",
        "cloth_pin_drag",
        "cloth_two_layer",
    ] {
        let b = std::fs::read(root.join("packs").join(format!("{id}.tnpk"))).unwrap();
        let g = std::fs::read(root.join("goldens").join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&b).unwrap();
        let g = Pack::decode(&g).unwrap();
        let mut solver =
            CoupledReference::from_pack(&d, &q, &p).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        solver.encode_frame(&q, &mut enc).unwrap();
        q.submit(Some(enc.finish()));
        assert_eq!(solver.frame(), 1);
        let got = floats(&d, &q, solver.positions());
        assert_eq!(g.record("traj.checkpoints").unwrap().u32s().unwrap()[0], 1);
        let expected = g.record("traj.pos").unwrap().f32s().unwrap();
        let mut max_dist = 0f64;
        for (i, p) in got.iter().enumerate() {
            assert!(p.iter().all(|v| v.is_finite()), "{id} {i}");
            let dist = (0..3)
                .map(|k| (f64::from(p[k]) - f64::from(expected[3 * i + k])).powi(2))
                .sum::<f64>()
                .sqrt();
            max_dist = max_dist.max(dist);
        }
        let limit = if id == "jelly_tet" { 0.05 } else { 0.5 };
        println!(
            "{id}: full first-frame max distance {:.6} mm vs hardware tolerance {limit} mm",
            1000. * max_dist
        );
        assert!(1000. * max_dist <= limit, "{id} first frame divergence");
    }
}

// Independent CPU comparisons use the pinned conformance/compare.mjs
// definitions and hardware tolerances (Apache upstream provenance included).
// No result is compared to itself; golden trajectory bytes are frozen.
type V = [f64; 3];
fn sub(a: V, b: V) -> V {
    std::array::from_fn(|k| a[k] - b[k])
}
fn add(a: V, b: V) -> V {
    std::array::from_fn(|k| a[k] + b[k])
}
fn scale(a: V, s: f64) -> V {
    a.map(|v| v * s)
}
fn dot(a: V, b: V) -> f64 {
    (0..3).map(|k| a[k] * b[k]).sum()
}
fn norm(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn xyz4(p: [f32; 4]) -> V {
    [p[0] as f64, p[1] as f64, p[2] as f64]
}
fn xyz3(p: [f32; 3]) -> V {
    p.map(f64::from)
}
fn stats(p: &[V], rest: &[V], edges: &[[u32; 2]]) -> (V, V, f64, f64) {
    let n = p.len() as f64;
    let c = std::array::from_fn(|k| p.iter().map(|x| x[k] / n).sum());
    let extent = std::array::from_fn(|k| {
        p.iter().map(|x| x[k]).fold(f64::NEG_INFINITY, f64::max)
            - p.iter().map(|x| x[k]).fold(f64::INFINITY, f64::min)
    });
    let mut mean = 0.;
    let mut max_strain = 0f64;
    for &[a, b] in edges {
        let r = norm(sub(rest[a as usize], rest[b as usize]));
        let ratio = if r > 0. {
            norm(sub(p[a as usize], p[b as usize])) / r
        } else {
            1.
        };
        mean += ratio / edges.len().max(1) as f64;
        max_strain = max_strain.max(ratio);
    }
    (c, extent, mean, max_strain)
}
fn segment_dist(p: V, a: V, b: V) -> f64 {
    let ab = sub(b, a);
    let d = dot(ab, ab);
    let t = if d > 0. {
        (dot(sub(p, a), ab) / d).clamp(0., 1.)
    } else {
        0.
    };
    norm(sub(p, add(a, scale(ab, t))))
}
fn triangle(p: V, a: V, b: V, c: V) -> (f64, f64, bool) {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let n = cross(ab, ac);
    let len = norm(n);
    let height = dot(ap, n) / if len > 0. { len } else { 1. };
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    let bp = sub(p, b);
    let cp = sub(p, c);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    let vc = d1 * d4 - d3 * d2;
    let vb = d5 * d2 - d1 * d6;
    let va = d3 * d6 - d5 * d4;
    let (q, interior) = if d1 <= 0. && d2 <= 0. {
        (a, false)
    } else if d3 >= 0. && d4 <= d3 {
        (b, false)
    } else if vc <= 0. && d1 >= 0. && d3 <= 0. {
        (add(a, scale(ab, d1 / (d1 - d3))), false)
    } else if d6 >= 0. && d5 <= d6 {
        (c, false)
    } else if vb <= 0. && d2 >= 0. && d6 <= 0. {
        (add(a, scale(ac, d2 / (d2 - d6))), false)
    } else if va <= 0. && d4 - d3 >= 0. && d5 - d6 >= 0. {
        (
            add(b, scale(sub(c, b), (d4 - d3) / (d4 - d3 + d5 - d6))),
            false,
        )
    } else {
        let d = 1. / (va + vb + vc);
        (add(add(a, scale(ab, vb * d)), scale(ac, vc * d)), true)
    };
    let v = sub(p, q);
    (dot(v, v), height, interior)
}
fn sides(p: &[V], faces: &[[u32; 4]], layers: &[usize], n_layers: usize) -> Vec<i8> {
    let mut out = vec![0; p.len() * n_layers];
    for (i, &v) in p.iter().enumerate() {
        for l in 0..n_layers {
            if l == layers[i] {
                continue;
            }
            let mut best = None::<(f64, f64, bool)>;
            for &[a, b, c, _] in faces {
                if layers[a as usize] != l {
                    continue;
                }
                let r = triangle(v, p[a as usize], p[b as usize], p[c as usize]);
                if best.is_none_or(|x| r.0 < x.0) {
                    best = Some(r);
                }
            }
            if let Some((_, h, true)) = best {
                if h != 0. {
                    out[i * n_layers + l] = if h > 0. { 1 } else { -1 };
                }
            }
        }
    }
    out
}
#[test]
#[ignore = "Explicit actual Vulkan full multi-frame trajectory conformance"]
fn all_six_full_trajectories_and_invariants_on_actual_gpu() {
    let i = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let a = i
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(a.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated native complete trajectories"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo");
    let mut failures = Vec::new();
    for id in [
        "cloth_hang",
        "cloth_sphere",
        "jelly_tet",
        "cloth_capsule",
        "cloth_pin_drag",
        "cloth_two_layer",
    ] {
        let b = std::fs::read(root.join("packs").join(format!("{id}.tnpk"))).unwrap();
        let g = std::fs::read(root.join("goldens").join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&b).unwrap();
        let g = Pack::decode(&g).unwrap();
        let f = |k| p.record(k).unwrap().f32s().unwrap();
        let u = |k| p.record(k).unwrap().u32s().unwrap();
        let pos = f("m.positions");
        let rest: Vec<V> = pos.as_chunks::<4>().0.iter().copied().map(xyz4).collect();
        let n = rest.len();
        let rest_pos = f("m.rest_pos");
        let pinned = f("m.pinned");
        let edge = u("m.edges");
        let edges = edge.as_chunks::<2>().0;
        let face = u("m.faces");
        let faces = face.as_chunks::<4>().0;
        let mut ids = rest_pos
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| p[3])
            .collect::<Vec<_>>();
        ids.sort_by(f32::total_cmp);
        ids.dedup();
        let layers = rest_pos
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| ids.iter().position(|&x| x == p[3]).unwrap())
            .collect::<Vec<_>>();
        let has_layers = ids.len() > 1 && p.record("m.tets").is_err();
        let rest_sides = if has_layers {
            sides(&rest, faces, &layers, ids.len())
        } else {
            vec![]
        };
        let dt = f("p.dt")[0] as f64;
        let sphere = f("p.sphere");
        let sphere_center = [sphere[0] as f64, sphere[1] as f64, sphere[2] as f64];
        let floor = f("p.floor_y")[0] as f64;
        let caps = p
            .record("p.capsules")
            .ok()
            .map(|r| r.f32s().unwrap())
            .unwrap_or_default();
        let pin_vel = p.record("t.pin_vel").ok().map(|r| r.f32s().unwrap());
        let checkpoints = u("t.checkpoints");
        assert_eq!(
            g.record("traj.checkpoints").unwrap().u32s().unwrap(),
            checkpoints
        );
        let expected = g.record("traj.pos").unwrap().f32s().unwrap();
        let mut solver =
            CoupledReference::from_pack(&d, &q, &p).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        let mut max_first = 0f64;
        let mut cen = 0f64;
        let mut ext = 0f64;
        let mut strain = 0f64;
        let mut max_strain = 0f64;
        let mut pin_drift = 0f64;
        let mut floor_pen = 0f64;
        let mut sphere_pen = 0f64;
        let mut cap_pen = 0f64;
        let mut crossings = 0usize;
        let timer = std::time::Instant::now();
        for frame in 1..=solver.frames() {
            let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
            solver.encode_frame(&q, &mut enc).unwrap();
            q.submit(Some(enc.finish()));
            if let Some(k) = checkpoints.iter().position(|&x| x == frame) {
                let got = floats(&d, &q, solver.positions());
                assert_eq!(got.len(), n);
                assert!(
                    got.iter().flatten().all(|v| v.is_finite()),
                    "{id} frame {frame}"
                );
                // Source mass channel must remain unchanged, not pin flag.
                assert!(got
                    .iter()
                    .zip(pos.as_chunks::<4>().0)
                    .all(|(a, b)| a[3].to_bits() == b[3].to_bits()));
                let actual = got.into_iter().map(xyz4).collect::<Vec<_>>();
                let gold = expected[k * n * 3..(k + 1) * n * 3]
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .copied()
                    .map(xyz3)
                    .collect::<Vec<_>>();
                if k == 0 {
                    for (a, b) in actual.iter().zip(&gold) {
                        max_first = max_first.max(norm(sub(*a, *b)) * 1000.);
                    }
                } else {
                    let (c, e, s, m) = stats(&actual, &rest, edges);
                    let (gc, ge, gs, _) = stats(&gold, &rest, edges);
                    cen = cen.max(norm(sub(c, gc)) * 1000.);
                    ext = ext.max(
                        (0..3)
                            .map(|j| (e[j] - ge[j]).abs() * 1000.)
                            .fold(0., f64::max),
                    );
                    strain = strain.max((s - gs).abs());
                    max_strain = max_strain.max(m);
                }
                for (i, &a) in actual.iter().enumerate() {
                    if pinned[i] > 0.5 {
                        let target = if let Some(v) = &pin_vel {
                            std::array::from_fn(|k| {
                                f64::from(
                                    (f64::from(rest_pos[4 * i + k])
                                        + f64::from(v[k]) * f64::from(frame) * dt)
                                        as f32,
                                )
                            })
                        } else {
                            rest[i]
                        };
                        pin_drift = pin_drift
                            .max((0..3).map(|k| (a[k] - target[k]).abs()).fold(0., f64::max));
                    }
                    floor_pen = floor_pen.max(floor - a[1]);
                    if sphere[3] > 0. {
                        sphere_pen = sphere_pen.max(sphere[3] as f64 - norm(sub(a, sphere_center)));
                    }
                    for r in caps.as_chunks::<12>().0 {
                        let t = f64::from(frame - 1) * dt;
                        let a0 = std::array::from_fn(|k| {
                            f64::from((f64::from(r[k]) + f64::from(r[8 + k]) * t) as f32)
                        });
                        let b0 = std::array::from_fn(|k| {
                            f64::from((f64::from(r[4 + k]) + f64::from(r[8 + k]) * t) as f32)
                        });
                        cap_pen = cap_pen.max(f64::from(r[3]) - segment_dist(a, a0, b0));
                    }
                }
                if has_layers {
                    let side = sides(&actual, faces, &layers, ids.len());
                    crossings += side
                        .iter()
                        .zip(&rest_sides)
                        .filter(|(a, b)| **a != 0 && **b != 0 && a != b)
                        .count();
                }
            }
        }
        let limit_first = if id == "jelly_tet" { 0.05 } else { 0.5 };
        let limit_strain = if id == "jelly_tet" { 0.05 } else { 0.004 };
        let limit_max_strain = if id == "jelly_tet" { 2.0 } else { 1.25 };
        let checks = [
            ("frame1 mm", max_first, limit_first),
            ("centroid mm", cen, 40.),
            ("extent mm", ext, 100.),
            ("mean strain", strain, limit_strain),
            ("max strain", max_strain, limit_max_strain),
            ("pin drift mm", pin_drift * 1000., 0.001),
            ("floor mm", floor_pen * 1000., 2.),
            ("sphere mm", sphere_pen * 1000., 2.),
            ("capsule mm", cap_pen * 1000., 2.),
            ("layer crossings", crossings as f64, 0.),
        ];
        println!(
            "{id}: {} frames / {} checkpoints in {:.3}s",
            solver.frames(),
            checkpoints.len(),
            timer.elapsed().as_secs_f64()
        );
        for (name, value, limit) in checks {
            println!("  {name}: {value:.8} <= {limit}");
            if value > limit || !value.is_finite() {
                failures.push(format!("{id} {name}: {value} > {limit}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
