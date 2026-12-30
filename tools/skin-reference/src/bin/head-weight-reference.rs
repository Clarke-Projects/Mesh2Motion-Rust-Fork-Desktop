//! Independent legacy four-slot head redistribution witness, using real measured
//! Float32 geometry getter positions. No production solver dependency.
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/head-weight-corrector-oracle.tsv";
const RIG: &str = "crates/m2m-document/tests/fixtures/rig-identity-oracle.json";
const ARM: [&str; 10] = [
    "arm", "shoulder", "hand", "finger", "thumb", "elbow", "index", "middle", "ring", "pinky",
];
fn bad(message: impl Into<String>) -> io::Error {
    io::Error::other(message.into())
}
fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn decode_float(s: &str) -> io::Result<f64> {
    u64::from_str_radix(s, 16)
        .map(f64::from_bits)
        .map_err(io::Error::other)
}
fn decode_name(s: &str) -> io::Result<String> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return Err(bad("Invalid bone name encoding"));
    }
    let bytes = (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16))
        .collect::<Result<Vec<_>, _>>()
        .map_err(io::Error::other)?;
    String::from_utf8(bytes).map_err(io::Error::other)
}
fn correct(
    names: &[String],
    plane: f64,
    y: f64,
    mut j: [usize; 4],
    mut w: [f64; 4],
) -> ([usize; 4], [f64; 4]) {
    let names: Vec<_> = names.iter().map(|n| n.to_lowercase()).collect();
    let Some(head) = names.iter().position(|n| n.contains("head")) else {
        return (j, w);
    };
    let is_arm = |i: usize| {
        names
            .get(i)
            .is_some_and(|n| ARM.iter().any(|k| n.contains(k)))
    };
    if !(0..names.len()).any(is_arm) || y <= plane {
        return (j, w);
    }
    if is_arm(j[0]) && w[0] > 0.5 {
        return ([head, 0, 0, 0], [1., 0., 0., 0.]);
    }
    for k in 0..4 {
        if is_arm(j[k]) && w[k] > 0.3 {
            if let Some(h) = j.iter().position(|&i| i == head) {
                w[h] += w[k];
                w[k] = 0.;
                j[k] = 0;
            } else {
                j[k] = head;
            }
        }
    }
    let sum = w[0] + w[1] + w[2] + w[3];
    if sum > 0. {
        for value in &mut w {
            *value /= sum
        }
    }
    (j, w)
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let output = args.next();
    if args.next().is_some() {
        return Err(bad("Usage: head-weight-reference [repo] [new-output]"));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let source = sha(&m2m_skin_reference::historical_head_corrector_bytes(&repo)?);
    let rig = sha(&fs::read(repo.join(RIG))?);
    let mut rows = frozen.lines();
    let header = format!("V\t1\t187\t{source}\t{rig}");
    if rows.next() != Some(header.as_str()) {
        return Err(bad("Original source/rig identity changed"));
    }
    let mut result = header + "\n";
    let mut groups = 0;
    let mut total = 0;
    let mut refused = 0;
    while let Some(line) = rows.next() {
        let fields: Vec<_> = line.split('\t').collect();
        if fields.len() != 6 || fields[0] != "G" {
            return Err(bad("Invalid group"));
        }
        let plane = decode_float(fields[2])?;
        let n = fields[4].parse::<usize>().map_err(io::Error::other)?;
        let count = fields[5].parse::<usize>().map_err(io::Error::other)?;
        result.push_str(line);
        result.push('\n');
        groups += 1;
        let mut names = Vec::with_capacity(n);
        for _ in 0..n {
            let line = rows.next().ok_or_else(|| bad("Missing bone"))?;
            names.push(decode_name(
                line.strip_prefix("B\t")
                    .ok_or_else(|| bad("Invalid bone"))?,
            )?);
            result.push_str(line);
            result.push('\n');
        }
        // These labels are historical native admission cases, not changes to legacy arithmetic.
        if !matches!(fields[3], "parity" | "overlap" | "duplicate" | "malformed") {
            return Err(bad("Unknown historical admission label"));
        }
        if fields[3] != "parity" {
            refused += 1
        }
        for _ in 0..count {
            let line = rows.next().ok_or_else(|| bad("Missing vertex"))?;
            let r: Vec<_> = line.split('\t').collect();
            if r.len() != 20 || r[0] != "R" {
                return Err(bad("Invalid vertex"));
            }
            let _x = decode_float(r[1])?;
            let y = decode_float(r[2])?;
            let _z = decode_float(r[3])?;
            let mut j = [0; 4];
            let mut w = [0.; 4];
            for i in 0..4 {
                j[i] = r[4 + i].parse().map_err(io::Error::other)?;
                w[i] = decode_float(r[8 + i])?
            }
            let (j, w) = correct(&names, plane, y, j, w);
            let mut computed = r[..12].join("\t");
            for i in j {
                computed.push_str(&format!("\t{i}"))
            }
            for value in w {
                computed.push_str(&format!("\t{:016x}", value.to_bits()))
            }
            if computed != line {
                return Err(bad(format!(
                    "Head correction differs in {} vertex {total}",
                    fields[1]
                )));
            }
            result.push_str(&computed);
            result.push('\n');
            total += 1;
        }
        if rows.next() != Some("E") {
            return Err(bad("Missing end marker"));
        }
        result.push_str("E\n");
    }
    if result != frozen {
        return Err(bad("Head reference serialization differs"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!("{groups} original head groups, {total} vertex rows, {refused} historical native refusal groups exact");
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
    fn thresholds_first_head_and_zero_slot() {
        let ns = ["head_leaf", "head", "arm", "spine"].map(str::to_owned);
        assert_eq!(
            correct(&ns, 0., 0., [2, 3, 0, 0], [0.8, 0.2, 0., -0.]).1[3].to_bits(),
            (-0.0_f64).to_bits()
        );
        assert_eq!(
            correct(&ns, 0., 1., [2, 3, 1, 0], [0.8, 0.2, 0., 0.]),
            ([0, 0, 0, 0], [1., 0., 0., 0.])
        );
        let (j, w) = correct(&ns, 0., 1., [3, 2, 0, 1], [0.2, 0.4, 0., 0.4]);
        assert_eq!(j, [3, 0, 0, 1]);
        assert_eq!(w, [0.2, 0., 0.4, 0.4]);
    }
}
