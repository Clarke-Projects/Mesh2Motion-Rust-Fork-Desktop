use std::{path::PathBuf, process::Command};
#[test]
fn actual_44_document_conversion_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let out = Command::new(env!("CARGO_BIN_EXE_document-conversion-reference"))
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
        "44 original document conversion cases exact; 9 intentional native divergences"
    );
}
