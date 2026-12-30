// R1 spike probe: parse an FBX with fbx-rs and emit normalized stats
// compare with source-specific FBXLoader readback (historical Mixamo evidence
// is held; owned-fbx-three-readback.json is the public owned-fixture reference).
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: fbx-probe <file.fbx> [out.json]");
        std::process::exit(2);
    }
    let path = PathBuf::from(&args[1]);
    let bytes = std::fs::read(&path).expect("read fixture");
    let started = std::time::Instant::now();
    let scene = match fbx_rs::load(&bytes, &fbx_rs::LoadOptions::default()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("LOAD FAILED: {e:?}");
            std::process::exit(1);
        }
    };
    let load_time = started.elapsed();

    let mut bones: Vec<String> = scene.bones().iter().map(|b| b.name.clone()).collect();
    bones.sort();

    let meshes: Vec<serde_json::Value> = scene
        .meshes()
        .iter()
        .map(|m| {
            serde_json::json!({
                "name": m.name(),
                "vertices": m.num_vertices(),
                "faces": m.faces().len(),
                "corners": m.num_corners(),
            })
        })
        .collect();

    // Animation: bake each stack selection (diagnose empty bake).
    let mut bake_tries = Vec::new();
    for stack in [None, Some(0usize), Some(1usize)] {
        let opts = fbx_rs::BakeOptions::default();
        match scene.bake_animation(stack, &opts) {
            Ok(b) => bake_tries.push(serde_json::json!({
                "stack": stack, "nodes": b.nodes.len(), "properties": b.properties.len(),
                "duration": b.playback_duration,
            })),
            Err(e) => {
                bake_tries.push(serde_json::json!({"stack": stack, "error": format!("{e:?}")}))
            }
        }
    }
    let baked = scene.bake_animation(None, &fbx_rs::BakeOptions::default());
    let (baked_nodes, baked_props, duration) = match baked {
        Ok(b) => (b.nodes.len(), b.properties.len(), b.playback_duration),
        Err(_) => (0, 0, 0.0f64),
    };
    let skin_stats = serde_json::json!({
        "skin_clusters": scene.skin_clusters().len(),
        "poses": scene.poses().len(),
        "mesh_skin_deformers": scene.meshes().iter().map(|m| m.skin_deformers().len()).collect::<Vec<_>>(),
    });

    let out = serde_json::json!({
        "crate": "fbx-rs",
        "file": path.file_name().unwrap_or_default().to_string_lossy(),
        "load_time_ms": load_time.as_millis(),
        "scene": {
            "bones": { "count": bones.len(), "names_sorted": bones },
            "meshes": meshes,
            "materials_unique": scene.materials().len(),
        },
        "animation": {
            "stacks": scene.animation_stacks().len(),
            "layers": scene.animation_layers().len(),
            "values": scene.animation_values().len(),
            "curves": scene.animation_curves().len(),
            "baked_nodes": baked_nodes,
            "baked_properties": baked_props,
            "playback_duration_s": duration,
            "bake_tries": bake_tries,
        },
        "skin": skin_stats,
        "warnings": scene.warnings().len(),
        "unsupported": scene.unsupported().len(),
    });

    let text = serde_json::to_string_pretty(&out).unwrap();
    if let Some(out_path) = args.get(2) {
        std::fs::write(out_path, &text).expect("write output");
        eprintln!("probe written: {out_path}");
    }
    println!("{text}");
}
