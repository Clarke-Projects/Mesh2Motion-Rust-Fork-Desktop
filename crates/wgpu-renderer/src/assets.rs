//! Resolve native rig assets relative to the installed executable, not the
//! developer's checkout. The explicit local override remains available for QA.
use crate::RendererError;
use std::path::{Path, PathBuf};

const PRODUCT: &str = "Mesh2Motion (Rust Fork Desktop)";
const ASSETS: &[&str] = &[
    "human", "fox", "bird", "dragon", "kaiju", "spider", "snake", "shark", "horse",
];

fn installed_asset(executable: &Path, id: &str) -> Option<PathBuf> {
    let bin = executable.parent()?;
    // Manual single-root Linux package and dev/Windows Tauri resource layout.
    [
        bin.join("../lib").join(PRODUCT).join("assets"),
        bin.join("assets"),
        bin.join("../Resources/assets"),
    ]
    .into_iter()
    .map(|dir| dir.join(id).join("model.glb"))
    .find(|path| path.is_file())
}

pub fn resolve_rig_model(id: &str) -> Result<PathBuf, RendererError> {
    if !ASSETS.contains(&id) {
        return Err(RendererError::InvalidScene(
            "unsupported bundled rig".into(),
        ));
    }
    if let Some(model) = std::env::var_os("M2M_RIG_MODEL").filter(|_| id == "human") {
        return Ok(PathBuf::from(model));
    }
    if let Some(dir) = std::env::var_os("M2M_RIG_ASSETS_DIR") {
        return Ok(PathBuf::from(dir).join(id).join("model.glb"));
    }
    if let Some(path) = std::env::current_exe()
        .ok()
        .and_then(|executable| installed_asset(&executable, id))
    {
        return Ok(path);
    }
    // Only debug developer builds may use checkout assets. A packaged release
    // must not silently work only on its builder's PC.
    #[cfg(debug_assertions)]
    {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../native-assets/assets")
            .join(id)
            .join("model.glb");
        if path.is_file() {
            return Ok(path);
        }
    }
    Err(RendererError::InvalidScene(format!(
        "bundled rig asset missing: {id}"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolves_installed_product_relative_to_exe_without_checkout() {
        let root = std::env::temp_dir().join(format!("m2m-assets-test-{}", std::process::id()));
        let bin = root.join("bin");
        let asset = root.join("lib").join(PRODUCT).join("assets/fox/model.glb");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(asset.parent().unwrap()).unwrap();
        std::fs::write(&asset, b"fixture").unwrap();
        let found = installed_asset(&bin.join("mesh2motion"), "fox").unwrap();
        assert_eq!(found.canonicalize().unwrap(), asset.canonicalize().unwrap());
        assert!(installed_asset(&bin.join("mesh2motion"), "bird").is_none());
        assert!(resolve_rig_model("../fox").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
