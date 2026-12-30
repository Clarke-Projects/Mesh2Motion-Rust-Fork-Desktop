//! Pure, versioned authority journal and transition rules. No filesystem,
//! WebKit, application activation or permission to write a real profile.
//! Observations/lease/backup proofs are attestations from a future qualified
//! owner adapter; these types do not acquire a lock or verify an actual file.
use super::{MAX_LIBRARY_BYTES, MAX_SAFE_INTEGER};
use serde::{Deserialize, Serialize};

pub const AUTHORITY_SCHEMA_VERSION: u32 = 1;
pub(super) const MAX_JOURNAL_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PayloadIdentity {
    pub sha256: String,
    pub byte_len: usize,
}
impl PayloadIdentity {
    fn valid(&self) -> bool {
        super::is_hex_digest(&self.sha256) && (2..=MAX_LIBRARY_BYTES).contains(&self.byte_len)
    }
}

/// Absence is distinct from a present explicit empty library (`[]`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum LegacyObservation {
    Missing,
    Present { payload: PayloadIdentity },
    Unreadable,
}
impl LegacyObservation {
    fn valid(&self) -> bool {
        match self {
            Self::Present { payload } => payload.valid(),
            _ => true,
        }
    }
    fn present(&self) -> Result<&PayloadIdentity, JournalError> {
        match self {
            Self::Present { payload } if payload.valid() => Ok(payload),
            _ => Err(JournalError::SourceUnavailable),
        }
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// An opaque lease receipt is not a security capability itself. The adapter
/// must acquire a real exclusive lifetime lock, quiesce all writers and
/// independently verify the receipt before calling a transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseEvidence {
    pub lease_id: String,
    pub exclusive: bool,
    pub writers_frozen: bool,
}
impl LeaseEvidence {
    fn require(&self, expected: Option<&str>) -> Result<(), JournalError> {
        if !valid_id(&self.lease_id)
            || !self.exclusive
            || !self.writers_frozen
            || expected.is_some_and(|id| id != self.lease_id)
        {
            Err(JournalError::LeaseRequired)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifiedBackup {
    pub backup_id: String,
    pub payload: PayloadIdentity,
    pub verified_readback: bool,
    pub external_distinct: bool,
}
impl VerifiedBackup {
    fn matches(&self, payload: &PayloadIdentity) -> bool {
        valid_id(&self.backup_id)
            && self.verified_readback
            && self.external_distinct
            && self.payload.valid()
            && &self.payload == payload
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSnapshotEvidence {
    pub repository_id: String,
    pub revision: u64,
    pub current: PayloadIdentity,
    pub immutable_original: PayloadIdentity,
    pub durable: bool,
}
impl NativeSnapshotEvidence {
    fn valid(&self) -> bool {
        valid_id(&self.repository_id)
            && (1..=MAX_SAFE_INTEGER).contains(&self.revision)
            && self.current.valid()
            && self.immutable_original.valid()
            && self.durable
    }
    fn initial_for(&self, source: &PayloadIdentity) -> bool {
        self.valid()
            && self.revision == 1
            && &self.current == source
            && &self.immutable_original == source
    }
    fn descendant_of(&self, active: &Self) -> bool {
        self.valid()
            && self.repository_id == active.repository_id
            && self.immutable_original == active.immutable_original
            && self.revision >= active.revision
            && (self.revision != active.revision || self.current == active.current)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeObservation {
    Absent,
    Present(NativeSnapshotEvidence),
    InvalidOrUncertain,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveNative {
    pub migration_id: String,
    pub legacy_source: PayloadIdentity,
    pub original_backup: VerifiedBackup,
    pub activation: NativeSnapshotEvidence,
}
impl ActiveNative {
    fn valid(&self) -> bool {
        valid_id(&self.migration_id)
            && self.legacy_source.valid()
            && self.original_backup.matches(&self.legacy_source)
            && self.activation.initial_for(&self.legacy_source)
            && self.original_backup.backup_id != self.activation.repository_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedNative {
    pub active: ActiveNative,
    pub last_native: NativeSnapshotEvidence,
    pub current_backup: VerifiedBackup,
}
impl RetainedNative {
    fn valid(&self) -> bool {
        self.active.valid()
            && self.last_native.descendant_of(&self.active.activation)
            && self.current_backup.matches(&self.last_native.current)
            && self.current_backup.backup_id != self.active.original_backup.backup_id
            && self.current_backup.backup_id != self.last_native.repository_id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationReason {
    MarkerMissingOrInvalid,
    LegacyChanged,
    LegacyUnavailable,
    NativeChangedOrUnavailable,
    BackupMissingOrInvalid,
    InterruptedMigration,
    InterruptedRollback,
    InterruptedNativeEdit,
    DurabilityUncertain,
    LeaseUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case", deny_unknown_fields)]
pub enum JournalPhase {
    Legacy {
        retained_native: Option<RetainedNative>,
    },
    Preparing {
        migration_id: String,
        lease_id: String,
        source: PayloadIdentity,
    },
    Prepared {
        lease_id: String,
        candidate: ActiveNative,
    },
    NativeActive {
        active: ActiveNative,
    },
    RollbackPreparing {
        lease_id: String,
        active: ActiveNative,
        last_native: NativeSnapshotEvidence,
    },
    RollbackPrepared {
        lease_id: String,
        retained: RetainedNative,
    },
    Reconciliation {
        blocked: Box<JournalPhase>,
        reason: ReconciliationReason,
    },
}
impl JournalPhase {
    fn valid(&self) -> bool {
        match self {
            Self::Legacy { retained_native } => {
                retained_native.as_ref().is_none_or(RetainedNative::valid)
            }
            Self::Preparing {
                migration_id,
                lease_id,
                source,
            } => valid_id(migration_id) && valid_id(lease_id) && source.valid(),
            Self::Prepared {
                lease_id,
                candidate,
            } => valid_id(lease_id) && candidate.valid(),
            Self::NativeActive { active } => active.valid(),
            Self::RollbackPreparing {
                lease_id,
                active,
                last_native,
            } => {
                valid_id(lease_id)
                    && active.valid()
                    && last_native.descendant_of(&active.activation)
            }
            Self::RollbackPrepared { lease_id, retained } => valid_id(lease_id) && retained.valid(),
            Self::Reconciliation { blocked, .. } => {
                !matches!(**blocked, Self::Reconciliation { .. }) && blocked.valid()
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorityJournal {
    schema_version: u32,
    generation: u64,
    phase: JournalPhase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalError {
    InvalidJournal,
    StaleGeneration,
    InvalidTransition,
    LeaseRequired,
    SourceUnavailable,
    SourceChanged,
    BackupInvalid,
    NativeMismatch,
    RetainedNativeNeedsDecision,
}

/// Logical marker CAS token. A future writer must check the actual marker
/// bytes and this token under its file lock before committing `next`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JournalToken {
    pub generation: u64,
    pub encoded_sha256: String,
}

/// A classification decision never changes the journal or chooses a fallback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryDecision {
    LegacyWritable,
    NativeWritable,
    Blocked(ReconciliationReason),
}

impl AuthorityJournal {
    /// A pristine marker may only be proposed after observing no existing
    /// repository/artifacts and qualifying legacy ownership. No auto fallback.
    pub fn pristine(
        lease: &LeaseEvidence,
        native: &NativeObservation,
    ) -> Result<Self, JournalError> {
        lease.require(None)?;
        if !matches!(native, NativeObservation::Absent) {
            return Err(JournalError::NativeMismatch);
        }
        Ok(Self {
            schema_version: AUTHORITY_SCHEMA_VERSION,
            generation: 1,
            phase: JournalPhase::Legacy {
                retained_native: None,
            },
        })
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }
    pub fn phase(&self) -> &JournalPhase {
        &self.phase
    }
    pub fn validate(&self) -> Result<(), JournalError> {
        if self.schema_version != AUTHORITY_SCHEMA_VERSION
            || !(1..=MAX_SAFE_INTEGER).contains(&self.generation)
            || !self.phase.valid()
        {
            Err(JournalError::InvalidJournal)
        } else {
            Ok(())
        }
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, JournalError> {
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(JournalError::InvalidJournal);
        }
        let journal: Self =
            serde_json::from_slice(bytes).map_err(|_| JournalError::InvalidJournal)?;
        journal.validate()?;
        // All markers are written in this versioned canonical wire form. A
        // future marker file CAS can therefore compare exact encoded bytes.
        if journal.encode()? != bytes {
            return Err(JournalError::InvalidJournal);
        }
        Ok(journal)
    }
    pub fn encode(&self) -> Result<Vec<u8>, JournalError> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|_| JournalError::InvalidJournal)?;
        if bytes.len() > MAX_JOURNAL_BYTES {
            return Err(JournalError::InvalidJournal);
        }
        Ok(bytes)
    }
    pub fn token(&self) -> Result<JournalToken, JournalError> {
        Ok(JournalToken {
            generation: self.generation,
            encoded_sha256: super::digest(&self.encode()?),
        })
    }
    fn ensure(&self, token: &JournalToken) -> Result<(), JournalError> {
        self.validate()?;
        if self.generation >= MAX_SAFE_INTEGER || &self.token()? != token {
            return Err(JournalError::StaleGeneration);
        }
        Ok(())
    }
    fn next(&self, phase: JournalPhase) -> Result<Self, JournalError> {
        let next = Self {
            schema_version: AUTHORITY_SCHEMA_VERSION,
            generation: self.generation + 1,
            phase,
        };
        next.validate()?;
        Ok(next)
    }
    pub fn begin_migration(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        migration_id: &str,
        observed: &LegacyObservation,
        native: &NativeObservation,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        lease.require(None)?;
        match &self.phase {
            JournalPhase::Legacy {
                retained_native: None,
            } => (),
            JournalPhase::Legacy {
                retained_native: Some(_),
            } => return Err(JournalError::RetainedNativeNeedsDecision),
            _ => return Err(JournalError::InvalidTransition),
        }
        if !matches!(native, NativeObservation::Absent) {
            return Err(JournalError::NativeMismatch);
        }
        self.next(JournalPhase::Preparing {
            migration_id: migration_id.to_owned(),
            lease_id: lease.lease_id.clone(),
            source: observed.present()?.clone(),
        })
    }
    pub fn prepare(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        observed: &LegacyObservation,
        backup: VerifiedBackup,
        native: NativeSnapshotEvidence,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        let JournalPhase::Preparing {
            migration_id,
            lease_id,
            source,
        } = &self.phase
        else {
            return Err(JournalError::InvalidTransition);
        };
        lease.require(Some(lease_id))?;
        if observed.present()? != source {
            return Err(JournalError::SourceChanged);
        }
        if !backup.matches(source) {
            return Err(JournalError::BackupInvalid);
        }
        if !native.initial_for(source) || backup.backup_id == native.repository_id {
            return Err(JournalError::NativeMismatch);
        }
        self.next(JournalPhase::Prepared {
            lease_id: lease_id.clone(),
            candidate: ActiveNative {
                migration_id: migration_id.clone(),
                legacy_source: source.clone(),
                original_backup: backup,
                activation: native,
            },
        })
    }
    pub fn activate_native(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        observed: &LegacyObservation,
        backup: &VerifiedBackup,
        native: &NativeSnapshotEvidence,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        let JournalPhase::Prepared {
            lease_id,
            candidate,
        } = &self.phase
        else {
            return Err(JournalError::InvalidTransition);
        };
        lease.require(Some(lease_id))?;
        if observed.present()? != &candidate.legacy_source {
            return Err(JournalError::SourceChanged);
        }
        if backup != &candidate.original_backup {
            return Err(JournalError::BackupInvalid);
        }
        if native != &candidate.activation {
            return Err(JournalError::NativeMismatch);
        }
        self.next(JournalPhase::NativeActive {
            active: candidate.clone(),
        })
    }
    pub fn begin_rollback(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        native: NativeSnapshotEvidence,
        original_backup: &VerifiedBackup,
        observed: &LegacyObservation,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        let JournalPhase::NativeActive { active } = &self.phase else {
            return Err(JournalError::InvalidTransition);
        };
        lease.require(None)?;
        if observed.present()? != &active.legacy_source {
            return Err(JournalError::SourceChanged);
        }
        if original_backup != &active.original_backup {
            return Err(JournalError::BackupInvalid);
        }
        if !native.descendant_of(&active.activation) {
            return Err(JournalError::NativeMismatch);
        }
        self.next(JournalPhase::RollbackPreparing {
            lease_id: lease.lease_id.clone(),
            active: active.clone(),
            last_native: native,
        })
    }
    /// Staging proves exact current native bytes were copied once while both
    /// stores were frozen. The old legacy observation precedes the staged copy.
    pub fn prepare_rollback(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        prior_legacy: &LegacyObservation,
        staged_legacy: &LegacyObservation,
        current_backup: VerifiedBackup,
        current_native: &NativeSnapshotEvidence,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        let JournalPhase::RollbackPreparing {
            lease_id,
            active,
            last_native,
        } = &self.phase
        else {
            return Err(JournalError::InvalidTransition);
        };
        lease.require(Some(lease_id))?;
        if prior_legacy.present()? != &active.legacy_source
            || staged_legacy.present()? != &last_native.current
        {
            return Err(JournalError::SourceChanged);
        }
        if current_native != last_native {
            return Err(JournalError::NativeMismatch);
        }
        if !current_backup.matches(&last_native.current)
            || current_backup.backup_id == active.original_backup.backup_id
            || current_backup.backup_id == last_native.repository_id
        {
            return Err(JournalError::BackupInvalid);
        }
        self.next(JournalPhase::RollbackPrepared {
            lease_id: lease_id.clone(),
            retained: RetainedNative {
                active: active.clone(),
                last_native: last_native.clone(),
                current_backup,
            },
        })
    }
    pub fn activate_legacy(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        observed: &LegacyObservation,
        backup: &VerifiedBackup,
        native: &NativeSnapshotEvidence,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        let JournalPhase::RollbackPrepared { lease_id, retained } = &self.phase else {
            return Err(JournalError::InvalidTransition);
        };
        lease.require(Some(lease_id))?;
        if observed.present()? != &retained.last_native.current {
            return Err(JournalError::SourceChanged);
        }
        if backup != &retained.current_backup {
            return Err(JournalError::BackupInvalid);
        }
        if native != &retained.last_native {
            return Err(JournalError::NativeMismatch);
        }
        self.next(JournalPhase::Legacy {
            retained_native: Some(retained.clone()),
        })
    }
    /// Explicitly preserve all interrupted-state evidence; this is a blocked
    /// journal, never a permission to select or reconstruct a writable store.
    pub fn reconcile(
        &self,
        token: &JournalToken,
        lease: &LeaseEvidence,
        reason: ReconciliationReason,
    ) -> Result<Self, JournalError> {
        self.ensure(token)?;
        lease.require(None)?;
        if matches!(self.phase, JournalPhase::Reconciliation { .. }) {
            return Err(JournalError::InvalidTransition);
        }
        self.next(JournalPhase::Reconciliation {
            blocked: Box::new(self.phase.clone()),
            reason,
        })
    }
}

/// Classify startup, including missing/malformed marker. An absence must be
/// explicitly qualified through `pristine`; it is never writable by default.
pub fn recovery_decision(
    journal: Option<&AuthorityJournal>,
    lease: &LeaseEvidence,
    legacy: &LegacyObservation,
    native: &NativeObservation,
    backup: Option<&VerifiedBackup>,
) -> RecoveryDecision {
    use ReconciliationReason as R;
    if lease.require(None).is_err() {
        return RecoveryDecision::Blocked(R::LeaseUnavailable);
    }
    let Some(j) = journal.filter(|journal| journal.validate().is_ok()) else {
        return RecoveryDecision::Blocked(R::MarkerMissingOrInvalid);
    };
    if !legacy.valid() || matches!(legacy, LegacyObservation::Unreadable) {
        return RecoveryDecision::Blocked(R::LegacyUnavailable);
    }
    match &j.phase {
        JournalPhase::Legacy {
            retained_native: None,
        } => {
            if matches!(native, NativeObservation::Absent) {
                RecoveryDecision::LegacyWritable
            } else {
                RecoveryDecision::Blocked(R::NativeChangedOrUnavailable)
            }
        }
        JournalPhase::Legacy {
            retained_native: Some(retained),
        } => {
            if !matches!(native, NativeObservation::Present(actual) if actual == &retained.last_native)
            {
                RecoveryDecision::Blocked(R::NativeChangedOrUnavailable)
            } else if backup != Some(&retained.current_backup) {
                RecoveryDecision::Blocked(R::BackupMissingOrInvalid)
            } else {
                RecoveryDecision::LegacyWritable
            }
        }
        JournalPhase::NativeActive { active } => {
            if legacy.present().ok() != Some(&active.legacy_source) {
                RecoveryDecision::Blocked(R::LegacyChanged)
            } else if !matches!(native, NativeObservation::Present(actual) if actual.descendant_of(&active.activation))
            {
                RecoveryDecision::Blocked(R::NativeChangedOrUnavailable)
            } else if backup != Some(&active.original_backup) {
                RecoveryDecision::Blocked(R::BackupMissingOrInvalid)
            } else {
                RecoveryDecision::NativeWritable
            }
        }
        JournalPhase::Preparing { .. } | JournalPhase::Prepared { .. } => {
            RecoveryDecision::Blocked(R::InterruptedMigration)
        }
        JournalPhase::RollbackPreparing { .. } | JournalPhase::RollbackPrepared { .. } => {
            RecoveryDecision::Blocked(R::InterruptedRollback)
        }
        JournalPhase::Reconciliation { reason, .. } => RecoveryDecision::Blocked(*reason),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(raw: &[u8]) -> PayloadIdentity {
        PayloadIdentity {
            sha256: super::super::digest(raw),
            byte_len: raw.len(),
        }
    }
    fn legacy(raw: &[u8]) -> LegacyObservation {
        LegacyObservation::Present {
            payload: payload(raw),
        }
    }
    fn lease(id: &str) -> LeaseEvidence {
        LeaseEvidence {
            lease_id: id.into(),
            exclusive: true,
            writers_frozen: true,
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
    fn native(revision: u64, raw: &[u8]) -> NativeSnapshotEvidence {
        NativeSnapshotEvidence {
            repository_id: "repo-new".into(),
            revision,
            current: payload(raw),
            immutable_original: payload(b"[]"),
            durable: true,
        }
    }
    fn source() -> LegacyObservation {
        legacy(b"[]")
    }
    fn original_backup() -> VerifiedBackup {
        backup("backup-original", b"[]")
    }
    fn current_backup() -> VerifiedBackup {
        backup("backup-latest", b" []")
    }
    fn token(j: &AuthorityJournal) -> JournalToken {
        j.token().unwrap()
    }
    fn initial() -> AuthorityJournal {
        AuthorityJournal::pristine(&lease("lease-1"), &NativeObservation::Absent).unwrap()
    }
    fn preparing() -> AuthorityJournal {
        let j = initial();
        j.begin_migration(
            &token(&j),
            &lease("lease-1"),
            "migration-1",
            &source(),
            &NativeObservation::Absent,
        )
        .unwrap()
    }
    fn prepared() -> AuthorityJournal {
        let j = preparing();
        j.prepare(
            &token(&j),
            &lease("lease-1"),
            &source(),
            original_backup(),
            native(1, b"[]"),
        )
        .unwrap()
    }
    fn active() -> AuthorityJournal {
        let j = prepared();
        j.activate_native(
            &token(&j),
            &lease("lease-1"),
            &source(),
            &original_backup(),
            &native(1, b"[]"),
        )
        .unwrap()
    }
    fn rollback_preparing() -> AuthorityJournal {
        let j = active();
        j.begin_rollback(
            &token(&j),
            &lease("lease-2"),
            native(2, b" []"),
            &original_backup(),
            &source(),
        )
        .unwrap()
    }
    fn rollback_prepared() -> AuthorityJournal {
        let j = rollback_preparing();
        j.prepare_rollback(
            &token(&j),
            &lease("lease-2"),
            &source(),
            &legacy(b" []"),
            current_backup(),
            &native(2, b" []"),
        )
        .unwrap()
    }

    #[test]
    fn complete_migration_and_rollback_preserve_one_authority_and_exact_backup() {
        let a = initial();
        let b = preparing();
        let c = prepared();
        let d = active();
        let e = rollback_preparing();
        let f = rollback_prepared();
        let g = f
            .activate_legacy(
                &token(&f),
                &lease("lease-2"),
                &legacy(b" []"),
                &current_backup(),
                &native(2, b" []"),
            )
            .unwrap();
        let j = [&a, &b, &c, &d, &e, &f, &g];
        for (i, phase) in j.iter().enumerate() {
            assert_eq!(phase.generation(), i as u64 + 1);
            let encoded = phase.encode().unwrap();
            assert_eq!(AuthorityJournal::decode(&encoded).unwrap(), **phase);
            assert_eq!(
                phase.token().unwrap().encoded_sha256,
                super::super::digest(&encoded)
            );
        }
        let n1 = NativeObservation::Present(native(1, b"[]"));
        let n2 = NativeObservation::Present(native(2, b" []"));
        assert_eq!(
            recovery_decision(
                Some(&a),
                &lease("lease-3"),
                &source(),
                &NativeObservation::Absent,
                None
            ),
            RecoveryDecision::LegacyWritable
        );
        for phase in [&b, &c] {
            assert_eq!(
                recovery_decision(
                    Some(phase),
                    &lease("lease-3"),
                    &source(),
                    &n1,
                    Some(&original_backup())
                ),
                RecoveryDecision::Blocked(ReconciliationReason::InterruptedMigration)
            );
        }
        assert_eq!(
            recovery_decision(
                Some(&d),
                &lease("lease-3"),
                &source(),
                &n2,
                Some(&original_backup())
            ),
            RecoveryDecision::NativeWritable
        );
        for phase in [&e, &f] {
            assert_eq!(
                recovery_decision(
                    Some(phase),
                    &lease("lease-3"),
                    &legacy(b" []"),
                    &n2,
                    Some(&current_backup())
                ),
                RecoveryDecision::Blocked(ReconciliationReason::InterruptedRollback)
            );
        }
        assert_eq!(
            recovery_decision(
                Some(&g),
                &lease("lease-3"),
                &legacy(b" []"),
                &n2,
                Some(&current_backup())
            ),
            RecoveryDecision::LegacyWritable
        );
        let JournalPhase::Legacy {
            retained_native: Some(retained),
        } = g.phase()
        else {
            panic!("expected retained native after rollback");
        };
        assert_eq!(retained.last_native.revision, 2);
        assert_eq!(retained.current_backup, current_backup());
        assert_eq!(retained.active.original_backup, original_backup());
        assert_eq!(
            g.begin_migration(
                &token(&g),
                &lease("lease-3"),
                "migration-2",
                &legacy(b" []"),
                &n2
            ),
            Err(JournalError::RetainedNativeNeedsDecision)
        );
    }

    #[test]
    fn exact_marker_cas_and_lease_required_and_initial_source_explicit() {
        let j = initial();
        let mut stale = token(&j);
        stale.generation = 2;
        assert_eq!(
            j.begin_migration(
                &stale,
                &lease("lease-1"),
                "m",
                &source(),
                &NativeObservation::Absent
            ),
            Err(JournalError::StaleGeneration)
        );
        stale = token(&j);
        stale.encoded_sha256 = "0".repeat(64);
        assert_eq!(
            j.begin_migration(
                &stale,
                &lease("lease-1"),
                "m",
                &source(),
                &NativeObservation::Absent
            ),
            Err(JournalError::StaleGeneration)
        );
        let mut bad_lease = lease("lease-1");
        bad_lease.writers_frozen = false;
        assert_eq!(
            j.begin_migration(
                &token(&j),
                &bad_lease,
                "m",
                &source(),
                &NativeObservation::Absent
            ),
            Err(JournalError::LeaseRequired)
        );
        for missing in [LegacyObservation::Missing, LegacyObservation::Unreadable] {
            assert_eq!(
                j.begin_migration(
                    &token(&j),
                    &lease("lease-1"),
                    "m",
                    &missing,
                    &NativeObservation::Absent
                ),
                Err(JournalError::SourceUnavailable)
            );
        }
        assert_eq!(
            AuthorityJournal::pristine(&lease("lease-1"), &NativeObservation::InvalidOrUncertain),
            Err(JournalError::NativeMismatch)
        );
        let j = preparing();
        assert_eq!(
            j.prepare(
                &token(&j),
                &lease("lease-2"),
                &source(),
                original_backup(),
                native(1, b"[]")
            ),
            Err(JournalError::LeaseRequired)
        );
    }

    #[test]
    fn source_backup_and_native_exact_proofs_refuse_every_mismatch() {
        let j = preparing();
        let l = lease("lease-1");
        let t = token(&j);
        assert_eq!(
            j.prepare(&t, &l, &legacy(b" []"), original_backup(), native(1, b"[]")),
            Err(JournalError::SourceChanged)
        );
        let mut bad = original_backup();
        bad.verified_readback = false;
        assert_eq!(
            j.prepare(&t, &l, &source(), bad, native(1, b"[]")),
            Err(JournalError::BackupInvalid)
        );
        let mut invalid = native(1, b"[]");
        invalid.durable = false;
        assert_eq!(
            j.prepare(&t, &l, &source(), original_backup(), invalid),
            Err(JournalError::NativeMismatch)
        );
        assert_eq!(
            j.prepare(&t, &l, &source(), original_backup(), native(2, b"[]")),
            Err(JournalError::NativeMismatch)
        );
        assert_eq!(
            j.prepare(
                &t,
                &l,
                &source(),
                backup("repo-new", b"[]"),
                native(1, b"[]")
            ),
            Err(JournalError::NativeMismatch)
        );
        let j = prepared();
        let t = token(&j);
        assert_eq!(
            j.activate_native(
                &t,
                &l,
                &legacy(b" []"),
                &original_backup(),
                &native(1, b"[]")
            ),
            Err(JournalError::SourceChanged)
        );
        assert_eq!(
            j.activate_native(
                &t,
                &l,
                &source(),
                &backup("another", b"[]"),
                &native(1, b"[]")
            ),
            Err(JournalError::BackupInvalid)
        );
        assert_eq!(
            j.activate_native(&t, &l, &source(), &original_backup(), &native(2, b"[]")),
            Err(JournalError::NativeMismatch)
        );
    }

    #[test]
    fn rollback_never_overwrites_newer_native_or_mismatched_legacy_and_requires_distinct_backup() {
        let j = rollback_preparing();
        let t = token(&j);
        let l = lease("lease-2");
        let n = native(2, b" []");
        assert_eq!(
            j.prepare_rollback(
                &t,
                &l,
                &legacy(b" []"),
                &legacy(b" []"),
                current_backup(),
                &n
            ),
            Err(JournalError::SourceChanged)
        );
        assert_eq!(
            j.prepare_rollback(&t, &l, &source(), &legacy(b"[]"), current_backup(), &n),
            Err(JournalError::SourceChanged)
        );
        assert_eq!(
            j.prepare_rollback(
                &t,
                &l,
                &source(),
                &legacy(b" []"),
                current_backup(),
                &native(3, b" []")
            ),
            Err(JournalError::NativeMismatch)
        );
        assert_eq!(
            j.prepare_rollback(
                &t,
                &l,
                &source(),
                &legacy(b" []"),
                backup("backup-original", b" []"),
                &n
            ),
            Err(JournalError::BackupInvalid)
        );
        let j = rollback_prepared();
        let t = token(&j);
        assert_eq!(
            j.activate_legacy(&t, &l, &source(), &current_backup(), &n),
            Err(JournalError::SourceChanged)
        );
        assert_eq!(
            j.activate_legacy(
                &t,
                &l,
                &legacy(b" []"),
                &current_backup(),
                &native(3, b" []")
            ),
            Err(JournalError::NativeMismatch)
        );
        assert_eq!(
            j.activate_legacy(&t, &l, &legacy(b" []"), &original_backup(), &n),
            Err(JournalError::BackupInvalid)
        );
    }

    #[test]
    fn recovery_never_silently_falls_back_and_preserves_interrupted_state() {
        let l = lease("lease-3");
        let a = active();
        let n = NativeObservation::Present(native(2, b" []"));
        assert_eq!(
            recovery_decision(None, &l, &source(), &NativeObservation::Absent, None),
            RecoveryDecision::Blocked(ReconciliationReason::MarkerMissingOrInvalid)
        );
        assert_eq!(
            recovery_decision(Some(&initial()), &l, &source(), &n, None),
            RecoveryDecision::Blocked(ReconciliationReason::NativeChangedOrUnavailable)
        );
        assert_eq!(
            recovery_decision(
                Some(&a),
                &l,
                &source(),
                &NativeObservation::Absent,
                Some(&original_backup())
            ),
            RecoveryDecision::Blocked(ReconciliationReason::NativeChangedOrUnavailable)
        );
        assert_eq!(
            recovery_decision(Some(&a), &l, &legacy(b" []"), &n, Some(&original_backup())),
            RecoveryDecision::Blocked(ReconciliationReason::LegacyChanged)
        );
        assert_eq!(
            recovery_decision(Some(&a), &l, &source(), &n, None),
            RecoveryDecision::Blocked(ReconciliationReason::BackupMissingOrInvalid)
        );
        let mut bad = native(1, b" []");
        bad.repository_id = "foreign".into();
        assert_eq!(
            recovery_decision(
                Some(&a),
                &l,
                &source(),
                &NativeObservation::Present(bad),
                Some(&original_backup())
            ),
            RecoveryDecision::Blocked(ReconciliationReason::NativeChangedOrUnavailable)
        );
        let mut bad_lease = l.clone();
        bad_lease.exclusive = false;
        assert_eq!(
            recovery_decision(
                Some(&a),
                &bad_lease,
                &source(),
                &n,
                Some(&original_backup())
            ),
            RecoveryDecision::Blocked(ReconciliationReason::LeaseUnavailable)
        );
        let p = prepared();
        let r = p
            .reconcile(&token(&p), &l, ReconciliationReason::DurabilityUncertain)
            .unwrap();
        assert_eq!(
            recovery_decision(Some(&r), &l, &source(), &n, Some(&original_backup())),
            RecoveryDecision::Blocked(ReconciliationReason::DurabilityUncertain)
        );
        assert!(
            matches!(r.phase(),JournalPhase::Reconciliation { blocked, .. } if **blocked == *p.phase())
        );
        assert_eq!(
            r.reconcile(&token(&r), &l, ReconciliationReason::LegacyChanged),
            Err(JournalError::InvalidTransition)
        );
    }

    #[test]
    fn invalid_transition_matrix_and_strict_canonical_wire() {
        let stages = [
            initial(),
            preparing(),
            prepared(),
            active(),
            rollback_preparing(),
            rollback_prepared(),
        ];
        for (i, j) in stages.iter().enumerate() {
            let t = token(j);
            let l = lease("lease-1");
            if i != 0 {
                assert_eq!(
                    j.begin_migration(&t, &l, "m", &source(), &NativeObservation::Absent),
                    Err(JournalError::InvalidTransition)
                );
            }
            if i != 1 {
                assert_eq!(
                    j.prepare(&t, &l, &source(), original_backup(), native(1, b"[]")),
                    Err(JournalError::InvalidTransition)
                );
            }
            if i != 2 {
                assert_eq!(
                    j.activate_native(&t, &l, &source(), &original_backup(), &native(1, b"[]")),
                    Err(JournalError::InvalidTransition)
                );
            }
            if i != 3 {
                assert_eq!(
                    j.begin_rollback(&t, &l, native(2, b" []"), &original_backup(), &source()),
                    Err(JournalError::InvalidTransition)
                );
            }
            if i != 4 {
                assert_eq!(
                    j.prepare_rollback(
                        &t,
                        &l,
                        &source(),
                        &legacy(b" []"),
                        current_backup(),
                        &native(2, b" []")
                    ),
                    Err(JournalError::InvalidTransition)
                );
            }
            if i != 5 {
                assert_eq!(
                    j.activate_legacy(
                        &t,
                        &l,
                        &legacy(b" []"),
                        &current_backup(),
                        &native(2, b" []")
                    ),
                    Err(JournalError::InvalidTransition)
                );
            }
        }
        let mut invalid = initial();
        invalid.schema_version = 99;
        assert_eq!(invalid.encode(), Err(JournalError::InvalidJournal));
        let mut wire = initial().encode().unwrap();
        wire.push(b' ');
        assert_eq!(
            AuthorityJournal::decode(&wire),
            Err(JournalError::InvalidJournal)
        );
        assert_eq!(AuthorityJournal::decode(br#"{"schema_version":1,"generation":1,"phase":{"phase":"legacy","retained_native":null,"unexpected":true}}"#),Err(JournalError::InvalidJournal));
        assert_eq!(
            AuthorityJournal::decode(&vec![b' '; MAX_JOURNAL_BYTES + 1]),
            Err(JournalError::InvalidJournal)
        );
        let mut max = initial();
        max.generation = MAX_SAFE_INTEGER;
        assert_eq!(
            max.begin_migration(
                &token(&max),
                &lease("lease-1"),
                "m",
                &source(),
                &NativeObservation::Absent
            ),
            Err(JournalError::StaleGeneration)
        );
    }
}
