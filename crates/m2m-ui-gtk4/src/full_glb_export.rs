//! Preserve the exact selected model's geometry, material, texture and bind
//! graph. Append validated animation channel buffers; remap by unique bone
//! identity, never assign a source node index to an unrelated target.
use m2m_glb::{parse_glb, read_accessor, Accessor};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
const LIMIT: usize = 64 * 1024 * 1024;
fn idx(v: &Value) -> Result<usize, String> {
    v.as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or("Invalid GLB index".into())
}
pub(crate) fn binary(data: &[u8]) -> Result<&[u8], String> {
    let u = |at: usize| {
        data.get(at..at + 4)
            .and_then(|x| x.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or("GLB chunk extent")
    };
    let offset = 20usize
        .checked_add(u(12)? as usize)
        .ok_or("GLB JSON extent")?;
    let size = u(offset)? as usize;
    if data.get(offset + 4..offset + 8) != Some(b"BIN\0") {
        return Err("Expected contained BIN".into());
    }
    let start = offset + 8;
    data.get(start..start.checked_add(size).ok_or("GLB BIN extent")?)
        .ok_or("GLB binary bounds".into())
}
pub(crate) fn encode(doc: &Value, bin: &[u8]) -> Result<Vec<u8>, String> {
    let mut json = serde_json::to_vec(doc).map_err(|e| e.to_string())?;
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 28usize
        .checked_add(json.len())
        .and_then(|n| n.checked_add(bin.len()))
        .ok_or("GLB size")?;
    if total > LIMIT || !bin.len().is_multiple_of(4) {
        return Err("Output exceeds GLB size or alignment bound".into());
    }
    let mut out = Vec::with_capacity(total);
    out.extend(b"glTF");
    out.extend(2u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(json);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(bin);
    parse_glb(&out).map_err(|e| e.to_string())?;
    Ok(out)
}
pub fn append_animations(model: &[u8], clips: &[(&str, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if model.len() > LIMIT || clips.is_empty() || clips.len() > 512 {
        return Err("Invalid model / clip inventory".into());
    }
    let (mut doc, mut bin) =
        m2m_glb::materialize_contained_glb(model, LIMIT).map_err(|e| e.to_string())?;
    let buffers = doc["buffers"].as_array().ok_or("No model buffers")?;
    if buffers.len() != 1 || buffers[0].get("uri").is_some() {
        return Err("Model is not single contained GLB".into());
    }
    let nodes = doc["nodes"].as_array().ok_or("Model nodes missing")?;
    let joint_nodes: HashSet<usize> = doc["skins"]
        .as_array()
        .ok_or("Model has no skin")?
        .iter()
        .flat_map(|x| x["joints"].as_array().into_iter().flatten())
        .map(idx)
        .collect::<Result<_, _>>()?;
    let mut names = HashMap::new();
    for index in joint_nodes {
        let n = nodes
            .get(index)
            .and_then(|v| v["name"].as_str())
            .ok_or("Unnamed model joint")?;
        if names.insert(n.to_owned(), index).is_some() {
            return Err(format!("Ambiguous joint {n}"));
        }
    }
    let mut views = doc["bufferViews"]
        .as_array()
        .ok_or("Missing source buffer views")?
        .clone();
    let mut accessors = doc["accessors"]
        .as_array()
        .ok_or("Missing source accessors")?
        .clone();
    let mut out_animations = vec![];
    let mut labels = HashSet::new();
    for (name, bytes) in clips {
        if bytes.len() > LIMIT || name.is_empty() || name.len() > 512 || !labels.insert(*name) {
            return Err("Invalid or duplicate animation label".into());
        }
        let clip = parse_glb(bytes).map_err(|e| e.to_string())?;
        let source = clip.json();
        let an = source["animations"]
            .as_array()
            .ok_or("Source no animations")?;
        if an.len() != 1 {
            return Err("Each selected source must contain exactly one animation".into());
        }
        let channels = an[0]["channels"].as_array().ok_or("Source no channels")?;
        let samplers = an[0]["samplers"].as_array().ok_or("Source no samplers")?;
        let source_nodes = source["nodes"].as_array().ok_or("Source no nodes")?;
        let mut output_channels = vec![];
        let mut output_samplers = vec![];
        let mut targets = HashSet::new();
        for channel in channels {
            let target = &channel["target"];
            let n = source_nodes
                .get(idx(&target["node"])?)
                .and_then(|v| v["name"].as_str())
                .ok_or("Source target unnamed")?;
            let to = *names
                .get(n)
                .ok_or_else(|| format!("Target joint missing: {n}"))?;
            let property = target["path"].as_str().ok_or("Source target property")?;
            let components = match property {
                "translation" | "scale" => 3,
                "rotation" => 4,
                _ => return Err(format!("Unsupported source channel {property}")),
            };
            if !targets.insert((to, property)) {
                return Err("Duplicate target animation channel".into());
            }
            let sampler = samplers
                .get(idx(&channel["sampler"])?)
                .ok_or("Invalid sampler")?;
            let interp = sampler["interpolation"].as_str().unwrap_or("LINEAR");
            if !matches!(interp, "LINEAR" | "STEP" | "CUBICSPLINE") {
                return Err("Unsupported interpolation".into());
            }
            let floats = |v: &Value| -> Result<Vec<f32>, String> {
                match read_accessor(&clip, idx(v)?).map_err(|e| e.to_string())? {
                    Accessor::Float(a) => Ok(a),
                    _ => Err("Animation accessor must be float".into()),
                }
            };
            let times = floats(&sampler["input"])?;
            let vals = floats(&sampler["output"])?;
            let rows = times
                .len()
                .checked_mul(if interp == "CUBICSPLINE" { 3 } else { 1 })
                .ok_or("Animation rows")?;
            if times.is_empty()
                || times.iter().any(|t| !t.is_finite() || *t < 0.)
                || times.windows(2).any(|x| x[1] <= x[0])
                || vals.len() != rows.checked_mul(components).ok_or("Animation rows")?
                || vals.iter().any(|v| !v.is_finite())
            {
                return Err("Invalid animation sampler values or dimensions".into());
            }
            let mut add = |values: &[f32],
                           width: usize,
                           kind: &str,
                           time: bool|
             -> Result<usize, String> {
                let extent = values.len().checked_mul(4).ok_or("Animation size")?;
                if bin.len().checked_add(extent).is_none_or(|n| n > LIMIT) {
                    return Err("Animation output exceeds bound".into());
                }
                let at = bin.len();
                for v in values {
                    bin.extend_from_slice(&v.to_le_bytes());
                }
                views.push(json!({"buffer":0,"byteOffset":at,"byteLength":extent}));
                let mut a = json!({"bufferView":views.len()-1,"componentType":5126,"count":values.len()/width,"type":kind});
                if time {
                    a["min"] = json!([values[0]]);
                    a["max"] = json!([values[values.len() - 1]]);
                }
                accessors.push(a);
                Ok(accessors.len() - 1)
            };
            let input = add(&times, 1, "SCALAR", true)?;
            let output = add(
                &vals,
                components,
                if components == 3 { "VEC3" } else { "VEC4" },
                false,
            )?;
            let si = output_samplers.len();
            output_samplers.push(json!({"input":input,"output":output,"interpolation":interp}));
            output_channels.push(json!({"sampler":si,"target":{"node":to,"path":property}}));
        }
        if output_channels.is_empty() {
            return Err("Animation source has no channels".into());
        }
        out_animations
            .push(json!({"name":name,"channels":output_channels,"samplers":output_samplers}));
    }
    doc["animations"] = json!(out_animations);
    doc["accessors"] = json!(accessors);
    doc["bufferViews"] = json!(views);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    encode(&doc, &bin)
}

/// Single-file standard glTF JSON with a base64 buffer. Preserve all original
/// mesh, texture, joint, and animation accessors; no filesystem dependencies.
pub fn gltf_json(bytes: &[u8]) -> Result<Vec<u8>, String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let (mut doc, materialized) =
        m2m_glb::materialize_contained_glb(bytes, LIMIT).map_err(|e| e.to_string())?;
    let buffer = doc["buffers"].as_array().ok_or("Missing GLB buffer")?;
    if buffer.len() != 1 || buffer[0].get("uri").is_some() {
        return Err("Expected one contained GLB buffer".into());
    }
    let length = idx(&buffer[0]["byteLength"])?;
    let bin = materialized.get(..length).ok_or("GLB buffer extent")?;
    if length
        .checked_add(2)
        .and_then(|n| (n / 3).checked_mul(4))
        .is_none_or(|n| n > LIMIT)
    {
        return Err("glTF base64 buffer exceeds supported input budget".into());
    }
    doc["buffers"][0]["uri"] = json!(format!(
        "data:application/octet-stream;base64,{}",
        STANDARD.encode(bin)
    ));
    let out = serde_json::to_vec(&doc).map_err(|e| e.to_string())?;
    if out.len() > LIMIT {
        return Err("glTF JSON exceeds supported input budget".into());
    }
    Ok(out)
}

/// Save in the selected directory by atomic replacement. A failing write
/// does not truncate the user's existing file.
pub fn write_selected(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    write_selected_with_preset(path, bytes, None)
}
pub fn write_selected_with_preset(
    path: &std::path::Path,
    bytes: &[u8],
    fbx_preset: Option<&str>,
) -> Result<(), String> {
    write_selected_inner(path, bytes, fbx_preset, false, None)
}
pub(crate) fn write_selected_output(
    target: &crate::file_access::OutputFile,
    bytes: &[u8],
    fbx_preset: Option<&str>,
) -> Result<(), String> {
    write_selected_inner(target.path(), bytes, fbx_preset, false, target.scope())
}
/// Explicit private authored-seed export never replaces any existing file,
/// including its original imported source or companion. Same atomic writer.
pub(crate) fn write_new_seed_glb(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    if path.extension().and_then(|v| v.to_str()).is_none_or(|v| !v.eq_ignore_ascii_case("glb")) {
        return Err("Choose a new .glb filename for the independent seed draft".into());
    }
    write_selected_inner(path, bytes, None, true, None)
}

pub(crate) fn write_new_seed_glb_output(
    target: &crate::file_access::OutputFile,
    bytes: &[u8],
) -> Result<(), String> {
    let path = target.path();
    if path.extension().and_then(|v| v.to_str()).is_none_or(|v| !v.eq_ignore_ascii_case("glb")) {
        return Err("Choose a new .glb filename for the independent seed draft".into());
    }
    match target.scope() {
        Some(scope) => write_selected_inner(path, bytes, None, true, Some(scope)),
        None => write_new_seed_glb(path, bytes),
    }
}
/// Internal encoded source-skin FBX output from the qualified Rust writer.
pub fn is_native_fbx(bytes: &[u8]) -> bool {
    bytes.starts_with(b"Kaydara FBX Binary  \0\x1a\0")
}
fn write_selected_inner(
    path: &std::path::Path,
    bytes: &[u8],
    fbx_preset: Option<&str>,
    no_replace: bool,
    scope: Option<&crate::scoped_fs::ScopedDestination>,
) -> Result<(), String> {
    use std::{
        fs::OpenOptions,
        io::Write,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let extension = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let converted;
    let bytes = if is_native_fbx(bytes) {
        if extension != "fbx" {
            return Err("Native source-skin FBX must be saved as .fbx".into());
        }
        bytes
    } else {
        match extension.as_str() {
            "glb" => bytes,
            "gltf" => {
                converted = gltf_json(bytes)?;
                &converted
            }
            "fbx" => {
                let preset = fbx_preset.ok_or("Choose a full-model FBX preset for this export")?;
                converted = crate::fbx_export::encode(bytes, preset)?;
                &converted
            }
            _ => return Err("Choose a .glb, .gltf or supported .fbx filename".into()),
        }
    };
    if let Some(scope) = scope {
        if scope.path() != path {
            return Err("Scoped export destination differs from the accepted filename".into());
        }
        // Scope is a pinned parent FD and new-only filename, revalidated
        // inside the atomic publisher immediately after actual encoding.
        return scope.write_atomic(bytes);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Missing destination directory")?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let tmp = parent.join(format!(
        ".m2m-save-{}-{stamp}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| e.to_string())?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        if no_replace {
            // Different extension inferred from an explicit filter. GTK has
            // not confirmed an overwrite at this other path. Atomic
            // no-clobber link on the same filesystem prevents that race.
            std::fs::hard_link(&tmp, path)?;
            std::fs::remove_file(&tmp)
        } else {
            std::fs::rename(&tmp, path)
        }
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(tmp);
        return Err(e.to_string());
    }
    Ok(())
}

// Native file chooser filters select actual format/preset. No conversion by
// silently switching engines. The filename remains the explicit final format.
pub fn configure_formats(dlg: &impl gtk::prelude::IsA<gtk::FileChooser>, full: bool) {
    configure_format_choices(dlg, full, false)
}
/// A source-material target can preserve exact FBX roles without
/// routing its full model through the GLB converter.
pub fn configure_source_material_formats(dlg: &impl gtk::prelude::IsA<gtk::FileChooser>) {
    configure_format_choices(dlg, true, true)
}
fn configure_format_choices(
    dlg: &impl gtk::prelude::IsA<gtk::FileChooser>,
    full: bool,
    source_material: bool,
) {
    use gtk::prelude::*;
    let choices = if source_material {
        vec![
            ("GLB (binary)", "*.glb"),
            ("glTF (contained JSON)", "*.gltf"),
            ("FBX (source skin)", "*.fbx"),
        ]
    } else if full {
        vec![
            ("GLB (binary)", "*.glb"),
            ("glTF (contained JSON)", "*.gltf"),
            ("FBX (Unity)", "*.fbx"),
            ("FBX (Unreal)", "*.fbx"),
        ]
    } else {
        vec![
            ("GLB (binary)", "*.glb"),
            ("glTF (contained JSON)", "*.gltf"),
        ]
    };
    for (i, (name, pattern)) in choices.into_iter().enumerate() {
        let f = gtk::FileFilter::new();
        f.set_name(Some(name));
        f.add_pattern(pattern);
        dlg.add_filter(&f);
        if i == 0 {
            dlg.set_filter(&f);
        }
    }
    dlg.connect_notify_local(Some("filter"), |d, _| {
        let extension = match d.filter().and_then(|f| f.name()).as_deref() {
            Some("GLB (binary)") => "glb",
            Some("glTF (contained JSON)") => "gltf",
            Some("FBX (Unity)" | "FBX (Unreal)" | "FBX (source skin)") => "fbx",
            _ => return,
        };
        if let Some(name) = d.current_name() {
            let mut path = std::path::PathBuf::from(name.as_str());
            path.set_extension(extension);
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                d.set_current_name(name);
            }
        }
    });
}
// Encode and atomically save on a worker; no full FBX/JSON conversion on the
// GTK render thread. A refused save reports the real error in a dialog.
pub fn save_async(
    dlg: &gtk::FileChooserNative,
    path: std::path::PathBuf,
    bytes: Vec<u8>,
    full: bool,
    status: gtk::Label,
) {
    use gtk::prelude::*;
    save_async_from_chooser(dlg, dlg.transient_for(), path, bytes, full, status);
}
/// The same exact selected-format saver is used by in-process file dialogs.
pub fn save_async_from_chooser(
    dlg: &impl gtk::prelude::IsA<gtk::FileChooser>,
    parent: Option<gtk::Window>,
    path: std::path::PathBuf,
    bytes: Vec<u8>,
    full: bool,
    status: gtk::Label,
) {
    use gtk::prelude::*;
    let selected = dlg.filter().and_then(|f| f.name()).map(|v| v.to_string());
    save_async_inner(selected.as_deref(), parent, crate::file_access::OutputFile::Host(path), bytes, full, status);
}

pub(crate) fn save_async_selection(
    selection: &crate::file_access::Selection,
    bytes: Vec<u8>,
    full: bool,
    status: gtk::Label,
) {
    match selection.output() {
        Ok(target) => save_async_inner(
            selection.filter_name(), selection.parent(), target, bytes, full, status,
        ),
        Err(error) => status.set_text(&error),
    }
}

fn save_async_inner(
    selected: Option<&str>,
    parent: Option<gtk::Window>,
    mut target: crate::file_access::OutputFile,
    bytes: Vec<u8>,
    full: bool,
    status: gtk::Label,
) {
    use gtk::{glib, prelude::*};
    let fbx = if full {
        Some(if selected == Some("FBX (Unreal)") {
            "unreal"
        } else {
            "unity"
        })
    } else {
        None
    };
    // Native GTK may not reflect a filter-driven filename change while the
    // chooser is visible. Honor explicit nondefault format choice without
    // ever overwriting an unconfirmed target of the corrected extension.
    let format = match selected {
        Some("FBX (Unity)" | "FBX (Unreal)" | "FBX (source skin)") => Some("fbx"),
        Some("glTF (contained JSON)") => Some("gltf"),
        Some("GLB (binary)") => Some("glb"),
        _ => None,
    };
    let mut changed = false;
    if let Some(ext) = format {
        if target.path()
            .extension()
            .and_then(|v| v.to_str())
            .is_none_or(|v| !v.eq_ignore_ascii_case(ext))
        {
            target = match target.with_extension(ext) {
                Ok(target) => target,
                Err(error) => { status.set_text(&error); return; }
            };
            changed = true;
        }
    }
    let label = target.path()
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    status.set_text("Encoding and saving selected format…");
    let worker = std::thread::Builder::new()
        .name("m2m-native-save".into())
        .spawn(move || {
            let result = write_selected_inner(target.path(), &bytes, fbx, changed, target.scope());
            let _ = tx.send(result);
        });
    if let Err(e) = worker {
        status.set_text(&e.to_string());
        return;
    }
    glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(std::sync::mpsc::TryRecvError::Empty) => return glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("Export worker stopped".into()),
        };
        match result {
            Ok(()) => status.set_text(&format!("Saved {label}")),
            Err(e) => {
                status.set_text(&e);
                let d = gtk::MessageDialog::builder()
                    .modal(true)
                    .message_type(gtk::MessageType::Error)
                    .buttons(gtk::ButtonsType::Close)
                    .text("Could not export selected format")
                    .secondary_text(&e)
                    .build();
                if let Some(p) = parent.as_ref() {
                    d.set_transient_for(Some(p));
                }
                d.connect_response(|d, _| d.close());
                d.present();
            }
        }
        glib::ControlFlow::Break
    });
}
