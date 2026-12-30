//! The original actual Three/TypeScript fixture remains immutable.
use std::{path::PathBuf, process::Command};
#[test]
fn all_160_original_weight_normalizer_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_weight-normalizer-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "160 original normalizer cases exact: 121 accepted, 39 refusals"
    );
}
