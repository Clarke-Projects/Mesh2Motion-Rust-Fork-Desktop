use std::{path::PathBuf, process::Command};
#[test]
fn actual_22491_weight_rows_and_ordered_adjacency() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let out = Command::new(env!("CARGO_BIN_EXE_weight-adjacency-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stderr)
        .contains("TSV SHA a61a9a7a70f840fc53287d5ddb0d300ed9c585fb0ac6dd313c5a814eda71c140"));
}
