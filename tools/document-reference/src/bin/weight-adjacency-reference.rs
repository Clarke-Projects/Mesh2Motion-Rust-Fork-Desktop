//! Independent actual asset corpus audit, not the native skin-core solver.
//! Reads actual raw dense asset GLBs, ordered edge events and weight ratios.
use m2m_wire_reference::{
    raw_glb_reference::{array, index, Glb},
    reference_math::js_num,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/weight-adjacency-legacy-results.json";
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
fn number(v: f64) -> io::Result<Value> {
    if v.is_nan() {
        Ok(json!("NaN"))
    } else if v == f64::INFINITY {
        Ok(json!("Infinity"))
    } else if v == f64::NEG_INFINITY {
        Ok(json!("-Infinity"))
    } else {
        js_num(v)
    }
}
fn numbers(xs: &[f64]) -> io::Result<Vec<Value>> {
    xs.iter().map(|&x| number(x)).collect()
}
fn sum(xs: &[f64]) -> f64 {
    xs.iter().fold(0., |acc, x| acc + x)
}
fn normalize(vertices: usize, w: &[f64]) -> Result<(Vec<f64>, Vec<usize>), &'static str> {
    if w.len() != vertices * 4 {
        return Err("INVALID_WEIGHT_LENGTH");
    }
    let mut output = w.to_vec();
    let mut changed = Vec::new();
    for (i, row) in w.as_chunks::<4>().0.iter().enumerate() {
        for &x in row {
            if !x.is_finite() {
                return Err("NON_FINITE_WEIGHT");
            }
            if !(0. ..=1.).contains(&x) {
                return Err("WEIGHT_OUT_OF_RANGE");
            }
        }
        let total = sum(row);
        if total <= 0. {
            return Err("NO_INFLUENCE");
        }
        if (total - 1.).abs() > 1e-4 {
            changed.push(i);
            for j in 0..4 {
                output[i * 4 + j] /= total
            }
        }
    }
    Ok((output, changed))
}
fn adjacency(n: usize, indices: &[usize]) -> Vec<Vec<usize>> {
    // Capture all directed edge events in traversal order, then stable group
    // first-occurrence neighbors. This is shared paint adjacency, not the
    // private smoothing kernel's different self-edge and corner ordering.
    let mut events = Vec::new();
    for &[a, b, c] in indices.as_chunks::<3>().0 {
        for (x, y) in [(a, b), (b, c), (c, a)] {
            if x != y && x < n && y < n {
                events.push((x, y));
                events.push((y, x));
            }
        }
    }
    let mut out = vec![Vec::new(); n];
    for (a, b) in events {
        if !out[a].contains(&b) {
            out[a].push(b)
        }
    }
    out
}
fn synthetic() -> io::Result<Vec<Value>> {
    let cases: Vec<Vec<f64>> = vec![
        vec![0.5, 0., 0., 0.],
        vec![0.2, 0.2, 0., 0.],
        vec![0.1, 0.2, 0.3, 0.],
        vec![0.1; 4],
        vec![0.9, 0.2, 0.001, 0.001],
        vec![0.; 4],
        vec![f64::NAN, 0., 0., 0.],
        vec![f64::INFINITY, 0., 0., 0.],
        vec![1.2, -0.2, 0., 0.],
        vec![-0.1, 0.1, 0., 0.],
        vec![0.25; 3],
        vec![1., 0., 0., 0.],
    ];
    cases.iter().map(|input|match normalize(1,input){
  Ok((output,before))=>{let(_,after)=normalize(1,&output).map_err(bad)?;Ok(json!({"input":numbers(input)?,"output":numbers(&output)?,"before":before,"after":after,"sum":number(sum(&output))?}))},
  Err(e)=>Ok(json!({"input":numbers(input)?,"rejected":e}))
 }).collect()
}
fn line_numbers(
    out: &mut String,
    prefix: &str,
    values: impl IntoIterator<Item = f64>,
) -> io::Result<()> {
    out.push_str(prefix);
    for n in values {
        out.push('\t');
        out.push_str(&js_num(n)?.to_string())
    }
    out.push('\n');
    Ok(())
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let tsv = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err(bad(
            "Usage: weight-adjacency-reference [repo] [fresh TSV output]",
        ));
    }
    let mut rigs =
        fs::read_dir(repo.join("native-assets/assets"))?.collect::<Result<Vec<_>, _>>()?;
    rigs.sort_by_key(|r| r.file_name());
    let mut stats = Vec::new();
    let mut lines = String::new();
    let mut vertex_total = 0;
    let mut tri_total = 0;
    let mut links = 0;
    for rig in rigs {
        let path = rig.path().join("model.glb");
        if !path.is_file() {
            continue;
        }
        let name = rig
            .file_name()
            .into_string()
            .map_err(|_| bad("Non-UTF8 rig name"))?;
        let bytes = fs::read(path)?;
        let g = Glb::parse(&bytes)?;
        for (mi, m) in array(&g.root["meshes"])?.iter().enumerate() {
            for (pi, p) in array(&m["primitives"])?.iter().enumerate() {
                let a = &p["attributes"];
                let wi = index(&a["WEIGHTS_0"])?;
                let ji = index(&a["JOINTS_0"])?;
                let ix = index(&p["indices"])?;
                for id in [wi, ji, ix] {
                    if g.root["accessors"][id]["normalized"] == json!(true) {
                        return Err(bad("Unexpected normalized accessor"));
                    }
                }
                let n = g.count(wi)?;
                if n != g.count(ji)? {
                    return Err(bad("Skin accessor counts differ"));
                }
                let skin = array(&g.root["nodes"])?
                    .iter()
                    .find(|x| x["mesh"].as_u64() == Some(mi as u64))
                    .ok_or_else(|| bad("Mesh node missing"))?;
                let bones = array(&g.root["skins"][index(&skin["skin"])?]["joints"])?.len();
                let w = (0..n)
                    .map(|i| g.row::<4>(wi, i))
                    .collect::<io::Result<Vec<_>>>()?;
                let j = (0..n)
                    .map(|i| g.row::<4>(ji, i))
                    .collect::<io::Result<Vec<_>>>()?;
                let idx = (0..g.count(ix)?)
                    .map(|i| g.row::<1>(ix, i).map(|a| a[0] as usize))
                    .collect::<io::Result<Vec<_>>>()?;
                if !idx.len().is_multiple_of(3) {
                    return Err(bad("Incomplete asset triangles"));
                }
                let flat = w.iter().flatten().copied().collect::<Vec<_>>();
                let (normalized, before) = normalize(n, &flat).map_err(bad)?;
                let (_, after) = normalize(n, &normalized).map_err(bad)?;
                let adj = adjacency(n, &idx);
                let mut slots = [0usize; 5];
                let mut max_error = 0f64;
                let mut invalid = 0;
                let mut duplicates = 0;
                lines.push_str(&format!(
                    "G\t{name}\t{mi}\t{pi}\t{n}\t{bones}\t{}\n",
                    idx.len() / 3
                ));
                for i in 0..n {
                    let p = w[i].iter().filter(|v| **v > 0.).count();
                    slots[p] += 1;
                    max_error = max_error.max((sum(&w[i]) - 1.).abs());
                    if w[i]
                        .iter()
                        .any(|v| !v.is_finite() || !(0. ..=1.).contains(v))
                        || j[i].iter().any(|v| *v >= bones as f64)
                        || p == 0
                    {
                        invalid += 1
                    }
                    let mut active = Vec::new();
                    let mut duplicate = false;
                    for k in 0..4 {
                        if w[i][k] > 0. {
                            if active.contains(&j[i][k]) {
                                duplicate = true
                            }
                            active.push(j[i][k])
                        }
                    }
                    if duplicate {
                        duplicates += 1
                    }
                    line_numbers(
                        &mut lines,
                        "W",
                        j[i].into_iter()
                            .chain(w[i])
                            .chain(normalized[i * 4..i * 4 + 4].iter().copied()),
                    )?;
                }
                for t in idx.as_chunks::<3>().0 {
                    line_numbers(&mut lines, "T", t.iter().map(|&v| v as f64))?
                }
                let adjacency_links = adj.iter().map(Vec::len).sum::<usize>();
                for a in &adj {
                    line_numbers(&mut lines, "A", a.iter().map(|&v| v as f64))?
                }
                stats.push(json!({"rig":name,"mesh":mi,"primitive":pi,"vertices":n,"triangles":idx.len()/3,"activeSlots":slots,"maxError":js_num(max_error)?,"invalid":invalid,"duplicates":duplicates,"legacyCorrects":before.len(),"legacyLeftover":after.len(),"adjacencyLinks":adjacency_links}));
                vertex_total += n;
                tri_total += idx.len() / 3;
                links += adjacency_links;
            }
        }
    }
    if (vertex_total, tri_total, links, stats.len()) != (22491, 36113, 116162, 10) {
        return Err(bad("Asset corpus counts changed"));
    }
    let result=serde_json::to_string_pretty(&json!({"synthetic":synthetic()?,"malformedAdj":adjacency(4,&[0,1,7,2,2,3,1]),"models":stats})).map_err(io::Error::other)?+"\n";
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    if result != frozen {
        return Err(bad("Original fixed TS corpus stats differ"));
    }
    if let Some(p) = tsv {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(lines.as_bytes())?
    }
    eprintln!("9 real model GLBs, {vertex_total} rows, {tri_total} triangles, {links} ordered links; TSV SHA {}",Sha256::digest(lines.as_bytes()).iter().map(|v|format!("{v:02x}")).collect::<String>());
    print!("{result}");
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
    fn paint_adjacency_distinct_and_normalizer() {
        assert_eq!(
            adjacency(4, &[0, 1, 7, 2, 2, 3, 1]),
            vec![vec![1], vec![0], vec![3], vec![2]]
        );
        assert_eq!(
            normalize(1, &[0.5, 0., 0., 0.]).unwrap().0,
            vec![1., 0., 0., 0.]
        );
        assert_eq!(normalize(1, &[0.; 4]), Err("NO_INFLUENCE"));
    }
}
