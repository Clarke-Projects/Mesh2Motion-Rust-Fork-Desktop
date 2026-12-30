use std::{path::PathBuf, process::Command};
#[test]
fn actual_14_creation_and_25_edit_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let out = Command::new(env!("CARGO_BIN_EXE_document-create-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "14 original creation cases and 25 edit cases exact"
    );
}
