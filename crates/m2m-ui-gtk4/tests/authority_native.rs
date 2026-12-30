use m2m_ui_gtk4::{
    persistence::SettingsStore,
    settings::{SceneSettings, Theme},
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "m2m-settings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        assert!(!p.exists());
        fs::create_dir(&p).unwrap();
        Self(p.canonicalize().unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn exact_settings_roundtrip_and_restart_stale_write_preserves_current_file() {
    let t = Temp::new();
    let path = t.0.join("native");
    let mut a = SettingsStore::open(&path).unwrap();
    let mut b = SettingsStore::open(&path).unwrap();
    assert_eq!(a.current(), SceneSettings::default());
    let wanted = SceneSettings {
        theme: Theme::Light,
        light_multiplier: 1.75,
        turntable: 2.1,
        opacity: 0.1,
        grid: false,
        solid_background: false,
    };
    assert!(a.save(wanted).unwrap());
    let file = path.join("settings-v1.json");
    let before = fs::read(&file).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o077, 0);
    assert!(!a.save(wanted).unwrap());
    assert_eq!(fs::read(&file).unwrap(), before);
    assert!(b
        .save(SceneSettings {
            theme: Theme::Dark,
            ..Default::default()
        })
        .is_err());
    assert_eq!(fs::read(&file).unwrap(), before);
    let reopened = SettingsStore::open(&path).unwrap();
    assert_eq!(reopened.current(), wanted);
}
#[test]
fn malformed_settings_and_symlink_refuse_without_overwrite() {
    let t = Temp::new();
    let path = t.0.join("native");
    let mut s = SettingsStore::open(&path).unwrap();
    let wanted = SceneSettings {
        theme: Theme::Dark,
        ..Default::default()
    };
    s.save(wanted).unwrap();
    let file = path.join("settings-v1.json");
    fs::write(&file, b"corrupt settings").unwrap();
    assert!(SettingsStore::open(&path).is_err());
    assert!(s
        .save(SceneSettings {
            theme: Theme::Light,
            ..Default::default()
        })
        .is_err());
    assert_eq!(fs::read(&file).unwrap(), b"corrupt settings");
    fs::remove_file(&file).unwrap();
    let outside = t.0.join("outside");
    fs::write(&outside, b"do-not-touch").unwrap();
    std::os::unix::fs::symlink(&outside, &file).unwrap();
    assert!(SettingsStore::open(&path).is_err());
    assert!(s.save(SceneSettings::default()).is_err());
    assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");
}

#[test]
fn legacy_settings_migrate_only_after_workspace_change_and_preserve_cas() {
    use m2m_rig_catalog::SkeletonType;
    use m2m_ui_gtk4::settings::WorkspacePreferences;
    let t = Temp::new();
    let path = t.0.join("native");
    let mut legacy = SettingsStore::open(&path).unwrap();
    let scene = SceneSettings {
        theme: Theme::Light,
        ..Default::default()
    };
    legacy.save(scene).unwrap();
    let file = path.join("settings-v1.json");
    let v1 = fs::read(&file).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&v1).unwrap()["schema"],
        "m2m-native-settings/v1"
    );
    let mut store = SettingsStore::open(&path).unwrap();
    assert_eq!(*store.workspace(), WorkspacePreferences::default());
    assert!(!store
        .save_all(scene, WorkspacePreferences::default())
        .unwrap());
    assert_eq!(fs::read(&file).unwrap(), v1);
    let mut prefs = WorkspacePreferences {
        left_width: Some(300),
        right_width: Some(420),
        left_collapsed: true,
        ..Default::default()
    };
    assert!(prefs.toggle_favorite((SkeletonType::Human, "Bow".into())));
    assert!(prefs.toggle_favorite((SkeletonType::Bird, "Flap".into())));
    assert!(!prefs.toggle_favorite((SkeletonType::None, "invalid".into())));
    assert!(store.save_all(scene, prefs.clone()).unwrap());
    let v2 = fs::read(&file).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&v2).unwrap()["schema"],
        "m2m-native-settings/v2"
    );
    assert!(legacy.save(SceneSettings::default()).is_err());
    assert_eq!(fs::read(&file).unwrap(), v2);
    let mut reopened = SettingsStore::open(&path).unwrap();
    assert_eq!(reopened.current(), scene);
    assert_eq!(*reopened.workspace(), prefs);
    let mut invalid = prefs.clone();
    invalid.left_width = Some(999);
    assert!(reopened.save_all(scene, invalid).is_err());
    assert_eq!(fs::read(&file).unwrap(), v2);
    // Existing scene-only API must never drop migrated preferences.
    assert!(reopened.save(SceneSettings::default()).unwrap());
    let final_store = SettingsStore::open(&path).unwrap();
    assert_eq!(*final_store.workspace(), prefs);
}
