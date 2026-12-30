//! Independent exact decimal-key grouping reference. Observed binary64 getter
//! positions are frozen inputs; use integer rounding and linear first-occurrence
//! grouping, not the production fixed_six or HashMap implementation.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/smoother-grouping-oracle.json";
const SOURCES: [&str; 2] = ["BoneClassifier", "WeightSmoother"];
#[derive(Deserialize)]
struct Input {
    name: String,
    positions: Vec<[String; 3]>,
    count: usize,
    limit: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Key {
    Fixed { negative: bool, units: u128 },
    Nan,
    PositiveInfinity,
    NegativeInfinity,
    Exponential(u64),
}
fn bits(s: &str) -> io::Result<f64> {
    if s.len() != 16 {
        return Err(io::Error::other("Invalid observed binary64 input"));
    }
    Ok(f64::from_bits(
        u64::from_str_radix(s, 16).map_err(io::Error::other)?,
    ))
}
fn key(v: f64) -> Key {
    if v.is_nan() {
        return Key::Nan;
    }
    if v == f64::INFINITY {
        return Key::PositiveInfinity;
    }
    if v == f64::NEG_INFINITY {
        return Key::NegativeInfinity;
    }
    if v.abs() >= 1e21 {
        return Key::Exponential(v.to_bits());
    }
    let raw = v.abs().to_bits();
    let exponent = ((raw >> 52) & 0x7ff) as i32;
    let fraction = raw & ((1u64 << 52) - 1);
    let (mantissa, power) = if exponent == 0 {
        (fraction, -1074)
    } else {
        (fraction | (1u64 << 52), exponent - 1023 - 52)
    };
    let numerator = u128::from(mantissa) * 1_000_000;
    let units = if power >= 0 {
        numerator << (power as u32)
    } else {
        let shift = (-power) as u32;
        if shift >= 128 {
            0
        } else {
            let quotient = numerator >> shift;
            let remainder = numerator & ((1u128 << shift) - 1);
            quotient + u128::from(remainder >= 1u128 << (shift - 1))
        }
    };
    Key::Fixed {
        negative: v < 0.0,
        units,
    }
}
fn expected(input: &Input, positions: &[[f64; 3]]) -> Value {
    if positions.len() != input.count {
        return json!({"error":"TypeError","message":"Cannot read properties of undefined (reading 'toFixed')"});
    }
    let mut groups: Vec<([Key; 3], Vec<usize>)> = Vec::new();
    let mut membership = Vec::new();
    for (i, p) in positions.iter().enumerate() {
        let k = p.map(key);
        let at = groups
            .iter()
            .position(|(existing, _)| *existing == k)
            .unwrap_or_else(|| {
                groups.push((k, Vec::new()));
                groups.len() - 1
            });
        groups[at].1.push(i);
        membership.push(at);
    }
    json!({"groups":groups.iter().map(|(_,ids)|ids).collect::<Vec<_>>(),"shared":membership.iter().map(|&i|&groups[i].1).collect::<Vec<_>>()})
}
fn native_error(input: &Input, positions: &[[f64; 3]]) -> Option<&'static str> {
    if input.count > input.limit || u32::try_from(input.count).is_err() {
        Some("VertexBudget")
    } else if positions.len() != input.count {
        Some("Shape")
    } else if positions
        .iter()
        .flatten()
        .any(|v| !v.is_finite() || v.abs() >= 1e21)
    {
        Some("UnsupportedCoordinate")
    } else {
        None
    }
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let output = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err(io::Error::other(
            "usage: smoother-grouping-reference [repo-root [new-output-file]]",
        ));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let parsed: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    let mut source_sha = serde_json::Map::new();
    for name in SOURCES {
        let bytes = if name == "BoneClassifier" {
            m2m_skin_reference::historical_classifier_bytes(&repo)?
        } else {
            m2m_skin_reference::historical_smoother_bytes(&repo)?
        };
        let sha: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if parsed["source_sha256"][name] != sha {
            return Err(io::Error::other(
                "Historical smoother source identity changed",
            ));
        }
        source_sha.insert(name.to_owned(), json!(sha));
    }
    if parsed["three_revision"] != "187" {
        return Err(io::Error::other("Historical Three revision changed"));
    }
    let mut rows = Vec::new();
    let mut accepted = 0;
    let mut refused = 0;
    for original in parsed["cases"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing historical grouping inputs"))?
    {
        let input: Input = serde_json::from_value(original.clone()).map_err(io::Error::other)?;
        let positions = input
            .positions
            .iter()
            .map(|p| Ok([bits(&p[0])?, bits(&p[1])?, bits(&p[2])?]))
            .collect::<io::Result<Vec<_>>>()?;
        let native = native_error(&input, &positions);
        if native.is_none() {
            accepted += 1
        } else {
            refused += 1
        }
        let row = json!({"name":input.name,"positions":input.positions,"count":input.count,"limit":input.limit,"native_error":native,"expected":expected(&input,&positions)});
        if row != *original {
            return Err(io::Error::other(format!(
                "Original frozen grouping differs: {}",
                row["name"]
            )));
        }
        rows.push(serde_json::to_string(&row).map_err(io::Error::other)?);
    }
    let meta=serde_json::to_string(&json!({"schema":"m2m-smoother-grouping-oracle/v1","source_sha256":source_sha,"three_revision":"187"})).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        meta.strip_suffix('}')
            .ok_or_else(|| io::Error::other("Missing metadata suffix"))?,
        rows.join(",\n")
    );
    if result != frozen {
        return Err(io::Error::other(
            "Original frozen grouping JSON serialization differs",
        ));
    }
    if let Some(path) = output {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        f.write_all(result.as_bytes())?;
    }
    println!(
        "{} original smoother grouping cases exact: {accepted} native accepted, {refused} refusals",
        rows.len()
    );
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_binary_tie_and_negative_zero() {
        assert_eq!(
            key(1.0 / 128.0),
            Key::Fixed {
                negative: false,
                units: 7813
            }
        );
        assert_eq!(key(-0.0), key(0.0));
        assert_ne!(key(-f64::from_bits(1)), key(0.0));
        assert_eq!(key(f64::INFINITY), Key::PositiveInfinity);
    }
}
