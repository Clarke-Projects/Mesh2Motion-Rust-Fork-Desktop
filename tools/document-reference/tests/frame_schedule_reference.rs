//! Verify the original frozen reference, including all full F32-byte hashes.
use std::{path::PathBuf, process::Command};
#[test]
fn all_133_original_frame_schedule_inputs_exact() {
    let repo = std::env::var_os("M2M_QA_REPO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let o = Command::new(env!("CARGO_BIN_EXE_frame-schedule-reference"))
        .arg(repo)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(),"133 original frame schedule inputs exact: 115 accepted, 18 refusals; full Float32 byte hashes match");
}
