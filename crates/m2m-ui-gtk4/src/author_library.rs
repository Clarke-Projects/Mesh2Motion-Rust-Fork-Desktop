//! Native GTK adapter to the already qualified m2m-persistence repository.
//! No second storage engine, no legacy profile reads or owner migration here.
//! Preserve untouched record JSON exactly and compare whole-repository CAS
//! token on save or deletion. A fresh native-only profile starts empty.
use crate::{author::AuthorDraft, catalog::Assets, display_adjustment::sha};
use m2m_document::{AnimationDocument, MAX_DOCUMENT_BYTES};
use m2m_persistence::{CommitReceipt, Durability, Error, Repository, Snapshot};
use serde_json::value::RawValue;
use std::{fs::DirBuilder, os::unix::fs::DirBuilderExt, path::Path};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
#[derive(Clone, Debug)]
pub struct SavedEntry {
    pub id: String,
    pub digest: String,
    pub document: AnimationDocument,
    pub source_name: Option<String>,
    pub saved_at: u64,
    bytes: Vec<u8>,
}
impl SavedEntry {
    pub fn open(&self, assets: &Assets) -> Result<AuthorDraft, String> {
        let mut draft = AuthorDraft::from_json(assets, &self.bytes)?;
        draft.bind_saved(self.id.clone(), self.digest.clone());
        draft.set_source_name(self.source_name.clone());
        Ok(draft)
    }
}
pub struct AuthorLibrary {
    repo: Repository,
}
impl AuthorLibrary {
    pub fn open(root: &Path) -> Result<Self, String> {
        if !root.is_absolute() {
            return Err("Authored library requires an absolute private directory".into());
        }
        match DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(err(e)),
        }
        let repo = Repository::open(root).map_err(err)?;
        let store = Self { repo };
        match store.repo.snapshot() {
            Ok(_) => {}
            Err(Error::Missing) => {
                let receipt = store.repo.initialize_legacy(b"[]").map_err(err)?;
                store.confirm(receipt)?;
            }
            Err(e) => return Err(err(e)),
        }
        Ok(store)
    }
    fn confirm(&self, receipt: CommitReceipt) -> Result<(), String> {
        if receipt.durability != Durability::Synced {
            self.repo.confirm_observed(&receipt.token).map_err(err)?;
        }
        Ok(())
    }
    fn entries(snapshot: &Snapshot) -> Result<Vec<SavedEntry>, String> {
        let raw = Self::raw_records(snapshot)?;
        if raw.len() != snapshot.entries.len() {
            return Err("Saved repository record count changed".into());
        }
        snapshot
            .entries
            .iter()
            .zip(raw)
            .map(|(record, wire)| {
                let fields: std::collections::HashMap<String, Box<RawValue>> =
                    serde_json::from_str(wire.get()).map_err(err)?;
                let bytes = fields
                    .get("document")
                    .ok_or("Missing stored document bytes")?
                    .get()
                    .as_bytes()
                    .to_vec();
                if bytes.len() > MAX_DOCUMENT_BYTES {
                    return Err("Saved document exceeds native document budget".into());
                }
                let actual = sha(&bytes);
                let digest = record
                    .document_digest
                    .clone()
                    .unwrap_or_else(|| actual.clone());
                if record.document_digest.is_some() && digest != actual {
                    return Err(
                        "Stored authored document digest unverified; preserve original bytes"
                            .into(),
                    );
                }
                Ok(SavedEntry {
                    id: record.id.clone(),
                    digest,
                    document: record.document.clone(),
                    source_name: record.source_name.clone(),
                    saved_at: record.saved_at,
                    bytes,
                })
            })
            .collect()
    }
    fn raw_records(snapshot: &Snapshot) -> Result<Vec<Box<RawValue>>, String> {
        // RawValue retains the exact source member bytes (including unknown
        // whitespace/order) for every untouched record. Repository performs
        // bounded full-array validation before any replacement.
        serde_json::from_slice(snapshot.current_bytes()).map_err(err)
    }
    pub fn list(&self) -> Result<Vec<SavedEntry>, String> {
        Self::entries(&self.repo.snapshot().map_err(err)?)
    }
    pub fn get(&self, id: &str, expected_digest: &str) -> Result<SavedEntry, String> {
        let entry = self
            .list()?
            .into_iter()
            .find(|e| e.id == id)
            .ok_or("Unknown saved authored clip")?;
        if entry.digest != expected_digest {
            return Err("Saved clip digest mismatch".into());
        }
        Ok(entry)
    }
    pub fn save(&self, draft: &AuthorDraft) -> Result<SavedEntry, String> {
        self.save_with_catalog(draft, |_| Ok(()))
    }

    /// Installed applicationOwner.apply_committed_clip transaction: storage
    /// first, actual live insertion second, compensate only this write on
    /// failure. The existing Repository revision+digest CAS owns all bytes.
    pub fn save_with_catalog(
        &self,
        draft: &AuthorDraft,
        apply: impl FnOnce(&[SavedEntry]) -> Result<(), String>,
    ) -> Result<SavedEntry, String> {
        if draft.document().channels.is_empty() {
            return Err("Create at least one keyframe before saving".into());
        }
        // This is a playable library entry, not an arbitrary JSON document.
        draft.export()?;
        let bytes = draft.json_bytes()?;
        let digest = sha(&bytes);
        let snapshot = self.repo.snapshot().map_err(err)?;
        let entries = Self::entries(&snapshot)?;
        let document = draft.document();
        let same = entries.iter().position(|e| {
            e.document.rig == document.rig && e.document.clip.name == document.clip.name
        });
        if let Some(i) = same {
            if entries[i].digest == digest {
                apply(&entries)?;
                return Ok(entries[i].clone());
            }
            if draft.saved_binding() != Some((entries[i].id.as_str(), entries[i].digest.as_str())) {
                return Err("Saved clip changed or has the same name; open its exact stored revision or choose a new name".into());
            }
            if document.revision <= entries[i].document.revision {
                return Err("Saved clip revision is not newer; open the exact saved clip or choose a new name".into());
            }
        }
        if same.is_none() && entries.len() >= m2m_persistence::MAX_CLIPS {
            return Err("Authored library is full".into());
        }
        let id = same.map_or_else(|| format!("authored-{digest}"), |i| entries[i].id.clone());
        let saved_at = u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(err)?
                .as_millis(),
        )
        .map_err(err)?;
        // Original installed save_once_reducer hashes exact document JSON
        // bytes. Do not pass the document through Value, which reorders keys.
        let row = RawValue::from_string(format!(
            r#"{{"id":{},"document":{},"source_name":{},"saved_at":{},"document_digest":{}}}"#,
            serde_json::to_string(&id).map_err(err)?,
            std::str::from_utf8(&bytes).map_err(err)?,
            serde_json::to_string(&draft.source_name()).map_err(err)?,
            saved_at,
            serde_json::to_string(&digest).map_err(err)?,
        ))
        .map_err(err)?;
        let mut raw = Self::raw_records(&snapshot)?;
        if let Some(i) = same {
            raw[i] = row;
        } else {
            raw.push(row);
        }
        let payload = serde_json::to_vec(&raw).map_err(err)?;
        self.replace_with_catalog(&snapshot, &payload, |entries| {
            let saved = entries
                .iter()
                .find(|e| e.id == id && e.digest == digest)
                .cloned()
                .ok_or("Committed saved entry is missing")?;
            apply(entries)?;
            Ok(saved)
        })
    }

    fn replace_with_catalog<T>(
        &self,
        before: &Snapshot,
        payload: &[u8],
        apply: impl FnOnce(&[SavedEntry]) -> Result<T, String>,
    ) -> Result<T, String> {
        let receipt = self.repo.replace(&before.token, payload).map_err(err)?;
        let token = receipt.token.clone();
        let result = (|| {
            self.confirm(receipt)?;
            let observed = self.repo.snapshot().map_err(err)?;
            if observed.token != token {
                return Err("Saved repository changed before live insertion".into());
            }
            apply(&Self::entries(&observed)?)
        })();
        match result {
            Ok(value) => Ok(value),
            Err(cause) => {
                // Compensation is an ordinary new checked revision, exactly
                // like the repository's existing native transaction. Never
                // overwrite an intervening save or restore the migration root.
                let restored = self
                    .repo
                    .replace(&token, before.current_bytes())
                    .map_err(err)
                    .and_then(|r| self.confirm(r));
                match restored {
                    Ok(()) => Err(format!(
                        "Live catalog change failed; saved bytes restored: {cause}"
                    )),
                    Err(e) => Err(format!(
                        "Live catalog change failed: {cause}; exact compensation refused: {e}"
                    )),
                }
            }
        }
    }

    /// Caller must obtain visible permission to delete this exact observed
    /// immutable ID/digest. CAS protects against another instance's changes.
    pub fn delete(&self, id: &str, expected_digest: &str) -> Result<(), String> {
        self.delete_with_catalog(id, expected_digest, |_| Ok(()))
    }

    pub fn delete_with_catalog(
        &self,
        id: &str,
        expected_digest: &str,
        apply: impl FnOnce(&[SavedEntry]) -> Result<(), String>,
    ) -> Result<(), String> {
        let snapshot = self.repo.snapshot().map_err(err)?;
        // Installed exact record-delete kernel, including missing/mismatched
        // raw digest refusals.
        let payload = m2m_persistence::delete_exact_record_bytes(
            snapshot.current_bytes(),
            id,
            expected_digest,
        )
        .map_err(|e| format!("Saved clip deletion refused: {e:?}"))?;
        self.replace_with_catalog(&snapshot, &payload, apply)
    }
}
