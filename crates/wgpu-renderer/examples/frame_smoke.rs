//! Diagnostic: enumerate adapters and render one small real wgpu frame.
//! Run with `cargo run --offline --example frame_smoke`.

use mesh2motion_rust_fork_desktop_wgpu_renderer::{probe_adapters, NativeRenderer, RendererConfig};

fn main() {
    let adapters = probe_adapters();
    println!("adapters={adapters:?}");

    let config = RendererConfig {
        width: 64,
        height: 64,
        max_frames: 1,
    };
    let mut renderer = match NativeRenderer::new(config) {
        Ok(renderer) => renderer,
        Err(error) => {
            println!("config error: {error}");
            return;
        }
    };
    match renderer.capture_frame() {
        Ok(frame) => {
            let checksum: u32 = frame.rgba.iter().map(|byte| u32::from(*byte)).sum();
            println!(
                "frame {}x{} {} bytes backend={:?} checksum={checksum}",
                frame.info.width,
                frame.info.height,
                frame.info.byte_len,
                renderer.backend()
            );
        }
        Err(error) => println!("frame error: {error}"),
    }
}
