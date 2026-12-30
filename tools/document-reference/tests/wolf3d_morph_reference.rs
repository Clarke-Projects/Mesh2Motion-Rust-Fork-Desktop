use std::{path::PathBuf, process::Command};
#[test]
fn all_8_real_wolf3d_morph_samples_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let out = Command::new(env!("CARGO_BIN_EXE_wolf3d-morph-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout)
        .starts_with("8 real Wolf3D morph/skin samples exact: "));
}
