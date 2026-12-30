//! Independent original Three/TypeScript classifier fixture comparison.
use std::{path::PathBuf, process::Command};
#[test]
fn all_532_names_and_ordered_boundary_masks_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_m2m-skin-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "9 native classifier groups, 504 real bones + 28 synthetic names, all ordered masks exact"
    );
}
