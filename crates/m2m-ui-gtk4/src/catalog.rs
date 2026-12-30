use m2m_rig_catalog::{
    bundled_native_catalog, Catalog, PreviewTheme, RigAnimation, RigEntry, SkeletonType,
};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Assets {
    root: PathBuf,
    pub catalog: Catalog,
    poster_inventory: BTreeSet<String>,
}
#[derive(Clone, Debug)]
pub struct Clip {
    pub id: String,
    pub label: String,
    pub animation: RigAnimation,
    pub poster: PathBuf,
    pub file: PathBuf,
}
impl Assets {
    pub fn open(root: &Path) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|e| format!("Asset root unavailable: {e}"))?;
        let path = root.join("animpreviews/animated-preview-manifest.json");
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("Preview manifest unavailable: {e}"))?;
        if text.len() > 2 * 1024 * 1024 {
            return Err("Preview manifest exceeds bound".into());
        }
        let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let rows = doc["rows"].as_array().ok_or("Malformed preview rows")?;
        if doc["schema"] != "m2m-animated-preview-candidate/v1"
            || doc["full_inventory"] != true
            || doc["source_count"] != 684
            || doc["converted_count"] != 684
            || rows.len() != 684
        {
            return Err("Incomplete preview manifest".into());
        }
        let mut poster_inventory = BTreeSet::new();
        for row in rows {
            let path = row["output"].as_str().ok_or("Missing preview path")?;
            let base = path
                .strip_suffix(".anim.webp")
                .ok_or("Unexpected preview extension")?;
            let poster = format!("{base}.webp");
            if !safe_relative(Path::new(&poster)) || !poster_inventory.insert(poster) {
                return Err("Malformed or duplicate poster identity".into());
            }
        }
        let catalog =
            bundled_native_catalog().map_err(|e| format!("Bundled rig catalog rejected: {e:?}"))?;
        let assets = Self {
            root,
            catalog,
            poster_inventory,
        };
        // Every actual bundled clip has a matching manifest entry and file.
        // Extra historical poster assets never inflate the player catalog.
        for rig in &assets.catalog.entries {
            assets.path(&rig.model_file)?;
            for variation in &rig.model_variations {
                assets.path(&variation.model_file)?;
                assets.path(&variation.preview_image)?;
            }
            assets.clips(rig.skeleton_type, PreviewTheme::Dark)?;
            assets.clips(rig.skeleton_type, PreviewTheme::Light)?;
        }
        Ok(assets)
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn path(&self, relative: &str) -> Result<PathBuf, String> {
        let rel = Path::new(relative);
        if !safe_relative(rel) {
            return Err("Asset path escapes root".into());
        }
        let path = self
            .root
            .join(rel)
            .canonicalize()
            .map_err(|e| format!("Missing asset {relative}: {e}"))?;
        if !path.starts_with(&self.root) || !path.is_file() {
            return Err("Asset outside exact root".into());
        }
        Ok(path)
    }
    pub fn rig(&self, family: SkeletonType) -> &RigEntry {
        self.catalog.by_skeleton_type(family).expect("known family")
    }
    /// Installed StepWeightPainting test controls: exact preferred names,
    /// then source manifest order (not the sorted Explore display order).
    pub fn weight_test_animations(&self, family: SkeletonType) -> Vec<RigAnimation> {
        let preferred: &[&str] = match family {
            SkeletonType::Human => &["Idle_A", "Walk", "Run_Female", "Crouch_Walk"],
            SkeletonType::Fox => &["Idle", "Walk", "Run", "Trot"],
            SkeletonType::Bird => &["Flap", "Walk", "Glide", "Hop"],
            SkeletonType::Dragon => &["Fly Flap", "Walk", "Fly Glide", "Take_Off"],
            SkeletonType::Kaiju => &["Idle", "Walk", "Roar", "Attack"],
            SkeletonType::Spider => &["Idle", "Walk", "Jump", "Attack"],
            SkeletonType::Snake => &["Idle", "Coiled", "Dance", "Side winding"],
            SkeletonType::Fish => &["Idle", "Swim Horizontal", "Swim Vertical", "Bite"],
            SkeletonType::Horse => &["Idle", "Walk", "Trot", "Run"],
            SkeletonType::Error | SkeletonType::None => return Vec::new(),
        };
        let available = self.catalog.animations_for(family);
        let mut selected = Vec::new();
        for name in preferred {
            if let Some(i) = available
                .iter()
                .position(|a| a.name == *name && a.name != "Rest Pose")
            {
                if !selected.contains(&i) {
                    selected.push(i);
                }
            }
        }
        for (i, a) in available.iter().enumerate() {
            if selected.len() == 4 {
                break;
            }
            if a.name != "Rest Pose" && !selected.contains(&i) {
                selected.push(i);
            }
        }
        selected.into_iter().map(|i| available[i].clone()).collect()
    }
    pub fn clips(&self, family: SkeletonType, theme: PreviewTheme) -> Result<Vec<Clip>, String> {
        let mut clips = Vec::new();
        for animation in self.catalog.animations_for(family) {
            let url = self
                .catalog
                .preview_urls(family, theme, &animation.name)
                .ok_or("Missing catalog preview identity")?;
            let poster = url
                .poster
                .strip_prefix("../animpreviews/")
                .ok_or("Unexpected poster prefix")?;
            if !self.poster_inventory.contains(poster) {
                return Err(format!("Missing manifest poster {poster}"));
            }
            clips.push(Clip {
                id: animation.name.clone(),
                label: animation.name.replace('_', " "),
                animation: animation.clone(),
                poster: self.path(&format!("animpreviews/{poster}"))?,
                file: self.path(&animation.file)?,
            });
        }
        // Existing AnimationLibrary sorts by exact animation name before display.
        clips.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(clips)
    }
}
fn safe_relative(path: &Path) -> bool {
    path.components().next().is_some()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}
/// Explicit QA root or relocatable installed payload. No builder's path.
pub fn discover_root() -> Result<PathBuf, String> {
    if let Some(root) = std::env::var_os("M2M_UI_STATIC_ROOT") {
        return Ok(PathBuf::from(root));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let bin = exe.parent().ok_or("No executable directory")?;
    let candidates = [
        bin.join("../lib/Mesh2Motion (Rust Fork Desktop)"),
        bin.join("../share/mesh2motion"),
        bin.join("../Resources"),
    ];
    candidates
        .into_iter()
        .find(|p| {
            p.join("animpreviews/animated-preview-manifest.json")
                .is_file()
        })
        .ok_or(
            "Native static payload missing. For private development set M2M_UI_STATIC_ROOT.".into(),
        )
}
