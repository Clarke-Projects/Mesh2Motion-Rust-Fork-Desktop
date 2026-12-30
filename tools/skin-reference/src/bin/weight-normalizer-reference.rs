//! Independent Rust reference for exact historical weight-validation/normalization.
//! Use the actual observed bit inputs from the immutable old Three/TS fixture;
//! no production Rust normalizer code is imported.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/weight-normalizer-oracle.json";
const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
#[derive(Deserialize)]
struct JointInput {
    count_bits: String,
    indices: Vec<String>,
}
#[derive(Deserialize)]
struct Case {
    name: String,
    position_count_bits: Option<String>,
    weights: Vec<String>,
    joints: Option<JointInput>,
}
struct Error {
    code: &'static str,
    detail: String,
}
impl Error {
    fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
    fn wire(&self) -> Value {
        json!({"error":{"code":self.code,"message":format!("RIG_UNAVAILABLE: invalid skin weights ({}): {}",self.code,self.detail)}})
    }
}
fn bits(s: &str) -> io::Result<f64> {
    if s.len() != 16 {
        return Err(io::Error::other("Invalid observed binary64 input"));
    }
    Ok(f64::from_bits(
        u64::from_str_radix(s, 16).map_err(io::Error::other)?,
    ))
}
fn hex(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}
fn number_text(v: f64) -> String {
    if v == 0.0 {
        "0".into()
    } else if v.is_nan() {
        "NaN".into()
    } else if v == f64::INFINITY {
        "Infinity".into()
    } else if v == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        v.to_string()
    }
}
fn safe(v: f64) -> bool {
    v.is_finite() && v.abs() <= MAX_SAFE && v.fract() == 0.0
}
/// Reference computes a validated per-row sum table, then maps every slot to
/// either its original bit string or a proportional normalized value. Strict
/// preflight and first error ordering match the historical observed contract.
fn normalize(
    count: Option<f64>,
    weights: &[f64],
    joints: Option<(f64, &[f64])>,
) -> Result<(Vec<usize>, Vec<f64>), Error> {
    let count = count
        .filter(|&c| safe(c) && c >= 0.0)
        .ok_or_else(|| Error::new("INVALID_VERTEX_COUNT", "invalid geometry position count"))?;
    let expected = count * 4.0;
    if !safe(expected) || expected != weights.len() as f64 {
        return Err(Error::new(
            "INVALID_WEIGHT_LENGTH",
            format!(
                "expected {} slots, got {}",
                number_text(expected),
                weights.len()
            ),
        ));
    }
    if let Some((count, indices)) = joints {
        if !safe(count) || !(1.0..=65536.0).contains(&count) {
            return Err(Error::new(
                "INVALID_JOINT_COUNT",
                format!("unsupported skeleton joint count {}", number_text(count)),
            ));
        }
        if indices.len() != weights.len() {
            return Err(Error::new(
                "INVALID_JOINT_LENGTH",
                format!("expected {} slots, got {}", weights.len(), indices.len()),
            ));
        }
    }
    let mut rows = Vec::new();
    for (vertex, slots) in weights.as_chunks::<4>().0.iter().enumerate() {
        for (slot, &weight) in slots.iter().enumerate() {
            if !weight.is_finite() {
                return Err(Error::new(
                    "NON_FINITE_WEIGHT",
                    format!("vertex {vertex} slot {slot}"),
                ));
            }
            if !(0.0..=1.0).contains(&weight) {
                return Err(Error::new(
                    "WEIGHT_OUT_OF_RANGE",
                    format!("vertex {vertex} slot {slot}: {}", number_text(weight)),
                ));
            }
            if let Some((n, joint)) = joints {
                let j = joint[vertex * 4 + slot];
                if !safe(j) || j < 0.0 || j >= n {
                    return Err(Error::new(
                        "JOINT_OUT_OF_RANGE",
                        format!("vertex {vertex} slot {slot}: {}", number_text(j)),
                    ));
                }
            }
        }
        let sum = slots.iter().fold(0.0, |acc, &v| acc + v);
        if sum <= 0.0 {
            return Err(Error::new("NO_INFLUENCE", format!("vertex {vertex}")));
        }
        rows.push(sum);
    }
    let corrections = rows
        .iter()
        .enumerate()
        .filter(|(_, sum)| (*sum - 1.0).abs() > 1e-4)
        .map(|(i, _)| i)
        .collect::<Vec<_>>();
    let after = weights
        .iter()
        .enumerate()
        .map(|(i, &weight)| {
            let sum = rows[i / 4];
            if (sum - 1.0).abs() > 1e-4 {
                weight / sum
            } else {
                weight
            }
        })
        .collect();
    Ok((corrections, after))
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
            "usage: weight-normalizer-reference [repo-root [new-output-file]]",
        ));
    }
    let expected = fs::read_to_string(repo.join(FIXTURE))?;
    let parsed: Value = serde_json::from_str(&expected).map_err(io::Error::other)?;
    let source = m2m_skin_reference::historical_normalizer_bytes(&repo)?;
    let sha: String = Sha256::digest(source)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if parsed["source_sha256"] != sha || parsed["three_revision"] != "187" {
        return Err(io::Error::other(
            "Historical weight-normalizer source identity changed",
        ));
    }
    let mut accepted = 0;
    let mut refused = 0;
    let mut rows = Vec::new();
    for original in parsed["cases"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing historical inputs"))?
    {
        let c: Case = serde_json::from_value(original.clone()).map_err(io::Error::other)?;
        let count = c.position_count_bits.as_deref().map(bits).transpose()?;
        let weights = c
            .weights
            .iter()
            .map(|s| bits(s))
            .collect::<io::Result<Vec<_>>>()?;
        let j = c
            .joints
            .as_ref()
            .map(|j| -> io::Result<_> {
                Ok((
                    bits(&j.count_bits)?,
                    j.indices
                        .iter()
                        .map(|s| bits(s))
                        .collect::<io::Result<Vec<_>>>()?,
                ))
            })
            .transpose()?;
        let (find, norm, after) =
            match normalize(count, &weights, j.as_ref().map(|(n, v)| (*n, v.as_slice()))) {
                Ok((correction, after)) => {
                    accepted += 1;
                    (
                        json!({"result":correction}),
                        json!({"result":null}),
                        after.into_iter().map(hex).collect::<Vec<_>>(),
                    )
                }
                Err(error) => {
                    refused += 1;
                    let r = error.wire();
                    (r.clone(), r, c.weights.clone())
                }
            };
        let row = json!({"name":c.name,"position_count_bits":c.position_count_bits,"weights":c.weights,"joints":original["joints"],"find":find,"normalize":norm,"after":after});
        if row != *original {
            return Err(io::Error::other(format!(
                "Original frozen normalization differs: {}",
                row["name"]
            )));
        }
        rows.push(serde_json::to_string(&row).map_err(io::Error::other)?);
    }
    let metadata=serde_json::to_string(&json!({"schema":"m2m-weight-normalizer-oracle/v1","source_sha256":sha,"three_revision":"187"})).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        metadata
            .strip_suffix('}')
            .ok_or_else(|| io::Error::other("Missing metadata suffix"))?,
        rows.join(",\n")
    );
    if result != expected {
        return Err(io::Error::other(
            "Original frozen normalization JSON serialization differs",
        ));
    }
    if let Some(path) = output {
        let mut writer = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        writer.write_all(result.as_bytes())?;
    }
    println!(
        "{} original normalizer cases exact: {accepted} accepted, {refused} refusals",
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
    fn preserves_signed_zero_and_refuses_bad_shape() {
        let (c, after) = normalize(Some(1.0), &[0.5, -0.0, 0.0, 0.0], None)
            .ok()
            .unwrap();
        assert_eq!(c, vec![0]);
        assert_eq!(after[0], 1.0);
        assert_eq!(after[1].to_bits(), (-0.0f64).to_bits());
        assert_eq!(
            normalize(Some(1.0), &[f64::NAN], Some((0.0, &[])))
                .err()
                .unwrap()
                .code,
            "INVALID_WEIGHT_LENGTH"
        );
    }
}
