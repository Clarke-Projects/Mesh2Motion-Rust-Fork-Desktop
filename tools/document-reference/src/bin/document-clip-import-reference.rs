use m2m_wire_reference::{
    legacy_document_reference::{
        arr, bad, bits, from_bits, identity, replace_channel, text, validation, verify_sources,
    },
    reference_math::js_num,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-document/tests/fixtures/clip-import-oracle.json";
fn raw(v: &Value) -> io::Result<Vec<f64>> {
    arr(v)?
        .iter()
        .map(|n| {
            n.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .map(|n| f64::from(f32::from_bits(n)))
                .ok_or_else(|| bad("Expected Float32 bit word"))
        })
        .collect()
}
fn value(x: f64) -> io::Result<Value> {
    if x.is_finite() {
        js_num(x)
    } else {
        Ok(Value::Null)
    }
}
fn normalize(q: &[f64]) -> Result<Vec<f64>, String> {
    let [x, y, z, w] = <[f64; 4]>::try_from(q)
        .map_err(|_| format!("quaternion must have 4 values, got {}", q.len()))?;
    let n = (x * x + y * y + z * z + w * w).sqrt();
    if !n.is_finite() || n == 0. {
        return Err("cannot normalize a zero-length or non-finite quaternion".into());
    }
    Ok(vec![x / n, y / n, z / n, w / n])
}
fn parsed(name: &str) -> Option<(&str, &str)> {
    ["quaternion", "position", "scale"]
        .into_iter()
        .find_map(|p| name.strip_suffix(&format!(".{p}")).map(|b| (p, b)))
}
fn matches(name: &str, display: &str) -> bool {
    name == display || name.ends_with(display) || name.contains(&format!("[{display}]"))
}
fn clamp(t: f64, d: f64) -> f64 {
    if t.is_nan() || d.is_nan() {
        f64::from_bits(0xfff8000000000000)
    } else {
        t.max(0.).min(d)
    }
}
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::from_bits(0xfff8000000000000)
    } else {
        a.max(b)
    }
}
type LegacyKeys = Result<(Vec<Value>, Vec<Value>), String>;
fn keys(prop: &str, track: &Value, duration: f64) -> io::Result<LegacyKeys> {
    let times = raw(&track["times"])?;
    let values = raw(&track["values"])?;
    let arity = if prop == "quaternion" { 4 } else { 3 };
    let mut groups: Vec<(f64, Vec<f64>)> = Vec::new();
    for (i, t) in times.iter().enumerate() {
        let time = clamp(*t, duration);
        let Some(v) = values.get(i * arity..i * arity + arity) else {
            continue;
        };
        let time = if time == 0. { 0. } else { time };
        if let Some(old) = groups
            .iter_mut()
            .find(|(t, _)| *t == time || t.is_nan() && time.is_nan())
        {
            old.1 = v.to_vec()
        } else {
            groups.push((time, v.to_vec()))
        }
    }
    // Stable JS sort where NaN comparator is equality.
    for i in 1..groups.len() {
        let mut j = i;
        while j > 0 && groups[j].0 < groups[j - 1].0 {
            groups.swap(j, j - 1);
            j -= 1
        }
    }
    let mode = if track["interpolation"] == json!("discrete") {
        "step"
    } else if prop == "quaternion" {
        "slerp"
    } else {
        "linear"
    };
    let mut frames = Vec::new();
    let mut bits_out = Vec::new();
    for (t, v) in groups {
        let v = if prop == "quaternion" {
            match normalize(&v) {
                Ok(v) => v,
                Err(e) => return Ok(Err(e)),
            }
        } else {
            v
        };
        frames.push(json!({"time_seconds":value(t)?,"values":v.iter().map(|&v|value(v)).collect::<io::Result<Vec<_>>>()?,"interpolation":mode}));
        bits_out.push(json!({"time":bits(t),"values":v.into_iter().map(bits).collect::<Vec<_>>()}));
    }
    Ok(Ok((frames, bits_out)))
}
fn historical(row: &Value) -> io::Result<Value> {
    let duration = js_max(from_bits(&row["duration_bits"])?, 0.001);
    let name = text(&row["clip_name"])?;
    let name = if name.is_empty() {
        text(&row["source_name"])?
    } else {
        name
    };
    let mut doc = row["template"].clone();
    doc["clip"] = json!({"name":format!("{name} (imported)"),"duration_seconds":value(duration)?});
    doc["channels"] = json!([]);
    doc["revision"] = json!(1);
    let mut imported = 0;
    let mut skipped = Vec::new();
    let mut bit_rows: Vec<(String, String, Value)> = Vec::new();
    for track in arr(&row["tracks"])? {
        let name = text(&track["name"])?;
        let Some((prop, source_name)) = parsed(name) else {
            skipped.push(name);
            continue;
        };
        let Some(b) = arr(&doc["bones"])?.iter().find(|b| {
            b["display_name"]
                .as_str()
                .is_some_and(|s| matches(source_name, s))
        }) else {
            skipped.push(name);
            continue;
        };
        let id = text(&b["id"])?.to_owned();
        let (frames, bits) = match keys(prop, track, duration)? {
            Ok(x) => x,
            Err(e) => return Ok(json!({"error":e})),
        };
        let channel = json!({"bone_id":id,"property":prop,"keyframes":frames});
        doc = replace_channel(&doc, &channel)?;
        bit_rows.retain(|(old, p, _)| old != &id || p != prop);
        bit_rows.push((id, prop.to_owned(), json!(bits)));
        imported += 1;
    }
    Ok(
        json!({"document":doc,"report":{"imported":imported,"skipped":skipped},"clip_duration_bits":bits(duration),"key_bits":bit_rows.into_iter().map(|(_,_,v)|v).collect::<Vec<_>>() }),
    )
}
fn native(row: &Value, trusted: &Value, bones: &Value) -> io::Result<(Value, Value, Value)> {
    let duration = from_bits(&row["duration_bits"])?;
    let template = &row["template"];
    if !duration.is_finite() || !(0. ..=3600.).contains(&duration) {
        return Ok((json!("InvalidClipDuration"), Value::Null, Value::Null));
    }
    if template["rig"] != *trusted || template["bones"] != *bones {
        return Ok((json!("UntrustedTemplate"), Value::Null, Value::Null));
    }
    if template.get("rest_transforms").is_some()
        && template["rest_transforms"]
            .as_array()
            .is_none_or(|v| v.len() != arr(bones).map_or(0, <[Value]>::len))
    {
        return Ok((json!("InvalidDocument"), Value::Null, Value::Null));
    }
    let label = |code: &str, i: usize| Ok((json!(code), json!(i), Value::Null));
    for (i, track) in arr(&row["tracks"])?.iter().enumerate() {
        let Some((prop, source)) = parsed(text(&track["name"])?) else {
            continue;
        };
        let candidates = arr(bones)?
            .iter()
            .filter(|b| {
                b["display_name"]
                    .as_str()
                    .is_some_and(|s| matches(source, s))
            })
            .collect::<Vec<_>>();
        let claims = arr(&row["bindings"])?
            .iter()
            .filter(|b| b["source_bone_name"] == json!(source))
            .collect::<Vec<_>>();
        if candidates.len() > 1 || claims.len() > 1 {
            return label("AmbiguousBinding", i);
        }
        if candidates.is_empty() {
            if !claims.is_empty() {
                return label("BindingMismatch", i);
            }
            continue;
        }
        if claims.is_empty() {
            return label("UnqualifiedBinding", i);
        }
        if claims[0]["bone_id"] != candidates[0]["id"] {
            return label("BindingMismatch", i);
        }
        let times = raw(&track["times"])?;
        let values = raw(&track["values"])?;
        let arity = if prop == "quaternion" { 4 } else { 3 };
        let kind = if prop == "quaternion" {
            "quaternion"
        } else {
            "vector"
        };
        if times.is_empty() || values.len() != arity * times.len() || track["kind"] != json!(kind) {
            return label("InvalidTrackShape", i);
        }
        if times.iter().chain(&values).any(|x| !x.is_finite()) {
            return label("NonFiniteTrack", i);
        }
        if !matches!(track["interpolation"].as_str(), Some("linear" | "discrete")) {
            return label("UnsupportedInterpolation", i);
        }
        if prop == "quaternion" && keys(prop, track, js_max(duration, 0.001))?.is_err() {
            return label("InvalidQuaternion", i);
        }
    }
    let legacy = historical(row)?;
    let native_validation = if legacy.get("document").is_some()
        && legacy["document"]["validation"] != validation(&legacy["document"])
    {
        validation(&legacy["document"])["state"].clone()
    } else {
        Value::Null
    };
    Ok((Value::Null, Value::Null, native_validation))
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
            "Usage: document-clip-import-reference [repo] [fresh output JSON]",
        ));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let data: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    verify_sources(
        &repo,
        &data,
        &[
            "types",
            "sha256",
            "rigIdentity",
            "validation",
            "create",
            "conventions",
            "clipImport",
        ],
    )?;
    let (trusted, bones) = identity("human", arr(&data["rest"])?)?;
    if trusted != data["trusted_rig"] {
        return Err(bad("Trusted import rig differs"));
    }
    let mut rebuilt = Vec::new();
    let mut refused = 0;
    let mut count = 0;
    for mut row in arr(&data["cases"])?.iter().cloned() {
        let expected = historical(&row)?;
        let (error, track, native_validation) = native(&row, &trusted, &bones)?;
        for (field, v) in [
            ("expected", expected),
            ("native_error", error),
            ("error_track", track),
            ("native_validation", native_validation),
        ] {
            if row[field] != v {
                return Err(bad(format!(
                    "Clip import {} {field} differs: Rust {v}, original {}",
                    row["name"], row[field]
                )));
            }
            row[field] = v
        }
        if !row["native_error"].is_null() {
            refused += 1
        }
        count += 1;
        rebuilt.push(serde_json::to_string(&row).map_err(io::Error::other)?);
    }
    let mut header = data.as_object().ok_or_else(|| bad("Metadata"))?.clone();
    header.shift_remove("cases");
    let header = serde_json::to_string(&header).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        header
            .strip_suffix('}')
            .ok_or_else(|| bad("Metadata suffix"))?,
        rebuilt.join(",\n")
    );
    if result != frozen {
        return Err(bad("Clip import JSON bytes differ"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!("{count} original clip import cases exact; {refused} native refusals");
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
