//! Bounded standalone cross-language corpus digest probe, not production
//! transport. Trusted actual Composer rig comes from previously qualified
//! independent source fixture, never from caller's raw JSON.
use m2m_remix::{boundary::BoundSource, source_digest::display_source_digest, RigBinding};
use serde::Deserialize;
use std::io::{self, Read};
#[derive(Deserialize)]
struct Corpus {
    rig: RigBinding,
}
const MAX: u64 = 8 * 1024 * 1024;
fn run() -> Result<(), &'static str> {
    let mut raw = Vec::new();
    io::stdin()
        .take(MAX + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "READ_FAILED")?;
    if raw.len() as u64 > MAX {
        return Err("REQUEST_LIMIT");
    }
    let source: BoundSource = serde_json::from_slice(&raw).map_err(|_| "INVALID_SOURCE")?;
    let trusted: Corpus =
        serde_json::from_str(include_str!("../tests/fixtures/composer-real-sources.json"))
            .map_err(|_| "FIXTURE_INVALID")?;
    let digest = display_source_digest(&source, &trusted.rig).map_err(|_| "DIGEST_REFUSED")?;
    println!("{digest}");
    Ok(())
}
fn main() {
    if let Err(stage) = run() {
        eprintln!("{stage}");
        std::process::exit(2);
    }
}
