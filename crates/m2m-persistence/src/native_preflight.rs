//! Pure NativeActive and latest-data rollback request binding.
//! These are observations/transition proposals, not a lock, an IPC API, a
//! repository writer or permission to activate the real application authority.
use crate::{
    authority::{
        recovery_decision, AuthorityJournal, JournalError, JournalToken, LeaseEvidence,
        LegacyObservation, NativeObservation, NativeSnapshotEvidence, ReconciliationReason,
        RecoveryDecision, VerifiedBackup,
    },
    RevisionToken,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeBindingToken {
    pub marker: JournalToken,
    pub native: RevisionToken,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreflightError {
    Journal(JournalError),
    NativeNotActive,
    Blocked(ReconciliationReason),
    StaleNative,
}

impl From<JournalError> for PreflightError {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}

/// The future owner must obtain these observations independently under its
/// live lifetime lock, with writers fenced. Client-asserted facts do not count.
pub struct NativeActiveFacts<'a> {
    pub journal: &'a AuthorityJournal,
    pub lease: &'a LeaseEvidence,
    pub legacy: &'a LegacyObservation,
    pub native: &'a NativeSnapshotEvidence,
    pub original_backup: &'a VerifiedBackup,
}

/// A pure bound request receipt, not a durable permission or reusable CAS
/// capability. New mutations must preflight against fresh actual observations.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeActiveBinding {
    token: NativeBindingToken,
}

impl NativeActiveBinding {
    pub fn token(&self) -> &NativeBindingToken {
        &self.token
    }
}

fn check_tokens(
    journal: &AuthorityJournal,
    native: &NativeSnapshotEvidence,
    expected: &NativeBindingToken,
) -> Result<(), PreflightError> {
    journal.validate()?;
    if journal.token()? != expected.marker {
        return Err(JournalError::StaleGeneration.into());
    }
    if native.revision != expected.native.revision
        || native.current.sha256 != expected.native.payload_sha256
    {
        return Err(PreflightError::StaleNative);
    }
    Ok(())
}

pub fn bind_native_active(
    facts: &NativeActiveFacts<'_>,
    expected: &NativeBindingToken,
) -> Result<NativeActiveBinding, PreflightError> {
    check_tokens(facts.journal, facts.native, expected)?;
    match recovery_decision(
        Some(facts.journal),
        facts.lease,
        facts.legacy,
        &NativeObservation::Present(facts.native.clone()),
        Some(facts.original_backup),
    ) {
        RecoveryDecision::NativeWritable => Ok(NativeActiveBinding {
            token: expected.clone(),
        }),
        RecoveryDecision::LegacyWritable => Err(PreflightError::NativeNotActive),
        RecoveryDecision::Blocked(reason) => Err(PreflightError::Blocked(reason)),
    }
}

/// The requested latest-data rollback cannot bind an older valid descendant.
/// Returns only the existing pure journal's proposed blocked next phase.
pub fn propose_latest_rollback(
    facts: &NativeActiveFacts<'_>,
    expected: &NativeBindingToken,
) -> Result<AuthorityJournal, PreflightError> {
    let binding = bind_native_active(facts, expected)?;
    Ok(facts.journal.begin_rollback(
        &binding.token.marker,
        facts.lease,
        facts.native.clone(),
        facts.original_backup,
        facts.legacy,
    )?)
}

pub struct RollbackStageFacts<'a> {
    pub journal: &'a AuthorityJournal,
    pub lease: &'a LeaseEvidence,
    pub native: &'a NativeSnapshotEvidence,
    pub prior_legacy: &'a LegacyObservation,
    pub staged_legacy: &'a LegacyObservation,
    pub latest_backup: &'a VerifiedBackup,
}

/// After the writer-owner has actually staged the exact latest raw source
/// while frozen, bind the latest still-current token and let the existing
/// legal transition check the source, distinct backup and same lease.
pub fn propose_rollback_prepared(
    facts: &RollbackStageFacts<'_>,
    expected: &NativeBindingToken,
) -> Result<AuthorityJournal, PreflightError> {
    check_tokens(facts.journal, facts.native, expected)?;
    Ok(facts.journal.prepare_rollback(
        &expected.marker,
        facts.lease,
        facts.prior_legacy,
        facts.staged_legacy,
        facts.latest_backup.clone(),
        facts.native,
    )?)
}

pub struct LegacyActivationFacts<'a> {
    pub journal: &'a AuthorityJournal,
    pub lease: &'a LeaseEvidence,
    pub native: &'a NativeSnapshotEvidence,
    pub staged_legacy: &'a LegacyObservation,
    pub latest_backup: &'a VerifiedBackup,
}

pub fn propose_legacy_activation(
    facts: &LegacyActivationFacts<'_>,
    expected: &NativeBindingToken,
) -> Result<AuthorityJournal, PreflightError> {
    check_tokens(facts.journal, facts.native, expected)?;
    Ok(facts.journal.activate_legacy(
        &expected.marker,
        facts.lease,
        facts.staged_legacy,
        facts.latest_backup,
        facts.native,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{JournalPhase, PayloadIdentity};

    fn payload(raw: &[u8]) -> PayloadIdentity {
        PayloadIdentity {
            sha256: crate::digest(raw),
            byte_len: raw.len(),
        }
    }

    fn legacy(raw: &[u8]) -> LegacyObservation {
        LegacyObservation::Present {
            payload: payload(raw),
        }
    }

    fn native(revision: u64, raw: &[u8]) -> NativeSnapshotEvidence {
        NativeSnapshotEvidence {
            repository_id: "native-id".into(),
            revision,
            current: payload(raw),
            immutable_original: payload(b"[]"),
            durable: true,
        }
    }

    fn backup(id: &str, raw: &[u8]) -> VerifiedBackup {
        VerifiedBackup {
            backup_id: id.into(),
            payload: payload(raw),
            verified_readback: true,
            external_distinct: true,
        }
    }

    fn lease(id: &str) -> LeaseEvidence {
        LeaseEvidence {
            lease_id: id.into(),
            exclusive: true,
            writers_frozen: true,
        }
    }

    fn original() -> VerifiedBackup {
        backup("original", b"[]")
    }

    fn token(journal: &AuthorityJournal, snapshot: &NativeSnapshotEvidence) -> NativeBindingToken {
        NativeBindingToken {
            marker: journal.token().unwrap(),
            native: RevisionToken {
                revision: snapshot.revision,
                payload_sha256: snapshot.current.sha256.clone(),
            },
        }
    }

    fn prepared() -> AuthorityJournal {
        let owner = lease("migration-owner");
        let first = AuthorityJournal::pristine(&owner, &NativeObservation::Absent).unwrap();
        let preparing = first
            .begin_migration(
                &first.token().unwrap(),
                &owner,
                "migration-id",
                &legacy(b"[]"),
                &NativeObservation::Absent,
            )
            .unwrap();
        preparing
            .prepare(
                &preparing.token().unwrap(),
                &owner,
                &legacy(b"[]"),
                original(),
                native(1, b"[]"),
            )
            .unwrap()
    }

    fn active() -> AuthorityJournal {
        let prepared = prepared();
        prepared
            .activate_native(
                &prepared.token().unwrap(),
                &lease("migration-owner"),
                &legacy(b"[]"),
                &original(),
                &native(1, b"[]"),
            )
            .unwrap()
    }

    #[test]
    fn confirmed_descendant_latest_request_required_not_merely_valid_descendant() {
        let j = active();
        let latest = native(3, b"[]\n");
        let facts = NativeActiveFacts {
            journal: &j,
            lease: &lease("new-owner"),
            legacy: &legacy(b"[]"),
            native: &latest,
            original_backup: &original(),
        };
        // Restarted owner can bind actual descendant, not act on stale valid rev2.
        assert_eq!(
            bind_native_active(&facts, &token(&j, &latest))
                .unwrap()
                .token(),
            &token(&j, &latest)
        );
        assert_eq!(
            propose_latest_rollback(&facts, &token(&j, &native(2, b" []"))),
            Err(PreflightError::StaleNative)
        );
        let mut stale = token(&j, &latest);
        stale.marker.encoded_sha256 = "0".repeat(64);
        assert_eq!(
            bind_native_active(&facts, &stale),
            Err(PreflightError::Journal(JournalError::StaleGeneration))
        );
        let mut stale = token(&j, &latest);
        stale.native.payload_sha256 = "0".repeat(64);
        assert_eq!(
            bind_native_active(&facts, &stale),
            Err(PreflightError::StaleNative)
        );
    }

    #[test]
    fn prepared_invalid_backup_source_lease_and_unconfirmed_native_block() {
        let prepared = prepared();
        let active = active();
        let snapshot = native(1, b"[]");
        let owner = lease("migration-owner");
        let source = legacy(b"[]");
        let original = original();
        let mut facts = NativeActiveFacts {
            journal: &prepared,
            lease: &owner,
            legacy: &source,
            native: &snapshot,
            original_backup: &original,
        };
        assert_eq!(
            bind_native_active(&facts, &token(&prepared, &snapshot)),
            Err(PreflightError::Blocked(
                ReconciliationReason::InterruptedMigration
            ))
        );
        facts.journal = &active;
        let expected = token(&active, &snapshot);
        let changed_source = legacy(b" []");
        facts.legacy = &changed_source;
        assert_eq!(
            bind_native_active(&facts, &expected),
            Err(PreflightError::Blocked(ReconciliationReason::LegacyChanged))
        );
        facts.legacy = &source;
        let mut invalid_backup = original.clone();
        invalid_backup.verified_readback = false;
        facts.original_backup = &invalid_backup;
        assert_eq!(
            bind_native_active(&facts, &expected),
            Err(PreflightError::Blocked(
                ReconciliationReason::BackupMissingOrInvalid
            ))
        );
        facts.original_backup = &original;
        let mut uncertain = snapshot.clone();
        uncertain.durable = false;
        facts.native = &uncertain;
        assert_eq!(
            bind_native_active(&facts, &expected),
            Err(PreflightError::Blocked(
                ReconciliationReason::NativeChangedOrUnavailable
            ))
        );
        facts.native = &snapshot;
        let mut owner_unfrozen = owner.clone();
        owner_unfrozen.writers_frozen = false;
        facts.lease = &owner_unfrozen;
        assert_eq!(
            bind_native_active(&facts, &expected),
            Err(PreflightError::Blocked(
                ReconciliationReason::LeaseUnavailable
            ))
        );
    }

    #[test]
    fn latest_backup_exact_stage_and_current_native_checked_twice_before_legacy() {
        let j = active();
        let latest = native(3, b"[]\n");
        let earlier = native(2, b" []");
        let owner = lease("rollback-owner");
        let source = legacy(b"[]");
        let latest_source = legacy(b"[]\n");
        let latest_backup = backup("latest", b"[]\n");
        let original_backup = original();
        let active = NativeActiveFacts {
            journal: &j,
            lease: &owner,
            legacy: &source,
            native: &latest,
            original_backup: &original_backup,
        };
        let preparing = propose_latest_rollback(&active, &token(&j, &latest)).unwrap();
        assert!(
            matches!(preparing.phase(), JournalPhase::RollbackPreparing { last_native, .. } if last_native == &latest)
        );

        let mut staging = RollbackStageFacts {
            journal: &preparing,
            lease: &owner,
            native: &latest,
            prior_legacy: &source,
            staged_legacy: &source, // incorrect attempt to restore immutable original
            latest_backup: &latest_backup,
        };
        let expected = token(&preparing, &latest);
        assert_eq!(
            propose_rollback_prepared(&staging, &expected),
            Err(PreflightError::Journal(JournalError::SourceChanged))
        );
        staging.staged_legacy = &latest_source;
        staging.latest_backup = &original_backup;
        assert_eq!(
            propose_rollback_prepared(&staging, &expected),
            Err(PreflightError::Journal(JournalError::BackupInvalid))
        );
        staging.latest_backup = &latest_backup;
        staging.native = &earlier;
        assert_eq!(
            propose_rollback_prepared(&staging, &expected),
            Err(PreflightError::StaleNative)
        );
        staging.native = &latest;
        let prepared = propose_rollback_prepared(&staging, &expected).unwrap();
        let mut activation = LegacyActivationFacts {
            journal: &prepared,
            lease: &owner,
            native: &latest,
            staged_legacy: &latest_source,
            latest_backup: &latest_backup,
        };
        let expected = token(&prepared, &latest);
        let changed = native(4, b"[] ");
        activation.native = &changed;
        assert_eq!(
            propose_legacy_activation(&activation, &expected),
            Err(PreflightError::StaleNative)
        );
        activation.native = &latest;
        let other = lease("restarted-without-recovery");
        activation.lease = &other;
        assert_eq!(
            propose_legacy_activation(&activation, &expected),
            Err(PreflightError::Journal(JournalError::LeaseRequired))
        );
        activation.lease = &owner;
        let legacy = propose_legacy_activation(&activation, &expected).unwrap();
        assert!(
            matches!(legacy.phase(), JournalPhase::Legacy { retained_native: Some(retained) } if retained.last_native == latest && retained.current_backup == latest_backup)
        );
    }
}
