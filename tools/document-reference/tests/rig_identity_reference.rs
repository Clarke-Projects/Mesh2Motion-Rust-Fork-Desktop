use std::{path::PathBuf, process::Command};
#[test]
fn all_26_original_rig_identity_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let out = Command::new(env!("CARGO_BIN_EXE_rig-identity-reference"))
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
        "26 original rig identity cases exact: 1157 bones, 12 refusals"
    );
}
