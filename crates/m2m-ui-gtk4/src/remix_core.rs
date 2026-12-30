//! Native Remix surface's application adapter. Geometry and rest transforms
//! come from the authoritative reference rig; sampled tracks use the already
//! qualified Rust Remix core, never a parallel approximation or a TS route.
use crate::catalog::{Assets, Clip};
use m2m_document::{
    animation_utility::{is_root_motion, plan_tracks, ObservedTrackName, TrackOperation},
    AnimationProperty, AnimationRig, Interpolation,
};
use m2m_glb_animation_export::{write_animation_glb, PreparedClip, PreparedTrack, TrustedSkeleton};
use m2m_remix::{
    boundary::BoundSource, compose, source_manifest::SourceManifest, Property, RigBinding,
    SourceClip, Track, TrackMode,
};
use m2m_rig_catalog::SkeletonType;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};
/// A private, uniquely created native-preview GLB. The directory is mode 0700
/// on Unix and the file is create-new. Drop never follows or recursively
/// deletes arbitrary paths. No new runtime dependency or global state.
#[derive(Debug)]
pub struct PrivateClip {
    directory: PathBuf,
    path: PathBuf,
}
impl PrivateClip {
    pub fn new(bytes: &[u8]) -> Result<Self, String> {
        Self::new_for_import(bytes, m2m_document::managed_glb::ManagedImportFormat::Glb)
    }
    pub fn new_for_import(
        bytes: &[u8],
        format: m2m_document::managed_glb::ManagedImportFormat,
    ) -> Result<Self, String> {
        use std::{
            fs::{DirBuilder, OpenOptions},
            io::Write,
            sync::atomic::{AtomicU64, Ordering},
            time::{SystemTime, UNIX_EPOCH},
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let directory = std::env::temp_dir().join(format!(
            "m2m-native-remix-{}-{stamp}-{id}",
            std::process::id()
        ));
        let mut dir = DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir.mode(0o700);
        }
        dir.create(&directory).map_err(|e| e.to_string())?;
        let owned = Self {
            path: directory.join(match format {
                m2m_document::managed_glb::ManagedImportFormat::Glb => "clip.glb",
                m2m_document::managed_glb::ManagedImportFormat::Fbx => "model.fbx",
            }),
            directory,
        };
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&owned.path)
            .and_then(|mut f| f.write_all(bytes))
            .map_err(|e| e.to_string())?;
        Ok(owned)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for PrivateClip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.directory);
    }
}

pub struct NativeRemix {
    pub name: String,
    pub duration: f32,
    pub bytes: Vec<u8>,
    pub model: PathBuf,
}
// Read the actual source channel order and values. The native GLB parser owns
// binary bounds/type validation; the Remix kernel validates the stable rig,
// per-channel dimensions, time monotonicity and interpolation semantics.
fn source(
    path: &Path,
    rig: &RigBinding,
    bone: &str,
    manifest: &SourceManifest,
    clip: &Clip,
) -> Result<SourceClip, String> {
    use m2m_glb::{parse_glb, read_accessor, Accessor};
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > 32 * 1024 * 1024 {
        return Err("Remix clip exceeds input bound".into());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let row = manifest
        .entries
        .iter()
        .find(|r| r.entry_id == clip.animation.file && r.entry_name == clip.id)
        .ok_or("Unqualified Remix source")?;
    manifest
        .verify_asset(row, &data)
        .map_err(|e| format!("Remix asset: {e:?}"))?;
    let glb = parse_glb(&data).map_err(|e| format!("GLB: {e:?}"))?;
    let json = glb.json();
    let animations = json["animations"].as_array().ok_or("No animation")?;
    if animations.len() != 1 {
        return Err("Remix requires one source animation".into());
    }
    let animation = &animations[0];
    let channels = animation["channels"].as_array().ok_or("No channels")?;
    let samplers = animation["samplers"].as_array().ok_or("No samplers")?;
    let nodes = json["nodes"].as_array().ok_or("No nodes")?;
    let ids: HashMap<_, _> = rig
        .bones
        .iter()
        .map(|b| (b.display_name.as_str(), b.id.as_str()))
        .collect();
    let idx = |v: &serde_json::Value| {
        v.as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or("Invalid accessor index")
    };
    let floats = |v: &serde_json::Value| -> Result<Vec<f32>, String> {
        match read_accessor(&glb, idx(v)?).map_err(|e| format!("Accessor: {e:?}"))? {
            Accessor::Float(a) => Ok(a),
            _ => Err("Remix input must be float".into()),
        }
    };
    let mut tracks = Vec::new();
    let mut duration = 0f32;
    let mut names = Vec::new();
    for channel in channels {
        let target = &channel["target"];
        let node = nodes
            .get(idx(&target["node"])?)
            .ok_or("Missing target node")?;
        let name = node["name"].as_str().ok_or("Unnamed target")?;
        let bone_id = ids
            .get(name)
            .ok_or_else(|| format!("Non-reference animation target {name}"))?
            .to_string();
        let property = match target["path"].as_str() {
            Some("translation") => Property::Position,
            Some("rotation") => Property::Quaternion,
            Some("scale") => Property::Scale,
            _ => return Err(format!("Unsupported animation target {name}")),
        };
        let sampler = samplers
            .get(idx(&channel["sampler"])?)
            .ok_or("Missing sampler")?;
        let mode = match sampler["interpolation"].as_str().unwrap_or("LINEAR") {
            "LINEAR" if property == Property::Quaternion => TrackMode::Slerp,
            "LINEAR" => TrackMode::Linear,
            "STEP" => TrackMode::Step,
            other => return Err(format!("Unsupported Remix interpolation {other}")),
        };
        let times = floats(&sampler["input"])?;
        let values = floats(&sampler["output"])?;
        duration = duration.max(*times.last().ok_or("Empty track")?);
        let suffix = match property {
            Property::Position => "position",
            Property::Quaternion => "quaternion",
            Property::Scale => "scale",
            Property::Unsupported => return Err("Unsupported property".into()),
        };
        let binding = format!("{name}.{suffix}");
        names.push(ObservedTrackName {
            original: binding.encode_utf16().collect(),
            lower: binding.to_lowercase().encode_utf16().collect(),
        });
        tracks.push(Track {
            bone_id,
            property,
            mode,
            times,
            values,
        });
    }
    let raw_name = animation["name"].as_str().ok_or("Missing source name")?;
    if raw_name != row.raw_clip_name {
        return Err("Remix raw source name mismatch".into());
    }
    let clean = plan_tracks(
        &names,
        &TrackOperation::Clean {
            root_motion: is_root_motion(
                &raw_name.to_lowercase().encode_utf16().collect::<Vec<_>>(),
            ),
            bone_original: Some(bone.encode_utf16().collect()),
        },
    );
    let mut keep = clean.indices.into_iter().peekable();
    let mut i = 0;
    tracks.retain(|_| {
        let yes = keep.peek() == Some(&i);
        if yes {
            keep.next();
        }
        i += 1;
        yes
    });
    let display = SourceClip {
        rig: rig.clone(),
        duration: f64::from(duration),
        tracks,
    };
    manifest
        .qualify_source(&BoundSource {
            entry_id: clip.animation.file.clone(),
            entry_name: clip.id.clone(),
            display_clip: display.clone(),
        })
        .map_err(|e| format!("Remix display qualification: {e:?}"))?;
    Ok(display)
}

pub fn build(assets: &Assets, upper: &Clip, lower: &Clip) -> Result<NativeRemix, String> {
    let human = assets.rig(SkeletonType::Human);
    let raw = include_str!("../../m2m-remix/tests/fixtures/composer-source-manifest.json");
    let manifest: SourceManifest = serde_json::from_str(raw).map_err(|e| e.to_string())?;
    manifest
        .validate()
        .map_err(|e| format!("Remix manifest: {e:?}"))?;
    let model = assets.path(&manifest.model_file)?;
    let model_bytes = std::fs::read(&model).map_err(|e| e.to_string())?;
    let catalog_bytes =
        std::fs::read(assets.path("assets/manifest.json")?).map_err(|e| e.to_string())?;
    manifest
        .verify_bundle_identity(&model_bytes, &catalog_bytes)
        .map_err(|e| format!("Remix bundle: {e:?}"))?;
    let rig = manifest.rig.clone();
    let root = rig
        .bones
        .iter()
        .find(|b| b.display_name == "spine_01")
        .ok_or("Missing upper body root")?;
    let upper_source = source(
        &upper.file,
        &rig,
        &human.position_tracking_bone_name,
        &manifest,
        upper,
    )?;
    let lower_source = source(
        &lower.file,
        &rig,
        &human.position_tracking_bone_name,
        &manifest,
        lower,
    )?;
    let sampled = compose(
        &upper_source,
        &lower_source,
        &rig,
        &root.id,
        f64::from(human.fps),
    )
    .map_err(|e| format!("Remix: {e:?}"))?;
    let name = format!("{}_{}_Remix", upper.id, lower.id);
    let identity = AnimationRig {
        identifier: rig.identifier.clone(),
        fingerprint: rig.fingerprint.clone(),
    };
    let trusted = TrustedSkeleton {
        rig: identity.clone(),
        bones: rig.bones,
        snapshot_local: rig.rest.clone(),
        bind_rest: Some(rig.rest),
    };
    let tracks = sampled
        .tracks
        .into_iter()
        .map(|t| {
            let property = match t.property {
                Property::Position => AnimationProperty::Position,
                Property::Quaternion => AnimationProperty::Quaternion,
                Property::Scale => AnimationProperty::Scale,
                Property::Unsupported => return Err("Unsupported Remix property"),
            };
            let mode = match t.mode {
                TrackMode::Linear => Interpolation::Linear,
                TrackMode::Step => Interpolation::Step,
                TrackMode::Slerp => Interpolation::Slerp,
                _ => return Err("Unsupported Remix interpolation"),
            };
            Ok(PreparedTrack {
                bone_id: t.bone_id,
                property,
                mode,
                times: t.times,
                values: t.values,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let prepared = PreparedClip {
        rig: identity,
        name: name.clone(),
        duration_seconds: sampled.duration,
        tracks,
    };
    let bytes =
        write_animation_glb(&trusted, &[prepared]).map_err(|e| format!("Remix export: {e}"))?;
    Ok(NativeRemix {
        name,
        duration: sampled.duration as f32,
        bytes,
        model,
    })
}

/// Reuse the same digest-qualified source loader for the native retarget path.
pub fn qualified_human_source(
    assets: &Assets,
    clip: &Clip,
) -> Result<(PathBuf, SourceClip), String> {
    let manifest: SourceManifest = serde_json::from_str(include_str!(
        "../../m2m-remix/tests/fixtures/composer-source-manifest.json"
    ))
    .map_err(|e| e.to_string())?;
    manifest
        .validate()
        .map_err(|e| format!("Source manifest: {e:?}"))?;
    let model = assets.path(&manifest.model_file)?;
    let bytes = std::fs::read(&model).map_err(|e| e.to_string())?;
    let catalog = std::fs::read(assets.path("assets/manifest.json")?).map_err(|e| e.to_string())?;
    manifest
        .verify_bundle_identity(&bytes, &catalog)
        .map_err(|e| format!("Human source bundle: {e:?}"))?;
    let human = assets.rig(SkeletonType::Human);
    let source = source(
        &clip.file,
        &manifest.rig,
        &human.position_tracking_bone_name,
        &manifest,
        clip,
    )?;
    Ok((model, source))
}
