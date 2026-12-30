//! Independent set-based IEEE-754 frame schedule reference. The immutable
//! original JS-generated input bit patterns are the input, never its outputs.
//! No production Rust frame_times or frontend source implementation is called.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-document/tests/fixtures/frame-schedule-oracle.json";
const MAX_INTERVALS: f64 = 1_000_000.0;
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    Invalid,
    Unrepresentable,
    Limit,
}
fn represented(duration: f64, fps: f64) -> Result<Vec<u32>, Refusal> {
    if !(duration >= 0.0 && duration.is_finite() && fps > 0.0 && fps.is_finite()) {
        return Err(Refusal::Invalid);
    }
    let endpoint = duration as f32;
    if !endpoint.is_finite() || (duration > 0.0 && endpoint == 0.0) {
        return Err(Refusal::Unrepresentable);
    }
    let theoretical = (duration * fps).ceil();
    let intervals = if duration == 0.0 {
        0.0
    } else {
        theoretical.max(1.0)
    };
    if !intervals.is_finite() || intervals > MAX_INTERVALS {
        return Err(Refusal::Limit);
    }
    // The reference is set membership rather than the production streaming
    // previous-time comparison: collect represented grid points, sort their
    // nonnegative IEEE encodings, and deduplicate, then compare full-byte hash.
    let mut set = Vec::with_capacity(intervals as usize + 1);
    set.push(0u32);
    for k in 1..intervals as usize {
        let t = (k as f64 / fps) as f32;
        if t > 0.0 && t < endpoint {
            set.push(t.to_bits());
        }
    }
    if endpoint > 0.0 {
        set.push(endpoint.to_bits());
    }
    set.sort_unstable();
    set.dedup();
    Ok(set)
}
fn refusal(error: &Refusal, retarget: bool) -> Value {
    let operation = if retarget { "Retarget bake" } else { "Remix" };
    let context = if retarget { "Retarget" } else { "Remix" };
    let error = match error {
        Refusal::Invalid => {
            format!("{operation} requires a finite nonnegative duration and positive frame rate")
        }
        Refusal::Unrepresentable => {
            format!("{context} duration is not representable in Float32 keyframe times")
        }
        Refusal::Limit => format!("{operation} exceeds the supported frame count"),
    };
    json!({"error":error})
}
fn success(bits: &[u32]) -> Value {
    let mut digest = Sha256::new();
    for b in bits {
        digest.update(b.to_le_bytes());
    }
    let sha: String = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let recorded = if bits.len() <= 512 {
        json!(bits)
    } else {
        Value::Null
    };
    json!({"length":bits.len(),"sha256":sha,"bits":recorded,"first_bits":bits.first(),"last_bits":bits.last()})
}
fn f64_bits(hex: &str) -> io::Result<f64> {
    if hex.len() != 16 || !hex.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return Err(io::Error::other("Invalid historical f64 bits"));
    }
    let mut b = [0u8; 8];
    for (i, v) in b.iter_mut().enumerate() {
        *v = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).map_err(io::Error::other)?;
    }
    Ok(f64::from_le_bytes(b))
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
            "usage: frame-schedule-reference [repo-root [new-output-file]]",
        ));
    }
    let original = fs::read_to_string(repo.join(FIXTURE))?;
    let parsed: Value = serde_json::from_str(&original).map_err(io::Error::other)?;
    let mut result = Vec::new();
    let mut accepted = 0;
    let mut refused = 0;
    for c in parsed["cases"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing original inputs"))?
    {
        let name = c["name"]
            .as_str()
            .ok_or_else(|| io::Error::other("Missing original case identity"))?;
        let d = c["duration_bits"]
            .as_str()
            .ok_or_else(|| io::Error::other("Missing original duration bits"))?;
        let f = c["fps_bits"]
            .as_str()
            .ok_or_else(|| io::Error::other("Missing original FPS bits"))?;
        let (remix, retarget) = match represented(f64_bits(d)?, f64_bits(f)?) {
            Ok(bits) => {
                accepted += 1;
                let r = success(&bits);
                (r.clone(), r)
            }
            Err(e) => {
                refused += 1;
                (refusal(&e, false), refusal(&e, true))
            }
        };
        if remix != c["remix"] || retarget != c["retarget"] {
            return Err(io::Error::other(format!(
                "Original frozen frame schedule differs: {name}"
            )));
        }
        result.push(
            json!({"name":name,"duration_bits":d,"fps_bits":f,"remix":remix,"retarget":retarget}),
        );
    }
    let regenerated = format!(
        "{}\n",
        serde_json::to_string_pretty(
            &json!({"schema":"m2m-frame-schedule-oracle/v1","cases":result})
        )
        .map_err(io::Error::other)?
    );
    if regenerated != original {
        return Err(io::Error::other(
            "Original frozen frame oracle serialization differs",
        ));
    }
    if let Some(path) = output {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        f.write_all(regenerated.as_bytes())?;
    }
    println!("{} original frame schedule inputs exact: {accepted} accepted, {refused} refusals; full Float32 byte hashes match",result.len());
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
    fn set_order_dedup_and_refusals() {
        assert_eq!(represented(-0.0, 30.0), Ok(vec![0]));
        assert_eq!(represented(0.1, 10.0), Ok(vec![0, 0.1f32.to_bits()]));
        assert_eq!(represented(f64::NAN, -1.0), Err(Refusal::Invalid));
        assert_eq!(
            represented(f64::MAX, f64::MAX),
            Err(Refusal::Unrepresentable)
        );
        assert_eq!(represented(1.0, 1_000_001.0), Err(Refusal::Limit));
        assert_eq!(
            f64_bits("0000000000000080").unwrap().to_bits(),
            (-0.0f64).to_bits()
        );
    }
}
