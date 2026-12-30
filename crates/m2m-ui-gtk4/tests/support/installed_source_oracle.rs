//! Exact independently captured installed-source gesture witness; test-only.
use sha2::{Digest, Sha256};

pub fn read() -> &'static str {
    let text = include_str!("../fixtures/custom-transform-controls-source-oracle-137b697.json");
    let hash: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        hash,
        "c1682f7500132d7ed05240d86a36a92e513e6213781493863dc2e072d7b07496",
        "installed source gesture oracle changed"
    );
    text
}
