//! Independent original private WeightSmoother actual Three grouping fixture.
use std::{path::PathBuf, process::Command};
#[test]
fn all_80_original_position_grouping_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_smoother-grouping-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "80 original smoother grouping cases exact: 73 native accepted, 7 refusals"
    );
}
