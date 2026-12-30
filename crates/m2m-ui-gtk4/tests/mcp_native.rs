use m2m_ui_gtk4::{
    app_state::{Observations, Publisher},
    catalog::Assets,
};
use mesh2motion_rust_fork_desktop_mcp::{AppPage, AppPhase};
use std::{path::Path, sync::Arc};

#[test]
fn actual_bundled_rigs_and_uninitialized_viewport_do_not_fabricate_live_state() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
    let assets = Arc::new(Assets::open(&source).unwrap());
    let observations = Observations::default();
    let mut publisher = Publisher::new(assets, observations.clone());
    let first = publisher.snapshot("Explore", true).unwrap();
    assert_eq!(first.application.page, AppPage::Explore);
    assert_eq!(first.application.phase, AppPhase::Loading);
    assert_eq!(first.rigs.len(), 9);
    assert!(!first.renderer.created);
    assert!(!first.scene.model.loaded);
    assert_eq!(first.scene.model.vertex_count, 0);
    assert!(first.animations.is_empty());
    let next = publisher.snapshot("Remix", true).unwrap();
    assert_eq!(next.application.page, AppPage::Remix);
    assert_eq!(next.meta.sequence, first.meta.sequence + 1);
    observations.pointer("Explore", "orbit", true);
    observations.pointer("Explore", "pan", true);
    observations.pointer("Explore", "orbit", false);
    assert!(observations.interacting("Explore"));
    assert!(!observations.interacting("Remix"));
    observations.pointer("Explore", "pan", false);
    assert!(!observations.interacting("Explore"));
}
