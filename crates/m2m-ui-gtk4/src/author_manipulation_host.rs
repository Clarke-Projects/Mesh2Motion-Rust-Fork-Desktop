//! Native authoring bridge for the verified installed-source gesture kernel.
//! GTK owns pointer arbitration, accepted-frame serials and invalidation;
//! this module maps exact renderer and document witnesses without inventing
//! transforms or making a second keyframe planner.
use crate::{
    app_state::PageObservation,
    author::AuthorDraft,
    author_manipulation::{
        picking, ray, ray_camera_from_view, Affine12, BoneFrame, CameraFrame, GizmoMode,
        Transaction, TrsEdit,
    },
    viewport::{EditorBoneFrame, EditorFrameReceipt, EditorFrameSource},
};
use m2m_document::{AnimationDocument, AnimationProperty, EvaluatedValue};
use std::path::PathBuf;

/// Native renderer and document store use glTF XYZW. The delivered Hermes
/// public driver uses WXYZ. Never pass the arrays through unchanged.
pub fn xyzw_to_wxyz(q: [f64; 4]) -> [f64; 4] {
    [q[3], q[0], q[1], q[2]]
}

pub fn wxyz_to_xyzw(q: [f64; 4]) -> [f64; 4] {
    [q[1], q[2], q[3], q[0]]
}

fn native_bone_frame(frame: &EditorBoneFrame) -> BoneFrame {
    BoneFrame {
        world: Affine12(frame.world.0),
        parent_world: frame.parent_world.map(|m| Affine12(m.0)),
        local_position: frame.local.position,
        local_rotation: xyzw_to_wxyz(frame.local.quaternion),
        local_scale: frame.local.scale,
    }
}

/// A missing parent matrix here means native local inversion failed, not
/// that the bone is a root. Even an actual root has a renderer-derived
/// parent witness when its local affine is invertible.
fn require_editable_bone(frame: &BoneFrame) -> Result<(), String> {
    let parent = frame
        .parent_world
        .ok_or("Missing accepted parent transform")?;
    if !frame.finite() || parent.inverse().is_none() {
        return Err("Singular or nonfinite accepted bone frame".into());
    }
    Ok(())
}

/// Exact native pose/camera from a previously accepted editor observation.
/// The caller MUST first obtain this observation via
/// AuthorAuthority::accepted_editor_frame(current physical picture size),
/// which additionally checks the worker serial and current owner view.
#[derive(Clone, Debug)]
pub struct NativeAuthorFrame {
    pub camera: CameraFrame,
    pub ray_camera: ray::Camera,
    pub bones: Vec<BoneFrame>,
    pub receipt: EditorFrameReceipt,
    names: Vec<String>,
}

impl NativeAuthorFrame {
    pub fn from_accepted(
        draft: &AuthorDraft,
        observation: &PageObservation,
    ) -> Result<Self, String> {
        let doc = draft.document();
        let render = &observation.render;
        let receipt = render
            .editor_frame
            .ok_or("Missing accepted authoring frame receipt")?;
        if receipt.source != EditorFrameSource::AuthorDocument
            || receipt.requested.dimensions != render.dimensions
            || receipt.requested.time != render.time
            || receipt.requested.bones != render.bones
            || !receipt.near.is_finite()
            || !receipt.far.is_finite()
            || receipt.near <= 0.
            || receipt.far <= receipt.near
            || !receipt
                .view_matrix
                .iter()
                .chain(receipt.projection_matrix.iter())
                .all(|v| v.is_finite())
        {
            return Err("Invalid accepted authoring camera/receipt".into());
        }
        let camera = CameraFrame {
            view_projection: render.view_projection,
            dimensions: render.dimensions,
            camera: render.camera,
            camera_target: render.camera_target,
        };
        if !camera.finite() || camera.camera == camera.camera_target {
            return Err("Invalid accepted authoring camera".into());
        }
        // Preserve the actual accepted split matrices, including native
        // orthographic projection and explicit camera up at the poles.
        let ray_camera = ray_camera_from_view(
            receipt.view_matrix.map(f64::from),
            receipt.projection_matrix.map(f64::from),
            !receipt.requested.orthographic,
        )
        .map_err(|e| format!("Accepted editor ray camera: {e:?}"))?;
        let identity = m2m_document::rig_identity_v1(&observation.skeleton_type, &render.rest)
            .map_err(|e| format!("Accepted editor rig identity: {e:?}"))?;
        if observation.skeleton_type != doc.rig.identifier
            || identity.fingerprint != doc.rig.fingerprint
            || identity.bones != doc.bones
            || render.bone_names.len() != doc.bones.len()
            || render
                .bone_names
                .iter()
                .zip(&doc.bones)
                .any(|(name, b)| name != &b.display_name)
        {
            return Err("Accepted editor rig differs from current document".into());
        }
        let frames = render
            .editor_bones
            .as_ref()
            .ok_or("Missing accepted editor bone pose")?;
        if frames.len() != doc.bones.len()
            || doc
                .bones
                .iter()
                .enumerate()
                .any(|(i, b)| usize::from(b.index) != i)
        {
            return Err("Accepted editor pose is not in document bone order".into());
        }
        let bones = frames.iter().map(native_bone_frame).collect::<Vec<_>>();
        if bones.iter().any(|b| !b.finite()) {
            return Err("Nonfinite accepted editor bone pose".into());
        }
        Ok(Self {
            camera,
            ray_camera,
            bones,
            receipt,
            names: render.bone_names.clone(),
        })
    }

    /// Installed newAnimationWorkspace.ts 246-265, 333-339: closest bone in
    /// normalized canvas coordinates, strict first-index tie, then reject
    /// root (no next-closest fall-through). Input is physical picture pixels.
    pub fn pick_bone(&self, screen: [f64; 2]) -> Option<usize> {
        if screen.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let world = self
            .bones
            .iter()
            .map(BoneFrame::origin_world)
            .collect::<Vec<_>>();
        let names = self.names.iter().map(String::as_str).collect::<Vec<_>>();
        let index = picking::pick_bone(
            &world,
            screen[0],
            screen[1],
            0.,
            0.,
            f64::from(self.camera.dimensions[0]),
            f64::from(self.camera.dimensions[1]),
            &self.receipt.view_matrix.map(f64::from),
            &self.receipt.projection_matrix.map(f64::from),
            0.02,
        )?;
        (!picking::rejects_root(&names, index)).then_some(index)
    }

    /// Only the selected bone needs an invertible parent to start a drag.
    /// The production driver consumes the exact split ray camera (including
    /// either projection kind); the installed ray oracle covers both.
    pub fn editable_bone(&self, index: usize) -> Result<&BoneFrame, String> {
        let frame = self
            .bones
            .get(index)
            .ok_or("Selected bone is outside the accepted frame")?;
        require_editable_bone(frame)?;
        Ok(frame)
    }
}

pub fn property_for_mode(mode: GizmoMode) -> AnimationProperty {
    match mode {
        GizmoMode::Translate => AnimationProperty::Position,
        GizmoMode::Rotate => AnimationProperty::Quaternion,
        GizmoMode::Scale => AnimationProperty::Scale,
    }
}

/// Convert the single component controlled by the active gesture, not all
/// three TRS arrays; rotation is reordered back to document XYZW.
fn edit_values(mode: GizmoMode, edit: TrsEdit) -> Result<Vec<f64>, String> {
    let values = match mode {
        GizmoMode::Translate => edit.position.to_vec(),
        GizmoMode::Rotate => wxyz_to_xyzw(edit.quaternion).to_vec(),
        GizmoMode::Scale => edit.scale.to_vec(),
    };
    if values
        .iter()
        .any(|v| !v.is_finite() || !(*v as f32).is_finite())
    {
        return Err("Gesture transform is not representable in the native renderer".into());
    }
    if mode == GizmoMode::Rotate {
        let norm = values.iter().map(|v| v * v).sum::<f64>().sqrt();
        if !norm.is_finite() || (norm - 1.).abs() > 1e-4 {
            return Err("Gesture quaternion is not normalized".into());
        }
    }
    Ok(values)
}

/// The GTK host must supply its live selection/cursor/generation on each
/// update and release. A new accepted pose is NOT substituted mid-gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EditContext {
    pub generation: u64,
    pub bone: usize,
    pub mode: GizmoMode,
    pub cursor_time: f64,
    pub selected_key_time: Option<f64>,
}

/// Validated, immutable gesture-start identity. The bounded document snapshot
/// plus model path distinguishes different drafts sharing a revision number.
/// The editor's semantic generation additionally rejects recreations/seeks;
/// camera/size, playback and ownership fences remain GTK's responsibility.
#[derive(Clone, Debug)]
pub struct EditWitness {
    context: EditContext,
    document: AnimationDocument,
    model: PathBuf,
    key_time: f64,
}

impl EditWitness {
    pub fn capture(draft: &AuthorDraft, context: EditContext) -> Result<Self, String> {
        let document = draft.document();
        draft.validate_candidate(document)?;
        let bone = document
            .bones
            .get(context.bone)
            .filter(|b| usize::from(b.index) == context.bone)
            .ok_or("No selected document bone")?;
        if !context.cursor_time.is_finite()
            || context.cursor_time < 0.
            || context.cursor_time > document.clip.duration_seconds
        {
            return Err("Gesture cursor is outside the document".into());
        }
        let keys = document
            .channels
            .iter()
            .find(|c| c.bone_id == bone.id && c.property == property_for_mode(context.mode))
            .map(|c| c.keyframes.as_slice())
            .unwrap_or_default();
        // Installed keyframeEditor.ts:258-267, selected marker has priority.
        let key_time = m2m_document::keyframe_editor::selected_key(keys, context.selected_key_time)
            .map_err(|_| "Invalid selected gesture key")?
            .map_or(context.cursor_time, |k| k.time_seconds);
        Ok(Self {
            context,
            document: document.clone(),
            model: draft.model.clone(),
            key_time,
        })
    }

    pub fn key_time(&self) -> f64 {
        self.key_time
    }

    pub fn check(&self, draft: &AuthorDraft, current: EditContext) -> Result<(), String> {
        if current != self.context
            || draft.model != self.model
            || draft.document() != &self.document
        {
            return Err("Author gesture is stale; draft, cursor or selection changed".into());
        }
        Ok(())
    }

    /// An ephemeral evaluated row for the existing renderer's override path.
    /// No upsert/approval/history change occurs on pointer move.
    pub fn preview_value(
        &self,
        draft: &AuthorDraft,
        current: EditContext,
        edit: TrsEdit,
    ) -> Result<EvaluatedValue, String> {
        self.check(draft, current)?;
        let bone = &self.document.bones[self.context.bone];
        Ok(EvaluatedValue {
            bone_id: bone.id.clone(),
            index: bone.index,
            property: property_for_mode(self.context.mode),
            values: edit_values(self.context.mode, edit)?,
        })
    }

    fn transaction_value(
        &self,
        draft: &AuthorDraft,
        current: EditContext,
        tx: &Transaction,
    ) -> Result<EvaluatedValue, String> {
        if tx.generation != self.context.generation
            || tx.bone_id != self.context.bone
            || tx.mode != self.context.mode
        {
            return Err("Gesture transaction does not match the frozen witness".into());
        }
        self.preview_value(draft, current, tx.edit)
    }

    /// Run the actual revision planner on an isolated draft with the exact
    /// same retained history. AuthorDraft's validator remains authoritative.
    pub fn validate_transaction(
        &self,
        draft: &AuthorDraft,
        current: EditContext,
        tx: &Transaction,
    ) -> Result<(), String> {
        let value = self.transaction_value(draft, current, tx)?;
        let mut candidate = draft.clone();
        candidate.upsert(
            &value.bone_id,
            value.property,
            self.key_time,
            value.values,
            None,
        )
    }

    /// One actual upsert on release. The witness stops a second commit after
    /// the first has advanced the document revision; undo/redo is retained.
    /// Returns the written marker time for the GTK owner's selected-key field.
    pub fn commit_transaction(
        &self,
        draft: &mut AuthorDraft,
        current: EditContext,
        tx: &Transaction,
    ) -> Result<f64, String> {
        let value = self.transaction_value(draft, current, tx)?;
        draft.upsert(
            &value.bone_id,
            value.property,
            self.key_time,
            value.values,
            None,
        )?;
        Ok(self.key_time)
    }
}

/// Apply only the temporary edited component to the existing evaluated
/// renderer pose; authored channels absent at the cursor get a preview row.
pub fn apply_preview_row(rows: &mut Vec<EvaluatedValue>, value: EvaluatedValue) {
    rows.retain(|row| row.index != value.index || row.property != value.property);
    rows.push(value);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{author_manipulation::GizmoAxis, catalog::Assets};
    use m2m_document::Interpolation;
    use m2m_rig_catalog::SkeletonType;
    use std::path::Path;

    fn real_draft() -> AuthorDraft {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let assets = Assets::open(&root).expect("actual bundled reference inventory");
        AuthorDraft::create(&assets, SkeletonType::Human, "Author gesture witness", 1.)
            .expect("actual native Human reference")
    }

    fn nonroot(draft: &AuthorDraft) -> usize {
        draft
            .document()
            .bones
            .iter()
            .position(|b| b.parent_id.is_some())
            .expect("non-root real reference bone")
    }

    fn edit() -> TrsEdit {
        // Nonidentity + nonsymmetric quaternion to catch silent component order.
        TrsEdit {
            position: [0.1, 0.2, 0.3],
            quaternion: [0.5, 0.5, 0.5, -0.5],
            scale: [1., 1., 1.],
        }
    }

    #[test]
    fn exact_native_quaternion_order_and_missing_parent_refusal() {
        let draft = real_draft();
        let bone = nonroot(&draft);
        let mut local = draft.document().rest_transforms.as_ref().unwrap()[bone].clone();
        local.quaternion = [0.5, 0.5, -0.5, 0.5];
        let frame = EditorBoneFrame {
            world: m2m_scene::Affine64::IDENTITY,
            parent_world: None,
            local,
        };
        let observed = native_bone_frame(&frame);
        assert_eq!(observed.local_rotation, [0.5, 0.5, 0.5, -0.5]);
        assert_eq!(
            wxyz_to_xyzw(observed.local_rotation),
            frame.local.quaternion
        );
        assert!(require_editable_bone(&observed).is_err());
    }

    #[test]
    fn actual_author_draft_single_channel_marker_commit_preview_undo_redo() {
        let mut draft = real_draft();
        let bone = nonroot(&draft);
        let id = draft.document().bones[bone].id.clone();
        draft
            .upsert(
                &id,
                AnimationProperty::Quaternion,
                0.25,
                vec![0., 0., 0., 1.],
                Some(Interpolation::Step),
            )
            .unwrap();
        draft
            .upsert(
                &id,
                AnimationProperty::Position,
                0.65,
                vec![0.1, 0.2, 0.3],
                None,
            )
            .unwrap();
        let before = draft.document().clone();
        let context = EditContext {
            generation: 42,
            bone,
            mode: GizmoMode::Rotate,
            cursor_time: 0.5,
            selected_key_time: Some(0.25),
        };
        let witness = EditWitness::capture(&draft, context).unwrap();
        assert_eq!(witness.key_time(), 0.25);
        let tx = Transaction {
            bone_id: bone,
            mode: GizmoMode::Rotate,
            axis: GizmoAxis::X,
            edit: edit(),
            generation: context.generation,
        };
        let mut sample = draft.sample(context.cursor_time).unwrap();
        let temporary = witness.preview_value(&draft, context, tx.edit).unwrap();
        assert_eq!(temporary.values, vec![0.5, 0.5, -0.5, 0.5]);
        apply_preview_row(&mut sample, temporary);
        assert_eq!(sample.len(), before.channels.len());
        assert_eq!(draft.document(), &before);
        witness.validate_transaction(&draft, context, &tx).unwrap();
        assert_eq!(draft.document(), &before);
        assert_eq!(
            witness
                .commit_transaction(&mut draft, context, &tx)
                .unwrap(),
            0.25
        );
        let after = draft.document().clone();
        assert_eq!(after.revision, before.revision + 1);
        assert_eq!(after.channels.len(), before.channels.len());
        let quaternion = after
            .channels
            .iter()
            .find(|c| c.property == AnimationProperty::Quaternion)
            .unwrap();
        assert_eq!(quaternion.keyframes.len(), 1);
        assert_eq!(quaternion.keyframes[0].time_seconds, 0.25);
        assert_eq!(quaternion.keyframes[0].values, vec![0.5, 0.5, -0.5, 0.5]);
        assert_eq!(quaternion.keyframes[0].interpolation, Interpolation::Slerp);
        assert_eq!(
            after
                .channels
                .iter()
                .find(|c| c.property == AnimationProperty::Position),
            before
                .channels
                .iter()
                .find(|c| c.property == AnimationProperty::Position)
        );
        assert!(witness
            .commit_transaction(&mut draft, context, &tx)
            .is_err());
        assert_eq!(draft.document(), &after);
        assert!(draft.undo());
        assert_eq!(draft.document().channels, before.channels);
        assert!(draft.redo());
        assert_eq!(draft.document().channels, after.channels);
    }

    #[test]
    fn stale_generation_selection_cursor_or_document_does_not_mutate() {
        let mut draft = real_draft();
        let bone = nonroot(&draft);
        let before = draft.document().clone();
        let context = EditContext {
            generation: 7,
            bone,
            mode: GizmoMode::Translate,
            cursor_time: 0.5,
            selected_key_time: None,
        };
        let witness = EditWitness::capture(&draft, context).unwrap();
        let mut tx = Transaction {
            bone_id: bone,
            mode: context.mode,
            axis: GizmoAxis::X,
            edit: edit(),
            generation: 8,
        };
        assert!(witness
            .commit_transaction(&mut draft, context, &tx)
            .is_err());
        tx.generation = context.generation;
        for current in [
            EditContext {
                generation: 8,
                ..context
            },
            EditContext {
                cursor_time: 0.7,
                ..context
            },
            EditContext { bone: 0, ..context },
            EditContext {
                mode: GizmoMode::Rotate,
                ..context
            },
        ] {
            assert!(witness
                .commit_transaction(&mut draft, current, &tx)
                .is_err());
        }
        assert_eq!(draft.document(), &before);
        assert!(!draft.can_undo());
        let mut preview = draft.sample(context.cursor_time).unwrap();
        apply_preview_row(
            &mut preview,
            witness.preview_value(&draft, context, tx.edit).unwrap(),
        );
        assert_eq!(preview.len(), 1);
        assert_eq!(preview[0].values, vec![0.1, 0.2, 0.3]);
        assert!(draft.document().channels.is_empty());
        // A replaced revision with otherwise unchanged owner context is also stale.
        let id = draft.document().bones[bone].id.clone();
        draft
            .upsert(&id, AnimationProperty::Scale, 0.75, vec![1.2, 1., 1.], None)
            .unwrap();
        let other_edit = draft.document().clone();
        assert!(witness
            .commit_transaction(&mut draft, context, &tx)
            .is_err());
        assert_eq!(draft.document(), &other_edit);
    }
}
