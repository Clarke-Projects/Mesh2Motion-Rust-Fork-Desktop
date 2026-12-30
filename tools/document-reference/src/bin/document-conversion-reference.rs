use m2m_wire_reference::{
    legacy_document_reference::{
        arr, bad, bits, from_bits, identity, text, validation, verify_sources,
    },
    reference_math::js_num,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-document/tests/fixtures/conversion-oracle.json";
fn modes(c: &Value) -> io::Result<(bool, bool)> {
    let k = arr(&c["keyframes"])?;
    let segments = &k[..k.len().saturating_sub(1)];
    Ok((
        segments.iter().any(|k| k["interpolation"] == json!("step")),
        segments.iter().any(|k| k["interpolation"] != json!("step")),
    ))
}
fn err(code: &str, message: String) -> Value {
    json!({"code":code,"message":message})
}
fn channel_err(code: &str, c: &Value, detail: &str) -> io::Result<Value> {
    Ok(
        json!({"code":code,"channel":c,"message":format!("{code}: {}.{}: {detail}",text(&c["bone_id"])?,text(&c["property"])?) }),
    )
}
fn precise(c: &Value, source: &Value) -> io::Result<Value> {
    let k = arr(source)?;
    for i in 1..k.len() {
        if from_bits(&k[i]["time"])? as f32 <= from_bits(&k[i - 1]["time"])? as f32 {
            return channel_err(
                "UNREPRESENTABLE_KEYFRAME_TIMES",
                c,
                &format!(
                    "keyframes {} and {i} coincide or are unordered at Float32 precision",
                    i - 1
                ),
            );
        }
    }
    Ok(Value::Null)
}
fn convert(
    row: &Value,
    trusted: &Value,
    trusted_bones: &Value,
) -> io::Result<(Value, Value, Value)> {
    let d = &row["document"];
    let channels = arr(&d["channels"])?;
    let sources = arr(&row["source_bits"])?;
    let duration = from_bits(&row["duration_bits"])?;
    if channels.len() != sources.len() {
        return Err(bad("Source bit channel count"));
    }
    let v = validation(d);
    let mut resolved = Vec::new();
    let mut tracks = Vec::new();
    if row["require_valid"] == json!(true) && v["state"] != "valid" {
        let errors = arr(&v["errors"])?
            .iter()
            .map(text)
            .collect::<io::Result<Vec<_>>>()?
            .join("; ");
        return Ok((
            json!({"error":err("INVALID_DOCUMENT",format!("cannot convert invalid AnimationDocument: {errors}"))}),
            json!(resolved),
            Value::Null,
        ));
    }
    let mut native =
        if v["state"] != json!("valid") || d["rig"] != *trusted || d["bones"] != *trusted_bones {
            Some("INVALID_DOCUMENT")
        } else {
            None
        };
    let mut names = BTreeMap::<String, String>::new();
    let mut ids = BTreeMap::<String, String>::new();
    for (c, s) in channels.iter().zip(sources) {
        let id = text(&c["bone_id"])?;
        let prop = text(&c["property"])?;
        resolved.push(id);
        let name = if let Some(seq) = row["resolver_sequence"].as_array() {
            seq.get(resolved.len() - 1).and_then(Value::as_str)
        } else {
            row["bindings"].get(id).and_then(Value::as_str)
        };
        let Some(name) = name else {
            return Ok((
                json!({"error":err("UNRESOLVED_BINDING",format!("cannot resolve bone_id \"{id}\" to a live bone name"))}),
                json!(resolved),
                Value::Null,
            ));
        };
        let (step, continuous) = modes(c)?;
        if step && continuous {
            return Ok((
                json!({"error":channel_err("UNSUPPORTED_MIXED_INTERPOLATION",c,"mixed STEP and continuous segments cannot be represented exactly by a single Three/glTF track. Preserve the document or use one interpolation mode for its outgoing segments.")?}),
                json!(resolved),
                Value::Null,
            ));
        }
        let precision = precise(c, s)?;
        if !precision.is_null() {
            return Ok((json!({"error":precision}), json!(resolved), Value::Null));
        }
        if name.is_empty() && native.is_none() {
            native = Some("INVALID_BINDING_NAME")
        }
        let conflict = names
            .insert(name.to_string(), id.to_string())
            .is_some_and(|p| p != id)
            || ids
                .insert(id.to_string(), name.to_string())
                .is_some_and(|p| p != name);
        if conflict && native.is_none() {
            native = Some("AMBIGUOUS_BINDING");
        }
        let keys = arr(&c["keyframes"])?;
        let discrete = step || keys.len() == 1 && keys[0]["interpolation"] == json!("step");
        let raw = arr(s)?;
        let mut times = Vec::new();
        let mut values = Vec::new();
        for key in raw {
            times.push((from_bits(&key["time"])? as f32).to_bits());
            for value in arr(&key["values"])? {
                let x = from_bits(value)? as f32;
                if !x.is_finite() && native.is_none() {
                    native = Some("UNREPRESENTABLE_TRACK_VALUE")
                }
                values.push(x.to_bits())
            }
        }
        if discrete
            && raw.last().is_some_and(|k| {
                from_bits(&k["time"]).is_ok_and(|t| (duration as f32) > (t as f32))
            })
        {
            times.push((duration as f32).to_bits());
            for value in arr(&raw.last().expect("checked")["values"])? {
                values.push((from_bits(value)? as f32).to_bits())
            }
        }
        tracks.push(json!({"binding_name":format!("{}{name}.{prop}",text(&row["prefix"])?),"kind":if prop=="quaternion"{"QuaternionKeyframeTrack"}else{"VectorKeyframeTrack"},"interpolation":if discrete{"step"}else if prop=="quaternion"{"slerp"}else{"linear"},"times_bits":times,"values_bits":values}));
    }
    if tracks.is_empty() {
        return Ok((
            json!({"error":err("EMPTY_CLIP","AnimationDocument has no channels; refusing to create an empty clip".into())}),
            json!(resolved),
            Value::Null,
        ));
    }
    Ok((
        json!({"name":d["clip"]["name"],"duration_bits":bits(duration),"tracks":tracks}),
        json!(resolved),
        json!(native),
    ))
}
fn sample(row: &Value) -> io::Result<Value> {
    let Some(specs) = row["samples"].as_array() else {
        return Ok(Value::Null);
    };
    let d = &row["document"];
    let channels = arr(&d["channels"])?;
    let sources = arr(&row["source_bits"])?;
    let mut result = Vec::new();
    for spec in specs {
        let t = from_bits(&spec["time"])?;
        let mut values = Vec::new();
        for (c, s) in channels.iter().zip(sources) {
            let kk = arr(&c["keyframes"])?;
            let raw = arr(s)?;
            let idx = if t <= from_bits(&raw[0]["time"])? {
                0
            } else if t >= from_bits(&raw[raw.len() - 1]["time"])? {
                raw.len() - 1
            } else {
                (0..raw.len() - 1)
                    .find(|&i| from_bits(&raw[i + 1]["time"]).is_ok_and(|x| t < x))
                    .ok_or_else(|| bad("Sample interval"))?
            };
            let a = arr(&raw[idx]["values"])?
                .iter()
                .map(from_bits)
                .collect::<io::Result<Vec<_>>>()?;
            let v = if idx + 1 == raw.len()
                || t <= from_bits(&raw[0]["time"])?
                || kk[idx]["interpolation"] == json!("step")
            {
                a
            } else {
                if kk[idx]["interpolation"] != json!("linear") {
                    return Err(bad("New pose sample requires slerp qualification"));
                }
                let start = from_bits(&raw[idx]["time"])?;
                let end = from_bits(&raw[idx + 1]["time"])?;
                let f = (t - start) / (end - start);
                let b = arr(&raw[idx + 1]["values"])?
                    .iter()
                    .map(from_bits)
                    .collect::<io::Result<Vec<_>>>()?;
                a.iter().zip(b).map(|(&a, b)| a + f * (b - a)).collect()
            };
            let bone = arr(&d["bones"])?
                .iter()
                .find(|b| b["id"] == c["bone_id"])
                .ok_or_else(|| bad("Sample bone"))?;
            values.push(json!({"bone_id":c["bone_id"],"index":bone["index"],"property":c["property"],"values":v.into_iter().map(js_num).collect::<io::Result<Vec<_>>>()?}));
        }
        result.push(json!({"time":spec["time"],"values":values}));
    }
    Ok(json!(result))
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
            "Usage: document-conversion-reference [repo] [fresh output JSON]",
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
            "conversion",
            "poseEvaluation",
        ],
    )?;
    let (trusted, bones) = identity("human", arr(&data["rest"])?)?;
    if trusted != data["trusted_rig"] {
        return Err(bad("Trusted rig identity differs"));
    }
    let mut rebuilt = Vec::new();
    let mut count = 0;
    let mut divergent = 0;
    for mut row in arr(&data["cases"])?.iter().cloned() {
        let (expected, resolved, native) = convert(&row, &trusted, &bones)?;
        let channels = arr(&row["document"]["channels"])?;
        let mixed = channels
            .iter()
            .map(modes)
            .collect::<io::Result<Vec<_>>>()?
            .iter()
            .any(|(a, b)| *a && *b);
        let precision = channels
            .iter()
            .zip(arr(&row["source_bits"])?)
            .map(|(c, s)| precise(c, s))
            .collect::<io::Result<Vec<_>>>()?;
        let samples = sample(&row)?;
        for (field, v) in [
            ("expected", expected),
            ("resolved", resolved),
            ("native_error", native),
            ("mixed", json!(mixed)),
            ("precision", json!(precision)),
            ("samples", samples),
        ] {
            if row[field] != v {
                return Err(bad(format!(
                    "Conversion {} {field} differs: Rust {v}, original {}",
                    row["name"], row[field]
                )));
            }
            row[field] = v;
        }
        if !row["native_error"].is_null() {
            divergent += 1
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
        return Err(bad("Conversion JSON bytes differ"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!("{count} original document conversion cases exact; {divergent} intentional native divergences");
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
