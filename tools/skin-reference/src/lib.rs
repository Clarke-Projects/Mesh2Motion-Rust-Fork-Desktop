//! Test-only historical byte provenance independent of production algorithms.
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path};

const HISTORICAL_CLASSIFIER: &str =
    "crates/m2m-skin-core/tests/fixtures/BoneClassifier.original.ts.txt";
const CLASSIFIER_SHA256: &str = "0e8d0c6862fb51b8e9ee5fa4726fd9fa12038cf60ddffea6976ab2ed4114a84c";

const HISTORICAL_NORMALIZER: &str =
    "crates/m2m-skin-core/tests/fixtures/WeightNormalizer.original.ts.txt";
const NORMALIZER_SHA256: &str = "c1e9175bfd91cbaafe990ea555d10f94075fd9a140296bba9f1f2c78d406020b";

/// Require exact tracked archived source bytes, never fall back to live or executable frontend.
fn historical_bytes(
    repo: &Path,
    archive: &str,
    expected: &str,
) -> io::Result<Vec<u8>> {
    let path = repo.join(archive);
    let bytes = fs::read(&path)?;
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if hash != expected {
        return Err(io::Error::other(
            "Historical source differs; requalification required",
        ));
    }
    Ok(bytes)
}

pub fn historical_classifier_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        HISTORICAL_CLASSIFIER,
        CLASSIFIER_SHA256,
    )
}

pub fn historical_normalizer_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        HISTORICAL_NORMALIZER,
        NORMALIZER_SHA256,
    )
}

pub fn historical_rig_config_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        "crates/m2m-skin-core/tests/fixtures/RigConfig.original.ts.txt",
        "668c5bb0ae7da8c3c6ce534714001a270bf3e63a3338a6cb561d894edc123b6f",
    )
}

pub fn historical_head_corrector_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        "crates/m2m-skin-core/tests/fixtures/HeadWeightCorrector.original.ts.txt",
        "5ff88affe935f02a3ac141ace837be5230701de19ef727cddce71f8ccc4f0987",
    )
}

pub fn historical_extremity_corrector_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        "crates/m2m-skin-core/tests/fixtures/ExtremityWeightCorrector.original.ts.txt",
        "2a6c9f6e06895460456eaeedecf0508155ee90b6afb3972e11366784c01e36e3",
    )
}

pub fn historical_weight_calculator_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        "crates/m2m-skin-core/tests/fixtures/WeightCalculator.original.ts.txt",
        "fd37668ea5a106ed0115b6fcd12c0ce7e7be0443414f0d9bf53e137beb174d13",
    )
}

pub fn historical_smoother_bytes(repo: &Path) -> io::Result<Vec<u8>> {
    historical_bytes(
        repo,
        "crates/m2m-skin-core/tests/fixtures/WeightSmoother.original.ts.txt",
        "0a15e68ae8396f39373a1edd5f6f34ef7e5aac6b31e81050caf765a11c8cf5b8",
    )
}
