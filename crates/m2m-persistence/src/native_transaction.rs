//! First standalone native writable-owner operation: exact-record deletion.
//! No host command, UI approval decision, marker cutback or owner migration.
//! The adapter owns the actual lifetime lease. Durable pending intent blocks
//! ordinary authority and requires a fresh exact projection decision on reopen.
//! No automatic replay, rollback, adoption of unrelated native state or fallback.
use crate::{
    authority::{
        JournalPhase, LegacyObservation, NativeSnapshotEvidence, PayloadIdentity, VerifiedBackup,
    },
    authority_marker::{AuthorityLease, MarkerError},
    digest,
    native_edit_journal::{self, Edit, Header},
    native_preflight::NativeBindingToken,
    CommitReceipt, Durability, Error, Repository, RevisionToken, Snapshot,
};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Debug)]
pub enum WriteError {
    Repository(Error),
    Marker(MarkerError),
    OwnerRefused,
    Pending,
    NotPending,
    WrongReceipt,
    SourceChanged,
    RecordMissing,
    DocumentDigestUnverified,
    Compensating,
    RecoveryConflict,
}
impl From<Error> for WriteError {
    fn from(value: Error) -> Self {
        Self::Repository(value)
    }
}
impl From<MarkerError> for WriteError {
    fn from(value: MarkerError) -> Self {
        Self::Marker(value)
    }
}

/// Must be freshly observed by the qualified trusted host under its frozen
/// legacy writer/owner barrier; neither these bytes nor the boolean represent
/// a public IPC/client permission. Raw values must both equal the immutable
/// native original. External backup identity/readback is actor-verified.
pub struct FreshOwnerProof<'a> {
    pub writers_frozen: bool,
    pub observed_legacy_raw: &'a [u8],
    pub observed_original_backup_raw: &'a [u8],
    pub original_backup: &'a VerifiedBackup,
}

/// Exact owner-authorized delete intent. The trusted actor must bind an
/// actual owner consent to these values; the adapter cannot authenticate UI.
#[derive(Clone, Debug)]
pub struct DeleteIntent {
    pub expected: NativeBindingToken,
    pub record_id: String,
    pub expected_document_digest: String,
    pub owner_confirmed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingToken {
    pub before: NativeBindingToken,
    pub committed: NativeBindingToken,
    pub durability: Durability,
}

/// A pending edit never authorizes replay. The observed repository revision
/// and exact raw payload determine the only supported recovery classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingRecoveryState {
    DeleteNotApplied,
    DeleteAppliedProjectionUnconfirmed,
    CompensationNotApplied,
    CompensationAppliedProjectionUnconfirmed,
}

/// Fresh bounded observation tied to the current lifetime lease. Not an
/// authorization, reusable intent or proof that UI projection really occurred.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryReceipt {
    pub journal_sha: String,
    pub original_lease: String,
    pub current_lease: String,
    pub observed: NativeBindingToken,
    pub state: PendingRecoveryState,
}

struct Pending {
    token: PendingToken,
    before_raw: Vec<u8>,
    committed_raw: Vec<u8>,
    compensation: Option<NativeBindingToken>,
    journal_sha: String,
}

pub struct NativeDeleteAdapter<'store> {
    lease: AuthorityLease<'store>,
    pending: Option<Pending>,
    clear_uncertain: bool,
}

fn identity(raw: &[u8]) -> PayloadIdentity {
    PayloadIdentity {
        sha256: digest(raw),
        byte_len: raw.len(),
    }
}

impl<'store> NativeDeleteAdapter<'store> {
    pub fn new(lease: AuthorityLease<'store>) -> Self {
        Self {
            lease,
            pending: None,
            clear_uncertain: false,
        }
    }

    fn observe(
        &mut self,
        expected: &NativeBindingToken,
        proof: &FreshOwnerProof<'_>,
        allow_pending: bool,
    ) -> Result<Snapshot, WriteError> {
        if !proof.writers_frozen {
            return Err(WriteError::OwnerRefused);
        }
        // Observe through the actual leased repository, not a separately
        // supplied path or client-asserted native snapshot.
        let snapshot = self
            .lease
            .guard()
            .confirm_observed(&expected.native)?
            .into_snapshot();
        if proof.observed_legacy_raw != snapshot.original_bytes()
            || proof.observed_original_backup_raw != snapshot.original_bytes()
            || proof.original_backup.payload != identity(snapshot.original_bytes())
        {
            return Err(WriteError::SourceChanged);
        }
        let journal = self.lease.confirm_observed(&expected.marker)?;
        let JournalPhase::NativeActive { active } = journal.phase() else {
            return Err(WriteError::OwnerRefused);
        };
        let native = NativeSnapshotEvidence {
            repository_id: active.activation.repository_id.clone(),
            revision: snapshot.token.revision,
            current: identity(snapshot.current_bytes()),
            immutable_original: identity(snapshot.original_bytes()),
            durable: true,
        };
        let legacy = LegacyObservation::Present {
            payload: identity(proof.observed_legacy_raw),
        };
        if allow_pending {
            self.lease.bind_native_active_inner(
                true,
                &legacy,
                &native,
                proof.original_backup,
                expected,
            )?;
        } else {
            self.lease.bind_native_active(
                true,
                &legacy,
                &native,
                proof.original_backup,
                expected,
            )?;
        }
        Ok(snapshot)
    }

    pub fn begin_delete(
        &mut self,
        intent: &DeleteIntent,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<PendingToken, WriteError> {
        self.begin_delete_with(intent, proof, Repository::replace)
    }

    fn begin_delete_with(
        &mut self,
        intent: &DeleteIntent,
        proof: &FreshOwnerProof<'_>,
        replace: impl FnOnce(&Repository, &RevisionToken, &[u8]) -> Result<CommitReceipt, Error>,
    ) -> Result<PendingToken, WriteError> {
        if self.pending.is_some()
            || self.clear_uncertain
            || native_edit_journal::artifacts_present(&self.lease)?
        {
            return Err(WriteError::Pending);
        }
        if !intent.owner_confirmed {
            return Err(WriteError::OwnerRefused);
        }
        let before = self.observe(&intent.expected, proof, false)?;
        let raw =
            delete_exact_record(&before, &intent.record_id, &intent.expected_document_digest)?;
        let after = RevisionToken {
            revision: before
                .token
                .revision
                .checked_add(1)
                .ok_or(WriteError::RecoveryConflict)?,
            payload_sha256: digest(&raw),
        };
        let edit = Edit {
            header: Header {
                version: 1,
                original_lease: self.lease.lease_id().to_owned(),
                marker: intent.expected.marker.clone(),
                before: before.token.clone(),
                after: after.clone(),
                record_id: intent.record_id.clone(),
                document_digest: intent.expected_document_digest.clone(),
                before_len: before.current_bytes().len(),
                after_len: raw.len(),
                compensation: None,
            },
            before_raw: before.current_bytes().to_vec(),
            after_raw: raw.clone(),
        };
        // Durable intent first. Failure or crash leaves a blocking artifact
        // and no native write. Native errors NEVER silently clear the intent.
        let journal_sha = native_edit_journal::persist(&self.lease, None, &edit)?;
        let receipt = replace(self.lease.guard(), &before.token, &raw)?;
        if receipt.token != after {
            return Err(WriteError::RecoveryConflict);
        }
        let token = PendingToken {
            before: intent.expected.clone(),
            committed: NativeBindingToken {
                marker: intent.expected.marker.clone(),
                native: receipt.token,
            },
            durability: receipt.durability,
        };
        self.pending = Some(Pending {
            token: token.clone(),
            before_raw: before.current_bytes().to_vec(),
            committed_raw: raw,
            compensation: None,
            journal_sha,
        });
        Ok(token)
    }

    fn exact_pending(&self, token: &PendingToken) -> Result<&Pending, WriteError> {
        let pending = self.pending.as_ref().ok_or(WriteError::NotPending)?;
        if &pending.token != token {
            return Err(WriteError::WrongReceipt);
        }
        Ok(pending)
    }

    fn confirm_pending_edit(&self, token: &PendingToken) -> Result<Edit, WriteError> {
        let pending = self.exact_pending(token)?;
        let edit =
            native_edit_journal::confirm(&self.lease)?.ok_or(WriteError::RecoveryConflict)?;
        if edit.token()? != pending.journal_sha
            || edit.header.original_lease != self.lease.lease_id()
            || edit.header.marker != token.committed.marker
            || edit.header.before != token.before.native
            || edit.header.after != token.committed.native
        {
            return Err(WriteError::RecoveryConflict);
        }
        Ok(edit)
    }

    fn clear_exact(&mut self, sha: &str, actual: &Snapshot) -> Result<(), WriteError> {
        match native_edit_journal::clear(&self.lease, sha, actual) {
            Ok(()) => {
                self.clear_uncertain = false;
                Ok(())
            }
            Err(error) => {
                // Any failure may be after unlink. Same-lease writes are
                // fenced until exact explicit recovery/reopen.
                self.clear_uncertain = true;
                Err(error.into())
            }
        }
    }

    /// Confirm actual current raw after successful owner projection. No new
    /// revision; cannot finalize if compensation has already been committed.
    pub fn finalize(
        &mut self,
        token: &PendingToken,
        projection_succeeded: bool,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<Snapshot, WriteError> {
        let pending = self.exact_pending(token)?;
        if pending.compensation.is_some() {
            return Err(WriteError::Compensating);
        }
        if !projection_succeeded {
            return Err(WriteError::OwnerRefused);
        }
        let raw = pending.committed_raw.clone();
        let edit = self.confirm_pending_edit(token)?;
        let actual = self.observe(&token.committed, proof, true)?;
        if actual.current_bytes() != raw {
            return Err(WriteError::SourceChanged);
        }
        self.clear_exact(&edit.token()?, &actual)?;
        self.pending = None;
        Ok(actual)
    }

    /// Projection failed: only the owned latest committed token can be
    /// compensated to exactly the captured before bytes, as a NEW revision.
    /// A sync-uncertain compensation is retained as pending and cannot repeat.
    pub fn begin_compensation(
        &mut self,
        token: &PendingToken,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<RevisionToken, WriteError> {
        self.begin_compensation_with(token, proof, Repository::replace)
    }

    fn begin_compensation_with(
        &mut self,
        token: &PendingToken,
        proof: &FreshOwnerProof<'_>,
        replace: impl FnOnce(&Repository, &RevisionToken, &[u8]) -> Result<CommitReceipt, Error>,
    ) -> Result<RevisionToken, WriteError> {
        let pending = self.exact_pending(token)?;
        if pending.compensation.is_some() {
            return Err(WriteError::Compensating);
        }
        let prior = pending.before_raw.clone();
        let committed = pending.committed_raw.clone();
        let mut edit = self.confirm_pending_edit(token)?;
        let actual = self.observe(&token.committed, proof, true)?;
        if actual.current_bytes() != committed {
            return Err(WriteError::SourceChanged);
        }
        let planned = RevisionToken {
            revision: actual
                .token
                .revision
                .checked_add(1)
                .ok_or(WriteError::RecoveryConflict)?,
            payload_sha256: digest(&prior),
        };
        let previous_sha = edit.token()?;
        edit.header.compensation = Some(planned.clone());
        let journal_sha = native_edit_journal::persist(&self.lease, Some(&previous_sha), &edit)?;
        let bound = NativeBindingToken {
            marker: token.committed.marker.clone(),
            native: planned.clone(),
        };
        let pending = self.pending.as_mut().expect("pending checked above");
        pending.compensation = Some(bound);
        pending.journal_sha = journal_sha;
        let receipt = replace(self.lease.guard(), &actual.token, &prior)?;
        if receipt.token != planned {
            return Err(WriteError::RecoveryConflict);
        }
        Ok(receipt.token)
    }

    pub fn finish_compensation(
        &mut self,
        token: &PendingToken,
        expected_compensation: &RevisionToken,
        projection_restored: bool,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<Snapshot, WriteError> {
        let pending = self.exact_pending(token)?;
        let bound = pending
            .compensation
            .as_ref()
            .ok_or(WriteError::NotPending)?;
        if &bound.native != expected_compensation {
            return Err(WriteError::WrongReceipt);
        }
        if !projection_restored {
            return Err(WriteError::OwnerRefused);
        }
        let bound = bound.clone();
        let raw = pending.before_raw.clone();
        let edit = self.confirm_pending_edit(token)?;
        let actual = self.observe(&bound, proof, true)?;
        if actual.current_bytes() != raw {
            return Err(WriteError::SourceChanged);
        }
        self.clear_exact(&edit.token()?, &actual)?;
        self.pending = None;
        Ok(actual)
    }

    /// Recovery is read-only except the durability re-confirmation. No
    /// automatic delete, compensation, marker change or selecting legacy.
    pub fn inspect_pending(
        &mut self,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<Option<(RecoveryReceipt, Snapshot)>, WriteError> {
        let Some(edit) = native_edit_journal::confirm(&self.lease)? else {
            if self.pending.is_some() || self.clear_uncertain {
                return Err(WriteError::RecoveryConflict);
            }
            return Ok(None);
        };
        let snapshot = self.lease.guard().snapshot()?;
        let (state, raw) =
            if snapshot.token == edit.header.before && edit.header.compensation.is_none() {
                (
                    PendingRecoveryState::DeleteNotApplied,
                    edit.before_raw.as_slice(),
                )
            } else if snapshot.token == edit.header.after {
                (
                    if edit.header.compensation.is_some() {
                        PendingRecoveryState::CompensationNotApplied
                    } else {
                        PendingRecoveryState::DeleteAppliedProjectionUnconfirmed
                    },
                    edit.after_raw.as_slice(),
                )
            } else if edit.header.compensation.as_ref() == Some(&snapshot.token) {
                (
                    PendingRecoveryState::CompensationAppliedProjectionUnconfirmed,
                    edit.before_raw.as_slice(),
                )
            } else {
                return Err(WriteError::RecoveryConflict);
            };
        if snapshot.current_bytes() != raw {
            return Err(WriteError::RecoveryConflict);
        }
        let observed = NativeBindingToken {
            marker: edit.header.marker.clone(),
            native: snapshot.token,
        };
        let actual = self.observe(&observed, proof, true)?;
        if actual.current_bytes() != raw {
            return Err(WriteError::RecoveryConflict);
        }
        let journal_sha = edit.token()?;
        let reread =
            native_edit_journal::confirm(&self.lease)?.ok_or(WriteError::RecoveryConflict)?;
        if reread.token()? != journal_sha {
            return Err(WriteError::RecoveryConflict);
        }
        Ok(Some((
            RecoveryReceipt {
                journal_sha,
                original_lease: edit.header.original_lease.clone(),
                current_lease: self.lease.lease_id().to_owned(),
                observed,
                state,
            },
            actual,
        )))
    }

    /// The new owner must explicitly choose the exact observed current
    /// state, rebuilt/verified in actual projection while both normal writers
    /// are frozen. An unapplied operation is discarded, not executed; an
    /// applied edit or compensation is accepted as actual current state only.
    /// A new request to undo/replay requires a separate later consent.
    pub fn accept_observed_recovery(
        &mut self,
        receipt: &RecoveryReceipt,
        owner_confirmed: bool,
        projection_verified: bool,
        proof: &FreshOwnerProof<'_>,
    ) -> Result<Snapshot, WriteError> {
        if !owner_confirmed || !projection_verified {
            return Err(WriteError::OwnerRefused);
        }
        let (fresh, actual) = self.inspect_pending(proof)?.ok_or(WriteError::NotPending)?;
        if &fresh != receipt {
            return Err(WriteError::WrongReceipt);
        }
        self.clear_exact(&fresh.journal_sha, &actual)?;
        self.pending = None;
        Ok(actual)
    }
}

#[derive(Deserialize)]
struct RawDocument<'a> {
    #[serde(borrow)]
    document: &'a RawValue,
}

fn delete_exact_record(
    snapshot: &Snapshot,
    id: &str,
    expected_document_digest: &str,
) -> Result<Vec<u8>, WriteError> {
    delete_exact_record_bytes(snapshot.current_bytes(), id, expected_document_digest)
}

pub fn delete_exact_record_bytes(
    raw: &[u8],
    id: &str,
    expected_document_digest: &str,
) -> Result<Vec<u8>, WriteError> {
    let typed = crate::parse_legacy(raw)?;
    let index = typed
        .iter()
        .position(|entry| entry.id == id)
        .ok_or(WriteError::RecordMissing)?;
    let entries: Vec<&RawValue> =
        serde_json::from_slice(raw).map_err(|error| Error::InvalidLegacy(error.to_string()))?;
    if entries.len() != typed.len() {
        return Err(WriteError::SourceChanged);
    }
    let document: RawDocument<'_> = serde_json::from_str(entries[index].get())
        .map_err(|error| Error::InvalidLegacy(error.to_string()))?;
    if typed[index].document_digest.as_deref() != Some(expected_document_digest)
        || digest(document.document.get().as_bytes()) != expected_document_digest
    {
        // Historical missing digest or non-exact wire encoding is not guessed.
        return Err(WriteError::DocumentDigestUnverified);
    }
    let mut result = Vec::new();
    result.push(b'[');
    for (i, entry) in entries.into_iter().enumerate() {
        if i == index {
            continue;
        }
        if result.len() > 1 {
            result.push(b',');
        }
        result.extend_from_slice(entry.get().as_bytes());
    }
    result.push(b']');
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        authority::NativeObservation,
        authority_marker::{AuthorityMarkerStore, MarkerIntent},
        tests_support::{serialize_unit_test, TestDir},
    };

    struct Fixture {
        original: Vec<u8>,
        retained: Vec<u8>,
        doc_digest: String,
        backup: VerifiedBackup,
    }
    impl Fixture {
        fn new() -> Self {
            let oracle: serde_json::Value = serde_json::from_str(include_str!(
                "../../m2m-document/tests/fixtures/js-wire-digest-oracle.json"
            ))
            .unwrap();
            let entry = |index: usize, id: &str| {
                let case = &oracle["cases"][index];
                let raw = case["compact"].as_str().unwrap();
                let sha = case["sha256"].as_str().unwrap();
                assert_eq!(digest(raw.as_bytes()), sha);
                format!(
                    r#"{{"id":"{id}","document":{raw},"source_name":null,"saved_at":1798211600000,"document_digest":"{sha}"}}"#
                )
            };
            let first = entry(0, "authored-delete");
            let second = entry(1, "authored-retain");
            let original = format!("  [\n{first},\n{second}\n] \n").into_bytes();
            let retained = format!("[{second}]").into_bytes();
            let doc_digest = oracle["cases"][0]["sha256"].as_str().unwrap().to_owned();
            let backup = VerifiedBackup {
                backup_id: "external-backup".into(),
                payload: identity(&original),
                verified_readback: true,
                external_distinct: true,
            };
            Self {
                original,
                retained,
                doc_digest,
                backup,
            }
        }
        fn proof(&self) -> FreshOwnerProof<'_> {
            FreshOwnerProof {
                writers_frozen: true,
                observed_legacy_raw: &self.original,
                observed_original_backup_raw: &self.original,
                original_backup: &self.backup,
            }
        }
        fn activate<'a>(
            &self,
            store: &'a AuthorityMarkerStore,
            repo: &Repository,
        ) -> (NativeDeleteAdapter<'a>, DeleteIntent) {
            let source = LegacyObservation::Present {
                payload: identity(&self.original),
            };
            let mut lease = store.acquire_owner().unwrap();
            let first = lease.initialize(true, &NativeObservation::Absent).unwrap();
            let start = lease
                .apply(
                    &first.token,
                    true,
                    MarkerIntent::BeginMigration {
                        migration_id: "migration".into(),
                        source: source.clone(),
                        native: NativeObservation::Absent,
                    },
                )
                .unwrap();
            let rev = repo.initialize_legacy(&self.original).unwrap();
            let native = NativeSnapshotEvidence {
                repository_id: "native-repo".into(),
                revision: 1,
                current: identity(&self.original),
                immutable_original: identity(&self.original),
                durable: true,
            };
            let prepared = lease
                .apply(
                    &start.token,
                    true,
                    MarkerIntent::Prepare {
                        source: source.clone(),
                        backup: self.backup.clone(),
                        native: native.clone(),
                    },
                )
                .unwrap();
            let active = lease
                .apply(
                    &prepared.token,
                    true,
                    MarkerIntent::ActivateNative {
                        source,
                        backup: self.backup.clone(),
                        native,
                    },
                )
                .unwrap();
            let intent = DeleteIntent {
                expected: NativeBindingToken {
                    marker: active.token,
                    native: rev.token,
                },
                record_id: "authored-delete".into(),
                expected_document_digest: self.doc_digest.clone(),
                owner_confirmed: true,
            };
            (NativeDeleteAdapter::new(lease), intent)
        }
    }

    #[test]
    fn actual_native_delete_finalize_preserves_raw_other_record_and_original() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let pending = owner.begin_delete(&intent, &f.proof()).unwrap();
        assert_eq!(pending.committed.native.revision, 2);
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        assert!(store.acquire_owner().is_err());
        assert!(matches!(
            owner.finalize(&pending, false, &f.proof()),
            Err(WriteError::OwnerRefused)
        ));
        let mut wrong = pending.clone();
        wrong.committed.native.payload_sha256 = "0".repeat(64);
        assert!(matches!(
            owner.finalize(&wrong, true, &f.proof()),
            Err(WriteError::WrongReceipt)
        ));
        let final_snapshot = owner.finalize(&pending, true, &f.proof()).unwrap();
        assert_eq!(final_snapshot.current_bytes(), f.retained);
        assert_eq!(final_snapshot.original_bytes(), f.original);
        assert_eq!(final_snapshot.entries[0].id, "authored-retain");
        assert_eq!(repo.snapshot().unwrap().token, pending.committed.native);
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Repository(Error::StaleRevision))
        ));
        drop(owner);
        let mut second = store.acquire_owner().unwrap();
        assert_eq!(
            second
                .confirm_observed(&pending.committed.marker)
                .unwrap()
                .token()
                .unwrap(),
            pending.committed.marker
        );
        assert_eq!(
            repo.confirm_observed(&pending.committed.native)
                .unwrap()
                .snapshot()
                .current_bytes(),
            f.retained
        );
    }

    #[test]
    fn actual_compensation_restores_owned_before_bytes_as_new_revision() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let pending = owner.begin_delete(&intent, &f.proof()).unwrap();
        let compensated = owner.begin_compensation(&pending, &f.proof()).unwrap();
        assert_eq!(compensated.revision, 3);
        assert_eq!(
            compensated.payload_sha256,
            intent.expected.native.payload_sha256
        );
        assert!(matches!(
            owner.begin_compensation(&pending, &f.proof()),
            Err(WriteError::Compensating)
        ));
        assert!(matches!(
            owner.finalize(&pending, true, &f.proof()),
            Err(WriteError::Compensating)
        ));
        assert!(matches!(
            owner.finish_compensation(&pending, &pending.committed.native, true, &f.proof()),
            Err(WriteError::WrongReceipt)
        ));
        assert!(matches!(
            owner.finish_compensation(&pending, &compensated, false, &f.proof()),
            Err(WriteError::OwnerRefused)
        ));
        let restored = owner
            .finish_compensation(&pending, &compensated, true, &f.proof())
            .unwrap();
        assert_eq!(restored.current_bytes(), f.original);
        assert_eq!(restored.original_bytes(), f.original);
        assert_eq!(restored.token, compensated);
    }

    #[test]
    fn refuses_unconfirmed_stale_raw_or_digest_without_write() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let mut bad = intent.clone();
        bad.owner_confirmed = false;
        assert!(matches!(
            owner.begin_delete(&bad, &f.proof()),
            Err(WriteError::OwnerRefused)
        ));
        let mut proof = f.proof();
        proof.observed_legacy_raw = b"[]";
        assert!(matches!(
            owner.begin_delete(&intent, &proof),
            Err(WriteError::SourceChanged)
        ));
        let mut proof = f.proof();
        proof.observed_original_backup_raw = b"[]";
        assert!(matches!(
            owner.begin_delete(&intent, &proof),
            Err(WriteError::SourceChanged)
        ));
        let mut proof = f.proof();
        proof.writers_frozen = false;
        assert!(matches!(
            owner.begin_delete(&intent, &proof),
            Err(WriteError::OwnerRefused)
        ));
        let mut bad = intent.clone();
        bad.expected_document_digest = "0".repeat(64);
        assert!(matches!(
            owner.begin_delete(&bad, &f.proof()),
            Err(WriteError::DocumentDigestUnverified)
        ));
        let mut bad = intent.clone();
        bad.record_id = "authored-missing".into();
        assert!(matches!(
            owner.begin_delete(&bad, &f.proof()),
            Err(WriteError::RecordMissing)
        ));
        let snapshot = repo.snapshot().unwrap();
        assert_eq!(snapshot.token, intent.expected.native);
        assert_eq!(snapshot.current_bytes(), f.original);
    }

    #[test]
    fn unrelated_later_repository_revision_cannot_be_compensated_or_finalized() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let pending = owner.begin_delete(&intent, &f.proof()).unwrap();
        // Negative fixture: an out-of-band repository writer violates the
        // intended app owner boundary; the adapter must refuse, never erase it.
        let unrelated = repo.replace(&pending.committed.native, b"[]").unwrap();
        assert!(matches!(
            owner.finalize(&pending, true, &f.proof()),
            Err(WriteError::Repository(Error::StaleRevision))
        ));
        assert!(matches!(
            owner.begin_compensation(&pending, &f.proof()),
            Err(WriteError::Repository(Error::StaleRevision))
        ));
        let current = repo.snapshot().unwrap();
        assert_eq!(current.token, unrelated.token);
        assert_eq!(current.current_bytes(), b"[]");
    }

    #[test]
    fn sync_uncertain_rename_is_pending_not_retriable_and_requires_confirmation() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let receipt = owner
            .begin_delete_with(&intent, &f.proof(), |repo, token, raw| {
                repo.replace_with_hook(
                    token,
                    raw,
                    |_| Ok(()),
                    |_| Err(std::io::Error::other("injected post-rename sync")),
                )
            })
            .unwrap();
        assert_eq!(
            receipt.durability,
            Durability::ReplacedButDirectorySyncFailed
        );
        assert_eq!(repo.snapshot().unwrap().token, receipt.committed.native);
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        let confirmed = owner.finalize(&receipt, true, &f.proof()).unwrap();
        assert_eq!(confirmed.token, receipt.committed.native);
        assert_eq!(confirmed.current_bytes(), f.retained);
    }

    #[test]
    fn compensation_restores_latest_before_not_original_migration() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let first = owner.begin_delete(&intent, &f.proof()).unwrap();
        let latest = owner.finalize(&first, true, &f.proof()).unwrap();
        let second_intent = DeleteIntent {
            expected: first.committed.clone(),
            record_id: "authored-retain".into(),
            expected_document_digest: latest.entries[0].document_digest.clone().unwrap(),
            owner_confirmed: true,
        };
        let second = owner.begin_delete(&second_intent, &f.proof()).unwrap();
        assert_eq!(repo.snapshot().unwrap().current_bytes(), b"[]");
        let comp = owner.begin_compensation(&second, &f.proof()).unwrap();
        let actual = owner
            .finish_compensation(&second, &comp, true, &f.proof())
            .unwrap();
        assert_eq!(actual.token.revision, 4);
        assert_eq!(actual.current_bytes(), f.retained);
        assert_eq!(actual.original_bytes(), f.original);
        assert_ne!(actual.current_bytes(), actual.original_bytes());
    }

    const CRASH_WORKER: &str = "native_transaction::tests::pending_crash_worker";
    #[test]
    #[ignore = "private subprocess exits intentionally; exercised by parent"]
    fn pending_crash_worker() {
        use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
        let root =
            PathBuf::from(std::env::var_os("M2M_PENDING_TEST_ROOT").expect("test-only root"));
        let parent = std::env::var("M2M_PENDING_TEST_PARENT").expect("test-only parent");
        assert!(!parent.is_empty() && parent.bytes().all(|b| b.is_ascii_digit()));
        assert!(
            root.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .strip_prefix(&format!("m2m-persistence-unit-{parent}-"))
                .is_some_and(
                    |suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
                )
        );
        assert_eq!(
            root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert_eq!(root.canonicalize().unwrap(), root);
        assert_eq!(
            fs::symlink_metadata(&root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let mode = std::env::var("M2M_PENDING_TEST_MODE").unwrap();
        assert!(matches!(
            mode.as_str(),
            "before-delete" | "after-delete" | "before-compensation" | "after-compensation"
        ));
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&root).unwrap();
        let repo = Repository::open(&root).unwrap();
        let lease = store.acquire_owner().unwrap();
        let marker = lease.read().unwrap().unwrap().token().unwrap();
        let native = repo.snapshot().unwrap();
        assert_eq!(native.current_bytes(), f.original);
        assert_eq!(native.token.revision, 1);
        let intent = DeleteIntent {
            expected: NativeBindingToken {
                marker,
                native: native.token,
            },
            record_id: "authored-delete".into(),
            expected_document_digest: f.doc_digest.clone(),
            owner_confirmed: true,
        };
        let mut owner = NativeDeleteAdapter::new(lease);
        if mode.ends_with("delete") {
            let after = mode == "after-delete";
            let _ = owner.begin_delete_with(&intent, &f.proof(), |repo, token, raw| {
                if after {
                    repo.replace(token, raw).unwrap();
                }
                std::process::exit(81)
            });
        } else {
            let pending = owner.begin_delete(&intent, &f.proof()).unwrap();
            let after = mode == "after-compensation";
            let _ = owner.begin_compensation_with(&pending, &f.proof(), |repo, token, raw| {
                if after {
                    repo.replace(token, raw).unwrap();
                }
                std::process::exit(81)
            });
        }
        panic!("crash fixture returned");
    }

    #[test]
    fn real_subprocess_death_before_and_after_both_native_renames_requires_new_owner_projection() {
        use crate::authority::{ReconciliationReason, RecoveryDecision};
        use std::{
            process::{Command, Stdio},
            thread,
            time::{Duration, Instant},
        };
        let _serial = serialize_unit_test();
        for (mode, expected_state, expected_revision, applied) in [
            (
                "before-delete",
                PendingRecoveryState::DeleteNotApplied,
                1,
                false,
            ),
            (
                "after-delete",
                PendingRecoveryState::DeleteAppliedProjectionUnconfirmed,
                2,
                true,
            ),
            (
                "before-compensation",
                PendingRecoveryState::CompensationNotApplied,
                2,
                true,
            ),
            (
                "after-compensation",
                PendingRecoveryState::CompensationAppliedProjectionUnconfirmed,
                3,
                false,
            ),
        ] {
            let dir = TestDir::new();
            let f = Fixture::new();
            let store = AuthorityMarkerStore::open(&dir.0).unwrap();
            let repo = Repository::open(&dir.0).unwrap();
            let (owner, intent) = f.activate(&store, &repo);
            drop(owner);
            let mut worker = Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", CRASH_WORKER, "--test-threads=1"])
                .env("M2M_PENDING_TEST_ROOT", &dir.0)
                .env("M2M_PENDING_TEST_PARENT", std::process::id().to_string())
                .env("M2M_PENDING_TEST_MODE", mode)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            let status = loop {
                if let Some(s) = worker.try_wait().unwrap() {
                    break s;
                }
                if Instant::now() >= deadline {
                    worker.kill().unwrap();
                    worker.wait().unwrap();
                    panic!("synthetic child timeout");
                }
                thread::sleep(Duration::from_millis(10));
            };
            assert_eq!(status.code(), Some(81));
            let actual = repo.snapshot().unwrap();
            assert_eq!(actual.token.revision, expected_revision);
            assert_eq!(actual.original_bytes(), f.original);
            let expected_raw = if applied { &f.retained } else { &f.original };
            assert_eq!(actual.current_bytes(), expected_raw);
            let mut lease = store.acquire_owner().unwrap();
            let source = LegacyObservation::Present {
                payload: identity(&f.original),
            };
            let evidence = NativeSnapshotEvidence {
                repository_id: "native-repo".into(),
                revision: actual.token.revision,
                current: identity(actual.current_bytes()),
                immutable_original: identity(&f.original),
                durable: true,
            };
            assert_eq!(
                lease
                    .classify(
                        true,
                        &source,
                        &NativeObservation::Present(evidence.clone()),
                        Some(&f.backup)
                    )
                    .unwrap(),
                RecoveryDecision::Blocked(ReconciliationReason::InterruptedNativeEdit)
            );
            let current = NativeBindingToken {
                marker: intent.expected.marker.clone(),
                native: actual.token.clone(),
            };
            assert!(matches!(
                lease.bind_native_active(true, &source, &evidence, &f.backup, &current),
                Err(MarkerError::PendingNativeEdit)
            ));
            assert!(matches!(
                lease.apply(
                    &current.marker,
                    true,
                    MarkerIntent::BeginRollback {
                        native: evidence,
                        original_backup: f.backup.clone(),
                        source
                    }
                ),
                Err(MarkerError::PendingNativeEdit)
            ));
            let mut owner = NativeDeleteAdapter::new(lease);
            assert!(matches!(
                owner.begin_delete(&intent, &f.proof()),
                Err(WriteError::Pending)
            ));
            let (receipt, snapshot) = owner.inspect_pending(&f.proof()).unwrap().unwrap();
            assert_ne!(receipt.original_lease, receipt.current_lease);
            assert_eq!(receipt.state, expected_state);
            assert_eq!(receipt.observed, current);
            assert_eq!(snapshot.current_bytes(), expected_raw);
            assert!(matches!(
                owner.accept_observed_recovery(&receipt, false, true, &f.proof()),
                Err(WriteError::OwnerRefused)
            ));
            assert!(matches!(
                owner.accept_observed_recovery(&receipt, true, false, &f.proof()),
                Err(WriteError::OwnerRefused)
            ));
            let mut wrong = receipt.clone();
            wrong.current_lease = receipt.original_lease.clone();
            assert!(matches!(
                owner.accept_observed_recovery(&wrong, true, true, &f.proof()),
                Err(WriteError::WrongReceipt)
            ));
            let recovered = owner
                .accept_observed_recovery(&receipt, true, true, &f.proof())
                .unwrap();
            assert_eq!(recovered.token, current.native);
            assert_eq!(recovered.current_bytes(), expected_raw);
            assert_eq!(recovered.original_bytes(), f.original);
            assert!(owner.inspect_pending(&f.proof()).unwrap().is_none());
            assert_eq!(repo.snapshot().unwrap().token, current.native);
            drop(owner);
            let mut lease = store.acquire_owner().unwrap();
            assert_eq!(
                lease
                    .confirm_observed(&current.marker)
                    .unwrap()
                    .token()
                    .unwrap(),
                current.marker
            );
        }
    }

    #[test]
    fn corrupt_or_orphan_pending_artifact_never_clears_or_grants_authority() {
        use crate::authority::{ReconciliationReason, RecoveryDecision};
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (owner, intent) = f.activate(&store, &repo);
        drop(owner);
        let path = dir.0.join("authored-library-pending-edit.v1");
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(b"corrupt").unwrap();
        file.sync_all().unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let source = LegacyObservation::Present {
            payload: identity(&f.original),
        };
        let actual = repo.snapshot().unwrap();
        let evidence = NativeSnapshotEvidence {
            repository_id: "native-repo".into(),
            revision: actual.token.revision,
            current: identity(actual.current_bytes()),
            immutable_original: identity(&f.original),
            durable: true,
        };
        assert_eq!(
            lease
                .classify(
                    true,
                    &source,
                    &NativeObservation::Present(evidence.clone()),
                    Some(&f.backup)
                )
                .unwrap(),
            RecoveryDecision::Blocked(ReconciliationReason::InterruptedNativeEdit)
        );
        let mut owner = NativeDeleteAdapter::new(lease);
        assert!(owner.inspect_pending(&f.proof()).is_err());
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
        drop(owner);
        std::fs::remove_file(path).unwrap();
        let orphan = dir.0.join(".authored-library-pending-edit.orphan.tmp");
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&orphan)
            .unwrap();
        file.write_all(b"interrupted staging").unwrap();
        file.sync_all().unwrap();
        let mut lease = store.acquire_owner().unwrap();
        assert_eq!(
            lease
                .classify(
                    true,
                    &source,
                    &NativeObservation::Present(evidence),
                    Some(&f.backup)
                )
                .unwrap(),
            RecoveryDecision::Blocked(ReconciliationReason::InterruptedNativeEdit)
        );
        let mut owner = NativeDeleteAdapter::new(lease);
        assert!(owner.inspect_pending(&f.proof()).is_err());
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        assert_eq!(std::fs::read(orphan).unwrap(), b"interrupted staging");
        assert_eq!(repo.snapshot().unwrap().token, intent.expected.native);
    }

    #[test]
    fn restart_with_unrelated_newer_repository_revision_stays_blocked() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let pending = owner.begin_delete(&intent, &f.proof()).unwrap();
        drop(owner);
        let unrelated = repo.replace(&pending.committed.native, b"[]").unwrap();
        let bytes = std::fs::read(dir.0.join("authored-library-pending-edit.v1")).unwrap();
        let mut owner = NativeDeleteAdapter::new(store.acquire_owner().unwrap());
        assert!(matches!(
            owner.inspect_pending(&f.proof()),
            Err(WriteError::RecoveryConflict)
        ));
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        assert_eq!(repo.snapshot().unwrap().token, unrelated.token);
        assert_eq!(repo.snapshot().unwrap().current_bytes(), b"[]");
        assert_eq!(
            std::fs::read(dir.0.join("authored-library-pending-edit.v1")).unwrap(),
            bytes
        );
    }

    #[test]
    fn journal_sync_uncertainty_never_authorizes_native_rename_or_retry() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let f = Fixture::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let (mut owner, intent) = f.activate(&store, &repo);
        let raw = f.retained.clone();
        let edit = Edit {
            header: Header {
                version: 1,
                original_lease: owner.lease.lease_id().to_owned(),
                marker: intent.expected.marker.clone(),
                before: intent.expected.native.clone(),
                after: RevisionToken {
                    revision: 2,
                    payload_sha256: digest(&raw),
                },
                record_id: intent.record_id.clone(),
                document_digest: intent.expected_document_digest.clone(),
                before_len: f.original.len(),
                after_len: raw.len(),
                compensation: None,
            },
            before_raw: f.original.clone(),
            after_raw: raw,
        };
        assert!(matches!(
            native_edit_journal::inject_post_rename_sync_failure(&owner.lease, &edit),
            Err(MarkerError::DurabilityUncertain)
        ));
        assert_eq!(repo.snapshot().unwrap().token, intent.expected.native);
        assert!(matches!(
            owner.begin_delete(&intent, &f.proof()),
            Err(WriteError::Pending)
        ));
        let (receipt, snapshot) = owner.inspect_pending(&f.proof()).unwrap().unwrap();
        assert_eq!(receipt.state, PendingRecoveryState::DeleteNotApplied);
        assert_eq!(snapshot.current_bytes(), f.original);
        let actual = owner
            .accept_observed_recovery(&receipt, true, true, &f.proof())
            .unwrap();
        assert_eq!(actual.token, intent.expected.native);
        assert_eq!(actual.current_bytes(), f.original);
    }
}
