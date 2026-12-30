//! fbx-dump: operational verification tool for the FBX import module.
//!
//! Usage: fbx-dump <file.fbx> [out.json]
//! Prints a summary line and writes the parsed scene as JSON.

use mesh2motion_rust_fork_desktop_fbx as fbx;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: fbx-dump <file.fbx> [out.json]");
        std::process::exit(2);
    }
    let path = PathBuf::from(&args[1]);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| {
        eprintln!("cannot read {}: {e}", path.display());
        std::process::exit(1);
    });
    let started = std::time::Instant::now();
    let scene = match fbx::load(&bytes) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let elapsed = started.elapsed();

    let track_count: usize = scene.clips.iter().map(|c| c.tracks.len()).sum();
    let cluster_count: usize = scene
        .meshes
        .iter()
        .filter_map(|m| m.skin.as_ref())
        .map(|s| s.clusters.len())
        .sum();
    // Cluster index-space diagnostics (cp vs corner): min/max + total entries.
    let mut cl_min = u32::MAX;
    let mut cl_max = 0u32;
    let mut cl_total = 0usize;
    for mesh in &scene.meshes {
        if let Some(skin) = mesh.skin.as_ref() {
            for cluster in &skin.clusters {
                cl_total += cluster.vertices.len();
                for &v in &cluster.vertices {
                    cl_min = cl_min.min(v);
                    cl_max = cl_max.max(v);
                }
            }
        }
    }
    println!(
        "  cluster entries={cl_total} index range=[{cl_min}..{cl_max}] (mesh vert counts: {:?})",
        scene
            .meshes
            .iter()
            .map(|m| m.vertices.len())
            .collect::<Vec<_>>()
    );
    println!(
        "  bind_poses={} (of {} bone nodes), bones_with_parent={}",
        scene.bind_poses.len(),
        scene
            .bones
            .iter()
            .filter(|b| !b.node_indices.is_empty())
            .count(),
        scene
            .bones
            .iter()
            .filter(|b| b.parent_node.is_some())
            .count(),
    );
    // Per-mesh geometry diagnostics: corner-space normals/UVs parallel to the
    // triangle-corner count, node-transform evidence, and source metadata.
    for mesh in &scene.meshes {
        let tri_corners = mesh.triangles.len() * 3;
        println!(
            "  mesh {:?}: normals={} uvs={} tri_corners={} tris={} uv_name={:?} node_transform={}",
            mesh.name,
            mesh.corner_normals.len(),
            mesh.uvs.len(),
            tri_corners,
            mesh.triangles.len(),
            mesh.uv_name,
            if mesh.node_transform.is_some() {
                "present"
            } else {
                "MISSING"
            },
        );
    }
    for err in &scene.stack_errors {
        eprintln!("  STACK BAKE FAILURE: {err}");
    }
    match &scene.source_metadata {
        Some(md) => println!(
            "  source_metadata: axes=({},{},{}) signs=({},{},{}) TimeMode={} CustomFrameRate={} UnitScaleFactor={}",
            md.up_axis,
            md.front_axis,
            md.coord_axis,
            md.up_axis_sign,
            md.front_axis_sign,
            md.coord_axis_sign,
            md.time_mode,
            md.custom_frame_rate,
            md.unit_scale_factor,
        ),
        None => {
            println!("  source_metadata: UNREADABLE (exporter falls back to reference defaults)")
        }
    }
    println!(
        "fbx-dump: {} in {:.0} ms — bones={} meshes={} clips={} tracks={} skin_clusters={} warnings={} unsupported={}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        elapsed.as_secs_f64() * 1000.0,
        scene.bones.len(),
        scene.meshes.len(),
        scene.clips.len(),
        track_count,
        cluster_count,
        scene.warnings,
        scene.unsupported,
    );
    for clip in &scene.clips {
        println!(
            "  clip {:?} stack={} duration={:.2}s tracks={}",
            clip.name,
            clip.stack_index,
            clip.duration_s,
            clip.tracks.len()
        );
    }

    let json = serde_json::to_string_pretty(&scene).expect("serialize");
    match args.get(2) {
        Some(out) => {
            std::fs::write(out, &json).unwrap_or_else(|e| {
                eprintln!("cannot write {out}: {e}");
                std::process::exit(1);
            });
            println!("  written: {out}");
        }
        None => println!("{json}"),
    }
}
