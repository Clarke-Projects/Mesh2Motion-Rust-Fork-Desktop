use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "m2m-posters-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("create exclusive test directory");
        Self(path)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn ffmpeg(args: &[&str], output: &Path) {
    let result = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error"])
        .args(args)
        .arg(output)
        .output()
        .expect("ffmpeg dependency");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}
fn video(path: &Path, frames: &str) {
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=128x80:rate=24",
            "-frames:v",
            frames,
            "-c:v",
            "mpeg4",
            "-f",
            "mp4",
        ],
        path,
    );
}
fn run(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_m2m-preview-posters"))
        .arg("--root")
        .arg(root)
        .output()
        .expect("execute poster CLI")
}
fn summary(out: &Output, expected: &str) {
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}

#[test]
fn exact_frame_and_idempotence() {
    let stage = Sandbox::new();
    let dir = stage.0.join("rig space");
    fs::create_dir(&dir).unwrap();
    let input = dir.join("Dark Action.MP4");
    video(&input, "5");
    let expected = stage.0.join("expected.webp");
    ffmpeg(&["-i",input.to_str().unwrap(),"-vf","select=eq(n\\,2),scale=100:120:force_original_aspect_ratio=decrease,pad=100:120:(ow-iw)/2:(oh-ih)/2","-frames:v","1","-q:v","70","-y"],&expected);
    let out = run(&stage.0);
    assert!(out.status.success());
    summary(&out, "preview posters: 1 generated, 0 up to date, 0 failed");
    let poster = input.with_extension("webp");
    assert_eq!(fs::read(&poster).unwrap(), fs::read(&expected).unwrap());
    let before = fs::metadata(&poster).unwrap().modified().unwrap();
    let out = run(&stage.0);
    assert!(out.status.success());
    summary(&out, "preview posters: 0 generated, 1 up to date, 0 failed");
    assert_eq!(fs::metadata(&poster).unwrap().modified().unwrap(), before);
}
#[test]
fn failed_encoding_preserves_previous_poster_and_never_leaves_temporary_file() {
    let stage = Sandbox::new();
    let input = stage.0.join("broken.mp4");
    let poster = input.with_extension("webp");
    fs::write(&poster, b"previous poster").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(32));
    fs::write(&input, b"not an mp4").unwrap();
    let short = stage.0.join("short.mp4");
    video(&short, "2");
    let result = run(&stage.0);
    assert!(!result.status.success());
    summary(
        &result,
        "preview posters: 0 generated, 0 up to date, 2 failed",
    );
    assert_eq!(fs::read(&poster).unwrap(), b"previous poster");
    assert!(!short.with_extension("webp").exists());
    assert!(fs::read_dir(&stage.0).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".m2m-poster-")));
}
#[cfg(unix)]
#[test]
fn symlink_input_not_traversed_and_symlink_poster_not_overwritten() {
    use std::os::unix::fs::symlink;
    let stage = Sandbox::new();
    let real = stage.0.join("real.mp4");
    video(&real, "5");
    symlink(&real, stage.0.join("alias.mp4")).unwrap();
    let target = stage.0.join("target.bin");
    fs::write(&target, b"keep").unwrap();
    symlink(&target, real.with_extension("webp")).unwrap();
    let result = run(&stage.0);
    assert!(!result.status.success());
    summary(
        &result,
        "preview posters: 0 generated, 0 up to date, 1 failed",
    );
    assert_eq!(fs::read(&target).unwrap(), b"keep");
    assert!(!stage.0.join("alias.webp").exists());
}
