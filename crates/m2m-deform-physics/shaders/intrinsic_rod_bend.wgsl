// Mesh2Motion independently derived isotropic intrinsic turn-angle energy.
// Separate from pinned tinyNeDO shaders; accumulator ABI is compatible with
// tinyNeDO signed 32.32 additive scatter / vertex flag / single grad_resolve.
struct Params {
    count: u32,
    minimum_segment: f32,
    minimum_sine: f32,
    pad: u32,
}
@group(0) @binding(0) var<uniform> p: Params;
@group(0) @binding(1) var<storage, read> nodes: array<vec4<u32>>;
@group(0) @binding(2) var<storage, read> stiffness: array<f32>;
@group(0) @binding(3) var<storage, read> rest: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> candidate: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> acc: array<atomic<u32>>;

const LIMIT: f32 = 16777216.0;
fn finite(x: f32) -> bool { return abs(x) <= 3.402823e38; }
fn fail(ids: vec3<u32>) {
    atomicOr(&acc[ids.x*8u+3u], 1u);
    atomicOr(&acc[ids.y*8u+3u], 1u);
    atomicOr(&acc[ids.z*8u+3u], 1u);
}
// Integer encoding and carry follow the pinned accumulator ABI, not a
// separate numerical accumulator. Each contribution is prechecked below.
fn add(word: u32, c: f32) {
    if (c == 0.0) { return; }
    let m = abs(c);
    let hm = floor(m);
    var lo = u32(round((m-hm)*4294967296.0));
    var hi = u32(hm);
    if (c < 0.0) {
        hi = ~hi + select(0u, 1u, lo == 0u);
        lo = 0u-lo;
    }
    let old = atomicAdd(&acc[word], lo);
    let dh = hi + select(0u, 1u, old > ~lo);
    if (dh != 0u) { atomicAdd(&acc[word+4u], dh); }
}
fn scatter(i: u32, g: vec3<f32>) {
    add(i*8u, g.x);
    add(i*8u+1u, g.y);
    add(i*8u+2u, g.z);
}

struct Turn {
    u: vec3<f32>,
    v: vec3<f32>,
    uv: vec3<f32>,
    l0: f32,
    l1: f32,
    sine: f32,
    cosine: f32,
    theta: f32,
    valid: bool,
}
fn turn(x0: vec3<f32>, x1: vec3<f32>, x2: vec3<f32>) -> Turn {
    let a = x1-x0;
    let b = x2-x1;
    let l0 = length(a);
    let l1 = length(b);
    var t: Turn;
    t.valid = false;
    if (!finite(l0) || !finite(l1) || !(l0 > p.minimum_segment) || !(l1 > p.minimum_segment)) {
        return t;
    }
    t.l0 = l0; t.l1 = l1;
    t.u = a/l0; t.v = b/l1;
    t.uv = cross(t.u,t.v);
    t.sine = length(t.uv);
    t.cosine = dot(t.u,t.v);
    t.theta = atan2(t.sine,t.cosine);
    t.valid = finite(t.sine) && finite(t.cosine) && finite(t.theta);
    return t;
}
@compute @workgroup_size(64)
fn intrinsic_bend(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= p.count) { return; }
    let ids = nodes[gid.x].xyz;
    let r = turn(rest[ids.x].xyz,rest[ids.y].xyz,rest[ids.z].xyz);
    let t = turn(candidate[ids.x].xyz,candidate[ids.y].xyz,candidate[ids.z].xyz);
    let k = stiffness[gid.x];
    // A nonstraight natural rest cannot select a binormal near a straight
    // or folded current shape. No artificial bend plane or zero stiffness.
    if (!r.valid || !t.valid || !(k > 0.0) || !finite(k)
       || (r.sine < p.minimum_sine && !(r.sine == 0.0 && r.cosine > 0.0))
       || (t.sine < p.minimum_sine && !(r.theta == 0.0 && t.cosine > 0.0))) {
        fail(ids); return;
    }
    let delta = t.theta-r.theta;
    // Identical FP32 reviewed rest coordinates take exact zero load. Both
    // angles evaluated by the same device expression, not a mixed-precision
    // uploaded scalar rest angle that could create a spurious residual.
    if (delta == 0.0) { return; }
    var ga: vec3<f32>;
    var gb: vec3<f32>;
    if (r.theta == 0.0 && t.cosine > 0.0 && t.sine < p.minimum_sine) {
        var ratio = 1.0;
        if (t.sine != 0.0) { ratio = t.theta/t.sine; }
        ga = (-k*ratio/t.l0)*cross(t.uv,t.u);
        gb = ( k*ratio/t.l1)*cross(t.uv,t.v);
    } else {
        let n = t.uv/t.sine;
        ga = (-k*delta/t.l0)*cross(n,t.u);
        gb = ( k*delta/t.l1)*cross(n,t.v);
    }
    let g0 = -ga;
    let g1 = ga-gb;
    let g2 = gb;
    // All coordinates admitted before any writing: nonfinite and per-term
    // fixed-point overflow (including NaN comparison) poison all three rows.
    if (!(all(abs(g0)<vec3<f32>(LIMIT)) && all(abs(g1)<vec3<f32>(LIMIT)) && all(abs(g2)<vec3<f32>(LIMIT)))) {
        fail(ids); return;
    }
    scatter(ids.x,g0); scatter(ids.y,g1); scatter(ids.z,g2);
}
