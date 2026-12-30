#!/usr/bin/env python3
"""Converter losslessness cross-check (independent of Rust).

Decodes every f64 in step_weight_paint_oracle_flat.tsv back to bits and
compares against step_weight_paint_oracle_frozen.json field-by-field. Proves
the JSON->TSV converter flipped NOTHING except the two documented, empirically
proven-harmless transforms:
  * JSON serializes -0 as 0  (and Math.max(0,-0)=+0 in TS, so behaviour identical)
  * JSON serializes NaN as null in raw (un-enc'd) numeric arrays
Any OTHER bit mismatch is a real defect and fails loudly.
"""
import json, struct, math, os, sys

BASE = os.path.dirname(os.path.abspath(__file__))
J = json.load(open(os.path.join(BASE, "step_weight_paint_oracle_frozen.json")))
TSV = [l for l in open(os.path.join(BASE, "step_weight_paint_oracle_flat.tsv")).read().splitlines()
       if l and not l.startswith("#")]

def bits(x):
    return struct.unpack("<Q", struct.pack("<d", float(x)))[0]

def f64_eq(a, b):
    """bit-exact, NaN==NaN (payload-insensitive), -0 vs +0 distinguished."""
    if isinstance(a, float) and math.isnan(a):
        return isinstance(b, float) and math.isnan(b)
    if isinstance(b, float) and math.isnan(b):
        return False
    return bits(a) == bits(b)

def json_f64(v):
    """JSON value -> float, applying the converter's documented normalizations."""
    if v is None:          return float("nan")   # raw-array NaN serializes to null
    if isinstance(v, str):
        if v == "NaN":     return float("nan")
        if v == "-0":      return -0.0
        return float(v)
    return float(v)

def tsv_hex(h):
    return struct.unpack("<d", struct.pack("<Q", int(h, 16)))[0]

errors = []
def check(cond, msg):
    if not cond:
        errors.append(msg)

tsv_by_tag = {}
for l in TSV:
    f = l.split("|")
    tsv_by_tag.setdefault(f[0], []).append(f)

# ---- VW ----
vw_json = J["vertex_weight"]; vw_tsv = tsv_by_tag.get("VW", [])
check(len(vw_json) == len(vw_tsv), f"VW count {len(vw_json)} vs {len(vw_tsv)}")
for c, f in zip(vw_json, vw_tsv):
    lbl = c["label"]
    check(f[1] == lbl, f"VW[{lbl}] label")
    check([int(x) for x in f[2].split(",")] == [int(x) for x in c["skin_indices"]], f"VW[{lbl}] skin_indices")
    sw_t = [tsv_hex(h) for h in f[3].split(",")]
    sw_j = [json_f64(x) for x in c["skin_weights"]]
    for i, (a, b) in enumerate(zip(sw_t, sw_j)):
        check(f64_eq(a, b), f"VW[{lbl}] sw[{i}] {a!r} vs {b!r}")
    check(int(f[4]) == int(c["vertex_index"]), f"VW[{lbl}] vertex_index")
    check(int(f[5]) == int(c["bone_index"]), f"VW[{lbl}] bone_index")
    check(f64_eq(tsv_hex(f[6]), json_f64(c["output"])), f"VW[{lbl}] output")

# ---- BNAI ----
bn_json = J["bone_name_at_intersection"]; bn_tsv = tsv_by_tag.get("BNAI", [])
check(len(bn_json) == len(bn_tsv), f"BNAI count {len(bn_json)} vs {len(bn_tsv)}")
for c, f in zip(bn_json, bn_tsv):
    lbl = c["label"]
    check(f[1] == lbl, f"BNAI[{lbl}] label")
    if "positions" in c:
        pos_t = [tsv_hex(h) for h in f[2].split(",")]
        pos_j = [float(x) for x in c["positions"]]
        check(len(pos_t) == len(pos_j) and all(f64_eq(a, b) for a, b in zip(pos_t, pos_j)), f"BNAI[{lbl}] positions")
        check([int(x) for x in f[3].split(",")] == [int(x) for x in c["skin_indices"]], f"BNAI[{lbl}] skin_indices")
        sw_t = [tsv_hex(h) for h in f[4].split(",")]
        sw_j = [json_f64(x) for x in c["skin_weights"]]
        check(len(sw_t) == len(sw_j) and all(f64_eq(a, b) for a, b in zip(sw_t, sw_j)), f"BNAI[{lbl}] skin_weights")
        check((int(f[5]), int(f[6]), int(f[7])) == (c["face"]["a"], c["face"]["b"], c["face"]["c"]), f"BNAI[{lbl}] face")
        pt_t = [tsv_hex(h) for h in f[8].split(",")]
        pt_j = [float(x) for x in c["point"]]
        check(all(f64_eq(a, b) for a, b in zip(pt_t, pt_j)), f"BNAI[{lbl}] point")
        check(f[9].split(",") == c["selectable"], f"BNAI[{lbl}] selectable")
    out_j = c["output"]
    out_expected = "NULL" if (out_j is None or out_j == "null") else out_j
    check(f[10] == out_expected, f"BNAI[{lbl}] output {f[10]!r} vs {out_expected!r}")

# ---- RAMP ----
w = J["write_weight_color"][0]; rt = tsv_by_tag.get("RAMP", [])
check(len(rt) == 1, "RAMP row count")
f = rt[0]
wt_t = [tsv_hex(h) for h in f[2].split(",")]
wt_j = [json_f64(x) for x in w["weights"]]
check(len(wt_t) == len(wt_j) and all(f64_eq(a, b) for a, b in zip(wt_t, wt_j)), "RAMP weights")
out_t = [tsv_hex(h) for h in f[3].split(",")]
out_j = []
for c in w["output"]:
    out_j += [json_f64(c["r"]), json_f64(c["g"]), json_f64(c["b"]), json_f64(c["a"])]
check(len(out_t) == len(out_j), f"RAMP output width {len(out_t)} vs {len(out_j)}")
for i, (a, b) in enumerate(zip(out_t, out_j)):
    check(f64_eq(a, b), f"RAMP out[{i}] {a!r} vs {b!r}")

print(f"cross-checked VW={len(vw_json)} BNAI={len(bn_json)} RAMP=1 case(s)")
if errors:
    print(f"FAIL: {len(errors)} mismatch(es):")
    for e in errors[:20]:
        print("  -", e)
    sys.exit(1)
print("PASS: converter is bit-lossless vs the frozen JSON (only -0->0 / null->NaN, both proven inert)")
