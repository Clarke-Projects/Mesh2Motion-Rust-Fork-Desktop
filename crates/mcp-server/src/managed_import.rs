//! Owner-designated local GLB inbox. No arbitrary paths or network resources.
use crate::managed_export::{digest, managed_directory};
use serde::Serialize;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

#[cfg(test)]
use m2m_document::managed_glb::{valid_file_name, validate_self_contained_glb};
pub use m2m_document::managed_glb::{
    ImportKind, ManagedImportFormat, MAX_IMPORT_CHUNK,
};
const MAX_FILES: usize = 256;

#[derive(Debug, Serialize)]
pub struct ImportEntry {
    pub file_name: String,
    pub byte_len: usize,
    pub sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ImportCatalog {
    pub directory: String,
    pub total: usize,
    pub next_offset: Option<usize>,
    pub entries: Vec<ImportEntry>,
}

#[cfg(test)]
fn read_from(directory: &Path, name: &str, kind: ImportKind) -> Result<Vec<u8>, String> {
    read_from_format(directory, name, kind, ManagedImportFormat::Glb)
}
fn read_from_format(
    directory: &Path,
    name: &str,
    kind: ImportKind,
    format: ManagedImportFormat,
) -> Result<Vec<u8>, String> {
    if !format.valid_file_name(name) {
        return Err(match format {
            ManagedImportFormat::Glb => "Invalid managed GLB file name",
            ManagedImportFormat::Fbx => "Invalid managed FBX file name",
        }
        .into());
    }
    let max_bytes = format.max_import_bytes(kind);
    let path = directory.join(name);
    let meta = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > max_bytes as u64 {
        return Err(match format {
            ManagedImportFormat::Glb => {
                "Managed GLB must be a regular non-symlink file within the model (64 MiB) or animation (16 MiB) limit"
            }
            ManagedImportFormat::Fbx => {
                "Managed FBX must be a regular non-symlink file within the 16 MiB limit"
            }
        }
        .into());
    }
    if path
        .canonicalize()
        .map_err(|error| error.to_string())?
        .parent()
        != Some(directory)
    {
        return Err("Managed file is outside the import directory".into());
    }
    let file = File::open(&path).map_err(|error| error.to_string())?;
    let opened = file.metadata().map_err(|error| error.to_string())?;
    if !opened.is_file() || opened.len() != meta.len() {
        return Err("Managed file changed during open".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != meta.dev() || opened.ino() != meta.ino() {
            return Err("Managed file identity changed during open".into());
        }
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    file.take((max_bytes + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() != opened.len() as usize {
        return Err("Managed file length changed during read".into());
    }
    format.validate_payload(&bytes, kind)?;
    Ok(bytes)
}

pub fn catalog(offset: usize, limit: usize, kind: ImportKind) -> Result<ImportCatalog, String> {
    catalog_for(offset, limit, kind, ManagedImportFormat::Glb)
}
pub fn catalog_for(
    offset: usize,
    limit: usize,
    kind: ImportKind,
    format: ManagedImportFormat,
) -> Result<ImportCatalog, String> {
    if limit == 0 || limit > 4 {
        return Err("Import catalog limit must be 1–4".into());
    }
    let directory = managed_directory("imports")?;
    let mut names = Vec::new();
    for (index, entry) in fs::read_dir(&directory)
        .map_err(|error| error.to_string())?
        .enumerate()
    {
        if index >= MAX_FILES {
            return Err("Managed import folder contains too many entries (max 256)".into());
        }
        let entry = entry.map_err(|error| error.to_string())?;
        if let Some(name) = entry
            .file_name()
            .to_str()
            .filter(|name| format.valid_file_name(name))
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    let total = names.len();
    let entries = names
        .iter()
        .skip(offset)
        .take(limit)
        .map(
            |name| match read_from_format(&directory, name, kind, format) {
                Ok(bytes) => ImportEntry {
                    file_name: name.clone(),
                    byte_len: bytes.len(),
                    sha256: Some(digest(&bytes)),
                    error: None,
                },
                Err(error) => ImportEntry {
                    file_name: name.clone(),
                    byte_len: 0,
                    sha256: None,
                    error: Some(error),
                },
            },
        )
        .collect();
    let next = offset.saturating_add(limit);
    Ok(ImportCatalog {
        directory: directory.to_string_lossy().into_owned(),
        total,
        next_offset: (next < total).then_some(next),
        entries,
    })
}

pub fn load_checked(name: &str, expected_sha: &str, kind: ImportKind) -> Result<Vec<u8>, String> {
    load_checked_for(name, expected_sha, kind, ManagedImportFormat::Glb)
}
pub fn load_checked_for(
    name: &str,
    expected_sha: &str,
    kind: ImportKind,
    format: ManagedImportFormat,
) -> Result<Vec<u8>, String> {
    let directory = managed_directory("imports")?;
    let bytes = read_from_format(&directory, name, kind, format)?;
    if digest(&bytes) != expected_sha {
        return Err("Managed import file digest changed; refresh catalog".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    fn fixture(value: Value) -> Vec<u8> {
        let mut json = serde_json::to_vec(&value).unwrap();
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
    fn contained_glb_and_external_resource_refusal() {
        let valid = fixture(serde_json::json!({"asset":{"version":"2.0"},"meshes":[{}]}));
        assert!(validate_self_contained_glb(&valid, ImportKind::Model).is_ok());
        let external = fixture(
            serde_json::json!({"asset":{"version":"2.0"},"meshes":[{}],"images":[{"uri":"https://external.example/image.png"}]}),
        );
        assert!(validate_self_contained_glb(&external, ImportKind::Model).is_err());
        assert!(!valid_file_name("../foreign.glb"));
        assert!(!valid_file_name("dir/file.glb"));
        assert!(valid_file_name("my-model.glb"));
    }
    #[test]
    fn managed_animation_only_glb() {
        let value = serde_json::json!({"asset":{"version":"2.0"},"animations":[{"channels":[{"target":{"node":0,"path":"rotation"}}],"samplers":[{}]}]});
        let bytes = fixture(value.clone());
        assert!(validate_self_contained_glb(&bytes, ImportKind::Animation).is_ok());
        assert!(validate_self_contained_glb(&bytes, ImportKind::Model).is_err());
        let mut bad = value;
        bad["animations"][0]["channels"][0]["target"]["path"] = serde_json::json!("weights");
        assert!(validate_self_contained_glb(&fixture(bad), ImportKind::Animation).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn refuses_symlink_folder_entries_before_reading() {
        let root = std::env::temp_dir().join(format!("m2m-import-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let data = fixture(serde_json::json!({"asset":{"version":"2.0"},"meshes":[{}]}));
        fs::write(root.join("real.glb"), &data).unwrap();
        std::os::unix::fs::symlink(root.join("real.glb"), root.join("linked.glb")).unwrap();
        assert_eq!(
            read_from(&root, "real.glb", ImportKind::Model).unwrap(),
            data
        );
        assert!(read_from(&root, "linked.glb", ImportKind::Model).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn exact_raw_fbx_boundary_and_no_symlinks() {
        let root = std::env::temp_dir().join(format!("m2m-fbx-import-test-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let bytes = include_bytes!(
            "../../m2m-fbx-transfer/tests/fixtures/generic-skin-dual-quaternion.fbx"
        );
        let fbx = ManagedImportFormat::Fbx;
        fs::write(root.join("real.fbx"), bytes).unwrap();
        fs::write(
            root.join("spoof.fbx"),
            fixture(serde_json::json!({"asset":{"version":"2.0"},"meshes":[{}]})),
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("real.fbx"), root.join("linked.fbx")).unwrap();
        assert_eq!(
            read_from_format(&root, "real.fbx", ImportKind::Model, fbx).unwrap(),
            bytes
        );
        for name in ["../real.fbx", "real.glb", "linked.fbx", "spoof.fbx"] {
            assert!(read_from_format(&root, name, ImportKind::Model, fbx).is_err());
        }
        assert!(read_from_format(&root, "real.fbx", ImportKind::Animation, fbx).is_err());
        assert!(fbx
            .validate_payload(b"M2FBXDEP fake FBXHeaderExtension", ImportKind::Model)
            .is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
