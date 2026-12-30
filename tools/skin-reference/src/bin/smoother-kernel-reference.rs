//! Independent complete legacy smoothing witness. Uses observed fixture inputs,
//! per-vertex face scans, ordered boundary rules, alias writes and phase replay.
//! Never calls the native smoothing implementation.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/smoother-kernel-oracle.json";
const SOURCES: [&str; 2] = ["BoneClassifier", "WeightSmoother"];
const EXT: &[&str] = &[
    "hand", "foot", "feet", "toe", "ball", "thumb", "index", "middle", "ring", "pinky", "finger",
    "teeth", "eye", "tongue", "wing", "feather", "leaf", "ear", "horn",
];
const LIMB: &[&str] = &[
    "arm", "upperarm", "lowerarm", "forearm", "elbow", "wrist", "nose", "shoulder", "clavicle",
    "ankle", "fin", "head", "chin", "jaw", "mouth", "thigh", "calf", "shin", "knee", "leg",
    "upleg", "lowleg", "neck", "humerus",
];
const TORSO: &[&str] = &[
    "spine", "chest", "hips", "pelvis", "torso", "abdomen", "body", "tail", "stomach", "collar",
    "scapula", "ribcage",
];
#[derive(Deserialize)]
struct Bone {
    name: String,
    parent: Option<usize>,
    has_bone_parent: bool,
}
#[derive(Clone, Deserialize)]
struct Row {
    joints: [i64; 4],
    weights: [String; 4],
}
#[derive(Deserialize)]
struct Input {
    name: String,
    bones: Vec<Bone>,
    positions: Vec<[String; 3]>,
    indices: Option<Vec<usize>>,
    rows: Vec<Row>,
    max_operations: usize,
}
#[derive(Clone, Copy)]
struct Pair {
    a: usize,
    b: usize,
    x: i64,
    y: i64,
    kind: &'static str,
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
    format!("{:016x}", v.to_bits())
}
fn category(b: Option<&Bone>) -> usize {
    let Some(b) = b else { return 4 };
    let n = b.name.to_lowercase();
    for (rules, k) in [(EXT, 2), (LIMB, 1), (TORSO, 0)] {
        if rules.iter().any(|v| n.contains(v)) {
            return k;
        }
    }
    if b.has_bone_parent {
        4
    } else {
        3
    }
}
fn pair_kind(bones: &[Bone], x: i64, y: i64) -> &'static str {
    let a = category(usize::try_from(x).ok().and_then(|i| bones.get(i)));
    let b = category(usize::try_from(y).ok().and_then(|i| bones.get(i)));
    // torso, limb, extremity, root, other; independent ordered lookup.
    const TABLE: [[&str; 5]; 5] = [
        ["torso", "torso", "standard", "torso", "torso"],
        ["torso", "limb", "limb", "limb", "limb"],
        ["standard", "limb", "extremity", "standard", "standard"],
        ["torso", "limb", "standard", "standard", "standard"],
        ["torso", "limb", "standard", "standard", "standard"],
    ];
    TABLE[a][b]
}
fn push_unique(v: &mut Vec<usize>, i: usize) {
    if !v.contains(&i) {
        v.push(i)
    }
}
fn adjacency(n: usize, indices: &[usize]) -> Option<Vec<Vec<usize>>> {
    if !indices.len().is_multiple_of(3) || indices.iter().any(|&v| v >= n) {
        return None;
    }
    Some(
        (0..n)
            .map(|i| {
                let mut edges = Vec::new();
                for t in indices.as_chunks::<3>().0 {
                    // For a repeated corner the source processes each occurrence. This scans
                    // occurrences in face order, retaining the first observed directed neighbor.
                    for k in 0..3 {
                        if t[k] == i {
                            for (j, &corner) in t.iter().enumerate() {
                                if j != k {
                                    push_unique(&mut edges, corner);
                                }
                            }
                        }
                    }
                }
                edges
            })
            .collect(),
    )
}
fn key(p: &[String; 3]) -> io::Result<[Option<i64>; 3]> {
    let mut out = [None; 3];
    for i in 0..3 {
        let x = number(&p[i])?;
        // This frozen kernel corpus uses only integral Float32 positions (or NaN).
        // Refuse an unqualified new domain instead of silently approximating toFixed.
        if x.is_nan() {
            continue;
        }
        if !x.is_finite() || x.fract() != 0. || x.abs() > 1e12 {
            return Err(bad(
                "New non-integral kernel fixture requires decimal-key requalification",
            ));
        }
        out[i] = Some(x as i64);
    }
    Ok(out)
}
fn topology(bones: &[Bone]) -> bool {
    for i in 0..bones.len() {
        let mut seen = Vec::new();
        let mut current = Some(i);
        while let Some(k) = current {
            let Some(b) = bones.get(k) else { return false };
            if seen.contains(&k) || b.parent.is_some() && !b.has_bone_parent {
                return false;
            }
            seen.push(k);
            current = b.parent;
        }
    }
    true
}
fn validate(
    c: &Input,
    keys: &[[Option<i64>; 3]],
    adj: Option<&[Vec<usize>]>,
) -> io::Result<Option<&'static str>> {
    if c.rows.len() != keys.len() {
        return Ok(Some("Shape"));
    }
    if adj.is_none() {
        return Ok(Some("Adjacency"));
    }
    if keys.iter().flatten().any(Option::is_none) {
        return Ok(Some("Grouping"));
    }
    if !topology(&c.bones) {
        return Ok(Some("ParentTopology"));
    }
    for r in &c.rows {
        let mut any = false;
        for i in 0..4 {
            if r.joints[i] < 0 || r.joints[i] as usize >= c.bones.len() {
                return Ok(Some("InvalidJoint"));
            }
            let value = number(&r.weights[i])?;
            if !value.is_finite() || !(0. ..=1.).contains(&value) {
                return Ok(Some("InvalidWeight"));
            }
            any |= value != 0.;
        }
        if !any {
            return Ok(Some("NoInfluence"));
        }
    }
    Ok(None)
}
fn rigid(r: Option<&Row>) -> bool {
    r.is_some_and(|r| r.weights[0] == "3ff0000000000000")
}
fn write(
    rows: &mut [Row],
    keys: &[[Option<i64>; 3]],
    vertex: usize,
    primary: i64,
    secondary: i64,
    weight: f64,
    cost: &mut usize,
) {
    for (i, key) in keys.iter().enumerate() {
        if *key == keys[vertex] && i < rows.len() {
            rows[i].joints = [primary, secondary, 0, 0];
            rows[i].weights = [bits(1. - weight), bits(weight), bits(0.), bits(0.)];
            *cost += 1;
        }
    }
}
fn pair_write(rows: &mut [Row], keys: &[[Option<i64>; 3]], p: Pair, cost: &mut usize) {
    write(rows, keys, p.a, p.x, p.y, 0.5, cost);
    write(rows, keys, p.b, p.y, p.x, 0.5, cost);
}
fn simulate(c: &Input, keys: &[[Option<i64>; 3]], adj: &[Vec<usize>]) -> (Value, usize) {
    let mut pairs = Vec::new();
    let mut seen = Vec::new();
    let mut cost = 0;
    for (i, edges) in adj.iter().enumerate() {
        if !rigid(c.rows.get(i)) {
            continue;
        }
        for &j in edges {
            cost += 1;
            if !rigid(c.rows.get(j)) {
                continue;
            }
            let x = c.rows[i].joints[0];
            let y = c.rows[j].joints[0];
            let unordered = (i.min(j), i.max(j));
            if x == y || seen.contains(&unordered) {
                continue;
            }
            seen.push(unordered);
            pairs.push(Pair {
                a: i,
                b: j,
                x,
                y,
                kind: pair_kind(&c.bones, x, y),
            });
        }
    }
    let mut rows = c.rows.clone();
    let mut processed = Vec::new();
    for &p in pairs.iter().filter(|p| p.kind == "torso") {
        pair_write(&mut rows, keys, p, &mut cost);
        push_unique(&mut processed, p.a);
        push_unique(&mut processed, p.b);
    }
    let mut ring = processed.clone();
    for weight in [0.25, 0.1] {
        let mut next = Vec::new();
        for vertex in ring {
            let primary = rows[vertex].joints[0];
            for &neighbor in &adj[vertex] {
                cost += 1;
                if processed.contains(&neighbor)
                    || !rigid(rows.get(neighbor))
                    || rows[neighbor].joints[0] != primary
                {
                    continue;
                }
                let secondary = rows[vertex].joints[1];
                if secondary == primary || secondary == 0 {
                    continue;
                }
                write(
                    &mut rows, keys, neighbor, primary, secondary, weight, &mut cost,
                );
                push_unique(&mut processed, neighbor);
                push_unique(&mut next, neighbor);
            }
        }
        ring = next;
    }
    let valid = topology(&c.bones);
    let parent = |x: i64, y: i64| {
        valid
            && x >= 0
            && y >= 0
            && (x as usize) < c.bones.len()
            && c.bones
                .get(y as usize)
                .is_some_and(|b| b.parent == Some(x as usize))
    };
    for &p in pairs.iter().filter(|p| p.kind == "limb") {
        if parent(p.x, p.y) {
            write(&mut rows, keys, p.b, p.y, p.x, 0.5, &mut cost)
        } else if parent(p.y, p.x) {
            write(&mut rows, keys, p.a, p.x, p.y, 0.5, &mut cost)
        } else {
            pair_write(&mut rows, keys, p, &mut cost)
        }
    }
    for &p in pairs.iter().filter(|p| p.kind == "standard") {
        pair_write(&mut rows, keys, p, &mut cost)
    }
    let pairs=pairs.iter().map(|p|json!({"vertex_a":p.a,"vertex_b":p.b,"bone_a":p.x,"bone_b":p.y,"smoothing_type":p.kind})).collect::<Vec<_>>();
    let rows = rows
        .iter()
        .map(|r| json!({"joints":r.joints,"weights":r.weights}))
        .collect::<Vec<_>>();
    (json!({"pairs":pairs,"rows":rows}), cost)
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let output = args.next();
    if args.next().is_some() {
        return Err(bad("Usage: smoother-kernel-reference [repo] [new-output]"));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let meta: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    let mut hashes = serde_json::Map::new();
    for name in SOURCES {
        let f = if name == "BoneClassifier" {
            m2m_skin_reference::historical_classifier_bytes(&repo)?
        } else {
            m2m_skin_reference::historical_smoother_bytes(&repo)?
        };
        hashes.insert(
            name.into(),
            json!(Sha256::digest(&f)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()),
        );
    }
    let header = json!({"schema":"m2m-smoother-kernel-oracle/v1","source_sha256":hashes,"three_revision":"187"});
    for (k, v) in header.as_object().ok_or_else(|| bad("Header"))? {
        if &meta[k] != v {
            return Err(bad(format!("Source identity changed: {k}")));
        }
    }
    let cases = meta["cases"]
        .as_array()
        .ok_or_else(|| bad("Missing cases"))?;
    let mut result = Vec::new();
    let mut refused = 0;
    for original in cases {
        let c: Input = serde_json::from_value(original.clone()).map_err(io::Error::other)?;
        let keys = c
            .positions
            .iter()
            .map(key)
            .collect::<io::Result<Vec<_>>>()?;
        let adj = adjacency(keys.len(), c.indices.as_deref().unwrap_or(&[]));
        let mut native = validate(&c, &keys, adj.as_deref())?;
        let expected = if let Some(adj) = adj {
            let (value, cost) = simulate(&c, &keys, &adj);
            if native.is_none() && cost > c.max_operations {
                native = Some("OperationBudget")
            }
            value
        } else {
            json!({"error":"TypeError","message":"Cannot read properties of undefined (reading 'add')"})
        };
        let mut row = original.clone();
        row["expected"] = expected;
        row["native_error"] = json!(native);
        if &row != original {
            return Err(bad(format!("Kernel reference differs: {}", c.name)));
        }
        if native.is_some() {
            refused += 1
        }
        result.push(serde_json::to_string(&row).map_err(io::Error::other)?);
    }
    let header = serde_json::to_string(&header).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        header
            .strip_suffix('}')
            .ok_or_else(|| bad("Header suffix"))?,
        result.join(",\n")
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
        "{} original smoother kernel cases exact: {} accepted, {refused} refusals",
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
    fn repeated_faces_and_priority() {
        assert_eq!(
            adjacency(3, &[1, 2, 2, 0, 1, 1]).unwrap(),
            vec![vec![1], vec![2, 0, 1], vec![1, 2]]
        );
        let bs = [
            Bone {
                name: "torso".into(),
                parent: None,
                has_bone_parent: false,
            },
            Bone {
                name: "arm".into(),
                parent: Some(0),
                has_bone_parent: true,
            },
        ];
        assert_eq!(pair_kind(&bs, 0, 1), "torso");
    }
}
