//! Independent original actual Three full smoothing witness.
use std::{path::PathBuf, process::Command};
#[test]
fn all_105_original_smoother_kernel_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_smoother-kernel-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "105 original smoother kernel cases exact: 92 accepted, 13 refusals"
    );
}
