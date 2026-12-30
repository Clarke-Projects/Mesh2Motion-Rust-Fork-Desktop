#!/usr/bin/env python3
"""Convert the frozen row223 StepWeightPainting JSON oracle into a flat,
manually-parseable TSV for the m2m-skin-core parity test (which avoids
serde_json per crate convention: include_str + split + f64::from_bits).

f64 values are encoded as 16-hex-digit IEEE754 bit patterns (little-endian
u64), matching tests/head_weight_corrector.rs. Special JSON markers used by
the capture ('NaN', '-0') are decoded to their exact f64 bit patterns.

Output columns (pipe-delimited, one case per line), tagged by kernel:
  VW|label|si_csv|sw_hex_csv|vertex_index|bone_index|out_hex
  BNAI|label|pos_hex_csv|si_csv|sw_hex_csv|a|b|c|point_hex_csv|sel_csv|out
  RAMP|label|weights_hex_csv|out_hex_csv        (out = 4 hex per weight: r,g,b,a)
Null bone-name outputs encode as the literal NULL.
"""
import json, struct, math, os

BASE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(BASE, "step_weight_paint_oracle_frozen.json")
OUT = os.path.join(BASE, "step_weight_paint_oracle_flat.tsv")

def f64_hex(v):
    """JSON value (number | 'NaN' | '-0' | null) -> 16-hex IEEE754 bits.
    `null` in a numeric-array context is JSON.stringify(NaN) (the capture's
    only non-finite value here; no Infinity cases), so it decodes to NaN."""
    if v is None:
        f = float("nan")
    elif isinstance(v, str):
        if v == "NaN":
            f = float("nan")
        elif v == "-0":
            f = -0.0
        else:
            f = float(v)
    else:
        f = float(v)
    bits = struct.unpack("<Q", struct.pack("<d", f))[0]
    return format(bits, "016x")

def int_csv(xs):
    return ",".join(str(int(x)) for x in xs)

def hex_csv(xs):
    return ",".join(f64_hex(x) for x in xs)

o = json.load(open(SRC))
lines = ["# row223 StepWeightPainting kernel oracle (flat, hex f64). source: step_weight_paint_oracle_frozen.json"]

for c in o["vertex_weight"]:
    lines.append("VW|{l}|{si}|{sw}|{v}|{b}|{out}".format(
        l=c["label"], si=int_csv(c["skin_indices"]), sw=hex_csv(c["skin_weights"]),
        v=int(c["vertex_index"]), b=int(c["bone_index"]), out=f64_hex(c["output"])))

for c in o["bone_name_at_intersection"]:
    if "positions" in c:
        pos, si, sw = hex_csv(c["positions"]), int_csv(c["skin_indices"]), hex_csv(c["skin_weights"])
        a, b, cc = int(c["face"]["a"]), int(c["face"]["b"]), int(c["face"]["c"])
        point = hex_csv(c["point"])
        sel = ",".join(c["selectable"])
    else:
        pos, si, sw, a, b, cc, point, sel = "", "", "", "", "", "", "", ""
    out = c["output"]
    out_s = "NULL" if (out is None or out == "null") else str(out)
    lines.append("BNAI|{l}|{pos}|{si}|{sw}|{a}|{b}|{c}|{pt}|{sel}|{out}".format(
        l=c["label"], pos=pos, si=si, sw=sw, a=a, b=b, c=cc, pt=point, sel=sel, out=out_s))

w = o["write_weight_color"][0]
weights = hex_csv(w["weights"])
outs = []
for c in w["output"]:
    outs += [f64_hex(c["r"]), f64_hex(c["g"]), f64_hex(c["b"]), f64_hex(c["a"])]
lines.append("RAMP|{l}|{wt}|{out}".format(l=w["label"], wt=weights, out=",".join(outs)))

open(OUT, "w").write("\n".join(lines) + "\n")
print("wrote", OUT)
print("lines:", len(lines) - 1, "(VW", len(o["vertex_weight"]),
      "+ BNAI", len(o["bone_name_at_intersection"]), "+ RAMP 1)")
# spot-check: NaN bits + -0 bits + 0.9 + the 0.6000000000000001 accumulation
print("NaN hex:", f64_hex("NaN"), "| -0 hex:", f64_hex("-0"), "| 0.9 hex:", f64_hex(0.9))
print("0.4+0.2 hex:", f64_hex(0.4 + 0.2), "(should equal VW mirror-side output)")
