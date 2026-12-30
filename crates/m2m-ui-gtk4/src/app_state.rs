//! Live state projection from actual GTK frame acceptance and application page.
//! No fabricated mesh, camera, tool state or file identifiers. The publisher
//! never loads a separate model merely to satisfy a snapshot.
use crate::{catalog::Assets, viewport::RenderObservation};
use mesh2motion_rust_fork_desktop_mcp::*;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Debug)]
pub struct PageObservation {
    pub render: RenderObservation,
    pub process_step: String,
    pub skeleton_type: String,
    pub catalog_rig: Option<m2m_rig_catalog::SkeletonType>,
    pub active_animation: Option<String>,
    pub active_track_count: Option<u32>,
    pub active_duration: Option<f32>,
}
type EditorPendingFrames = BTreeMap<&'static str, Option<u64>>;
type ObservedLibrary = Option<(
    m2m_rig_catalog::SkeletonType,
    Arc<Vec<m2m_rig_catalog::RigAnimation>>,
)>;
#[derive(Clone, Default)]
pub struct Observations(
    Rc<RefCell<BTreeMap<&'static str, PageObservation>>>,
    Rc<RefCell<BTreeSet<(&'static str, &'static str)>>>,
    Rc<RefCell<ObservedLibrary>>,
    Rc<RefCell<EditorPendingFrames>>,
);
impl Observations {
    pub fn library(
        &self,
        family: m2m_rig_catalog::SkeletonType,
        entries: Vec<m2m_rig_catalog::RigAnimation>,
    ) {
        *self.2.borrow_mut() = Some((family, Arc::new(entries)));
    }
    pub fn pointer(&self, page: &'static str, gesture: &'static str, active: bool) {
        if active {
            self.1.borrow_mut().insert((page, gesture));
        } else {
            self.1.borrow_mut().remove(&(page, gesture));
        }
    }
    pub fn interacting(&self, page: &str) -> bool {
        self.1.borrow().iter().any(|(p, _)| *p == page)
    }

    /// Mark pending before attempting a changed request. Only a successful
    /// enqueue may replace None with its exact worker serial. In-flight old
    /// frames may still display, but they cannot authorize direct picking.
    pub fn editor_pending(&self, page: &'static str, serial: Option<u64>) {
        let mut pending = self.3.borrow_mut();
        if pending.get(page).copied() != Some(serial) {
            pending.insert(page, serial);
        }
    }
    /// Exact accepted frame for a new interaction. The caller must pass the
    /// *current owner* state's expected camera/time/generation and actual
    /// physical picture dimensions; do not derive expected from the receipt.
    pub fn editor_frame(
        &self,
        page: &str,
        source: crate::viewport::EditorFrameSource,
        expected: crate::viewport::EditorFrameView,
    ) -> Option<PageObservation> {
        let serial = self.3.borrow().get(page).copied().flatten()?;
        let accepted = self.get(page)?;
        let receipt = accepted.render.editor_frame?;
        if !receipt.matches(serial, source, expected)
            || accepted.render.dimensions != expected.dimensions
            || accepted.render.editor_bones.as_ref()?.len() != accepted.render.rest.len()
        {
            return None;
        }
        Some(accepted)
    }
    pub fn accept(&self, page: &'static str, value: PageObservation) {
        self.0.borrow_mut().insert(page, value);
    }
    pub fn clear(&self, page: &'static str) {
        self.0.borrow_mut().remove(page);
        self.3.borrow_mut().remove(page);
    }
    pub fn get(&self, page: &str) -> Option<PageObservation> {
        self.0.borrow().get(page).cloned()
    }
}
pub struct Publisher {
    rigs: Vec<RigInfo>,
    manifest: BTreeMap<&'static str, Vec<m2m_rig_catalog::RigAnimation>>,
    observations: Observations,
    started: Instant,
    sequence: u64,
}
impl Publisher {
    pub fn new(assets: Arc<Assets>, observations: Observations) -> Self {
        let rigs = assets
            .catalog
            .entries
            .iter()
            .map(|r| RigInfo {
                key: r.skeleton_type.key().into(),
                display_name: r.rig_display_name.clone(),
                model_asset: r.model_file.clone(),
                rig_asset: r.rig_file.clone(),
                animation_assets: r.animations.iter().map(|c| c.file.clone()).collect(),
            })
            .collect();
        let manifest = assets
            .catalog
            .entries
            .iter()
            .map(|r| {
                let mut rows = assets.catalog.animations_for(r.skeleton_type).to_vec();
                rows.sort_by(|a, b| a.name.cmp(&b.name));
                (r.skeleton_type.key(), rows)
            })
            .collect();
        Self {
            rigs,
            manifest,
            observations,
            started: Instant::now(),
            sequence: 0,
        }
    }
    pub fn snapshot(&mut self, page: &str, enabled: bool) -> Result<ControlSnapshot, String> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or("snapshot sequence exhausted")?;
        let obs = self.observations.get(page);
        let app_page = match page {
            "Explore" => AppPage::Explore,
            "New Animation" => AppPage::NewAnimation,
            "Use Your Model" => AppPage::Create,
            "Use Your Rigged Model" => AppPage::Retarget,
            "Remix" => AppPage::Remix,
            _ => AppPage::Unknown,
        };
        let rigs = self.rigs.clone();
        let mut animations = vec![];
        let mut active_index = None;
        if let Some(obs) = &obs {
            if let Some(family) = obs.catalog_rig {
                let projected = if page == "Explore" {
                    self.observations
                        .2
                        .borrow()
                        .as_ref()
                        .filter(|(f, _)| *f == family)
                        .map(|(_, a)| a.clone())
                } else {
                    None
                };
                let clips = if let Some(rows) = projected.as_ref() {
                    rows.as_ref()
                } else {
                    self.manifest
                        .get(family.key())
                        .ok_or("Unknown observed rig catalog")?
                };
                for (i, c) in clips.iter().enumerate() {
                    let active = obs.active_animation.as_ref()
                        == Some(if page == "Explore" { &c.file } else { &c.name });
                    if active {
                        active_index = Some(i as u32);
                    }
                    animations.push(AnimationInfo {
                        index: i as u32,
                        name: c.name.clone(),
                        duration_s: if active {
                            obs.active_duration.unwrap_or(c.duration as f32)
                        } else {
                            c.duration as f32
                        },
                        track_count: if active {
                            obs.active_track_count.unwrap_or(0)
                        } else {
                            0
                        },
                        source_type: if c.file.starts_with("imported:") {
                            AnimationSource::CustomImport
                        } else {
                            AnimationSource::DefaultLibrary
                        },
                        tags: c.tags.clone(),
                        rig: Some(family.key().into()),
                        origin: if active {
                            AnimationOrigin::Loaded
                        } else {
                            AnimationOrigin::Manifest
                        },
                    });
                }
            }
        }
        let visible = obs.is_some();
        let (model, skeleton, camera, canvas, renderer_name, step, active_meshes, vertex_count) =
            if let Some(o) = obs {
                let r = o.render;
                let bones = r.bone_names.len();
                (
                    ModelSummary {
                        loaded: true,
                        mesh_count: r.meshes,
                        vertex_count: r.vertices as u64,
                        triangle_count: r.triangles as u64,
                    },
                    SkeletonSummary {
                        loaded: bones > 0,
                        skeleton_type: o.skeleton_type,
                        bone_count: bones as u32,
                        bone_names: r.bone_names.into_iter().take(512).collect(),
                        truncated: Some(bones > 512),
                        root_name: r.root_name,
                    },
                    CameraSummary { position: r.camera },
                    CanvasInfo {
                        width: r.dimensions[0],
                        height: r.dimensions[1],
                    },
                    Some(format!("wgpu {:?}", r.backend)),
                    o.process_step,
                    r.meshes as usize,
                    r.vertices,
                )
            } else {
                (
                    ModelSummary {
                        loaded: false,
                        mesh_count: 0,
                        vertex_count: 0,
                        triangle_count: 0,
                    },
                    SkeletonSummary {
                        loaded: false,
                        skeleton_type: "none".into(),
                        bone_count: 0,
                        bone_names: vec![],
                        truncated: None,
                        root_name: None,
                    },
                    CameraSummary { position: [0.; 3] },
                    CanvasInfo {
                        width: 0,
                        height: 0,
                    },
                    None,
                    "Awaiting actual viewport frame".into(),
                    0,
                    0,
                )
            };
        let snapshot = ControlSnapshot {
            meta: SnapshotMeta {
                schema_version: "1.0".into(),
                sequence: self.sequence,
                captured_at: chrono::Utc::now().to_rfc3339(),
                age_ms: 0,
            },
            application: ApplicationInfo {
                phase: if visible {
                    AppPhase::Ready
                } else {
                    AppPhase::Loading
                },
                page: app_page,
                version: crate::settings::product_version().into(),
                build: option_env!("M2M_UI_REVISION")
                    .unwrap_or("native-development")
                    .into(),
                uptime_ms: self.started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64,
                diagnostics_enabled: enabled,
                last_error: None,
                phase_inputs: Some(PhaseInputs {
                    first_frame_rendered: visible,
                    has_loaded_model: visible,
                    engine_attached: visible,
                    active_meshes,
                    vertex_count,
                }),
            },
            renderer: RendererInfo {
                created: visible,
                context_lost: false,
                loop_state: RenderLoopInfo {
                    active: visible,
                    stopped: false,
                    consecutive_failures: 0,
                },
                canvas,
                gl: renderer_name.map(|renderer| GlInfo {
                    vendor: None,
                    renderer: Some(renderer),
                    version: None,
                }),
                last_error: None,
            },
            rigs,
            animations,
            scene: SceneInfo {
                process_step: step,
                model,
                skeleton,
                animations: SceneAnimationSummary {
                    loaded_count: if active_index.is_some() { 1 } else { 0 },
                    active_index,
                },
                camera,
                object_count: active_meshes as u32,
            },
        };
        snapshot.validate().map_err(str::to_owned)?;
        Ok(snapshot)
    }
}
