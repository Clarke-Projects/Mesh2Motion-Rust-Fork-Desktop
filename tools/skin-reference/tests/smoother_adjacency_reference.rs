//! Independent original private WeightSmoother actual Three adjacency fixture.
use std::{path::PathBuf, process::Command};
#[test]
fn all_75_original_ordered_adjacency_cases_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_smoother-adjacency-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "75 original smoother adjacency cases exact: 65 native accepted, 10 refusals"
    );
}
