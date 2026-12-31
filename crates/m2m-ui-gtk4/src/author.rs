//! Native animation authoring application adapter using the existing canonical
//! Rust document validation, keyframe planner, history and GLB export. The
//! observed reference skeleton supplies ordered local bind rest; no synthetic
//! rig or parallel interpolation engine.
use crate::catalog::Assets;
use m2m_document::{
    create_empty_document,
    document_history_plan::{plan as history_plan, HistoryOp, HistoryPlan, HISTORY_VISIBLE},
    keyframe_editor::{remove_keyframe, upsert_keyframe},
    with_channel, AnimationDocument, AnimationKeyframe, AnimationProperty, AnimationRestTransform,
    AnimationValidation, DocumentCandidateContext, Interpolation, LiveRigCatalog, RigRestBone,
    ValidationState,
};
use m2m_glb_animation_export::{prepare_document, write_animation_glb, TrustedSkeleton};
use m2m_rig_catalog::SkeletonType;
use m2m_skeleton_edit::UndoRedoHistory;
use mesh2motion_rust_fork_desktop_wgpu_renderer::SkinnedRig;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};
#[derive(Clone)]
pub struct AuthorDraft {
    pub model: PathBuf,
    document: AnimationDocument,
    trusted: TrustedSkeleton,
    history: UndoRedoHistory<Arc<AnimationDocument>>,
    // The installed document store retains a bounded, sequential revision
    // history distinct from editable undo/redo branches. Decisions use the
    // already-qualified Rust document_history_plan; snapshots are immutable.
    retained: Vec<Arc<AnimationDocument>>,
    saved_binding: Option<(String, String)>,
    source_name: Option<String>,
}
impl AuthorDraft {
    pub fn create(
        assets: &Assets,
        family: SkeletonType,
        name: &str,
        duration: f64,
    ) -> Result<Self, String> {
        let entry = assets
            .catalog
            .by_skeleton_type(family)
            .ok_or("Unknown reference skeleton")?;
        let model = assets.path(&entry.model_file)?;
        let rig = SkinnedRig::load(&model, None).map_err(|e| e.to_string())?;
        let mut parents = HashMap::new();
        for (i, node) in rig.nodes.iter().enumerate() {
            for &child in &node.children {
                if parents.insert(child, i).is_some() {
                    return Err("Multiple node parents".into());
                }
            }
        }
        let indices: HashMap<_, _> = rig
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(i, &n)| (n, i))
            .collect();
        let mut names = HashSet::new();
        let mut rows = Vec::new();
        for (&node, name) in rig.joint_nodes.iter().zip(&rig.joint_names) {
            if !names.insert(name) {
                return Err("Ambiguous reference bone names".into());
            }
            let local = rig.nodes.get(node).ok_or("Missing actual bone node")?;
            let parent = parents.get(&node).and_then(|p| indices.get(p)).copied();
            rows.push(RigRestBone {
                name: name.clone(),
                parent,
                rest: AnimationRestTransform {
                    position: local.translation.map(f64::from),
                    quaternion: local.rotation.map(f64::from),
                    scale: local.scale.map(f64::from),
                },
            });
        }
        let mut document = create_empty_document(family.key(), &rows, name, duration)
            .map_err(|e| format!("Rig identity: {e:?}"))?;
        let rest = rows.into_iter().map(|r| r.rest).collect::<Vec<_>>();
        document.rest_transforms = Some(rest.clone());
        document
            .validate(&document.rig.fingerprint, &document.bones)
            .map_err(|v| v.join("; "))?;
        let trusted = TrustedSkeleton {
            rig: document.rig.clone(),
            bones: document.bones.clone(),
            snapshot_local: rest.clone(),
            bind_rest: Some(rest),
        };
        Ok(Self {
            model,
            retained: vec![Arc::new(document.clone())],
            document,
            trusted,
            history: UndoRedoHistory::new(HISTORY_VISIBLE),
            saved_binding: None,
            source_name: None,
        })
    }
    /// Import the exact selected bundled clip into an independent draft using
    /// the canonical Rust clip import and explicitly qualified bone bindings.
    /// No preview retarget, display warp or implicit authored-library mutation.
    pub fn from_bundled(
        assets: &Assets,
        family: SkeletonType,
        name: &str,
        clip_id: &str,
    ) -> Result<Self, String> {
        use m2m_document::{
            import_clip_as_document, ExactSourceBoneBinding, SelectedSourceClip, SourceClipTrack,
            SourceTrackInterpolation, SourceTrackKind,
        };
        use mesh2motion_rust_fork_desktop_wgpu_renderer::Interpolation as NativeInterpolation;
        let clip = assets
            .clips(family, m2m_rig_catalog::PreviewTheme::Dark)?
            .into_iter()
            .find(|c| c.id == clip_id)
            .ok_or("Unknown bundled animation")?;
        let source = crate::display_export::bounded(&clip.file)?;
        let native = SkinnedRig::animation_from_bytes(&source)
            .map_err(|e| e.to_string())?
            .ok_or("Selected bundled clip has no animation")?;
        let duration = f64::from(native.duration);
        let mut draft = Self::create(assets, family, name, duration.max(0.001))?;
        let bindings = draft
            .document
            .bones
            .iter()
            .map(|b| ExactSourceBoneBinding {
                source_bone_name: b.display_name.clone(),
                bone_id: b.id.clone(),
            })
            .collect::<Vec<_>>();
        let mut tracks = Vec::new();
        let mut ordered = native.tracks.into_iter().collect::<Vec<_>>();
        ordered.sort_by(|a, b| a.0.cmp(&b.0));
        for (bone, node) in ordered {
            macro_rules! field {
                ($member:ident, $suffix:literal, $kind:expr) => {
                    if let Some(t) = node.$member {
                        tracks.push(SourceClipTrack {
                            name: format!("{bone}.{}", $suffix),
                            kind: $kind,
                            interpolation: match t.interpolation {
                                NativeInterpolation::Linear => SourceTrackInterpolation::Linear,
                                NativeInterpolation::Step => SourceTrackInterpolation::Discrete,
                            },
                            times: t.times,
                            values: t.values.into_iter().flatten().collect(),
                        });
                    }
                };
            }
            field!(translations, "position", SourceTrackKind::Vector);
            field!(rotations, "quaternion", SourceTrackKind::Quaternion);
            field!(scales, "scale", SourceTrackKind::Vector);
        }
        let count = tracks.len();
        if count == 0 {
            return Err("Selected bundled clip is empty".into());
        }
        let imported = import_clip_as_document(
            &SelectedSourceClip {
                name: clip.label.clone(),
                duration_seconds: duration,
                tracks,
            },
            &draft.document,
            &clip.label,
            draft.context(),
            &bindings,
        )
        .map_err(|e| format!("Bundled source could not be admitted: {e:?}"))?;
        if imported.report.imported != count || !imported.report.skipped.is_empty() {
            return Err(format!(
                "Bundled source contains unbound tracks: {:?}",
                imported.report.skipped
            ));
        }
        let mut document = imported.document;
        document.clip.name = name.to_owned();
        draft.adopt(document)?;
        draft.source_name = Some(clip.label);
        Ok(draft)
    }

    /// The JSON document is validated against the actual selected source rig,
    /// not against self-reported identities inside the imported JSON.
    pub fn from_json(assets: &Assets, bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > m2m_document::MAX_DOCUMENT_BYTES {
            return Err("Animation document exceeds size bound".into());
        }
        let doc: AnimationDocument = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let family = SkeletonType::from_key(&doc.rig.identifier).ok_or("Unknown document rig")?;
        let mut draft = Self::create(assets, family, &doc.clip.name, doc.clip.duration_seconds)?;
        draft.adopt(doc)?;
        Ok(draft)
    }

    pub fn json_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate_candidate(&self.document)?;
        serde_json::to_vec(&self.document).map_err(|e| e.to_string())
    }

    pub fn read_json(assets: &Assets, path: &std::path::Path) -> Result<Self, String> {
        use std::io::Read;
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        if !f.metadata().map_err(|e| e.to_string())?.is_file() {
            return Err("Expected a regular animation document file".into());
        }
        let mut bytes = Vec::new();
        f.take(m2m_document::MAX_DOCUMENT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let mut draft = Self::from_json(assets, &bytes)?;
        draft.source_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| format!("file:{n}"));
        Ok(draft)
    }

    pub(crate) fn read_json_input(assets: &Assets, inputs: &crate::file_access::InputFiles) -> Result<Self, String> {
        let paths = inputs.paths();
        let [path] = paths.as_slice() else { return Err("Choose one animation document".into()); };
        let Some(scope) = inputs.scope() else { return Self::read_json(assets, path); };
        let bytes = scope.read(path, m2m_document::MAX_DOCUMENT_BYTES as u64)?;
        let mut draft = Self::from_json(assets, &bytes)?;
        draft.source_name = path.file_name().and_then(|n| n.to_str()).map(|n| format!("file:{n}"));
        Ok(draft)
    }

    pub(crate) fn write_json_output(target: &crate::file_access::OutputFile, bytes: &[u8]) -> Result<(), String> {
        let Some(scope) = target.scope() else { return Self::write_json(target.path(), bytes); };
        if target.path().extension().and_then(|v| v.to_str()) != Some("json")
            || bytes.is_empty() || bytes.len() > m2m_document::MAX_DOCUMENT_BYTES {
            return Err("Choose a bounded .json animation document".into());
        }
        scope.write_atomic(bytes)
    }

    /// Exact chosen destination, same-directory atomic replacement after
    /// native chooser confirmation; never truncate an existing document.
    pub fn write_json(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
        use std::{
            fs::OpenOptions,
            io::Write,
            os::unix::fs::OpenOptionsExt,
            sync::atomic::{AtomicU64, Ordering},
        };
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        if path.extension().and_then(|v| v.to_str()) != Some("json")
            || bytes.is_empty()
            || bytes.len() > m2m_document::MAX_DOCUMENT_BYTES
        {
            return Err("Choose a bounded .json animation document".into());
        }
        let parent = path
            .parent()
            .ok_or("Missing document destination directory")?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let temp = parent.join(format!(
            ".m2m-author-{}-{stamp}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let result = (|| {
            f.write_all(bytes)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&temp, path)
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&temp);
            return Err(e.to_string());
        }
        Ok(())
    }

    pub fn source_name(&self) -> Option<&str> {
        self.source_name.as_deref()
    }
    pub fn set_source_name(&mut self, source: Option<String>) {
        self.source_name = source;
    }
    pub fn saved_binding(&self) -> Option<(&str, &str)> {
        self.saved_binding
            .as_ref()
            .map(|(id, digest)| (id.as_str(), digest.as_str()))
    }
    pub fn bind_saved(&mut self, id: String, digest: String) {
        self.saved_binding = Some((id, digest));
    }
    pub fn clear_saved_binding(&mut self) {
        self.saved_binding = None;
    }
    fn revision_values(&self) -> Vec<u64> {
        self.retained.iter().map(|d| d.revision).collect()
    }
    pub fn retained_revisions(&self) -> Vec<u64> {
        let revisions = self.revision_values();
        match history_plan(&revisions, HistoryOp::History) {
            Ok(HistoryPlan::History { start }) => revisions[start..].to_vec(),
            _ => Vec::new(),
        }
    }
    pub fn retained_document(&self, revision: u64) -> Option<AnimationDocument> {
        match history_plan(
            &self.revision_values(),
            HistoryOp::Undo {
                target: Some(revision),
            },
        )
        .ok()?
        {
            HistoryPlan::Undo { index, .. } => Some((*self.retained.get(index)?.as_ref()).clone()),
            _ => None,
        }
    }
    /// Exact existing installed store undo: restore a retained revision's
    /// immutable payload at a NEW revision; never revive a revision number.
    pub fn restore_retained(&mut self, revision: u64) -> Result<(), String> {
        let mut next = self
            .retained_document(revision)
            .ok_or("Revision not retained")?;
        next.revision = self.document.revision;
        self.apply(next)?;
        self.finish_commit();
        Ok(())
    }
    /// Installed service revision floor survives cancellation and a new
    /// session. Adopt a new initial document before any user edit.
    pub fn raise_initial_revision(&mut self, floor: u64) -> Result<(), String> {
        if self.document.revision <= floor {
            let mut initial = self.document.clone();
            initial.revision = floor.checked_add(1).ok_or("Revision overflow")?;
            self.adopt(initial)?;
        }
        Ok(())
    }
    pub fn finish_commit(&mut self) {
        self.history = UndoRedoHistory::new(HISTORY_VISIBLE);
    }
    fn append_revision(&mut self, mut next: AnimationDocument) -> Result<(), String> {
        next.revision = self
            .document
            .revision
            .checked_add(1)
            .ok_or("Revision overflow")?;
        let HistoryPlan::Append { drop_front, .. } = history_plan(
            &self.revision_values(),
            HistoryOp::Commit {
                revision: next.revision,
            },
        )
        .map_err(|_| "Invalid retained revision history")?
        else {
            return Err("Revision mismatch".into());
        };
        self.validate_candidate(&next)?;
        if drop_front {
            self.retained.remove(0);
        }
        self.retained.push(Arc::new(next.clone()));
        self.document = next;
        Ok(())
    }
    pub fn document(&self) -> &AnimationDocument {
        &self.document
    }
    fn context(&self) -> DocumentCandidateContext<'_> {
        DocumentCandidateContext {
            rig_identifier: &self.trusted.rig.identifier,
            live: LiveRigCatalog {
                fingerprint: &self.trusted.rig.fingerprint,
                bones: &self.trusted.bones,
            },
        }
    }
    pub fn validate_candidate(&self, next: &AnimationDocument) -> Result<(), String> {
        if next.rig.identifier != self.trusted.rig.identifier {
            return Err("Document rig identifier differs from actual native editor".into());
        }
        if next
            .rest_transforms
            .as_ref()
            .is_some_and(|r| Some(r) != self.trusted.bind_rest.as_ref())
        {
            return Err("Document rest transforms differ from actual native bind rest".into());
        }
        next.validate(&self.trusted.rig.fingerprint, &self.trusted.bones)
            .map_err(|v| v.join("; "))?;
        if serde_json::to_vec(next).map_or(true, |v| v.len() > m2m_document::MAX_DOCUMENT_BYTES) {
            return Err("Document exceeds native size budget".into());
        }
        Ok(())
    }
    pub fn adopt(&mut self, mut next: AnimationDocument) -> Result<(), String> {
        self.validate_candidate(&next)?;
        next.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: vec![],
        };
        self.retained = vec![Arc::new(next.clone())];
        self.finish_commit();
        self.document = next;
        Ok(())
    }
    pub fn replace_document(&mut self, mut next: AnimationDocument) -> Result<(), String> {
        self.validate_candidate(&next)?;
        next.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: vec![],
        };
        self.apply(next)
    }
    pub fn replace_channel(
        &mut self,
        bone: &str,
        property: AnimationProperty,
        keys: Vec<AnimationKeyframe>,
    ) -> Result<(), String> {
        if keys.is_empty() {
            return Err("Empty native MCP keyframe channel".into());
        }
        let next = with_channel(&self.document, bone, property, keys, self.context());
        self.apply(next)
    }
    fn apply(&mut self, next: AnimationDocument) -> Result<(), String> {
        self.validate_candidate(&next)?;
        if next.validation.state == ValidationState::Invalid {
            return Err(next.validation.errors.join("; "));
        }
        let prior = self
            .retained
            .last()
            .cloned()
            .ok_or("Missing current revision")?;
        self.append_revision(next)?;
        self.history.store(prior);
        Ok(())
    }
    pub fn upsert(
        &mut self,
        bone: &str,
        property: AnimationProperty,
        time: f64,
        values: Vec<f64>,
        mode: Option<Interpolation>,
    ) -> Result<(), String> {
        let keys = self
            .document
            .channels
            .iter()
            .find(|c| c.bone_id == bone && c.property == property)
            .map(|c| c.keyframes.as_slice())
            .unwrap_or_default();
        let keys = upsert_keyframe(keys, property, time, values, mode)
            .map_err(|_| "Invalid keyframe input")?;
        let next = with_channel(&self.document, bone, property, keys, self.context());
        self.apply(next)
    }
    /// Timeline double-click inserts the actual evaluated local transform at
    /// the selected time. An absent channel samples the trusted bind rest;
    /// no identity substitute and no independent editor pose.
    /// The installed keyframe editor's move contract is already ported in
    /// m2m-document::keyframe_editor. Bind it directly, not a second planner.
    pub fn move_timeline_keyframe(
        &mut self,
        bone: &str,
        property: AnimationProperty,
        from: f64,
        to: f64,
    ) -> Result<f64, String> {
        use m2m_document::keyframe_editor::{move_keyframe, MovePlan};
        let channel = self
            .document
            .channels
            .iter()
            .find(|c| c.bone_id == bone && c.property == property)
            .ok_or("Unknown timeline channel")?;
        match move_keyframe(
            &channel.keyframes,
            from,
            to,
            self.document.clip.duration_seconds,
        )
        .map_err(|_| "Invalid keyframe move")?
        {
            MovePlan::Overlap => {
                Err("Keyframe would overlap another keyframe; move it to a free time".into())
            }
            MovePlan::Write { target, keyframes } => {
                let next = with_channel(&self.document, bone, property, keyframes, self.context());
                self.apply(next)?;
                Ok(target)
            }
        }
    }

    pub fn insert_sampled_keyframe(
        &mut self,
        bone: &str,
        property: AnimationProperty,
        time: f64,
    ) -> Result<(), String> {
        let index = self
            .document
            .bones
            .iter()
            .position(|b| b.id == bone)
            .ok_or("Unknown timeline bone")?;
        let sampled = self
            .sample(time)?
            .into_iter()
            .find(|row| row.bone_id == bone && row.property == property)
            .map(|r| r.values);
        let values = if let Some(v) = sampled {
            v
        } else {
            let rest = self
                .trusted
                .bind_rest
                .as_ref()
                .and_then(|r| r.get(index))
                .ok_or("Trusted rest transform unavailable")?;
            match property {
                AnimationProperty::Position => rest.position.to_vec(),
                AnimationProperty::Quaternion => rest.quaternion.to_vec(),
                AnimationProperty::Scale => rest.scale.to_vec(),
            }
        };
        self.upsert(bone, property, time, values, None)
    }

    pub fn remove(
        &mut self,
        bone: &str,
        property: AnimationProperty,
        time: f64,
    ) -> Result<(), String> {
        let channel = self
            .document
            .channels
            .iter()
            .find(|c| c.bone_id == bone && c.property == property)
            .ok_or("No authored channel")?;
        let keys = remove_keyframe(&channel.keyframes, time)
            .map_err(|_| "Invalid keyframe time")?
            .ok_or("No authored keyframe")?;
        let next = if keys.is_empty() {
            let mut d = self.document.clone();
            d.channels
                .retain(|c| c.bone_id != bone || c.property != property);
            d
        } else {
            with_channel(&self.document, bone, property, keys, self.context())
        };
        self.apply(next)
    }
    pub fn undo(&mut self) -> bool {
        let mut history = self.history.clone();
        let Some(current) = self.retained.last().cloned() else {
            return false;
        };
        let Some(d) = history.undo(current) else {
            return false;
        };
        if self.append_revision((*d).clone()).is_err() {
            return false;
        }
        self.history = history;
        true
    }
    pub fn redo(&mut self) -> bool {
        let mut history = self.history.clone();
        let Some(current) = self.retained.last().cloned() else {
            return false;
        };
        let Some(d) = history.redo(current) else {
            return false;
        };
        if self.append_revision((*d).clone()).is_err() {
            return false;
        }
        self.history = history;
        true
    }
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }
    pub fn sample(&self, time: f64) -> Result<Vec<m2m_document::EvaluatedValue>, String> {
        m2m_document::evaluate_document_at_time(
            &self.document,
            &self.trusted.rig.fingerprint,
            &self.trusted.bones,
            time,
        )
        .map_err(|e| format!("Draft evaluation: {e:?}"))
    }
    pub fn export_full(&self) -> Result<Vec<u8>, String> {
        let model = crate::display_export::bounded(&self.model)?;
        let clip = self.export()?;
        crate::full_glb_export::append_animations(&model, &[(&self.document.clip.name, clip)])
    }
    pub fn export(&self) -> Result<Vec<u8>, String> {
        let clip = prepare_document(&self.trusted, &self.document)
            .map_err(|e| format!("Author export: {e}"))?;
        write_animation_glb(&self.trusted, &[clip]).map_err(|e| format!("Author export: {e}"))
    }
}
