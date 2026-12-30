//! Bounded session-scoped mirror storage for the shared AnimationDocument v1.
//! The real application remains authoritative through the trusted frontend
//! request/response bridge. Re-export preserves existing public MCP paths.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

pub use m2m_document::*;

pub const MAX_DRAFTS: usize = 16;
pub const MAX_HISTORY: usize = 32;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DraftError {
    TooLarge,
    Invalid(Vec<String>),
    Missing,
    RevisionConflict,
    Capacity,
    LockPoisoned,
}

#[derive(Clone)]
struct Draft {
    current: AnimationDocument,
    history: Vec<AnimationDocument>,
    bytes: usize,
}

/// Limits active session drafts and per-draft history; only validated documents enter.
#[derive(Clone, Default)]
pub struct AnimationDraftStore(Arc<Mutex<BTreeMap<String, Draft>>>);

impl AnimationDraftStore {
    pub fn create(
        &self,
        session: &str,
        mut document: AnimationDocument,
        fingerprint: &str,
        catalog: &[AnimationBone],
    ) -> Result<(), DraftError> {
        if session.is_empty() || session.len() > 128 {
            return Err(DraftError::Invalid(vec![
                "invalid session identifier".into()
            ]));
        }
        let bytes = serde_json::to_vec(&document)
            .map_err(|_| DraftError::TooLarge)?
            .len();
        if bytes > MAX_DOCUMENT_BYTES {
            return Err(DraftError::TooLarge);
        }
        document
            .validate(fingerprint, catalog)
            .map_err(DraftError::Invalid)?;
        document.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: Vec::new(),
        };
        let mut entries = self.0.lock().map_err(|_| DraftError::LockPoisoned)?;
        if entries.contains_key(session) {
            return Err(DraftError::RevisionConflict);
        }
        if entries.len() >= MAX_DRAFTS {
            return Err(DraftError::Capacity);
        }
        entries.insert(
            session.to_owned(),
            Draft {
                current: document.clone(),
                history: vec![document],
                bytes,
            },
        );
        Ok(())
    }

    pub fn get(&self, session: &str) -> Result<AnimationDocument, DraftError> {
        self.0
            .lock()
            .map_err(|_| DraftError::LockPoisoned)?
            .get(session)
            .map(|d| d.current.clone())
            .ok_or(DraftError::Missing)
    }

    /// Reconcile the validated mirror with the application-owned document. A
    /// GUI edit can advance several revisions between MCP requests; do not
    /// invent intermediate history or allow a same-revision content overwrite.
    pub fn reconcile_authoritative(
        &self,
        session: &str,
        mut document: AnimationDocument,
        fingerprint: &str,
        catalog: &[AnimationBone],
    ) -> Result<AnimationDocument, DraftError> {
        document
            .validate(fingerprint, catalog)
            .map_err(DraftError::Invalid)?;
        document.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: Vec::new(),
        };
        let bytes = serde_json::to_vec(&document)
            .map_err(|_| DraftError::TooLarge)?
            .len();
        if bytes > MAX_DOCUMENT_BYTES {
            return Err(DraftError::TooLarge);
        }
        let mut entries = self.0.lock().map_err(|_| DraftError::LockPoisoned)?;
        let draft = entries.get_mut(session).ok_or(DraftError::Missing)?;
        if document.revision < draft.current.revision
            || (document.revision == draft.current.revision && document != draft.current)
        {
            return Err(DraftError::RevisionConflict);
        }
        if document.revision > draft.current.revision {
            draft.current = document.clone();
            draft.bytes = bytes;
            draft.history.push(document.clone());
            if draft.history.len() > MAX_HISTORY {
                draft.history.remove(0);
            }
        }
        Ok(document)
    }

    /// Atomically replace one channel's keyframes and append a new revision.
    /// This is the bounded primitive used by a future incremental MCP operation;
    /// it deliberately accepts only a live catalog supplied by the application.
    pub fn set_bone_keyframes(
        &self,
        session: &str,
        expected_revision: u64,
        replacement: AnimationChannel,
        live_rig: LiveRigCatalog<'_>,
    ) -> Result<AnimationDocument, DraftError> {
        if replacement.keyframes.len() > MAX_KEYFRAMES {
            return Err(DraftError::Invalid(vec!["too many keyframes".into()]));
        }
        let encoded = serde_json::to_vec(&replacement).map_err(|_| DraftError::TooLarge)?;
        if encoded.len() > MAX_DOCUMENT_BYTES {
            return Err(DraftError::TooLarge);
        }

        let mut next = self.get(session)?;
        if next.revision != expected_revision {
            return Err(DraftError::RevisionConflict);
        }
        let next_revision = expected_revision
            .checked_add(1)
            .ok_or(DraftError::RevisionConflict)?;
        let channel = next.channels.iter_mut().find(|channel| {
            channel.bone_id == replacement.bone_id && channel.property == replacement.property
        });
        if let Some(channel) = channel {
            channel.keyframes = replacement.keyframes;
        } else {
            next.channels.push(replacement);
        }
        next.revision = next_revision;
        self.commit(
            session,
            expected_revision,
            next,
            live_rig.fingerprint,
            live_rig.bones,
        )
    }

    pub fn commit(
        &self,
        session: &str,
        expected_revision: u64,
        mut next: AnimationDocument,
        fingerprint: &str,
        catalog: &[AnimationBone],
    ) -> Result<AnimationDocument, DraftError> {
        let bytes = serde_json::to_vec(&next)
            .map_err(|_| DraftError::TooLarge)?
            .len();
        if bytes > MAX_DOCUMENT_BYTES {
            return Err(DraftError::TooLarge);
        }
        next.validate(fingerprint, catalog)
            .map_err(DraftError::Invalid)?;
        next.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: Vec::new(),
        };
        let mut entries = self.0.lock().map_err(|_| DraftError::LockPoisoned)?;
        let draft = entries.get_mut(session).ok_or(DraftError::Missing)?;
        if draft.current.revision != expected_revision
            || Some(next.revision) != expected_revision.checked_add(1)
        {
            return Err(DraftError::RevisionConflict);
        }
        draft.current = next.clone();
        draft.bytes = bytes;
        draft.history.push(next.clone());
        if draft.history.len() > MAX_HISTORY {
            draft.history.remove(0);
        }
        Ok(next)
    }

    /// Restore a retained snapshot as a new revision without rewriting history.
    pub fn undo(
        &self,
        session: &str,
        expected_revision: u64,
        target_revision: u64,
        fingerprint: &str,
        catalog: &[AnimationBone],
    ) -> Result<AnimationDocument, DraftError> {
        let mut entries = self.0.lock().map_err(|_| DraftError::LockPoisoned)?;
        let draft = entries.get_mut(session).ok_or(DraftError::Missing)?;
        if draft.current.revision != expected_revision {
            return Err(DraftError::RevisionConflict);
        }
        let Some(mut restored) = draft
            .history
            .iter()
            .find(|document| document.revision == target_revision)
            .cloned()
        else {
            return Err(DraftError::Missing);
        };
        restored.revision = expected_revision
            .checked_add(1)
            .ok_or(DraftError::RevisionConflict)?;
        restored
            .validate(fingerprint, catalog)
            .map_err(DraftError::Invalid)?;
        restored.validation = AnimationValidation {
            state: ValidationState::Valid,
            errors: Vec::new(),
        };
        let bytes = serde_json::to_vec(&restored)
            .map_err(|_| DraftError::TooLarge)?
            .len();
        if bytes > MAX_DOCUMENT_BYTES {
            return Err(DraftError::TooLarge);
        }
        draft.bytes = bytes;
        draft.current = restored.clone();
        draft.history.push(restored.clone());
        if draft.history.len() > MAX_HISTORY {
            draft.history.remove(0);
        }
        Ok(restored)
    }

    pub fn remove(&self, session: &str) -> Result<(), DraftError> {
        self.0
            .lock()
            .map_err(|_| DraftError::LockPoisoned)?
            .remove(session)
            .map(|_| ())
            .ok_or(DraftError::Missing)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn valid() -> (AnimationDocument, Vec<AnimationBone>) {
        let bones = vec![AnimationBone {
            id: "human:bone:000".into(),
            display_name: "root".into(),
            index: 0,
            parent_id: None,
        }];
        let doc = AnimationDocument {
            schema_version: ANIMATION_DOCUMENT_SCHEMA.into(),
            rig: AnimationRig {
                identifier: "human".into(),
                fingerprint: "a".repeat(64),
            },
            bones: bones.clone(),
            rest_transforms: None,
            clip: AnimationClip {
                name: "walk".into(),
                duration_seconds: 1.0,
            },
            channels: vec![AnimationChannel {
                bone_id: bones[0].id.clone(),
                property: AnimationProperty::Quaternion,
                keyframes: vec![AnimationKeyframe {
                    time_seconds: 0.0,
                    values: vec![0.0, 0.0, 0.0, 1.0],
                    interpolation: Interpolation::Slerp,
                }],
            }],
            revision: 1,
            validation: AnimationValidation {
                state: ValidationState::Valid,
                errors: vec![],
            },
        };
        (doc, bones)
    }
    #[test]
    fn reconcile_reads_real_gui_revision_without_inventing_history_or_rewriting_same_revision() {
        let (doc, bones) = valid();
        let fingerprint = "a".repeat(64);
        let store = AnimationDraftStore::default();
        store
            .create("owner", doc.clone(), &fingerprint, &bones)
            .unwrap();
        let current = store.get("owner").unwrap();
        let mut edited = current.clone();
        edited.revision += 3;
        edited.clip.name = "GUI edited".into();
        assert_eq!(
            store
                .reconcile_authoritative("owner", edited.clone(), &fingerprint, &bones)
                .unwrap(),
            edited
        );
        assert!(matches!(
            store.reconcile_authoritative("owner", current, &fingerprint, &bones),
            Err(DraftError::RevisionConflict)
        ));
        let mut forged = edited.clone();
        forged.clip.name = "different content at same revision".into();
        assert!(matches!(
            store.reconcile_authoritative("owner", forged, &fingerprint, &bones),
            Err(DraftError::RevisionConflict)
        ));
        assert_eq!(store.get("owner").unwrap(), edited);
        assert!(matches!(
            store.undo(
                "owner",
                edited.revision,
                edited.revision - 1,
                &fingerprint,
                &bones
            ),
            Err(DraftError::Missing)
        ));
    }

    #[test]
    fn mutation_is_revision_checked_and_atomic() {
        let (doc, bones) = valid();
        let store = AnimationDraftStore::default();
        let fp = "a".repeat(64);
        store.create("client-1", doc.clone(), &fp, &bones).unwrap();
        let mut next = doc;
        next.revision = 2;
        next.clip.name = "run".into();
        assert!(store
            .commit("client-1", 1, next.clone(), &fp, &bones)
            .is_ok());
        let mut stale = next.clone();
        stale.revision = 3;
        assert_eq!(
            store.commit("client-1", 1, stale, &fp, &bones),
            Err(DraftError::RevisionConflict)
        );
        assert_eq!(store.get("client-1").unwrap(), next);
    }

    #[test]
    fn keyframe_replacement_appends_revision_atomically() {
        let (doc, bones) = valid();
        let store = AnimationDraftStore::default();
        let fingerprint = "a".repeat(64);
        store
            .create("client-1", doc.clone(), &fingerprint, &bones)
            .unwrap();

        let replacement = vec![
            AnimationKeyframe {
                time_seconds: 0.0,
                values: vec![0.0, 0.0, 0.0, 1.0],
                interpolation: Interpolation::Slerp,
            },
            AnimationKeyframe {
                time_seconds: 0.5,
                values: vec![
                    0.0,
                    0.0,
                    std::f64::consts::FRAC_1_SQRT_2,
                    std::f64::consts::FRAC_1_SQRT_2,
                ],
                interpolation: Interpolation::Slerp,
            },
        ];
        let committed = store
            .set_bone_keyframes(
                "client-1",
                1,
                AnimationChannel {
                    bone_id: bones[0].id.clone(),
                    property: AnimationProperty::Quaternion,
                    keyframes: replacement.clone(),
                },
                LiveRigCatalog {
                    fingerprint: &fingerprint,
                    bones: &bones,
                },
            )
            .unwrap();
        assert_eq!(committed.revision, 2);
        assert_eq!(committed.channels[0].keyframes, replacement);

        let before_rejection = store.get("client-1").unwrap();
        let invalid = store.set_bone_keyframes(
            "client-1",
            2,
            AnimationChannel {
                bone_id: "human:bone:999".into(),
                property: AnimationProperty::Position,
                keyframes: vec![AnimationKeyframe {
                    time_seconds: 0.0,
                    values: vec![0.0, 0.0, 0.0],
                    interpolation: Interpolation::Linear,
                }],
            },
            LiveRigCatalog {
                fingerprint: &fingerprint,
                bones: &bones,
            },
        );
        assert!(matches!(invalid, Err(DraftError::Invalid(_))));
        assert_eq!(store.get("client-1").unwrap(), before_rejection);

        let stale = store.set_bone_keyframes(
            "client-1",
            1,
            AnimationChannel {
                bone_id: bones[0].id.clone(),
                property: AnimationProperty::Quaternion,
                keyframes: replacement,
            },
            LiveRigCatalog {
                fingerprint: &fingerprint,
                bones: &bones,
            },
        );
        assert_eq!(stale, Err(DraftError::RevisionConflict));
        assert_eq!(store.get("client-1").unwrap(), before_rejection);
    }

    #[test]
    fn keyframe_replacement_rejects_payload_over_limits_without_mutation() {
        let (doc, bones) = valid();
        let store = AnimationDraftStore::default();
        let fingerprint = "a".repeat(64);
        store
            .create("client-1", doc.clone(), &fingerprint, &bones)
            .unwrap();
        let too_many = vec![
            AnimationKeyframe {
                time_seconds: 0.0,
                values: vec![0.0, 0.0, 0.0, 1.0],
                interpolation: Interpolation::Slerp,
            };
            MAX_KEYFRAMES + 1
        ];
        assert!(matches!(
            store.set_bone_keyframes(
                "client-1",
                1,
                AnimationChannel {
                    bone_id: bones[0].id.clone(),
                    property: AnimationProperty::Quaternion,
                    keyframes: too_many,
                },
                LiveRigCatalog {
                    fingerprint: &fingerprint,
                    bones: &bones,
                },
            ),
            Err(DraftError::Invalid(_))
        ));
        assert_eq!(store.get("client-1").unwrap(), doc);
    }

    #[test]
    fn undo_restores_snapshot_as_new_revision() {
        let (doc, bones) = valid();
        let store = AnimationDraftStore::default();
        let fp = "a".repeat(64);
        store.create("client-1", doc.clone(), &fp, &bones).unwrap();
        let mut next = doc.clone();
        next.revision = 2;
        next.clip.name = "run".into();
        store.commit("client-1", 1, next, &fp, &bones).unwrap();

        let restored = store.undo("client-1", 2, 1, &fp, &bones).unwrap();
        assert_eq!(restored.revision, 3);
        assert_eq!(restored.clip.name, "walk");
        assert_eq!(store.get("client-1").unwrap(), restored);
        assert_eq!(
            store.get("client-1").unwrap().validation.state,
            ValidationState::Valid
        );
    }
}
