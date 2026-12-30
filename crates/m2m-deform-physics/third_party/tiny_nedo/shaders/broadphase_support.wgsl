// Extracted from tinyNeDO broadphase.js at 4add69b0a58375a8cace0a77036ca5d99e071dfa.
// Modified only by resolving named integer template constants; shader logic unchanged.
// Apache-2.0; see ../LICENSE and ../NOTICE.
struct ScanParams { n: u32, src: u32, dst: u32, _p: u32 };
@group(0) @binding(0) var<uniform> sp: ScanParams;
@group(0) @binding(1) var<storage, read_write> data: array<u32>;
@group(0) @binding(2) var<storage, read_write> block_sums: array<u32>;

var<workgroup> wsum: array<u32, 256>;

// Exclusive prefix sum of data[src, src + n) into data[dst, dst + n), in two passes: each
// block of 1024 entries (4 per thread), then each block's offset from the earlier blocks' sums.
@compute @workgroup_size(256)
fn scan_blocks(@builtin(workgroup_id) wid: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    let base = wid.x * 1024u + li * 4u;
    var v = vec4<u32>(0u);
    for (var k: u32 = 0u; k < 4u; k++) {
        if (base + k < sp.n) { v[k] = data[sp.src + base + k]; }
    }
    let t = v.x + v.y + v.z + v.w;
    wsum[li] = t;
    workgroupBarrier();
    for (var o: u32 = 1u; o < 256u; o = o << 1u) {
        var x = 0u;
        if (li >= o) { x = wsum[li - o]; }
        workgroupBarrier();
        wsum[li] += x;
        workgroupBarrier();
    }
    var run = wsum[li] - t;
    for (var k: u32 = 0u; k < 4u; k++) {
        if (base + k < sp.n) { data[sp.dst + base + k] = run; }
        run += v[k];
    }
    if (li == 255u) { block_sums[wid.x] = wsum[255]; }
}

@compute @workgroup_size(256)
fn scan_add(@builtin(workgroup_id) wid: vec3<u32>, @builtin(local_invocation_index) li: u32) {
    var acc = 0u;
    for (var j = li; j < wid.x; j += 256u) { acc += block_sums[j]; }
    wsum[li] = acc;
    workgroupBarrier();
    for (var o: u32 = 128u; o > 0u; o = o >> 1u) {
        if (li < o) { wsum[li] += wsum[li + o]; }
        workgroupBarrier();
    }
    let off = wsum[0];
    let base = wid.x * 1024u + li * 4u;
    for (var k: u32 = 0u; k < 4u; k++) {
        if (base + k < sp.n) { data[sp.dst + base + k] += off; }
    }
}

// has_ee: 0 until the EE structures exist (ee_table is then a placeholder that is never read).
struct CheckParams { vt_cap: u32, ee_cap: u32, num_verts: u32, num_edges: u32, state: u32, has_ee: u32, _p1: u32, _p2: u32 };
@group(0) @binding(3) var<uniform> cp: CheckParams;
@group(0) @binding(4) var<storage, read_write> pair_counts: array<u32>;
@group(0) @binding(5) var<storage, read_write> vt_table: array<u32>;
@group(0) @binding(6) var<storage, read_write> ee_table: array<u32>;
// bp_check: the rebuild's dispatches (VT scan, scan add, rebuild; then EE). build_indirect:
// the VT (offset 0) and EE (offset 16) pair dispatches.
@group(0) @binding(7) var<storage, read_write> args: array<u32>;

fn set_args(i: u32, x: u32) {
    args[4u * i] = x;
    args[4u * i + 1u] = 1u;
    args[4u * i + 2u] = 1u;
    args[4u * i + 3u] = 0u;
}

// After both queries: statistics, and the rebuild's dispatch sizes (0 unless the pairs overflowed).
@compute @workgroup_size(1)
fn bp_check() {
    let s = cp.state;
    if (vt_table[s + 3u] != 0u) {
        vt_table[s + 3u] = 0u;
        vt_table[s + 4u] = max(vt_table[s + 4u], pair_counts[0]);
        vt_table[s + 6u] += 1u;
        vt_table[s + 7u] = max(vt_table[s + 7u], vt_table[s + 0u]);
        if (vt_table[s + 0u] > vt_table[s + 2u]) { vt_table[s + 8u] += 1u; }
    }
    if (cp.has_ee != 0u && ee_table[s + 3u] != 0u) {
        ee_table[s + 3u] = 0u;
        ee_table[s + 4u] = max(ee_table[s + 4u], pair_counts[1]);
        ee_table[s + 6u] += 1u;
        ee_table[s + 7u] = max(ee_table[s + 7u], ee_table[s + 0u]);
        if (ee_table[s + 0u] > ee_table[s + 2u]) { ee_table[s + 8u] += 1u; }
    }
    var vb = 0u;
    var vq = 0u;
    if (pair_counts[0] > cp.vt_cap) {
        vt_table[s + 5u] += 1u;
        vt_table[s + 1u] = 0u;
        vb = (cp.num_verts + 1023u) / 1024u;
        vq = (cp.num_verts + 63u) / 64u;
    }
    set_args(0u, vb);
    set_args(1u, vb);
    set_args(2u, vq);
    var eb = 0u;
    var eq = 0u;
    if (cp.has_ee != 0u && pair_counts[1] > cp.ee_cap) {
        ee_table[s + 5u] += 1u;
        ee_table[s + 1u] = 0u;
        eb = (cp.num_edges + 1023u) / 1024u;
        eq = (cp.num_edges + 63u) / 64u;
    }
    set_args(3u, eb);
    set_args(4u, eb);
    set_args(5u, eq);
}

// The pair counts the contact and Planar-DAT passes see: the total, or after a rebuild the pairs it kept.
@compute @workgroup_size(1)
fn build_indirect() {
    let s = cp.state;
    var vt = pair_counts[0];
    if (vt > cp.vt_cap) { vt = vt_table[s + 1u]; }
    var ee = pair_counts[1];
    if (cp.has_ee == 0u) { ee = 0u; } else if (ee > cp.ee_cap) { ee = ee_table[s + 1u]; }
    pair_counts[0] = vt;
    pair_counts[1] = ee;
    set_args(0u, (vt + 63u) / 64u);
    set_args(1u, (ee + 63u) / 64u);
}
