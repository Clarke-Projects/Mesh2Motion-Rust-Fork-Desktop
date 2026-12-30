use m2m_wire_reference::legacy_document_reference::{
    arr, bad, create, from_bits, replace_channel, text, verify_sources,
};
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-document/tests/fixtures/create-oracle.json";
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let output = args.next();
    if args.next().is_some() {
        return Err(bad(
            "Usage: document-create-reference [repo] [fresh output JSON]",
        ));
    }
    let frozen = fs::read_to_string(repo.join(FIXTURE))?;
    let data: Value = serde_json::from_str(&frozen).map_err(io::Error::other)?;
    verify_sources(
        &repo,
        &data,
        &["types", "sha256", "rigIdentity", "validation", "create"],
    )?;
    let mut creation = Vec::new();
    let mut trusted = Vec::new();
    for mut row in arr(&data["creation"])?.iter().cloned() {
        let bones = arr(&row["bones"])?;
        let identifier = text(&row["rig"])?;
        let name = text(&row["clip"])?;
        let out = create(identifier, bones, name, from_bits(&row["duration_bits"])?)?;
        if out != row["expected"] {
            return Err(bad(format!("Creation {} differs: {}", row["name"], out)));
        }
        let refusal = bones
            .iter()
            .any(|b| b["name"].as_str().is_some_and(|n| n.contains(['|', '\n'])))
            .then_some("AmbiguousName");
        let native_state = (out["validation"]["state"] == json!("valid") && name.trim().is_empty())
            .then_some("invalid");
        if json!(refusal) != row["native_refusal"] || json!(native_state) != row["native_state"] {
            return Err(bad("Historical native divergence mismatch"));
        }
        if !trusted
            .iter()
            .any(|v: &Value| v["rig"]["identifier"] == json!(identifier))
        {
            trusted.push(out.clone())
        }
        row["expected"] = out;
        creation.push(row);
    }
    let mut edits = Vec::new();
    for mut row in arr(&data["edits"])?.iter().cloned() {
        let out = replace_channel(&row["input"], &row["channel"])?;
        if out != row["expected"] {
            return Err(bad(format!("Edit {} differs: {}", row["name"], out)));
        }
        let base = trusted
            .iter()
            .find(|v| v["rig"]["identifier"] == row["trusted_rig"])
            .ok_or_else(|| bad("Missing trusted rig"))?;
        let native_state = (out["validation"]["state"] == json!("valid")
            && (out["rig"] != base["rig"]
                || out["bones"] != base["bones"]
                || out["clip"]["name"]
                    .as_str()
                    .is_some_and(|s| s.trim().is_empty())))
        .then_some("invalid");
        if json!(native_state) != row["native_state"] {
            return Err(bad(format!("Native divergence mismatch {}", row["name"])));
        }
        row["expected"] = out;
        edits.push(row);
    }
    let counts = (creation.len(), edits.len());
    // Original generator serialized one creation/edit row per line.
    let mut header = data.as_object().ok_or_else(|| bad("Metadata"))?.clone();
    header.shift_remove("creation");
    header.shift_remove("edits");
    let header = serde_json::to_string(&header).map_err(io::Error::other)?;
    let lines = |r: Vec<Value>| -> io::Result<String> {
        Ok(r.iter()
            .map(serde_json::to_string)
            .collect::<Result<Vec<_>, _>>()
            .map_err(io::Error::other)?
            .join(",\n"))
    };
    let result = format!(
        "{},\"creation\":[\n{}\n],\"edits\":[\n{}\n]}}\n",
        header
            .strip_suffix('}')
            .ok_or_else(|| bad("Metadata suffix"))?,
        lines(creation)?,
        lines(edits)?
    );
    if result != frozen {
        return Err(bad("Creation/edit JSON bytes differ"));
    }
    if let Some(p) = output {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(p)?
            .write_all(result.as_bytes())?
    }
    println!(
        "{} original creation cases and {} edit cases exact",
        counts.0, counts.1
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
