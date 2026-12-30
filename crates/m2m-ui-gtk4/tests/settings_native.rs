use m2m_ui_gtk4::settings::{SceneSettings, Theme};
#[test]
fn actual_shared_scene_preference_defaults_and_effective_environment() {
    let mut s = SceneSettings::default();
    assert_eq!(s.theme, Theme::Industrial);
    assert_eq!(s.floor(), [0x191d29, 0x353c4b]);
    assert_eq!(s.light(), 10.);
    assert_eq!(s.opacity, 0.4);
    assert!(s.grid);
    s.light_multiplier = 1.5;
    assert_eq!(s.light(), 15.);
    s.theme = Theme::Light;
    assert_eq!(s.light(), 21.);
    assert_eq!(s.floor(), [0xecf0f1, 0xcccccc]);
    assert_eq!(s.preview_theme(), m2m_rig_catalog::PreviewTheme::Light);
    s.turntable = 1.;
    assert!((s.angular_speed() - std::f32::consts::TAU / 60.).abs() < 1e-6);
}
