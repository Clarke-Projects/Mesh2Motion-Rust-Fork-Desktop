//! Independent original actual Three head-weight witness.
use std::{path::PathBuf, process::Command};
#[test]
fn all_25_original_head_rows_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_head-weight-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "11 original head groups, 25 vertex rows, 4 historical native refusal groups exact"
    );
}
