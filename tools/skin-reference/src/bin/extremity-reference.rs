//! Independent source-observation reference: use measured world positions and
//! ordered children, not the native skin-core implementation.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/extremity-correction-oracle.json";
const SOURCES: [(&str, &str); 5] = [
    ("BoneTransformState", "interfaces/BoneTransformState"),
    ("IntersectionPointData", "interfaces/IntersectionPointData"),
    ("BoneClassifier", "solvers/BoneClassifier"),
    ("Utilities", "Utilities"),
    (
        "ExtremityWeightCorrector",
        "solvers/ExtremityWeightCorrector",
    ),
];
const KEYWORDS: [&str; 19] = [
    "hand", "foot", "feet", "toe", "ball", "thumb", "index", "middle", "ring", "pinky", "finger",
    "teeth", "eye", "tongue", "wing", "feather", "leaf", "ear", "horn",
];
#[derive(Deserialize)]
struct Bone {
    name: String,
    world_position: [String; 3],
    parent_joint: Option<usize>,
    bone_children: Vec<usize>,
    child_count: usize,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    bones: Vec<Bone>,
    positions: Vec<String>,
    joints: Vec<usize>,
    weights: Vec<String>,
}
#[derive(Clone, Copy)]
struct Axis {
    joint: usize,
    parent: usize,
    child: Option<usize>,
    head: [f64; 3],
    delta: [f64; 3],
    length: f64,
    direction: [f64; 3],
}
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
fn number(s: &str) -> io::Result<f64> {
    u64::from_str_radix(s, 16)
        .map(f64::from_bits)
        .map_err(io::Error::other)
}
fn bits(v: f64) -> String {
    format!(
        "{:016x}",
        if v.is_nan() {
            f64::NAN.to_bits()
        } else {
            v.to_bits()
        }
    )
}
fn vector(n: &[String; 3]) -> io::Result<[f64; 3]> {
    Ok([number(&n[0])?, number(&n[1])?, number(&n[2])?])
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn axes(c: &Case) -> io::Result<Vec<Axis>> {
    let world = c
        .bones
        .iter()
        .map(|b| vector(&b.world_position))
        .collect::<io::Result<Vec<_>>>()?;
    let mut result = Vec::new();
    for (joint, b) in c.bones.iter().enumerate() {
        let Some(parent) = b.parent_joint else {
            continue;
        };
        if !KEYWORDS.iter().any(|k| b.name.to_lowercase().contains(k)) {
            continue;
        }
        let child = b.bone_children.iter().copied().min_by_key(|&i| {
            let n = c.bones[i].name.to_lowercase();
            !(c.bones[i].child_count == 0 && (n.contains("leaf") || n.contains("tip")))
        });
        let delta = match child {
            Some(i) => sub(world[i], world[joint]),
            None => sub(world[joint], world[parent]),
        };
        let length = dot(delta, delta).sqrt();
        let inverse = 1.
            / if length == 0. || length.is_nan() {
                1.
            } else {
                length
            };
        result.push(Axis {
            joint,
            parent,
            child,
            head: world[joint],
            delta,
            length,
            direction: delta.map(|v| v * inverse),
        });
    }
    Ok(result)
}
fn projection(positions: &[f64], i: usize, axis: &Axis) -> ([f64; 3], f64) {
    let point = std::array::from_fn(|k| positions.get(3 * i + k).copied().unwrap_or(f64::NAN));
    let d = sub(point, axis.head);
    (d, dot(d, axis.direction))
}
fn admission(c: &Case, p: &[f64], w: &[f64], axes: &[Axis]) -> Option<&'static str> {
    if !p.len().is_multiple_of(3) {
        return Some("PositionShape");
    }
    if c.joints.len() != w.len() || !w.len().is_multiple_of(4) {
        return Some("SkinShape");
    }
    if p.len() / 3 != w.len() / 4 {
        return Some("RowCount");
    }
    if c.bones
        .iter()
        .flat_map(|b| b.world_position.iter())
        .any(|x| number(x).map_or(true, |v| !v.is_finite()))
    {
        return Some("NonFiniteBonePosition");
    }
    for a in axes {
        if a.delta.iter().any(|v| !v.is_finite())
            || !a.length.is_finite()
            || (a.length == 0. && a.delta.iter().any(|v| *v != 0.))
            || a.direction.iter().any(|v| !v.is_finite())
        {
            return Some("InvalidAxis");
        }
    }
    for i in 0..p.len() / 3 {
        if p[i * 3..i * 3 + 3].iter().any(|v| !v.is_finite()) {
            return Some("NonFinitePosition");
        }
        let mut sum = 0.;
        for k in 0..4 {
            let s = i * 4 + k;
            if c.joints[s] >= c.bones.len() {
                return Some("JointOutOfRange");
            }
            if !w[s].is_finite() {
                return Some("NonFiniteWeight");
            }
            if !(0. ..=1.).contains(&w[s]) {
                return Some("WeightOutOfRange");
            }
            sum += w[s];
        }
        if sum <= 0. {
            return Some("NoInfluence");
        }
    }
    for i in 0..p.len() / 3 {
        if let Some(a) = axes.iter().find(|a| a.joint == c.joints[4 * i]) {
            let (d, v) = projection(p, i, a);
            if d.iter().any(|x| !x.is_finite()) || !v.is_finite() {
                return Some("NonFiniteProjection");
            }
        }
    }
    None
}
fn rebuild(c: &Case, original: &Value) -> io::Result<Value> {
    let p = c
        .positions
        .iter()
        .map(|s| number(s))
        .collect::<io::Result<Vec<_>>>()?;
    let w = c
        .weights
        .iter()
        .map(|s| number(s))
        .collect::<io::Result<Vec<_>>>()?;
    let axes = axes(c)?;
    let mut joints = c.joints.clone();
    let mut changed = 0;
    // JS loop bound is position-array length/3, including a partial final vertex.
    // Missing getter values become NaN; missing primary slot is unchanged.
    for i in 0..p.len().div_ceil(3) {
        if let Some(j) = joints.get_mut(4 * i) {
            if let Some(a) = axes.iter().find(|a| a.joint == *j) {
                if projection(&p, i, a).1 < 0. {
                    if *j != a.parent {
                        changed += 1
                    }
                    *j = a.parent;
                }
            }
        }
    }
    let encoded=axes.iter().map(|a|json!({"joint":a.joint,"parent_joint":a.parent,"primary_child":a.child,"head":a.head.map(bits),"direction":a.direction.map(bits)})).collect::<Vec<_>>();
    let mut out = original.clone();
    out["axes"] = json!(encoded);
    out["expected"] = json!({"joints":joints,"weights":c.weights,"corrected_vertices":changed});
    out["native_error"] = json!(admission(c, &p, &w, &axes));
    if &out != original {
        return Err(bad(format!("Extremity reference differs: {}", c.name)));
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
        return Err(bad("Usage: extremity-reference [repo] [new-output]"));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let meta: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    let mut hashes = serde_json::Map::new();
    for (name, path) in SOURCES {
        let f = if name == "BoneClassifier" {
            m2m_skin_reference::historical_classifier_bytes(&repo)?
        } else if name == "ExtremityWeightCorrector" {
            m2m_skin_reference::historical_extremity_corrector_bytes(&repo)?
        } else {
            if name == "Utilities" {
            fs::read(repo.join("crates/m2m-skin-core/tests/fixtures/Utilities.paint-names.original.ts.txt"))?
        } else {
            let interface = path.strip_prefix("interfaces/").ok_or_else(|| bad("Unrecognized frozen source"))?;
            fs::read(repo.join(format!("reference/legacy/oracle-source/skin/{interface}.ts.txt")))?
        }
        };
        hashes.insert(
            name.into(),
            json!(Sha256::digest(&f)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()),
        );
    }
    let header = json!({"schema":"m2m-extremity-correction-oracle/v1","source_sha256":hashes,"three_revision":"187"});
    for (k, v) in header.as_object().ok_or_else(|| bad("Header"))? {
        if &meta[k] != v {
            return Err(bad(format!("Source identity changed: {k}")));
        }
    }
    let cases = meta["cases"]
        .as_array()
        .ok_or_else(|| bad("Missing cases"))?;
    let mut rows = Vec::new();
    let mut refused = 0;
    for original in cases {
        let c: Case = serde_json::from_value(original.clone()).map_err(io::Error::other)?;
        let out = rebuild(&c, original)?;
        if !out["native_error"].is_null() {
            refused += 1
        }
        rows.push(serde_json::to_string(&out).map_err(io::Error::other)?);
    }
    let header = serde_json::to_string(&header).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        header
            .strip_suffix('}')
            .ok_or_else(|| bad("Header suffix"))?,
        rows.join(",\n")
    );
    if result != frozen {
        return Err(bad("Reference JSON serialization differs"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!(
        "{} original extremity cases exact: {} accepted, {refused} refusals",
        cases.len(),
        cases.len() - refused
    );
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
    fn projection_strict() {
        let a = Axis {
            joint: 1,
            parent: 0,
            child: None,
            head: [1., 0., 0.],
            delta: [1., 0., 0.],
            length: 1.,
            direction: [1., 0., 0.],
        };
        assert!(projection(&[0.5, 0., 0.], 0, &a).1 < 0.);
        assert_eq!(projection(&[1., 0., 0.], 0, &a).1, 0.);
        assert!(projection(&[1.5, 0., 0.], 0, &a).1 > 0.);
    }
}
