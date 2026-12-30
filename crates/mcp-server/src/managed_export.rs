//! Verified local export delivery. The caller chooses a safe file stem only;
//! the sidecar owns the export directory and never overwrites an existing file.
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::{MAX_EXPORT_BYTES, MAX_EXPORT_CHUNK};

#[derive(Debug, Serialize)]
pub struct ExportReceipt {
    pub path: String,
    pub byte_len: usize,
    pub sha256: String,
    pub animation_count: usize,
}

pub fn valid_stem(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn data_directory() -> Result<PathBuf, String> {
    #[cfg(target_os = "windows")]
    let explicit = std::env::var_os("LOCALAPPDATA");
    #[cfg(not(target_os = "windows"))]
    let explicit = std::env::var_os("XDG_DATA_HOME");
    if let Some(path) = explicit
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(path);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or("No absolute user data directory")?;
    #[cfg(target_os = "macos")]
    return Ok(home.join("Library/Application Support"));
    #[cfg(target_os = "windows")]
    return Ok(home.join("AppData/Local"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Ok(home.join(".local/share"))
}

fn ensure_private_directory(path: &Path) -> Result<(), String> {
    if !path.exists() {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("Cannot create managed export directory: {error}")),
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|error| error.to_string())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err("Managed export directory must be a real directory, not a symlink".into());
    }
    Ok(())
}

pub(crate) fn managed_directory(kind: &str) -> Result<PathBuf, String> {
    if !matches!(kind, "exports" | "imports") {
        return Err("Invalid managed directory kind".into());
    }
    let root = data_directory()?;
    fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    let app = root.join("mesh2motion-rust-fork-desktop");
    ensure_private_directory(&app)?;
    let directory = app.join(kind);
    ensure_private_directory(&directory)?;
    directory.canonicalize().map_err(|error| error.to_string())
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn validate_glb(bytes: &[u8], expected_count: usize, full: bool) -> Result<usize, String> {
    if bytes.len() < 20 || bytes.len() > MAX_EXPORT_BYTES || &bytes[0..4] != b"glTF" {
        return Err("Invalid GLB magic or size".into());
    }
    let u32_at = |offset: usize| {
        u32::from_le_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .expect("bounded GLB header"),
        )
    };
    if u32_at(4) != 2 || u32_at(8) as usize != bytes.len() || &bytes[16..20] != b"JSON" {
        return Err("Invalid GLB version, length or JSON chunk".into());
    }
    let end = 20usize
        .checked_add(u32_at(12) as usize)
        .filter(|end| *end <= bytes.len())
        .ok_or("GLB JSON chunk is out of bounds")?;
    let json: Value = serde_json::from_slice(&bytes[20..end]).map_err(|error| error.to_string())?;
    let animations = json["animations"]
        .as_array()
        .ok_or("GLB has no animations")?;
    if animations.len() != expected_count
        || animations
            .iter()
            .any(|clip| clip["channels"].as_array().is_none_or(Vec::is_empty))
    {
        return Err("GLB does not contain every requested nonempty animation".into());
    }
    let meshes = json["meshes"].as_array().map_or(0, Vec::len);
    let skins = json["skins"].as_array();
    if full {
        let nodes = json["nodes"].as_array().map_or(0, Vec::len);
        if meshes == 0
            || skins.is_none_or(|skins| {
                skins.is_empty()
                    || skins.iter().any(|skin| {
                        skin["joints"].as_array().is_none_or(|joints| {
                            joints.is_empty()
                                || joints.iter().any(|joint| {
                                    joint.as_u64().is_none_or(|index| index as usize >= nodes)
                                })
                        })
                    })
            })
        {
            return Err("Complete GLB is missing valid skin/mesh joints".into());
        }
    } else if meshes != 0 || skins.is_some_and(|skins| !skins.is_empty()) {
        return Err("Skeleton-only GLB unexpectedly contains meshes or skins".into());
    }
    Ok(animations.len())
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn temp_file(directory: &Path) -> Result<(Temporary, File), String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    for attempt in 0..16 {
        let path = directory.join(format!(
            ".m2m-export-{}-{nonce}-{attempt}.part",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((Temporary(path), file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Could not allocate a private export temporary file".into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Glb,
    Fbx,
}
impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Glb => "glb",
            Self::Fbx => "fbx",
        }
    }
}

fn write_to_directory(
    directory: &Path,
    stem: &str,
    bytes: &[u8],
    expected_sha: &str,
    expected_count: usize,
    full: bool,
) -> Result<ExportReceipt, String> {
    write_to_directory_format(
        directory,
        stem,
        bytes,
        expected_sha,
        expected_count,
        full,
        ExportFormat::Glb,
    )
}
fn write_to_directory_format(
    directory: &Path,
    stem: &str,
    bytes: &[u8],
    expected_sha: &str,
    expected_count: usize,
    full: bool,
    format: ExportFormat,
) -> Result<ExportReceipt, String> {
    if !valid_stem(stem) {
        return Err("Invalid export filename stem".into());
    }
    let sha256 = digest(bytes);
    if sha256 != expected_sha {
        return Err(match format {
            ExportFormat::Glb => "GLB bytes failed SHA-256 verification",
            ExportFormat::Fbx => "FBX bytes failed SHA-256 verification",
        }
        .into());
    }
    let animation_count = match format {
        ExportFormat::Glb => validate_glb(bytes, expected_count, full)?,
        ExportFormat::Fbx => {
            if !full {
                return Err("Managed FBX requires full model and animations".into());
            }
            m2m_fbx_transfer::editor_route::verify_managed_full_fbx(bytes, expected_count)
                .map_err(|e| format!("FBX independent managed artifact verification: {e:?}"))?
        }
    };
    let ext = format.extension();
    ensure_private_directory(directory)?;
    let (temporary, mut file) = temp_file(directory)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|error| error.to_string())?;
    drop(file);
    for suffix in 0..100 {
        let filename = if suffix == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{suffix}.{ext}")
        };
        let path = directory.join(filename);
        // Link a complete file atomically, never rename over a user's file.
        match fs::hard_link(&temporary.0, &path) {
            Ok(()) => {
                return Ok(ExportReceipt {
                    path: path.to_string_lossy().into_owned(),
                    byte_len: bytes.len(),
                    sha256,
                    animation_count,
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("Cannot publish verified export: {error}")),
        }
    }
    Err("Too many existing exports with that name; choose another stem".into())
}

pub fn write_verified(
    stem: &str,
    bytes: &[u8],
    sha: &str,
    count: usize,
    full: bool,
) -> Result<ExportReceipt, String> {
    write_to_directory(
        &managed_directory("exports")?,
        stem,
        bytes,
        sha,
        count,
        full,
    )
}

pub fn write_verified_fbx(
    stem: &str,
    bytes: &[u8],
    sha: &str,
    count: usize,
) -> Result<ExportReceipt, String> {
    write_to_directory_format(
        &managed_directory("exports")?,
        stem,
        bytes,
        sha,
        count,
        true,
        ExportFormat::Fbx,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Vec<u8> {
        let mut json =
            br#"{"asset":{"version":"2.0"},"nodes":[{}],"animations":[{"channels":[{}]}]}"#
                .to_vec();
        while !json.len().is_multiple_of(4) {
            json.push(b' ');
        }
        let mut bytes = b"glTF".to_vec();
        bytes.extend(2u32.to_le_bytes());
        bytes.extend((20 + json.len() as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(b"JSON");
        bytes.extend(json);
        bytes
    }
    #[test]
    fn exact_bytes_atomic_no_clobber_and_invalid_binding() {
        let root =
            std::env::temp_dir().join(format!("m2m-managed-export-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let data = fixture();
        let sha = digest(&data);
        assert!(write_to_directory(&root, "../escape", &data, &sha, 1, false).is_err());
        assert!(write_to_directory(&root, "clip", &data, &"0".repeat(64), 1, false).is_err());
        assert!(write_to_directory(&root, "clip", &data, &sha, 2, false).is_err());
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        let a = write_to_directory(&root, "clip", &data, &sha, 1, false).unwrap();
        let b = write_to_directory(&root, "clip", &data, &sha, 1, false).unwrap();
        assert_ne!(a.path, b.path);
        assert_eq!(fs::read(&a.path).unwrap(), data);
        assert_eq!(fs::read(&b.path).unwrap(), data);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn managed_fbx_artifact_requires_skin_exact_clips_and_no_overwrite() {
        let bytes = include_bytes!("../../fbx-loader/tests/fixtures/fixture-armature-anim.fbx");
        let root = std::env::temp_dir().join(format!("m2m-fbx-export-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let sha = digest(bytes);
        assert!(write_to_directory_format(
            &root,
            "clip",
            bytes,
            &"0".repeat(64),
            1,
            true,
            ExportFormat::Fbx
        )
        .is_err());
        assert!(
            write_to_directory_format(&root, "clip", bytes, &sha, 2, true, ExportFormat::Fbx)
                .is_err()
        );
        assert!(
            write_to_directory_format(&root, "clip", bytes, &sha, 1, false, ExportFormat::Fbx)
                .is_err()
        );
        assert!(fs::read_dir(&root).unwrap().next().is_none());
        let a = write_to_directory_format(&root, "clip", bytes, &sha, 1, true, ExportFormat::Fbx)
            .unwrap();
        let b = write_to_directory_format(&root, "clip", bytes, &sha, 1, true, ExportFormat::Fbx)
            .unwrap();
        assert_eq!(
            Path::new(&a.path).file_name().and_then(|n| n.to_str()),
            Some("clip.fbx")
        );
        assert_eq!(
            Path::new(&b.path).file_name().and_then(|n| n.to_str()),
            Some("clip-1.fbx")
        );
        assert_eq!(fs::read(&a.path).unwrap(), bytes);
        assert_eq!(fs::read(&b.path).unwrap(), bytes);
        fs::remove_dir_all(root).unwrap();
    }
}
