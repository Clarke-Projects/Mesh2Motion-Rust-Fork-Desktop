// Device representation of reviewed axial rest lengths.
// Exact expression from pinned rod_grad.wgsl stretch direction, evaluated
// once on immutable actual reviewed FP32 source; no new material constants.
@group(0) @binding(0) var<storage, read> rest: array<vec4<f32>>;
@group(0) @binding(1) var<storage, read> segments: array<vec2<u32>>;
@group(0) @binding(2) var<storage, read_write> lengths: array<vec4<f32>>;
@compute @workgroup_size(64)
fn intrinsic_rest_lengths(@builtin(global_invocation_id) gid: vec3<u32>) {
    if (gid.x >= arrayLength(&segments)) { return; }
    let seg = segments[gid.x];
    let x0 = rest[seg.x].xyz;
    let x1 = rest[seg.y].xyz;
    let e = x1 - x0;
    let len = length(e);
    lengths[gid.x] = vec4<f32>(len, 0.0, 0.0, 0.0);
}
