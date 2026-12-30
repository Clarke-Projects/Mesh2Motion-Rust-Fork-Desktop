use m2m_deform_physics::{
    conformance::Pack,
    mesh_build::{ClothOptions, TetOptions},
    simulation::{Config, NativeSimulation, SimulationError},
};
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
#[test]
#[ignore = "Explicit real device typed model runtime and deterministic replay"]
fn typed_cloth_and_tet_runtime_match_reference_and_repeat_after_reset() {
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
            label: Some("typed simulation and replay"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let d = Arc::new(d);
    let q = Arc::new(q);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo");
    for id in ["cloth_pin_drag", "jelly_tet"] {
        let b = std::fs::read(root.join("packs").join(format!("{id}.tnpk"))).unwrap();
        let g = std::fs::read(root.join("goldens").join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&b).unwrap();
        let g = Pack::decode(&g).unwrap();
        let f = |k| p.record(k).unwrap().f32s().unwrap();
        let u = |k| p.record(k).unwrap().u32s().unwrap();
        let original = f("m.rest_pos");
        let source = original
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[0], p[1], p[2]])
            .collect::<Vec<_>>();
        let pinned = f("m.pinned").iter().map(|&v| v == 1.).collect::<Vec<_>>();
        let config = Config {
            frame_dt: f("p.dt")[0],
            substeps: u("p.substeps")[0],
            iterations: u("p.iterations")[0],
            gravity: f("p.gravity")[0],
            damping: f("p.damping")[0],
            cloth_mu: f("p.mu")[0],
            cloth_ka: f("p.ka")[0],
            contact_radius: f("p.contact_r")[0],
            contact_stiffness: f("p.contact_k")[0],
            friction: f("p.friction")[0],
            query_radius: f("p.query_radius")[0],
            sdf_stiffness: f("p.sdf_k")[0],
            floor: f("p.floor_y")[0],
            sphere: f("p.sphere").try_into().unwrap(),
            sphere_velocity: f("p.sphere_vel").try_into().unwrap(),
            wind: f("p.wind").try_into().unwrap(),
            wind_drag: f("p.wind_drag")[0],
            warp: f("p.warp_scale")[0],
            weft: f("p.weft_scale")[0],
            wind_lift: f("p.wind_lift")[0],
            edge_contact: u("p.ee_enabled")[0] != 0,
            capsules: vec![],
        };
        let dt = f64::from(config.frame_dt);
        // The pack is an external test oracle only. Actual simulation accepts
        // raw vertices, faces/tets, and pin booleans via typed constructors.
        let mut sim = if id == "jelly_tet" {
            let t = u("m.tets");
            NativeSimulation::from_tets(
                d.clone(),
                q.clone(),
                &source,
                t.as_chunks::<4>().0,
                &pinned,
                TetOptions::default(),
                config,
            )
            .unwrap()
        } else {
            let faces = u("m.faces")
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| [p[0], p[1], p[2]])
                .collect::<Vec<_>>();
            NativeSimulation::from_cloth(
                d.clone(),
                q.clone(),
                &source,
                &faces,
                &pinned,
                ClothOptions::default(),
                config,
            )
            .unwrap()
        };
        let initial = read(&d, &q, sim.positions());
        assert_eq!(sim.frame(), 0);
        // Validate first, before changing any frame state.
        assert!(matches!(
            sim.advance(Some(&[[0.; 4]]), None),
            Err(SimulationError::FrameInput)
        ));
        assert_eq!(sim.frame(), 0);
        assert_eq!(read(&d, &q, sim.positions()), initial);
        let pin_velocity = p.record("t.pin_vel").ok().map(|r| r.f32s().unwrap());
        let frames = u("t.frames")[0];
        let checkpoints = u("t.checkpoints");
        let gold = g.record("traj.pos").unwrap().f32s().unwrap();
        let mut snapshots = Vec::new();
        let run = |sim: &mut NativeSimulation, snapshots: &mut Vec<Vec<u32>>, replay: bool| {
            let mut k = 0;
            for frame in 1..=frames {
                let targets = pin_velocity.as_ref().map(|v| {
                    source
                        .iter()
                        .zip(&pinned)
                        .map(|(r, &p)| {
                            if p {
                                [
                                    (f64::from(r[0]) + f64::from(v[0]) * f64::from(frame) * dt)
                                        as f32,
                                    (f64::from(r[1]) + f64::from(v[1]) * f64::from(frame) * dt)
                                        as f32,
                                    (f64::from(r[2]) + f64::from(v[2]) * f64::from(frame) * dt)
                                        as f32,
                                    1.,
                                ]
                            } else {
                                [0.; 4]
                            }
                        })
                        .collect::<Vec<_>>()
                });
                sim.advance(targets.as_deref(), None).unwrap();
                assert_eq!(sim.frame(), frame);
                if checkpoints.contains(&frame) {
                    let got = read(&d, &q, sim.positions());
                    if replay {
                        assert_eq!(
                            got, snapshots[k],
                            "{id} frame {frame} must repeat bit-exactly"
                        );
                    } else {
                        let rows = got.as_chunks::<4>().0;
                        assert!(rows
                            .iter()
                            .flatten()
                            .map(|&b| f32::from_bits(b))
                            .all(|v| v.is_finite()));
                        assert!(rows
                            .iter()
                            .zip(&sim.mesh().positions)
                            .all(|(a, b)| a[3] == b[3].to_bits()));
                        if frame == 1 {
                            let mut max = 0f64;
                            for (i, p) in rows.iter().enumerate() {
                                max = max.max(
                                    (0..3)
                                        .map(|k| {
                                            (f64::from(f32::from_bits(p[k]))
                                                - f64::from(gold[i * 3 + k]))
                                            .powi(2)
                                        })
                                        .sum::<f64>()
                                        .sqrt()
                                        * 1000.,
                                );
                            }
                            let limit = if id == "jelly_tet" { 0.05 } else { 0.5 };
                            println!(
                                "{id} typed first frame {max:.6} mm vs hardware limit {limit} mm"
                            );
                            assert!(max <= limit);
                        }
                        if let Some(t) = &targets {
                            for (i, &pin) in pinned.iter().enumerate() {
                                if pin {
                                    for j in 0..3 {
                                        assert!(
                                            (f32::from_bits(rows[i][j]) - t[i][j]).abs() <= 1e-6
                                        );
                                    }
                                }
                            }
                        }
                        assert!(rows.iter().all(|p| f32::from_bits(p[1]) >= -0.002));
                        snapshots.push(got);
                    }
                    k += 1;
                }
            }
        };
        run(&mut sim, &mut snapshots, false);
        sim.reset().unwrap();
        assert_eq!(sim.frame(), 0);
        assert_eq!(read(&d, &q, sim.positions()), initial);
        run(&mut sim, &mut snapshots, true);
        println!("{id}: typed construction, {frames} frames, {} checkpoints deterministic reset/replay, mass and pin constraints",checkpoints.len());
    }
}
