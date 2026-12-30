//! Independent nearest-median legacy witness, based on the actual frozen
//! Three-observed cache and tracking-ray distance, not production solver results.
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/weight-calculator-oracle.tsv";
const SOURCES: [&str; 3] = ["solvers/WeightCalculator", "Utilities", "RigConfig"];
struct Bone {
    name: String,
    skip: bool,
    median: [f64; 3],
}
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
fn number(s: &str) -> io::Result<f64> {
    u64::from_str_radix(s, 16)
        .map(f64::from_bits)
        .map_err(io::Error::other)
}
fn index(s: &str) -> io::Result<usize> {
    s.parse().map_err(io::Error::other)
}
fn name(s: &str) -> io::Result<String> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return Err(bad("Invalid name encoding"));
    }
    let v = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    String::from_utf8(v).map_err(io::Error::other)
}
fn nearest(
    bones: &[Bone],
    position: [f64; 3],
    human: bool,
    tracking: f64,
) -> (usize, &'static str) {
    let candidates = bones.iter().enumerate().filter(|(_, b)| {
        !b.skip
            && !(human
                && (b.name.contains("hips") || b.name.contains("pelvis"))
                && tracking < position[1])
    });
    let best = candidates
        .map(|(i, b)| {
            let d = std::array::from_fn::<_, 3, _>(|k| b.median[k] - position[k]);
            (i, (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt())
        })
        .filter(|(_, d)| d.is_finite())
        .min_by(|a, b| a.1.total_cmp(&b.1));
    match best {
        Some((i, d)) if d < 1000. => (i, "parity"),
        Some(_) => (0, "cutoff"),
        None => (0, "no-eligible"),
    }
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
            "Usage: weight-calculator-reference [repo] [new-output]",
        ));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let mut header = String::from("V\t1\t187");
    for p in SOURCES {
        let bytes = if p == "RigConfig" {
            m2m_skin_reference::historical_rig_config_bytes(&repo)?
        } else if p == "solvers/WeightCalculator" {
            m2m_skin_reference::historical_weight_calculator_bytes(&repo)?
        } else {
            if p == "Utilities" {
            fs::read(repo.join("crates/m2m-skin-core/tests/fixtures/Utilities.paint-names.original.ts.txt"))?
        } else {
            return Err(bad("Unrecognized frozen source"));
        }
        };
        let sha = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        header.push('\t');
        header.push_str(&sha);
    }
    let mut lines = frozen.lines();
    if lines.next() != Some(header.as_str()) {
        return Err(bad("Historical source identity changed"));
    }
    let mut result = header + "\n";
    let mut groups = 0;
    let mut total = 0;
    let mut parity = 0;
    let mut defects = 0;
    while let Some(line) = lines.next() {
        let g: Vec<_> = line.split('\t').collect();
        if g.len() != 7 || g[0] != "G" {
            return Err(bad("Invalid group"));
        }
        let n = index(g[5])?;
        let count = index(g[6])?;
        let tracking = number(g[4])?;
        let human = g[2] == "human";
        result.push_str(line);
        result.push('\n');
        groups += 1;
        let mut bones = Vec::new();
        for _ in 0..n {
            let line = lines.next().ok_or_else(|| bad("Missing bone"))?;
            let b: Vec<_> = line.split('\t').collect();
            if b.len() != 8 || b[0] != "B" {
                return Err(bad("Bone shape"));
            }
            let name = name(b[1])?;
            let lower = name.to_lowercase();
            let children = index(b[3])?;
            let skip = name == "root"
                || (children == 0 && (lower.contains("leaf") || lower.contains("tip")));
            if b[4] != (if skip { "1" } else { "0" }) {
                return Err(bad("Observed skip decision differs"));
            }
            bones.push(Bone {
                name,
                skip,
                median: [number(b[5])?, number(b[6])?, number(b[7])?],
            });
            result.push_str(line);
            result.push('\n');
        }
        let mut seg: Vec<Option<Vec<usize>>> = Vec::new();
        for i in 0..count {
            let line = lines.next().ok_or_else(|| bad("Missing vertex"))?;
            let r: Vec<_> = line.split('\t').collect();
            if r.len() != 12 || r[0] != "R" {
                return Err(bad("Vertex shape"));
            }
            let (joint, policy) = nearest(
                &bones,
                [number(r[1])?, number(r[2])?, number(r[3])?],
                human,
                tracking,
            );
            if policy != g[3] {
                return Err(bad(format!(
                    "Legacy defect policy differs: {} row {i}",
                    g[1]
                )));
            }
            if policy == "parity" {
                parity += 1
            } else {
                defects += 1
            }
            let row=format!("{}\t{joint}\t0\t0\t0\t3ff0000000000000\t0000000000000000\t0000000000000000\t0000000000000000",r[..4].join("\t"));
            if row != line {
                return Err(bad(format!("Weight row differs: {} row {i}", g[1])));
            }
            if seg.len() <= joint {
                seg.resize_with(joint + 1, || None)
            }
            seg[joint].get_or_insert_with(Vec::new).push(i);
            result.push_str(&row);
            result.push('\n');
            total += 1;
        }
        let s = format!(
            "S\t{}",
            seg.iter()
                .map(|entry| entry.as_ref().map_or_else(
                    || "-".into(),
                    |v| v.iter().map(usize::to_string).collect::<Vec<_>>().join(",")
                ))
                .collect::<Vec<_>>()
                .join(";")
        );
        if lines.next() != Some(s.as_str()) || lines.next() != Some("E") {
            return Err(bad("Sparse segmentation differs"));
        }
        result.push_str(&s);
        result.push_str("\nE\n");
    }
    if result != frozen {
        return Err(bad("Historical weight reference serialization differs"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!("{groups} original weight-calculator groups, {total} rows exact: {parity} parity, {defects} intentional legacy defects");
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
    fn tie_and_cutoff() {
        let bones = [
            Bone {
                name: "root".into(),
                skip: true,
                median: [0.; 3],
            },
            Bone {
                name: "hips".into(),
                skip: false,
                median: [1., 0., 0.],
            },
            Bone {
                name: "other".into(),
                skip: false,
                median: [-1., 0., 0.],
            },
        ];
        assert_eq!(nearest(&bones, [0.; 3], false, 0.), (1, "parity"));
        assert_eq!(nearest(&bones, [1001., 0., 0.], false, 0.), (0, "cutoff"));
        assert_eq!(nearest(&bones, [0., 1., 0.], true, 0.), (2, "parity"));
    }
}
