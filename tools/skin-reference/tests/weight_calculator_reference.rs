//! Independent original actual Three nearest-median witness.
use std::{path::PathBuf, process::Command};
#[test]
fn all_39_original_weight_calculator_rows_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_weight-calculator-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "17 original weight-calculator groups, 39 rows exact: 35 parity, 4 intentional legacy defects"
    );
}
