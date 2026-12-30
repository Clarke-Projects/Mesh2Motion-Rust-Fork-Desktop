//! fbx-export: round-trip verification tool — FBX in, FBX out via the Rust
//! module (load → from_loader_scene → export).
//!
//! Usage: fbx-export <in.fbx> <out.fbx>

use mesh2motion_rust_fork_desktop_fbx::export::{export, from_loader_scene};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: fbx-export <in.fbx> <out.fbx>");
        std::process::exit(2);
    }
    let input = PathBuf::from(&args[1]);
    let output = PathBuf::from(&args[2]);
    let bytes = std::fs::read(&input).unwrap_or_else(|e| {
        eprintln!("cannot read {}: {e}", input.display());
        std::process::exit(1);
    });
    let started = std::time::Instant::now();
    let scene = mesh2motion_rust_fork_desktop_fbx::load(&bytes).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    // Surface loader diagnostics rather than hiding them (M2M-035-R1-FIXES
    // item 5): stack bake failures and unreadable source metadata.
    for err in &scene.stack_errors {
        eprintln!("stack bake failure: {err}");
    }
    if scene.source_metadata.is_none() {
        eprintln!(
            "warning: source GlobalSettings unreadable — exporter falls back to \
             reference conventions (all-positive axes, 24 fps)"
        );
    }
    if !scene.derived_bind_poses.is_empty() {
        eprintln!(
            "note: source bind pose omits {} bone(s), derived from parent-bind × \
             node-local: {:?}",
            scene.derived_bind_poses.len(),
            scene.derived_bind_poses
        );
    }
    let export_scene = from_loader_scene(&scene).unwrap_or_else(|e| {
        eprintln!("scene conversion failed: {e}");
        std::process::exit(1);
    });
    let fbx = export(&export_scene).unwrap_or_else(|e| {
        eprintln!("export failed: {e}");
        std::process::exit(1);
    });
    std::fs::write(&output, &fbx).unwrap_or_else(|e| {
        eprintln!("cannot write {}: {e}", output.display());
        std::process::exit(1);
    });
    let elapsed = started.elapsed();
    let track_count: usize = export_scene.clips.iter().map(|c| c.tracks.len()).sum();
    println!(
        "fbx-export: {} -> {} in {:.0} ms: bones={} meshes={} clips={} tracks={} -> {} bytes",
        input.file_name().unwrap_or_default().to_string_lossy(),
        output.display(),
        elapsed.as_secs_f64() * 1000.0,
        export_scene.bones.len(),
        export_scene.meshes.len(),
        export_scene.clips.len(),
        track_count,
        fbx.len(),
    );
}
