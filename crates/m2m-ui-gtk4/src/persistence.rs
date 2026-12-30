//! Native GTK settings persist independently of the old WebKit owner profile.
//! Only scene preferences, dock presentation and stable favorite IDs live here.
//! No export, animation library or credentials are read or changed here.
use crate::settings::{SceneSettings, Theme, WorkspacePreferences};
use serde_json::{json, Value};
use std::{
    fs::{self, DirBuilder, File, Metadata, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
const FILE: &str = "settings-v1.json";
const LEGACY_BUDGET: u64 = 8192;
// 10,000 bounded 256-byte IDs, including worst-case JSON escaping, plus
// family keys and shape overhead. Retain the old v1 bound during decoding.
const BUDGET: u64 = 8 * 1024 * 1024;
static TEMP: AtomicU64 = AtomicU64::new(0);
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}
fn encode(settings: SceneSettings, workspace: &WorkspacePreferences) -> Result<Vec<u8>, String> {
    let theme = match settings.theme {
        Theme::Industrial => "industrial",
        Theme::Dark => "dark",
        Theme::Light => "light",
    };
    let mut value = json!({"schema":"m2m-native-settings/v1","theme":theme,"light_multiplier":settings.light_multiplier,"turntable":settings.turntable,"opacity":settings.opacity,"grid":settings.grid,"solid_background":settings.solid_background});
    // A legacy profile is not rewritten just by opening it. Preserve its v1
    // format for scene-only changes until a real workspace preference changes.
    if workspace != &WorkspacePreferences::default() {
        value["schema"] = json!("m2m-native-settings/v2");
        value["workspace"] = json!({
            "left_width": workspace.left_width, "right_width": workspace.right_width,
            "left_collapsed":workspace.left_collapsed, "right_collapsed":workspace.right_collapsed,
            "favorites":workspace.favorites,
        });
    }
    let bytes = serde_json::to_vec(&value).map_err(err)?;
    decode(&bytes)?;
    Ok(bytes)
}
fn decode(bytes: &[u8]) -> Result<(SceneSettings, WorkspacePreferences), String> {
    if bytes.len() as u64 > BUDGET {
        return Err("Oversized native settings file".into());
    }
    let v: Value = serde_json::from_slice(bytes).map_err(err)?;
    let obj = v.as_object().ok_or("Settings must be a JSON object")?;
    let workspace = match v["schema"].as_str() {
        Some("m2m-native-settings/v1") if obj.len() == 7 && bytes.len() as u64 <= LEGACY_BUDGET => {
            WorkspacePreferences::default()
        }
        Some("m2m-native-settings/v2") if obj.len() == 8 => {
            let w = &v["workspace"];
            let map = w
                .as_object()
                .filter(|o| o.len() == 5)
                .ok_or("Malformed workspace preferences")?;
            let width = |key: &str, min: i64, max: i64| -> Result<Option<i32>, String> {
                match map.get(key) {
                    Some(Value::Null) => Ok(None),
                    Some(n) => n
                        .as_i64()
                        .filter(|n| (min..=max).contains(n))
                        .map(|n| Some(n as i32))
                        .ok_or_else(|| format!("Invalid workspace width: {key}")),
                    None => Err(format!("Missing workspace width: {key}")),
                }
            };
            let rows = w["favorites"]
                .as_array()
                .filter(|a| a.len() <= WorkspacePreferences::MAX_FAVORITES)
                .ok_or("Malformed workspace favorites")?;
            let mut favorites = std::collections::BTreeSet::new();
            for row in rows {
                let key: (m2m_rig_catalog::SkeletonType, String) =
                    serde_json::from_value(row.clone()).map_err(err)?;
                if !WorkspacePreferences::valid_favorite(&key) || !favorites.insert(key) {
                    return Err("Invalid or duplicate favorite identity".into());
                }
            }
            WorkspacePreferences {
                left_width: width("left_width", 100, 440)?,
                right_width: width("right_width", 170, 590)?,
                left_collapsed: w["left_collapsed"]
                    .as_bool()
                    .ok_or("Invalid left collapse preference")?,
                right_collapsed: w["right_collapsed"]
                    .as_bool()
                    .ok_or("Invalid right collapse preference")?,
                favorites,
            }
        }
        _ => return Err("Unknown native settings document".into()),
    };
    let number = |key: &str, min: f32, max: f32| -> Result<f32, String> {
        let n = v[key]
            .as_f64()
            .map(|n| n as f32)
            .filter(|n| n.is_finite() && *n >= min && *n <= max)
            .ok_or_else(|| format!("Invalid settings field: {key}"))?;
        Ok(n)
    };
    Ok((
        SceneSettings {
            theme: match v["theme"].as_str() {
                Some("industrial") => Theme::Industrial,
                Some("dark") => Theme::Dark,
                Some("light") => Theme::Light,
                _ => return Err("Unknown native theme".into()),
            },
            light_multiplier: number("light_multiplier", 0.1, 2.)?,
            turntable: number("turntable", 0., 8.)?,
            opacity: number("opacity", 0.1, 0.7)?,
            grid: v["grid"].as_bool().ok_or("Invalid grid visibility")?,
            solid_background: v["solid_background"]
                .as_bool()
                .ok_or("Invalid background setting")?,
        },
        workspace,
    ))
}
/// A private, fixed-name repository. The exact last observed bytes are the
/// CAS precondition: another instance, invalid file or symlink is never
/// overwritten. The caller owns a single GTK state and invokes save only after
/// observed changes; no hot-path frame writes.
pub struct SettingsStore {
    root: PathBuf,
    identity: Metadata,
    observed: Option<Vec<u8>>,
    current: SceneSettings,
    workspace: WorkspacePreferences,
}
impl SettingsStore {
    pub fn open(root: &Path) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err("Native settings path must be absolute".into());
        }
        match DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(err(e)),
        }
        let identity = fs::symlink_metadata(root).map_err(err)?;
        if !identity.is_dir()
            || identity.mode() & 0o077 != 0
            || root.canonicalize().map_err(err)? != root
        {
            return Err("Native settings directory is not private and canonical".into());
        }
        let mut store = Self {
            root: root.to_owned(),
            identity,
            observed: None,
            current: SceneSettings::default(),
            workspace: WorkspacePreferences::default(),
        };
        let _lock = store.lock()?;
        store.observed = store.read()?;
        if let Some(raw) = &store.observed {
            (store.current, store.workspace) = decode(raw)?;
        }
        Ok(store)
    }
    pub fn current(&self) -> SceneSettings {
        self.current
    }
    pub fn workspace(&self) -> &WorkspacePreferences {
        &self.workspace
    }
    fn root_valid(&self) -> Result<(), String> {
        let now = fs::symlink_metadata(&self.root).map_err(err)?;
        if !now.is_dir()
            || now.mode() & 0o077 != 0
            || !same(&now, &self.identity)
            || self.root.canonicalize().map_err(err)? != self.root
        {
            return Err("Native settings directory changed".into());
        }
        Ok(())
    }
    fn verified(&self, path: &Path, file: &File) -> Result<Metadata, String> {
        let named = fs::symlink_metadata(path).map_err(err)?;
        let opened = file.metadata().map_err(err)?;
        if !named.is_file()
            || !opened.is_file()
            || named.uid() != self.identity.uid()
            || named.mode() & 0o077 != 0
            || named.nlink() != 1
            || !same(&named, &opened)
        {
            return Err("Native settings file is not a private regular file".into());
        }
        Ok(opened)
    }
    fn lock(&self) -> Result<File, String> {
        self.root_valid()?;
        let path = self.root.join(".settings.lock");
        // Never follow an existing symlink to open a writable target.
        let file = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let m = fs::symlink_metadata(&path).map_err(err)?;
                if !m.is_file()
                    || m.uid() != self.identity.uid()
                    || m.mode() & 0o077 != 0
                    || m.nlink() != 1
                {
                    return Err("Unsafe native settings lock".into());
                }
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&path)
                    .map_err(err)?
            }
            Err(e) => return Err(err(e)),
        };
        self.verified(&path, &file)?;
        file.try_lock().map_err(err)?;
        self.verified(&path, &file)?;
        Ok(file)
    }
    fn read(&self) -> Result<Option<Vec<u8>>, String> {
        self.root_valid()?;
        let path = self.root.join(FILE);
        let named = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
        };
        if !named.is_file() || named.len() > BUDGET {
            return Err("Malformed or oversized native settings file".into());
        }
        let file = File::open(&path).map_err(err)?;
        let m = self.verified(&path, &file)?;
        let mut raw = Vec::new();
        file.take(BUDGET + 1).read_to_end(&mut raw).map_err(err)?;
        if raw.len() as u64 != m.len() || raw.len() as u64 > BUDGET {
            return Err("Native settings changed during read".into());
        }
        decode(&raw)?;
        Ok(Some(raw))
    }
    pub fn save(&mut self, next: SceneSettings) -> Result<bool, String> {
        self.save_all(next, self.workspace.clone())
    }
    pub fn save_all(
        &mut self,
        next: SceneSettings,
        workspace: WorkspacePreferences,
    ) -> Result<bool, String> {
        if next == self.current && workspace == self.workspace {
            return Ok(false);
        }
        let raw = encode(next, &workspace)?;
        let _lock = self.lock()?;
        if self.read()? != self.observed {
            return Err("Native settings changed in another instance; refusing overwrite".into());
        }
        let path = self.root.join(format!(
            ".settings-{}-{}.tmp",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(err)?;
        let result = (|| -> Result<(), String> {
            file.write_all(&raw).map_err(err)?;
            file.sync_all().map_err(err)?;
            self.root_valid()?;
            self.verified(&path, &file)?;
            if self.read()? != self.observed {
                return Err("Native settings changed during save".into());
            }
            fs::rename(&path, self.root.join(FILE)).map_err(err)?;
            File::open(&self.root)
                .and_then(|f| f.sync_all())
                .map_err(err)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&path);
            return result.map(|_| false);
        }
        self.current = next;
        self.workspace = workspace;
        self.observed = Some(raw);
        Ok(true)
    }
}
