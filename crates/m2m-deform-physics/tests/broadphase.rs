use m2m_deform_physics::{
    broadphase::{validate, Broadphase, BroadphaseError, Mesh, Options},
    broadphase_support::{STATE_BROADPHASES, STATE_MAX_TOTAL, STATE_OVERFLOWS},
    conformance::Pack,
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
fn adj(m: &Mesh<'_>, a: u32, b: u32, exclude: bool) -> bool {
    a == b
        || (exclude
            && m.neighbors[m.rows[a as usize] as usize..m.rows[a as usize + 1] as usize]
                .contains(&b))
}
fn bounds(p: &[[f32; 4]], ids: &[u32]) -> ([f32; 3], [f32; 3]) {
    (
        std::array::from_fn(|k| {
            ids.iter()
                .map(|&i| p[i as usize][k])
                .fold(f32::INFINITY, f32::min)
        }),
        std::array::from_fn(|k| {
            ids.iter()
                .map(|&i| p[i as usize][k])
                .fold(f32::NEG_INFINITY, f32::max)
        }),
    )
}
// Independent brute-force AABB distance oracle, no hash grid or shader reads.
fn near(a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3]), r: f32) -> bool {
    (0..3)
        .map(|k| {
            let gap = (a.0[k] - b.1[k]).max(b.0[k] - a.1[k]).max(0.);
            gap * gap
        })
        .sum::<f32>()
        <= r * r
}
fn oracle(m: &Mesh<'_>, p: &[[f32; 4]], opt: Options) -> (Vec<[u32; 2]>, Vec<[u32; 2]>) {
    let face_boxes = m
        .faces
        .iter()
        .map(|f| bounds(p, &f[..3]))
        .collect::<Vec<_>>();
    let edge_boxes = m.edges.iter().map(|e| bounds(p, e)).collect::<Vec<_>>();
    let mut vt = Vec::new();
    let mut ee = Vec::new();
    for vi in 0..p.len() {
        let v = vi as u32;
        let bb = bounds(p, &[v]);
        for (fi, f) in m.faces.iter().enumerate() {
            if f[3] == 0
                && !f[..3].iter().any(|&b| adj(m, v, b, opt.exclude_one_ring))
                && near(bb, face_boxes[fi], opt.radius)
            {
                vt.push([v, fi as u32]);
            }
        }
    }
    if opt.ee_capacity != 0 {
        for (i, e) in m.edges.iter().enumerate() {
            for (j, b) in m.edges.iter().enumerate().skip(i + 1) {
                if !e
                    .iter()
                    .any(|&a| b.iter().any(|&b| adj(m, a, b, opt.exclude_one_ring)))
                    && near(edge_boxes[i], edge_boxes[j], opt.radius)
                {
                    ee.push([i as u32, j as u32]);
                }
            }
        }
    }
    (vt, ee)
}
fn retained(pairs: &[[u32; 2]], cap: u32) -> (&[[u32; 2]], &[[u32; 2]]) {
    if pairs.len() <= cap as usize {
        return (pairs, &[]);
    }
    let mut keep = 0;
    for group in pairs.chunk_by(|a, b| a[0] == b[0]) {
        if keep + group.len() > cap as usize {
            break;
        }
        keep += group.len();
    }
    pairs.split_at(keep)
}
fn check_run(
    d: &wgpu::Device,
    q: &wgpu::Queue,
    b: &Broadphase,
    m: &Mesh<'_>,
    p: &[[f32; 4]],
    opt: Options,
    step: u32,
) {
    b.update_positions(q, p).unwrap();
    let mut enc = d.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
    b.encode(&mut enc);
    q.submit(Some(enc.finish()));
    let (vt, ee) = oracle(m, p, opt);
    let (kept_v, dropped_v) = retained(&vt, opt.vt_capacity);
    let (kept_e, dropped_e) = retained(&ee, opt.ee_capacity);
    let actual = read(d, q, b.counts());
    assert_eq!(&actual[..2], &[kept_v.len() as u32, kept_e.len() as u32]);
    let read_pairs = |buf: &wgpu::Buffer, n: usize| {
        let words = read(d, q, buf);
        let mut pairs = words[..2 * n].as_chunks::<2>().0.to_vec();
        pairs.sort_unstable();
        pairs
    };
    assert_eq!(read_pairs(b.vt_pairs(), kept_v.len()), kept_v);
    if let Some(buf) = b.ee_pairs() {
        assert_eq!(read_pairs(buf, kept_e.len()), kept_e);
    } else {
        assert!(ee.is_empty());
    }
    let mut blocked = vec![0u32; p.len()];
    for &[v, f] in dropped_v {
        blocked[v as usize] = 1;
        for &v in &m.faces[f as usize][..3] {
            blocked[v as usize] = 1;
        }
    }
    for &[a, b] in dropped_e {
        for &v in m.edges[a as usize].iter().chain(&m.edges[b as usize]) {
            blocked[v as usize] = 1;
        }
    }
    let snapshot = read(d, q, b.snapshot());
    for (i, row) in snapshot.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(
            &row[..3],
            &p[i][..3].iter().map(|x| x.to_bits()).collect::<Vec<_>>()
        );
        assert_eq!(row[3], blocked[i], "blocked vertex {i}");
    }
    let args = read(d, q, b.indirect());
    assert_eq!(
        args,
        [
            actual[0].div_ceil(64),
            1,
            1,
            0,
            actual[1].div_ceil(64),
            1,
            1,
            0
        ]
    );
    let off = (2 * b.inventory().buckets) as usize;
    let table = read(d, q, b.vt_table());
    assert_eq!(table[off + STATE_BROADPHASES], step);
    assert!(table[off + STATE_MAX_TOTAL] >= vt.len() as u32);
    if !dropped_v.is_empty() {
        assert!(table[off + STATE_OVERFLOWS] > 0);
    }
    if let Some(tab) = b.ee_table() {
        let table = read(d, q, tab);
        assert_eq!(table[off + STATE_BROADPHASES], step);
        assert!(table[off + STATE_MAX_TOTAL] >= ee.len() as u32);
        if !dropped_e.is_empty() {
            assert!(table[off + STATE_OVERFLOWS] > 0);
        }
    }
    println!(
        "full VT/EE {} / {}; retained {} / {}; blocked {}",
        vt.len(),
        ee.len(),
        actual[0],
        actual[1],
        blocked.iter().sum::<u32>()
    );
}
fn opts() -> Options {
    Options {
        radius: 0.1,
        exclude_one_ring: true,
        vt_capacity: 64,
        ee_capacity: 64,
    }
}
const REST: [[f32; 4]; 6] = [
    [0., 0., 0., 0.],
    [1., 0., 0., 0.],
    [0., 1., 0., 0.],
    [0., 0., 0.05, 0.],
    [1., 0., 0.05, 0.],
    [0., 1., 0.05, 0.],
];
const FACES: [[u32; 4]; 2] = [[0, 1, 2, 0], [3, 4, 5, 0]];
const EDGES: [[u32; 2]; 6] = [[0, 1], [0, 2], [1, 2], [3, 4], [3, 5], [4, 5]];
const ROWS: [u32; 7] = [0, 2, 4, 6, 8, 10, 12];
const NEIGHBORS: [u32; 12] = [1, 2, 0, 2, 0, 1, 4, 5, 3, 5, 3, 4];
fn mesh() -> Mesh<'static> {
    Mesh {
        rest: &REST,
        faces: &FACES,
        edges: &EDGES,
        rows: &ROWS,
        neighbors: &NEIGHBORS,
    }
}
#[test]
fn rejects_bad_graph_positions_and_capacity_before_dispatch() {
    assert_eq!(validate(&mesh(), opts()).unwrap().buckets, 1024);
    let bad = [[0, 1, 6, 0]];
    assert_eq!(
        validate(
            &Mesh {
                faces: &bad,
                ..mesh()
            },
            opts()
        ),
        Err(BroadphaseError::Topology)
    );
    assert_eq!(
        validate(
            &Mesh {
                rows: &[0, 1],
                ..mesh()
            },
            opts()
        ),
        Err(BroadphaseError::Topology)
    );
    assert_eq!(
        validate(
            &mesh(),
            Options {
                vt_capacity: 0,
                ..opts()
            }
        ),
        Err(BroadphaseError::Capacity)
    );
    assert_eq!(
        validate(
            &mesh(),
            Options {
                radius: f32::NAN,
                ..opts()
            }
        ),
        Err(BroadphaseError::Nonfinite)
    );
    let mut rest = REST;
    rest[0][0] = f32::INFINITY;
    assert_eq!(
        validate(
            &Mesh {
                rest: &rest,
                ..mesh()
            },
            opts()
        ),
        Err(BroadphaseError::Nonfinite)
    );
}
#[test]
#[ignore = "Explicit real device VT/EE candidate search qualification"]
fn native_search_matches_independent_aabbs_and_overflow_blocks_omissions() {
    let inst = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        ..Default::default()
    });
    let adapter = inst
        .enumerate_adapters(wgpu::Backends::VULKAN)
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::DiscreteGpu)
        .expect("real GPU");
    let (d, q) = block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("isolated native VT/EE"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::default(),
        },
        None,
    ))
    .unwrap();
    let m = mesh();
    let (v, e) = oracle(&m, &REST, opts());
    assert_eq!(v.len(), 6);
    assert_eq!(e.len(), 9);
    let b = Broadphase::new(&d, &q, &m, opts()).unwrap();
    check_run(&d, &q, &b, &m, &REST, opts(), 1);
    let mut moved = REST;
    for p in &mut moved[3..] {
        p[2] = 4.;
    }
    check_run(&d, &q, &b, &m, &moved, opts(), 2);
    check_run(&d, &q, &b, &m, &REST, opts(), 3);
    let tiny = Options {
        vt_capacity: 2,
        ee_capacity: 4,
        ..opts()
    };
    let b = Broadphase::new(&d, &q, &m, tiny).unwrap();
    for step in 1..=3 {
        check_run(&d, &q, &b, &m, &REST, tiny, step);
    }
    let off = (2 * b.inventory().buckets) as usize;
    assert_eq!(read(&d, &q, b.vt_table())[off + STATE_OVERFLOWS], 3);
    assert_eq!(
        read(&d, &q, b.ee_table().unwrap())[off + STATE_OVERFLOWS],
        3
    );
    let noee = Options {
        ee_capacity: 0,
        ..opts()
    };
    let b = Broadphase::new(&d, &q, &m, noee).unwrap();
    check_run(&d, &q, &b, &m, &REST, noee, 1);
    let bad = [[0.; 4]; 2];
    assert_eq!(
        b.update_positions(&q, &bad),
        Err(BroadphaseError::Inventory)
    );
    // Independently authored upstream cloth/tet fixtures: exact input data,
    // compared with exhaustive CPU AABB pairs rather than a second hash grid.
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_nedo/packs");
    for id in [
        "cloth_hang",
        "cloth_sphere",
        "jelly_tet",
        "cloth_capsule",
        "cloth_pin_drag",
        "cloth_two_layer",
    ] {
        let bytes = std::fs::read(root.join(format!("{id}.tnpk"))).unwrap();
        let p = Pack::decode(&bytes).unwrap();
        let f = |k| p.record(k).unwrap().f32s().unwrap();
        let u = |k| p.record(k).unwrap().u32s().unwrap();
        let rest = f("m.rest_pos");
        let posed = f("k.pos_perturbed");
        let faces = u("m.faces");
        let edges = u("m.edges");
        let rows = u("m.csr_row_ptr");
        let neighbors = u("m.csr_neighbors");
        let m = Mesh {
            rest: rest.as_chunks::<4>().0,
            faces: faces.as_chunks::<4>().0,
            edges: edges.as_chunks::<2>().0,
            rows: &rows,
            neighbors: &neighbors,
        };
        let opt = Options {
            radius: f("p.query_radius")[0],
            exclude_one_ring: f("m.rest_excl_r2")[0] > 0.,
            vt_capacity: 65536,
            ee_capacity: if m.edges.is_empty() { 0 } else { 65536 },
        };
        println!("{id}:");
        let b = Broadphase::new(&d, &q, &m, opt).unwrap();
        check_run(&d, &q, &b, &m, posed.as_chunks::<4>().0, opt, 1);
    }
}
