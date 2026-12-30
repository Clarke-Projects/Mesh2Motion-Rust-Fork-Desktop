//! Test/example-only mapping of immutable historical asset path labels to
//! the relocated native roots. Do not rewrite pinned oracle metadata,
//! and never probe the old filesystem location.
use std::path::{Component, Path, PathBuf};

const HISTORICAL_CRATE_PREFIX: &str = "src-tauri/";
const HISTORICAL_ASSET_PREFIX: &str = "mesh2motion-app/static/";

pub fn resolve(repo: &Path, label: &str) -> PathBuf {
    let (root, relative) = if let Some(path) = label.strip_prefix(HISTORICAL_ASSET_PREFIX) {
        (repo.join("native-assets"), path)
    } else if let Some(path) = label.strip_prefix(HISTORICAL_CRATE_PREFIX) {
        (repo.join("crates"), path)
    } else {
        (repo.to_path_buf(), label)
    };
    let path = Path::new(relative);
    assert!(
        !relative.is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "oracle fixture path must be a nonempty relative path"
    );
    root.join(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn historical_label_resolves_to_new_root_only() {
        let repo = Path::new("/example");
        assert_eq!(
            resolve(repo, "mesh2motion-app/static/assets/human/model.glb"),
            repo.join("native-assets/assets/human/model.glb")
        );
        assert_eq!(
            resolve(repo, "src-tauri/m2m-glb/tests/fixtures/owned.glb"),
            repo.join("crates/m2m-glb/tests/fixtures/owned.glb")
        );
    }

    #[test]
    #[should_panic(expected = "oracle fixture path must be")]
    fn crate_traversal_refuses() {
        resolve(Path::new("/example"), "src-tauri/../outside");
    }

    #[test]
    #[should_panic(expected = "oracle fixture path must be")]
    fn traversal_refuses() {
        resolve(Path::new("/example"), "mesh2motion-app/static/../outside");
    }
}
