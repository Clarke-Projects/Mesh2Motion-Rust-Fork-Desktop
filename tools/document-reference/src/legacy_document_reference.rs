//! Independent deterministic historical document validation/constructors used
//! for reference fixtures, not the current native document implementation.
use crate::reference_math::{fixed_legacy, js_num};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, fs, io, path::Path};
const OLD_HASH: &str = "f97fa26b30befaa1466a8811e10a48f4bda62f17635bc1883952210676643abb";
pub fn bad(s: impl Into<String>) -> io::Error {
    io::Error::other(s.into())
}
pub fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub fn text(v: &Value) -> io::Result<&str> {
    v.as_str().ok_or_else(|| bad("Expected string"))
}
pub fn arr(v: &Value) -> io::Result<&[Value]> {
    v.as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| bad("Expected array"))
}
pub fn number(v: &Value) -> io::Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| bad("Expected finite number"))
}
pub fn from_bits(v: &Value) -> io::Result<f64> {
    u64::from_str_radix(text(v)?, 16)
        .map(f64::from_bits)
        .map_err(io::Error::other)
}
pub fn bits(v: f64) -> String {
    format!("{:016x}", v.to_bits())
}
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(|c:char|matches!(c,'\u{9}'..='\u{d}'|'\u{20}'|'\u{a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'))
}
pub fn verify_sources(repo: &Path, metadata: &Value, files: &[&str]) -> io::Result<()> {
    if metadata["three_revision"] != json!("187") {
        return Err(bad("Unexpected Three revision"));
    }
    for &name in files {
        let path = format!("reference/legacy/oracle-source/document/{name}.ts.txt");
        let hash = sha(&fs::read(repo.join(&path))?);
        if name == "sha256" && hash != OLD_HASH {
            return Err(bad("Historical digest source identity differs"));
        }
        if metadata["source_sha256"][name] != json!(hash) {
            return Err(bad(format!("Historical source changed: {name}")));
        }
    }
    Ok(())
}
pub fn identity(identifier: &str, bones: &[Value]) -> io::Result<(Value, Value)> {
    let mut signature = Vec::new();
    let mut ids = Vec::new();
    for (i, b) in bones.iter().enumerate() {
        let name = text(&b["name"])?;
        let parent = b["parent"].as_i64().unwrap_or(-1);
        let mut tokens = vec![name.to_owned(), parent.to_string()];
        for (field, size) in [("position", 3), ("quaternion", 4), ("scale", 3)] {
            let v = arr(&b["rest"][field])?;
            if v.len() != size {
                return Err(bad("Rest shape"));
            }
            for n in v {
                tokens.push(fixed_legacy(number(n)?))
            }
        }
        signature.push(tokens.join("|"));
        ids.push(json!({"id":format!("{identifier}:bone:{i:03}"),"display_name":name,"index":i,"parent_id":b["parent"].as_u64().map(|p|format!("{identifier}:bone:{p:03}"))}));
    }
    Ok((
        json!({"identifier":identifier,"fingerprint":sha(signature.join("\n").as_bytes())}),
        json!(ids),
    ))
}
fn finite(v: &Value) -> bool {
    v.as_f64().is_some_and(f64::is_finite)
}
fn norm4(v: &[Value]) -> Option<f64> {
    let q = v.iter().map(Value::as_f64).collect::<Option<Vec<_>>>()?;
    if q.len() != 4 {
        return None;
    }
    Some((q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt())
}
fn dims(p: &str) -> Option<usize> {
    match p {
        "position" | "scale" => Some(3),
        "quaternion" => Some(4),
        _ => None,
    }
}
pub fn validation(d: &Value) -> Value {
    let mut errors = Vec::new();
    if d["schema_version"] != json!("animation-document/v1") {
        errors.push(format!(
            "schema_version: expected \"animation-document/v1\", got \"{}\"",
            d["schema_version"].as_str().unwrap_or("undefined")
        ))
    }
    if d["clip"]["name"]
        .as_str()
        .is_none_or(|s| js_trim(s).is_empty())
    {
        errors.push("clip.name: empty clip name".into())
    }
    let duration = d["clip"]["duration_seconds"].as_f64().unwrap_or(f64::NAN);
    if !duration.is_finite() || duration <= 0. || duration > 3600. {
        errors.push("clip.duration_seconds: out of bounds".into())
    }
    if d["revision"].as_f64().is_none_or(|n| {
        !n.is_finite() || n.fract() != 0. || !(1. ..=9007199254740991.).contains(&n)
    }) {
        errors.push("revision: must be a positive integer".into())
    }
    let bones = d["bones"].as_array();
    if bones.is_none_or(Vec::is_empty) {
        errors.push("bones: no bones defined".into());
        return json!({"state":"invalid","errors":errors});
    }
    let bones = bones.expect("checked");
    if bones.len() > 256 {
        errors.push(format!("bones: {} exceeds limit 256", bones.len()))
    }
    let mut ids = BTreeSet::new();
    let mut indices = BTreeSet::new();
    for (i, b) in bones.iter().enumerate() {
        let id = b["id"].as_str().unwrap_or("");
        if id.is_empty() {
            errors.push(format!("bones[{i}]: empty id"))
        } else if !ids.insert(id) {
            errors.push(format!("bones[{i}]: duplicate id \"{id}\""))
        }
        ids.insert(id);
        let v = b["index"].as_i64();
        if v.is_none_or(|n| n < 0 || !indices.insert(n)) {
            errors.push(format!(
                "bones[{i}]: invalid or duplicate skeleton index {}",
                b["index"]
            ))
        }
        if let Some(parent) = b["parent_id"].as_str().filter(|p| !p.is_empty()) {
            if parent == id {
                errors.push(format!("bones[{i}]: self-parent"))
            } else if !bones.iter().any(|b| b["id"] == json!(parent)) {
                errors.push(format!("bones[{i}]: unknown parent_id \"{parent}\""))
            }
        }
    }
    if bones.len() <= 256 && ids.len() == bones.len() && !ids.contains("") {
        let cycle = bones.iter().any(|b| {
            let mut seen = BTreeSet::new();
            let mut current = b["id"].as_str().unwrap_or("");
            loop {
                if !seen.insert(current) {
                    break true;
                }
                let Some(b) = bones.iter().find(|b| b["id"] == json!(current)) else {
                    break false;
                };
                let Some(p) = b["parent_id"]
                    .as_str()
                    .filter(|p| !p.is_empty() && *p != current)
                else {
                    break false;
                };
                current = p;
            }
        });
        if cycle {
            errors.push("bone catalog contains parent cycle".into())
        }
    }
    if let Some(rest) = d.get("rest_transforms") {
        if rest.as_array().is_none_or(|v| v.len() != bones.len()) {
            errors.push("rest_transforms: one transform per bone is required".into())
        } else if !rest.as_array().expect("checked").iter().all(|r| {
            [("position", 3), ("quaternion", 4), ("scale", 3)]
                .iter()
                .all(|(p, n)| {
                    r[*p]
                        .as_array()
                        .is_some_and(|v| v.len() == *n && v.iter().all(finite))
                })
                && r["quaternion"]
                    .as_array()
                    .and_then(|v| norm4(v))
                    .is_some_and(|n| (n - 1.).abs() <= 1e-4)
        }) {
            errors.push("rest_transforms: invalid or non-finite bind pose".into())
        }
    }
    if let Some(channels) = d["channels"].as_array() {
        if channels.len() > 512 {
            errors.push(format!("channels: {} exceeds limit 512", channels.len()))
        }
        let mut keys = BTreeSet::new();
        let mut total = 0;
        for c in channels {
            let id = c["bone_id"].as_str().unwrap_or("");
            let prop = c["property"].as_str().unwrap_or("undefined");
            if !id.is_empty() && dims(prop).is_some() && !keys.insert((id, prop)) {
                errors.push("duplicate channel".into())
            }
            if id.is_empty() {
                errors.push("channel: empty bone_id".into())
            } else if !ids.contains(id) {
                errors.push(format!("channel: unknown bone_id \"{id}\""))
            }
            let Some(dim) = dims(prop) else {
                errors.push(format!("channel: invalid property \"{prop}\""));
                continue;
            };
            let Some(frames) = c["keyframes"].as_array().filter(|v| !v.is_empty()) else {
                errors.push(format!("channel {id}.{prop}: no keyframes"));
                continue;
            };
            total += frames.len();
            let mut previous = f64::NEG_INFINITY;
            for (i, k) in frames.iter().enumerate() {
                let label = format!("channel {id}.{prop} keyframe {i}");
                if let Some(t) = k["time_seconds"].as_f64().filter(|v| v.is_finite()) {
                    if t < 0. {
                        errors.push(format!("{label}: negative time"))
                    }
                    if t > duration {
                        errors.push(format!("{label}: time exceeds clip duration"))
                    }
                    if t <= previous {
                        errors.push(format!("{label}: time not strictly increasing"))
                    }
                    previous = t;
                } else {
                    errors.push(format!("{label}: non-finite time"))
                }
                if let Some(v) = k["values"].as_array().filter(|v| v.len() == dim) {
                    for (i, value) in v.iter().enumerate() {
                        if !finite(value) {
                            errors.push(format!("{label}: non-finite value at index {i}"))
                        }
                    }
                    if prop == "quaternion" {
                        if let Some(n) = norm4(v).filter(|n| n.is_finite() && *n > 0.) {
                            if (n - 1.).abs() > 1e-4 {
                                errors.push(format!("{label}: quaternion must be normalized"))
                            }
                        } else {
                            errors.push(format!("{label}: zero-length quaternion"))
                        }
                    }
                } else {
                    let got = k["values"]
                        .as_array()
                        .map_or_else(|| "none".into(), |v| v.len().to_string());
                    errors.push(format!("{label}: expected {dim} values, got {got}"))
                }
                let mode = k["interpolation"].as_str().unwrap_or("undefined");
                if !matches!(mode, "linear" | "step" | "slerp") {
                    errors.push(format!("{label}: invalid interpolation \"{mode}\""))
                } else if prop == "quaternion" && mode == "linear" {
                    errors.push(format!(
                        "{label}: quaternion interpolation must be slerp or step"
                    ))
                } else if prop != "quaternion" && mode == "slerp" {
                    errors.push(format!(
                        "{label}: slerp is only valid for quaternion channels"
                    ))
                }
            }
        }
        if total > 4096 {
            errors.push(format!("channels: {total} keyframes exceeds limit 4096"))
        }
    } else {
        errors.push("channels: not an array".into())
    }
    json!({"state":if errors.is_empty(){"valid"}else{"invalid"},"errors":errors})
}
pub fn create(identifier: &str, bones: &[Value], name: &str, duration: f64) -> io::Result<Value> {
    let (rig, bones) = identity(identifier, bones)?;
    let seconds = if duration.is_finite() {
        js_num(duration)?
    } else {
        Value::Null
    };
    let mut d = json!({"schema_version":"animation-document/v1","rig":rig,"bones":bones,"clip":{"name":name,"duration_seconds":seconds},"channels":[],"revision":1,"validation":{"state":"draft","errors":[]}});
    d["validation"] = validation(&d);
    Ok(d)
}
pub fn replace_channel(d: &Value, channel: &Value) -> io::Result<Value> {
    let mut out = d.clone();
    let mut channels = arr(&d["channels"])?
        .iter()
        .filter(|c| c["bone_id"] != channel["bone_id"] || c["property"] != channel["property"])
        .cloned()
        .collect::<Vec<_>>();
    channels.push(channel.clone());
    out["channels"] = json!(channels);
    out["validation"] = validation(&out);
    Ok(out)
}
