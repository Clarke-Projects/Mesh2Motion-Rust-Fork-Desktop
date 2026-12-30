//! Independent byte-level interleaved GLB morph and skin oracle. Actual legacy
//! Three math was rerun for qualification; no production scene reader called.
use m2m_wire_reference::raw_glb_reference::{array, index, Glb};
use m2m_wire_reference::reference_math::{js_num, js_vector, matmul};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const SOURCE: &str = "mesh2motion-app/static/test-files/human-interleaved-buffer-mesh.glb";
const FIXTURE: &str = "crates/m2m-glb-scene/tests/fixtures/wolf3d-morph-oracle.json";
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect()
}
fn vecn<const N: usize>(v: &Value) -> io::Result<[f64; N]> {
    let row = array(v)?;
    if row.len() != N {
        return Err(bad("Transform arity"));
    }
    let mut out = [0.; N];
    for (n, v) in out.iter_mut().zip(row) {
        *n = v
            .as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| bad("Invalid transform"))?;
    }
    Ok(out)
}
fn fallback<const N: usize>(v: &Value, default: [f64; N]) -> io::Result<[f64; N]> {
    if v.is_null() {
        Ok(default)
    } else {
        vecn(v)
    }
}
fn compose([px, py, pz]: [f64; 3], [x, y, z, w]: [f64; 4], [sx, sy, sz]: [f64; 3]) -> [f64; 16] {
    let (x2, y2, z2) = (x + x, y + y, z + z);
    let (xx, xy, xz, yy, yz, zz, wx, wy, wz) = (
        x * x2,
        x * y2,
        x * z2,
        y * y2,
        y * z2,
        z * z2,
        w * x2,
        w * y2,
        w * z2,
    );
    [
        (1. - (yy + zz)) * sx,
        (xy + wz) * sx,
        (xz - wy) * sx,
        0.,
        (xy - wz) * sy,
        (1. - (xx + zz)) * sy,
        (yz + wx) * sy,
        0.,
        (xz + wy) * sz,
        (yz - wx) * sz,
        (1. - (xx + yy)) * sz,
        0.,
        px,
        py,
        pz,
        1.,
    ]
}
fn apply([x, y, z]: [f64; 3], m: [f64; 16]) -> [f64; 3] {
    let w = 1. / (m[3] * x + m[7] * y + m[11] * z + m[15]);
    std::array::from_fn(|i| (m[i] * x + m[i + 4] * y + m[i + 8] * z + m[i + 12]) * w)
}
fn local(v: &Value) -> io::Result<[f64; 16]> {
    if !v["matrix"].is_null() {
        vecn(&v["matrix"])
    } else {
        Ok(compose(
            fallback(&v["translation"], [0.; 3])?,
            fallback(&v["rotation"], [0., 0., 0., 1.])?,
            fallback(&v["scale"], [1.; 3])?,
        ))
    }
}
fn worlds(
    locals: &[[f64; 16]],
    parents: &[Option<usize>],
    rotate: Option<usize>,
) -> io::Result<Vec<[f64; 16]>> {
    let (sin, cos) = 0.4f64.sin_cos();
    let rotation = [
        cos, sin, 0., 0., -sin, cos, 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    // Independently walk each ancestry chain and evaluate from root down.
    (0..locals.len())
        .map(|i| {
            let mut chain = Vec::new();
            let mut at = Some(i);
            while let Some(k) = at {
                if k >= locals.len() || chain.contains(&k) {
                    return Err(bad("Invalid parent topology"));
                }
                chain.push(k);
                at = parents[k]
            }
            let mut result = None;
            for k in chain.into_iter().rev() {
                let l = if rotate == Some(k) {
                    matmul(locals[k], rotation)
                } else {
                    locals[k]
                };
                result = Some(result.map_or(l, |v| matmul(v, l)));
            }
            result.ok_or_else(|| bad("Empty ancestry"))
        })
        .collect()
}
fn skin(
    g: &Glb<'_>,
    world: &[[f64; 16]],
    skin: &Value,
    point: [f64; 3],
    joints: [f64; 4],
    weights: [f64; 4],
) -> io::Result<[f64; 3]> {
    let mut out = [0.; 3];
    for (j, w) in joints.into_iter().zip(weights) {
        if w == 0. {
            continue;
        }
        if j < 0. || j.fract() != 0. {
            return Err(bad("Joint index"));
        }
        let j = j as usize;
        let joint = index(skin["joints"].get(j).ok_or_else(|| bad("Missing joint"))?)?;
        let p = apply(
            apply(point, g.row::<16>(index(&skin["inverseBindMatrices"])?, j)?),
            *world
                .get(joint)
                .ok_or_else(|| bad("Missing world matrix"))?,
        );
        for i in 0..3 {
            out[i] += p[i] * w;
        }
    }
    Ok(out)
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let output = args.next();
    if args.next().is_some() {
        return Err(bad(
            "Usage: wolf3d-morph-reference [repo] [fresh output JSON]",
        ));
    }
    let source = fs::read(repo.join("native-assets/test-files/human-interleaved-buffer-mesh.glb"))?;
    let g = Glb::parse(&source)?;
    let nodes = array(&g.root["nodes"])?;
    let locals = nodes.iter().map(local).collect::<io::Result<Vec<_>>>()?;
    let mut parents = vec![None; nodes.len()];
    for (i, n) in nodes.iter().enumerate() {
        if let Some(children) = n["children"].as_array() {
            for c in children {
                let j = index(c)?;
                let p = parents.get_mut(j).ok_or_else(|| bad("Child index"))?;
                if p.replace(i).is_some() {
                    return Err(bad("Duplicate parent"));
                }
            }
        }
    }
    let rest = worlds(&locals, &parents, None)?;
    let mut samples = Vec::new();
    for (mesh_i, mesh) in array(&g.root["meshes"])?.iter().enumerate() {
        if mesh["weights"].is_null() {
            continue;
        }
        let node = nodes
            .iter()
            .position(|n| n["mesh"].as_u64() == Some(mesh_i as u64))
            .ok_or_else(|| bad("Mesh node absent"))?;
        let sk = g.root["skins"]
            .get(index(&nodes[node]["skin"])?)
            .ok_or_else(|| bad("Skin absent"))?;
        let prim = &mesh["primitives"][0];
        let targets = array(&prim["targets"])?;
        for (slot, target) in targets.iter().enumerate() {
            let a = index(&target["POSITION"])?;
            let count = g.count(a)?;
            let mut best = None;
            for point in 0..count {
                let d = g.row::<3>(a, point)?;
                let norm = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
                if best.is_none_or(|(_, max)| norm > max) {
                    best = Some((point, norm));
                }
            }
            let (point, max) = best.ok_or_else(|| bad("Empty morph target"))?;
            let weights = if slot == 0 { [0.65, -0.2] } else { [0.2, 0.8] };
            if targets.len() != weights.len() {
                return Err(bad("Unexpected morph target count"));
            }
            let base = g.row::<3>(index(&prim["attributes"]["POSITION"])?, point)?;
            let mut morphed = base;
            for (w, t) in weights.into_iter().zip(targets) {
                let d = g.row::<3>(index(&t["POSITION"])?, point)?;
                for i in 0..3 {
                    morphed[i] += d[i] * w
                }
            }
            let joints = g.row::<4>(index(&prim["attributes"]["JOINTS_0"])?, point)?;
            let influence = g.row::<4>(index(&prim["attributes"]["WEIGHTS_0"])?, point)?;
            let primary =
                influence
                    .iter()
                    .enumerate()
                    .fold(0, |i, (j, v)| if *v > influence[i] { j } else { i });
            let rotate = index(&sk["joints"][joints[primary] as usize])?;
            let posed = worlds(&locals, &parents, Some(rotate))?;
            samples.push(json!({"mesh":mesh_i,"node":node,"slot":slot,"name":mesh["extras"]["targetNames"][slot],"point":point,"weights":[js_num(weights[0])?,js_num(weights[1])?],"rotateNode":rotate,"hasNonzeroDelta":max>0.,"base":js_vector(base)?,"morphed":js_vector(morphed)?,"world":js_vector(skin(&g,&rest,sk,morphed,joints,influence)?)?,"posed":js_vector(skin(&g,&posed,sk,morphed,joints,influence)?)?}));
        }
    }
    if samples.len() != 8 {
        return Err(bad("Unexpected real morph sample count"));
    }
    let candidate = json!({"source":SOURCE,"sourceSha256":sha(&source),"poseRotationZRadians":0.4,"samples":samples});
    let result = serde_json::to_string_pretty(&candidate).map_err(io::Error::other)? + "\n";
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    if result != frozen {
        let expected: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
        for (i, (a, b)) in array(&candidate["samples"])?
            .iter()
            .zip(array(&expected["samples"])?)
            .enumerate()
        {
            if a != b {
                return Err(bad(format!(
                    "Wolf3D sample {i} differs: Rust {a}, original {b}"
                )));
            }
        }
        return Err(bad("Wolf3D JSON bytes differ"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!("8 real Wolf3D morph/skin samples exact: {}", sha(&source));
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hierarchy_and_invalid_glb() {
        let m = compose([2., 3., 4.], [0., 0., 0., 1.], [1.; 3]);
        assert_eq!(apply([1., 2., 3.], m), [3., 5., 7.]);
        assert!(Glb::parse(b"glTF").is_err());
        assert!(worlds(&[m], &[Some(0)], None).is_err());
    }
}
