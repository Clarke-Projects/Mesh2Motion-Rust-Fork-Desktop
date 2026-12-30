//! Independent ordered legacy rig signatures from actual historical rest bits.
//! Production m2m-document and m2m-numeric are deliberately not dependencies.
use m2m_wire_reference::reference_math::fixed_legacy as fixed;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-document/tests/fixtures/rig-identity-oracle.json";
const SOURCE: &str = "reference/legacy/oracle-source/document/rigIdentity.ts.txt";
const OLD_RIG_SOURCE_HASH: &str =
    "25513b9c1f6b34281dd7a0da80b82c1826da4e1fb2cc46c19130297bdaf52a37";
const HASH_SOURCE: &str = "reference/legacy/oracle-source/document/sha256.ts.txt";
const OLD_HASH: &str = "f97fa26b30befaa1466a8811e10a48f4bda62f17635bc1883952210676643abb";
fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
fn sha(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|n| format!("{n:02x}"))
        .collect()
}
fn string(v: &Value) -> io::Result<&str> {
    v.as_str().ok_or_else(|| bad("Expected string"))
}
fn array(v: &Value) -> io::Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| bad("Expected array"))
}
fn number(s: &Value) -> io::Result<f64> {
    u64::from_str_radix(string(s)?, 16)
        .map(f64::from_bits)
        .map_err(io::Error::other)
}
fn historical_hash(repo: &Path) -> io::Result<String> {
    let hash = sha(&fs::read(repo.join(HASH_SOURCE))?);
    if hash != OLD_HASH {
        return Err(bad("Historical digest source identity differs"));
    }
    Ok(hash)
}
fn historical_rig_source(repo: &Path) -> io::Result<String> {
    let hash = sha(&fs::read(repo.join(SOURCE))?);
    if hash != OLD_RIG_SOURCE_HASH {
        return Err(bad("Historical rig identity TypeScript source differs"));
    }
    Ok(hash)
}
fn signature(bones: &[Value]) -> io::Result<String> {
    let mut lines = Vec::new();
    for b in bones {
        let name = string(&b["name"])?;
        let parent = b["parent"].as_i64().unwrap_or(-1);
        let mut fields = vec![name.to_owned(), parent.to_string()];
        for (field, size) in [("position", 3), ("quaternion", 4), ("scale", 3)] {
            let values = array(&b["rest"][field])?;
            if values.len() != size {
                return Err(bad("Rest shape"));
            }
            for v in values {
                fields.push(fixed(number(v)?))
            }
        }
        lines.push(fields.join("|"));
    }
    Ok(lines.join("\n"))
}
fn identities(identifier: &str, bones: &[Value]) -> io::Result<Value> {
    let rows=bones.iter().enumerate().map(|(i,b)|{
  let parent=b["parent"].as_u64().map(|j|format!("{identifier}:bone:{j:03}"));
  Ok(json!({"id":format!("{identifier}:bone:{i:03}"),"display_name":string(&b["name"])?,"index":i,"parent_id":parent}))
 }).collect::<io::Result<Vec<_>>>()?;
    Ok(json!(rows))
}
fn admission(identifier: &str, bones: &[Value]) -> io::Result<Option<&'static str>> {
    if identifier.is_empty() || identifier.len() > 1024 {
        return Ok(Some("InvalidIdentifier"));
    }
    if bones.len() > 256 {
        return Ok(Some("BoneLimit"));
    }
    for b in bones {
        let name = string(&b["name"])?;
        if name.len() > 1024 {
            return Ok(Some("NameLimit"));
        }
        if name.contains(['|', '\n']) {
            return Ok(Some("AmbiguousName"));
        }
        for field in ["position", "quaternion", "scale"] {
            for value in array(&b["rest"][field])? {
                let n = number(value)?;
                if !n.is_finite() || n.abs() >= 1e21 {
                    return Ok(Some("UnsupportedRestValue"));
                }
            }
        }
    }
    Ok(None)
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let output = args.next();
    if args.next().is_some() {
        return Err(bad("Usage: rig-identity-reference [repo] [new-output]"));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let data: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    let zero = "0000000000000000";
    let negzero = "8000000000000000";
    let one = "3ff0000000000000";
    let inverse = json!({"position":[zero,zero,zero],"quaternion":[zero,zero,zero,one],"scale":[one,one,one]});
    let fallback = json!({"position":[negzero,negzero,negzero],"quaternion":[zero,zero,zero,one],"scale":[one,one,one]});
    let a = signature(&[json!({"name":"","parent":null,"rest":inverse})])?;
    let b = signature(&[json!({"name":"","parent":null,"rest":fallback})])?;
    if a != b {
        return Err(bad("Zero branch differs"));
    }
    let header = json!({"zeroBranches":{"inverse":inverse,"fallback":fallback,"fingerprint":sha(a.as_bytes())},"schema":"m2m-rig-identity-oracle/v1","source_sha256":historical_rig_source(&repo)?,"hash_source_sha256":historical_hash(&repo)?,"three_revision":"187"});
    for (k, v) in header.as_object().ok_or_else(|| bad("Header"))? {
        if &data[k] != v {
            return Err(bad(format!("Header differs: {k}")));
        }
    }
    let cases = array(&data["cases"])?;
    let mut rebuilt = Vec::new();
    let mut count = 0;
    let mut refused = 0;
    for original in cases {
        let bones = array(&original["bones"])?;
        let identifier = string(&original["identifier"])?;
        let sig = signature(bones)?;
        let hash = sha(sig.as_bytes());
        if !original["provenance"].is_null() && original["provenance"]["fingerprint"] != json!(hash)
        {
            return Err(bad("Prior native catalog fingerprint differs"));
        }
        let native = admission(identifier, bones)?;
        if native.is_some() {
            refused += 1
        }
        let mut out = original.clone();
        out["signature"] = json!(sig);
        out["fingerprint"] = json!(hash);
        out["identities"] = identities(identifier, bones)?;
        out["rejected"] = json!(native);
        if &out != original {
            return Err(bad(format!("Rig identity mismatch: {}", original["name"])));
        }
        count += bones.len();
        rebuilt.push(serde_json::to_string(&out).map_err(io::Error::other)?);
    }
    let header = serde_json::to_string(&header).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        header
            .strip_suffix('}')
            .ok_or_else(|| bad("Header suffix"))?,
        rebuilt.join(",\n")
    );
    if result != frozen {
        return Err(bad("Historical rig identity JSON bytes differ"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!(
        "{} original rig identity cases exact: {count} bones, {refused} refusals",
        cases.len()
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
    fn fixed_ties_signed_zero() {
        assert_eq!(fixed(0.0078125), "0.007813");
        assert_eq!(fixed(-0.), "0.000000");
        assert_eq!(fixed(-f64::from_bits(1)), "-0.000000");
        assert_eq!(fixed(1e21), "1e+21");
        assert_eq!(fixed(f64::NAN), "NaN");
    }
}
