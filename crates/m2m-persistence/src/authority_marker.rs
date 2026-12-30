//! Isolated marker repository and OS lifetime owner lease. No real profile
//! discovery, application activation, external backup or WebKit mutation.
use super::authority::{
    self, AuthorityJournal, JournalError, JournalToken, LeaseEvidence, LegacyObservation,
    NativeObservation, NativeSnapshotEvidence, ReconciliationReason, RecoveryDecision,
    VerifiedBackup,
};
use super::{
    private_regular, same_inode, Durability, Error, Repository, TempFile, FILE_NAME, LOCK_NAME,
    TEMP_SEQUENCE,
};
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::Ordering;

const MARKER: &str = "authored-library-authority.v1";
const OWNER_LOCK: &str = ".authored-library-authority-owner.lock";
const MARKER_TMP_PREFIX: &str = ".authored-library-authority.";

#[derive(Debug)]
pub enum MarkerError {
    Repository(Error),
    Journal(JournalError),
    Missing,
    AlreadyExists,
    InvalidMarker,
    StaleMarker,
    DurabilityUncertain,
    PendingNativeEdit,
}
impl From<Error> for MarkerError {
    fn from(error: Error) -> Self {
        Self::Repository(error)
    }
}
impl From<io::Error> for MarkerError {
    fn from(error: io::Error) -> Self {
        Self::Repository(Error::Io(error))
    }
}
impl From<JournalError> for MarkerError {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}

/// These intents carry independently qualified observations from a future
/// application-owner adapter. They are NOT an IPC API, nor proof that source,
/// backup or native observation was verified just because it is supplied.
pub enum MarkerIntent {
    BeginMigration {
        migration_id: String,
        source: LegacyObservation,
        native: NativeObservation,
    },
    Prepare {
        source: LegacyObservation,
        backup: VerifiedBackup,
        native: NativeSnapshotEvidence,
    },
    ActivateNative {
        source: LegacyObservation,
        backup: VerifiedBackup,
        native: NativeSnapshotEvidence,
    },
    BeginRollback {
        native: NativeSnapshotEvidence,
        original_backup: VerifiedBackup,
        source: LegacyObservation,
    },
    PrepareRollback {
        old_source: LegacyObservation,
        staged_source: LegacyObservation,
        backup: VerifiedBackup,
        native: NativeSnapshotEvidence,
    },
    ActivateLegacy {
        source: LegacyObservation,
        backup: VerifiedBackup,
        native: NativeSnapshotEvidence,
    },
    Reconcile {
        reason: ReconciliationReason,
    },
}

/// An explicit fixed marker location, which discovers/creates no user profile.
pub struct AuthorityMarkerStore {
    guard: Repository,
}
impl AuthorityMarkerStore {
    pub fn open(root: &Path) -> Result<Self, MarkerError> {
        let guard = Repository::open(root)?;
        if guard.root_identity.permissions().mode() & 0o777 != 0o700 {
            return Err(Error::UnsafePath.into());
        }
        Ok(Self { guard })
    }
    /// Real exclusive lifetime ownership. This lock is distinct from the
    /// repository transaction lock and its persistent inode is never unlinked.
    pub fn acquire_owner(&self) -> Result<AuthorityLease<'_>, MarkerError> {
        self.guard.assert_root()?;
        let path = self.guard.root.join(OWNER_LOCK);
        let file = match OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&path)?;
                if !private_regular(&meta, self.guard.root_identity.uid())
                    || meta.permissions().mode() & 0o777 != 0o600
                {
                    return Err(Error::UnsafePath.into());
                }
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(error) => return Err(error.into()),
        };
        let verified = self.guard.verify_open_file(&path, &file)?;
        if verified.permissions().mode() & 0o777 != 0o600 {
            return Err(Error::UnsafePath.into());
        }
        match file.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Err(Error::Busy.into()),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        self.guard.verify_open_file(&path, &file)?;
        // Fresh OS entropy prevents accidental lease identity reuse between
        // different processes/reboots. Identity is not an authorization key.
        let mut random = [0u8; 16];
        File::open("/dev/urandom")?.read_exact(&mut random)?;
        let lease_id = random.iter().map(|b| format!("{b:02x}")).collect();
        // Existing markers (including invalid names) need a freshly observed
        // directory sync before any later transition after process restart.
        let uncertain = match fs::symlink_metadata(self.guard.root.join(MARKER)) {
            Ok(_) => true,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e.into()),
        };
        Ok(AuthorityLease {
            store: self,
            lock: file,
            lease_id,
            uncertain,
        })
    }
}

struct MarkerSnapshot {
    journal: AuthorityJournal,
    bytes: Vec<u8>,
    identity: Metadata,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerReceipt {
    pub journal: AuthorityJournal,
    pub token: JournalToken,
    pub durability: Durability,
}

/// Non-clone lease; mutating methods require exclusive Rust borrowing as well
/// as this persistent OS lock. Neither a client string nor a deserialized
/// LeaseEvidence can construct this value.
pub struct AuthorityLease<'a> {
    store: &'a AuthorityMarkerStore,
    lock: File,
    lease_id: String,
    uncertain: bool,
}
impl AuthorityLease<'_> {
    pub(crate) fn guard(&self) -> &Repository {
        &self.store.guard
    }
    pub(crate) fn check(&self) -> Result<(), MarkerError> {
        let guard = self.guard();
        guard.assert_root()?;
        if fs::symlink_metadata(&guard.root)?.permissions().mode() & 0o777 != 0o700 {
            return Err(Error::UnsafePath.into());
        }
        let meta = guard.verify_open_file(&guard.root.join(OWNER_LOCK), &self.lock)?;
        if meta.permissions().mode() & 0o777 != 0o600 {
            return Err(Error::UnsafePath.into());
        }
        Ok(())
    }
    pub(crate) fn lease_id(&self) -> &str {
        &self.lease_id
    }
    fn evidence(&self, writers_frozen_attested: bool) -> LeaseEvidence {
        LeaseEvidence {
            lease_id: self.lease_id.clone(),
            exclusive: true,
            writers_frozen: writers_frozen_attested,
        }
    }
    fn read_snapshot(&self) -> Result<Option<MarkerSnapshot>, MarkerError> {
        self.check()?;
        let guard = self.guard();
        let path = guard.root.join(MARKER);
        let named = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        if !private_regular(&named, guard.root_identity.uid())
            || named.permissions().mode() & 0o777 != 0o600
        {
            return Err(Error::UnsafePath.into());
        }
        if named.len() > authority::MAX_JOURNAL_BYTES as u64 {
            return Err(MarkerError::InvalidMarker);
        }
        let mut file = File::open(&path)?;
        let before = guard.verify_open_file(&path, &file)?;
        if !same_inode(&named, &before) || named.len() != before.len() {
            return Err(MarkerError::StaleMarker);
        }
        let mut bytes = Vec::with_capacity(before.len() as usize);
        (&mut file)
            .take((authority::MAX_JOURNAL_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        let after = guard.verify_open_file(&path, &file)?;
        if bytes.len() as u64 != before.len() || !same_metadata(&before, &after) {
            return Err(MarkerError::StaleMarker);
        }
        let journal = AuthorityJournal::decode(&bytes).map_err(|_| MarkerError::InvalidMarker)?;
        self.check()?;
        Ok(Some(MarkerSnapshot {
            journal,
            bytes,
            identity: before,
        }))
    }
    /// Missing is explicit `None`, never a default Legacy marker.
    pub fn read(&self) -> Result<Option<AuthorityJournal>, MarkerError> {
        Ok(self.read_snapshot()?.map(|s| s.journal))
    }
    fn no_native_artifacts(&self) -> Result<(), MarkerError> {
        // The fixed repository shares this explicitly supplied directory.
        // A left-over repo/transaction lock/temp or marker orphan is not a
        // pristine profile, even when the authoritative filename is missing.
        for entry in fs::read_dir(&self.guard().root)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if crate::native_edit_journal::is_edit_artifact(&name)
                || name == FILE_NAME
                || name == LOCK_NAME
                || (name.starts_with(".authored-library.") && name.ends_with(".tmp"))
                || (name.starts_with(MARKER_TMP_PREFIX) && name.ends_with(".tmp"))
            {
                return Err(MarkerError::AlreadyExists);
            }
        }
        Ok(())
    }
    /// Standalone explicit marker proposal only. The caller must attest that
    /// all application writers are frozen; this module cannot prove a UI fact.
    pub fn initialize(
        &mut self,
        writers_frozen_attested: bool,
        observed_native: &NativeObservation,
    ) -> Result<MarkerReceipt, MarkerError> {
        if self.uncertain {
            return Err(MarkerError::DurabilityUncertain);
        }
        if self.read_snapshot()?.is_some() {
            return Err(MarkerError::AlreadyExists);
        }
        self.no_native_artifacts()?;
        let journal =
            AuthorityJournal::pristine(&self.evidence(writers_frozen_attested), observed_native)?;
        self.commit(None, journal, |_| Ok(()), File::sync_all)
    }
    pub fn apply(
        &mut self,
        expected: &JournalToken,
        writers_frozen_attested: bool,
        intent: MarkerIntent,
    ) -> Result<MarkerReceipt, MarkerError> {
        self.apply_with_hook(
            expected,
            writers_frozen_attested,
            intent,
            |_| Ok(()),
            File::sync_all,
        )
    }
    fn apply_with_hook(
        &mut self,
        expected: &JournalToken,
        writers_frozen_attested: bool,
        intent: MarkerIntent,
        before_rename: impl FnOnce(&Path) -> Result<(), MarkerError>,
        sync_directory: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<MarkerReceipt, MarkerError> {
        if crate::native_edit_journal::artifacts_present(self)? {
            return Err(MarkerError::PendingNativeEdit);
        }
        if self.uncertain {
            return Err(MarkerError::DurabilityUncertain);
        }
        let before = self.read_snapshot()?.ok_or(MarkerError::Missing)?;
        if &before.journal.token()? != expected {
            return Err(MarkerError::StaleMarker);
        }
        let lease = self.evidence(writers_frozen_attested);
        let journal = &before.journal;
        // Only legal pure transitions can reach commit. No raw replace or
        // publicly constructible `next` generation, even if valid JSON.
        let next = match intent {
            MarkerIntent::BeginMigration {
                migration_id,
                source,
                native,
            } => {
                self.no_native_artifacts()?;
                journal.begin_migration(expected, &lease, &migration_id, &source, &native)?
            }
            MarkerIntent::Prepare {
                source,
                backup,
                native,
            } => journal.prepare(expected, &lease, &source, backup, native)?,
            MarkerIntent::ActivateNative {
                source,
                backup,
                native,
            } => journal.activate_native(expected, &lease, &source, &backup, &native)?,
            MarkerIntent::BeginRollback {
                native,
                original_backup,
                source,
            } => journal.begin_rollback(expected, &lease, native, &original_backup, &source)?,
            MarkerIntent::PrepareRollback {
                old_source,
                staged_source,
                backup,
                native,
            } => journal.prepare_rollback(
                expected,
                &lease,
                &old_source,
                &staged_source,
                backup,
                &native,
            )?,
            MarkerIntent::ActivateLegacy {
                source,
                backup,
                native,
            } => journal.activate_legacy(expected, &lease, &source, &backup, &native)?,
            MarkerIntent::Reconcile { reason } => journal.reconcile(expected, &lease, reason)?,
        };
        self.commit(Some(&before), next, before_rename, sync_directory)
    }
    /// Re-establish directory durability of the actually observed marker
    /// before classifying authority after an uncertain receipt/restart. Never
    /// reconstruct a missing marker or retry a mutating transition blindly.
    pub fn confirm_observed(
        &mut self,
        expected: &JournalToken,
    ) -> Result<AuthorityJournal, MarkerError> {
        self.uncertain = true;
        let prior = self.read_snapshot()?.ok_or(MarkerError::Missing)?;
        if &prior.journal.token()? != expected {
            return Err(MarkerError::StaleMarker);
        }
        let dir = File::open(&self.guard().root)?;
        if !same_inode(&dir.metadata()?, &self.guard().root_identity) {
            return Err(Error::UnsafePath.into());
        }
        if dir.sync_all().is_err() {
            self.uncertain = true;
            return Err(MarkerError::DurabilityUncertain);
        }
        let after = self.read_snapshot()?.ok_or(MarkerError::Missing)?;
        if prior.bytes != after.bytes || !same_metadata(&prior.identity, &after.identity) {
            return Err(MarkerError::StaleMarker);
        }
        self.uncertain = false;
        Ok(after.journal)
    }
    /// Pure classification bound to a freshly observed marker and actual OS
    /// lease. Actual source/backup/native proof and writer freeze still need
    /// qualification by the future owner adapter. No app activation here.
    pub fn classify(
        &mut self,
        writers_frozen_attested: bool,
        legacy: &LegacyObservation,
        native: &NativeObservation,
        backup: Option<&VerifiedBackup>,
    ) -> Result<RecoveryDecision, MarkerError> {
        if crate::native_edit_journal::artifacts_present(self)? {
            return Ok(RecoveryDecision::Blocked(
                ReconciliationReason::InterruptedNativeEdit,
            ));
        }
        let Some(journal) = self.read()? else {
            return Ok(RecoveryDecision::Blocked(
                ReconciliationReason::MarkerMissingOrInvalid,
            ));
        };
        let journal = self.confirm_observed(&journal.token()?)?;
        Ok(authority::recovery_decision(
            Some(&journal),
            &self.evidence(writers_frozen_attested),
            legacy,
            native,
            backup,
        ))
    }
    /// Bind an exact native request through the actual owner lease and the
    /// freshly confirmed marker. Legacy/native/backup facts must still be
    /// independently observed by the caller under its frozen owner barrier.
    pub fn bind_native_active(
        &mut self,
        writers_frozen_attested: bool,
        legacy: &LegacyObservation,
        native: &NativeSnapshotEvidence,
        backup: &VerifiedBackup,
        expected: &crate::native_preflight::NativeBindingToken,
    ) -> Result<crate::native_preflight::NativeActiveBinding, MarkerError> {
        if crate::native_edit_journal::artifacts_present(self)? {
            return Err(MarkerError::PendingNativeEdit);
        }
        self.bind_native_active_inner(writers_frozen_attested, legacy, native, backup, expected)
    }

    // Only the private transaction adapter invokes this after confirming its
    // exact durable edit journal and actual native/legacy/backup evidence.
    pub(crate) fn bind_native_active_inner(
        &mut self,
        writers_frozen_attested: bool,
        legacy: &LegacyObservation,
        native: &NativeSnapshotEvidence,
        backup: &VerifiedBackup,
        expected: &crate::native_preflight::NativeBindingToken,
    ) -> Result<crate::native_preflight::NativeActiveBinding, MarkerError> {
        let journal = self.confirm_observed(&expected.marker)?;
        let evidence = self.evidence(writers_frozen_attested);
        crate::native_preflight::bind_native_active(
            &crate::native_preflight::NativeActiveFacts {
                journal: &journal,
                lease: &evidence,
                legacy,
                native,
                original_backup: backup,
            },
            expected,
        )
        .map_err(|error| match error {
            crate::native_preflight::PreflightError::Journal(cause) => MarkerError::Journal(cause),
            crate::native_preflight::PreflightError::StaleNative => {
                MarkerError::Repository(Error::StaleRevision)
            }
            crate::native_preflight::PreflightError::NativeNotActive
            | crate::native_preflight::PreflightError::Blocked(_) => {
                MarkerError::Journal(JournalError::InvalidTransition)
            }
        })
    }

    fn commit(
        &mut self,
        previous: Option<&MarkerSnapshot>,
        journal: AuthorityJournal,
        before_rename: impl FnOnce(&Path) -> Result<(), MarkerError>,
        sync_directory: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<MarkerReceipt, MarkerError> {
        self.check()?;
        let guard = self.guard();
        let dir = File::open(&guard.root)?;
        if !same_inode(&dir.metadata()?, &guard.root_identity) {
            return Err(Error::UnsafePath.into());
        }
        let bytes = journal.encode()?;
        let token = journal.token()?;
        let (mut output, mut temporary) = (0..32)
            .find_map(|_| {
                let path = guard.root.join(format!(
                    "{MARKER_TMP_PREFIX}{}.{}.tmp",
                    std::process::id(),
                    TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
                ));
                match OpenOptions::new()
                    .create_new(true)
                    .read(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)
                {
                    Ok(file) => Some(file.metadata().map(|identity| {
                        (
                            file,
                            TempFile {
                                path,
                                identity,
                                consumed: false,
                            },
                        )
                    })),
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(error) => Some(Err(error)),
                }
            })
            .ok_or(Error::Busy)??;
        guard.verify_open_file(&temporary.path, &output)?;
        output.write_all(&bytes)?;
        output.flush()?;
        output.sync_all()?;
        before_rename(&temporary.path)?;
        self.check()?;
        let staged = guard.verify_open_file(&temporary.path, &output)?;
        if staged.permissions().mode() & 0o777 != 0o600 {
            return Err(Error::UnsafePath.into());
        }
        use std::io::{Seek, SeekFrom};
        output.seek(SeekFrom::Start(0))?;
        let mut actual = Vec::with_capacity(bytes.len());
        (&mut output)
            .take((authority::MAX_JOURNAL_BYTES + 1) as u64)
            .read_to_end(&mut actual)?;
        let after = guard.verify_open_file(&temporary.path, &output)?;
        if actual != bytes
            || !same_metadata(&staged, &after)
            || AuthorityJournal::decode(&actual)? != journal
        {
            return Err(MarkerError::StaleMarker);
        }
        let observed = self.read_snapshot()?;
        match (previous, observed.as_ref()) {
            (None, None) => self.no_native_artifacts_except(&temporary.path)?,
            (Some(old), Some(now))
                if old.bytes == now.bytes && same_metadata(&old.identity, &now.identity) => {}
            _ => return Err(MarkerError::StaleMarker),
        }
        self.check()?;
        fs::rename(&temporary.path, guard.root.join(MARKER))?;
        temporary.consumed = true;
        let durability = match sync_directory(&dir) {
            Ok(()) => Durability::Synced,
            Err(_) => Durability::ReplacedButDirectorySyncFailed,
        };
        // A rename has occurred. A failed sync cannot be reported as if no
        // commit happened; subsequent transitions require explicit reread.
        self.uncertain = durability != Durability::Synced;
        Ok(MarkerReceipt {
            journal,
            token,
            durability,
        })
    }
    fn no_native_artifacts_except(&self, own_temp: &Path) -> Result<(), MarkerError> {
        for entry in fs::read_dir(&self.guard().root)? {
            let entry = entry?;
            if entry.path() == own_temp {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == FILE_NAME
                || name == LOCK_NAME
                || (name.starts_with(".authored-library.") && name.ends_with(".tmp"))
                || (name.starts_with(MARKER_TMP_PREFIX) && name.ends_with(".tmp"))
            {
                return Err(MarkerError::AlreadyExists);
            }
        }
        Ok(())
    }
}
fn same_metadata(a: &Metadata, b: &Metadata) -> bool {
    same_inode(a, b)
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
        && a.permissions().mode() == b.permissions().mode()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authority::{JournalPhase, PayloadIdentity};
    use crate::tests_support::{serialize_unit_test, TestDir};
    use std::{
        process::{Child, Command, ExitStatus, Stdio},
        thread,
        time::{Duration, Instant},
    };
    const WORKER: &str = "authority_marker::tests::marker_worker";
    fn identity(raw: &[u8]) -> PayloadIdentity {
        PayloadIdentity {
            sha256: crate::digest(raw),
            byte_len: raw.len(),
        }
    }
    fn source(raw: &[u8]) -> LegacyObservation {
        LegacyObservation::Present {
            payload: identity(raw),
        }
    }
    fn backup(id: &str, raw: &[u8]) -> VerifiedBackup {
        VerifiedBackup {
            backup_id: id.into(),
            payload: identity(raw),
            verified_readback: true,
            external_distinct: true,
        }
    }
    fn native(revision: u64, raw: &[u8]) -> NativeSnapshotEvidence {
        NativeSnapshotEvidence {
            repository_id: "native-repo".into(),
            revision,
            current: identity(raw),
            immutable_original: identity(b"[]"),
            durable: true,
        }
    }
    fn begin() -> MarkerIntent {
        MarkerIntent::BeginMigration {
            migration_id: "migration".into(),
            source: source(b"[]"),
            native: NativeObservation::Absent,
        }
    }
    fn prepare() -> MarkerIntent {
        MarkerIntent::Prepare {
            source: source(b"[]"),
            backup: backup("original", b"[]"),
            native: native(1, b"[]"),
        }
    }
    fn reconcile() -> MarkerIntent {
        MarkerIntent::Reconcile {
            reason: ReconciliationReason::InterruptedMigration,
        }
    }

    #[test]
    fn exact_marker_sequence_is_legal_and_only_marker_files_exist() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        let mut lease = store.acquire_owner().unwrap();
        assert!(lease.read().unwrap().is_none());
        assert_eq!(
            lease
                .classify(true, &source(b"[]"), &NativeObservation::Absent, None)
                .unwrap(),
            RecoveryDecision::Blocked(ReconciliationReason::MarkerMissingOrInvalid)
        );
        let a = lease.initialize(true, &NativeObservation::Absent).unwrap();
        assert_eq!(
            a.token.encoded_sha256,
            crate::digest(&fs::read(dir.0.join(MARKER)).unwrap())
        );
        assert_eq!(a.durability, Durability::Synced);
        let b = lease.apply(&a.token, true, begin()).unwrap();
        let c = lease.apply(&b.token, true, prepare()).unwrap();
        let d = lease
            .apply(
                &c.token,
                true,
                MarkerIntent::ActivateNative {
                    source: source(b"[]"),
                    backup: backup("original", b"[]"),
                    native: native(1, b"[]"),
                },
            )
            .unwrap();
        let e = lease
            .apply(
                &d.token,
                true,
                MarkerIntent::BeginRollback {
                    native: native(2, b" []"),
                    original_backup: backup("original", b"[]"),
                    source: source(b"[]"),
                },
            )
            .unwrap();
        let f = lease
            .apply(
                &e.token,
                true,
                MarkerIntent::PrepareRollback {
                    old_source: source(b"[]"),
                    staged_source: source(b" []"),
                    backup: backup("latest", b" []"),
                    native: native(2, b" []"),
                },
            )
            .unwrap();
        let g = lease
            .apply(
                &f.token,
                true,
                MarkerIntent::ActivateLegacy {
                    source: source(b" []"),
                    backup: backup("latest", b" []"),
                    native: native(2, b" []"),
                },
            )
            .unwrap();
        for (i, r) in [a, b, c, d, e, f, g.clone()].iter().enumerate() {
            assert_eq!(r.token.generation, i as u64 + 1);
            assert_eq!(r.journal.token().unwrap(), r.token);
        }
        assert_eq!(lease.read().unwrap().unwrap(), g.journal);
        let final_bytes = fs::read(dir.0.join(MARKER)).unwrap();
        assert_eq!(final_bytes, g.journal.encode().unwrap());
        let independent: serde_json::Value = serde_json::from_slice(&final_bytes).unwrap();
        assert_eq!(independent["schema_version"], 1);
        assert_eq!(independent["generation"], 7);
        assert_eq!(independent["phase"]["phase"], "legacy");
        assert_eq!(
            independent["phase"]["retained_native"]["last_native"]["revision"],
            2
        );
        assert!(matches!(
            g.journal.phase(),
            JournalPhase::Legacy {
                retained_native: Some(_)
            }
        ));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        assert!(!dir.0.join(FILE_NAME).exists());
    }

    #[test]
    fn actual_owner_lease_native_binding_requires_confirmed_latest_and_exact_marker() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let a = lease.initialize(true, &NativeObservation::Absent).unwrap();
        let b = lease.apply(&a.token, true, begin()).unwrap();
        let repo = Repository::open(&dir.0).unwrap();
        let first = repo.initialize_legacy(b"[]").unwrap();
        repo.confirm_observed(&first.token).unwrap();
        let c = lease.apply(&b.token, true, prepare()).unwrap();
        let prepared = crate::native_preflight::NativeBindingToken {
            marker: c.token.clone(),
            native: first.token.clone(),
        };
        assert!(matches!(
            lease.bind_native_active(
                true,
                &source(b"[]"),
                &native(1, b"[]"),
                &backup("original", b"[]"),
                &prepared
            ),
            Err(MarkerError::Journal(JournalError::InvalidTransition))
        ));
        let d = lease
            .apply(
                &c.token,
                true,
                MarkerIntent::ActivateNative {
                    source: source(b"[]"),
                    backup: backup("original", b"[]"),
                    native: native(1, b"[]"),
                },
            )
            .unwrap();
        let second = repo.replace(&first.token, b" []").unwrap();
        let confirmed = repo.confirm_observed(&second.token).unwrap();
        assert_eq!(confirmed.snapshot().original_bytes(), b"[]");
        assert_eq!(confirmed.snapshot().current_bytes(), b" []");
        let latest = crate::native_preflight::NativeBindingToken {
            marker: d.token.clone(),
            native: second.token.clone(),
        };
        let stale = crate::native_preflight::NativeBindingToken {
            marker: d.token.clone(),
            native: first.token,
        };
        assert!(matches!(
            lease.bind_native_active(
                true,
                &source(b"[]"),
                &native(2, b" []"),
                &backup("original", b"[]"),
                &stale
            ),
            Err(MarkerError::Repository(Error::StaleRevision))
        ));
        assert!(lease
            .bind_native_active(
                false,
                &source(b"[]"),
                &native(2, b" []"),
                &backup("original", b"[]"),
                &latest
            )
            .is_err());
        assert_eq!(
            lease
                .bind_native_active(
                    true,
                    &source(b"[]"),
                    &native(2, b" []"),
                    &backup("original", b"[]"),
                    &latest
                )
                .unwrap()
                .token(),
            &latest
        );
        let marker_before = fs::read(dir.0.join(MARKER)).unwrap();
        drop(lease);
        let mut reopened = store.acquire_owner().unwrap();
        assert_eq!(
            reopened
                .bind_native_active(
                    true,
                    &source(b"[]"),
                    &native(2, b" []"),
                    &backup("original", b"[]"),
                    &latest
                )
                .unwrap()
                .token(),
            &latest
        );
        assert_eq!(fs::read(dir.0.join(MARKER)).unwrap(), marker_before);
        assert_eq!(repo.snapshot().unwrap().token, second.token);
    }

    #[test]
    fn wrong_generation_sha_lease_and_artifacts_fail_closed() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        assert!(matches!(
            lease.initialize(false, &NativeObservation::Absent),
            Err(MarkerError::Journal(JournalError::LeaseRequired))
        ));
        let a = lease.initialize(true, &NativeObservation::Absent).unwrap();
        let path = dir.0.join(MARKER);
        let original = fs::read(&path).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let mut bad = a.token.clone();
        bad.encoded_sha256 = "0".repeat(64);
        assert!(matches!(
            lease.apply(&bad, true, begin()),
            Err(MarkerError::StaleMarker)
        ));
        assert!(matches!(
            lease.apply(&a.token, false, begin()),
            Err(MarkerError::Journal(JournalError::LeaseRequired))
        ));
        assert!(matches!(
            lease.apply(&a.token, true, prepare()),
            Err(MarkerError::Journal(JournalError::InvalidTransition))
        ));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        let b = lease.apply(&a.token, true, begin()).unwrap();
        drop(lease);
        let mut resumed = store.acquire_owner().unwrap();
        assert!(matches!(
            resumed.apply(&b.token, true, prepare()),
            Err(MarkerError::DurabilityUncertain)
        ));
        resumed.confirm_observed(&b.token).unwrap();
        assert!(matches!(
            resumed.apply(&b.token, true, prepare()),
            Err(MarkerError::Journal(JournalError::LeaseRequired))
        ));
        assert_eq!(
            resumed
                .classify(true, &source(b"[]"), &NativeObservation::Absent, None)
                .unwrap(),
            RecoveryDecision::Blocked(ReconciliationReason::InterruptedMigration)
        );
        assert_eq!(
            resumed
                .apply(&b.token, true, reconcile())
                .unwrap()
                .token
                .generation,
            3
        );
    }

    fn write_private(path: &Path, bytes: &[u8]) {
        OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
    #[test]
    fn missing_marker_with_artifact_and_corrupt_marker_never_reinitialized() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let native = dir.0.join(FILE_NAME);
        write_private(&native, b"not an authorized candidate");
        assert!(matches!(
            lease.initialize(true, &NativeObservation::Absent),
            Err(MarkerError::AlreadyExists)
        ));
        assert!(!dir.0.join(MARKER).exists());
        assert_eq!(fs::read(native).unwrap(), b"not an authorized candidate");
        let dir2 = TestDir::new();
        let marker = dir2.0.join(MARKER);
        write_private(&marker, b"malformed marker");
        let store = AuthorityMarkerStore::open(&dir2.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        assert!(matches!(lease.read(), Err(MarkerError::InvalidMarker)));
        assert!(lease.initialize(true, &NativeObservation::Absent).is_err());
        assert_eq!(fs::read(marker).unwrap(), b"malformed marker");
    }

    #[test]
    fn marker_and_owner_lock_symlink_hardlink_foreign_sentinel_refused() {
        let _serial = serialize_unit_test();
        use std::os::unix::fs::symlink;
        let outside = TestDir::new();
        let sentinel = outside.0.join("sentinel");
        write_private(&sentinel, b"untouchable");
        for name in [MARKER, OWNER_LOCK] {
            for hard in [false, true] {
                let root = TestDir::new();
                let path = root.0.join(name);
                if hard {
                    fs::hard_link(&sentinel, &path).unwrap();
                } else {
                    symlink(&sentinel, &path).unwrap();
                }
                let store = AuthorityMarkerStore::open(&root.0).unwrap();
                if name == OWNER_LOCK {
                    assert!(matches!(
                        store.acquire_owner(),
                        Err(MarkerError::Repository(Error::UnsafePath))
                    ));
                } else {
                    let lease = store.acquire_owner().unwrap();
                    assert!(matches!(
                        lease.read(),
                        Err(MarkerError::Repository(Error::UnsafePath))
                    ));
                }
                assert_eq!(fs::read(&sentinel).unwrap(), b"untouchable");
            }
        }
        let root = TestDir::new();
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o750)).unwrap();
        assert!(AuthorityMarkerStore::open(&root.0).is_err());
        fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn pre_rename_error_staged_tamper_and_post_rename_sync_uncertainty() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let a = lease.initialize(true, &NativeObservation::Absent).unwrap();
        let path = dir.0.join(MARKER);
        let original = fs::read(&path).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let failed = lease.apply_with_hook(
            &a.token,
            true,
            begin(),
            |_| Err(io::Error::from_raw_os_error(28).into()),
            File::sync_all,
        );
        assert!(
            matches!(failed,Err(MarkerError::Repository(Error::Io(e))) if e.raw_os_error()==Some(28))
        );
        let tampered = lease.apply_with_hook(
            &a.token,
            true,
            begin(),
            |path| {
                OpenOptions::new().write(true).open(path)?.write_all(b"X")?;
                Ok(())
            },
            File::sync_all,
        );
        assert!(matches!(tampered, Err(MarkerError::StaleMarker)));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        let committed = lease
            .apply_with_hook(
                &a.token,
                true,
                begin(),
                |_| Ok(()),
                |_| Err(io::Error::other("synthetic directory sync failure")),
            )
            .unwrap();
        assert_eq!(
            committed.durability,
            Durability::ReplacedButDirectorySyncFailed
        );
        assert_eq!(lease.read().unwrap().unwrap(), committed.journal);
        assert!(matches!(
            lease.apply(&committed.token, true, prepare()),
            Err(MarkerError::DurabilityUncertain)
        ));
        assert_eq!(
            lease.confirm_observed(&committed.token).unwrap(),
            committed.journal
        );
        assert!(matches!(
            lease.apply(&a.token, true, prepare()),
            Err(MarkerError::StaleMarker)
        ));
        assert_eq!(
            lease
                .apply(&committed.token, true, prepare())
                .unwrap()
                .token
                .generation,
            3
        );
    }

    struct OwnedChild(Child);
    impl OwnedChild {
        fn start(dir: &TestDir, case: &str) -> Self {
            Self(
                Command::new(std::env::current_exe().unwrap())
                    .args(["--ignored", "--exact", WORKER, "--test-threads=1"])
                    .env("M2M_MARKER_TEST_ROOT", &dir.0)
                    .env("M2M_MARKER_TEST_PARENT", std::process::id().to_string())
                    .env("M2M_MARKER_TEST_CASE", case)
                    .stdin(Stdio::null())
                    .spawn()
                    .unwrap(),
            )
        }
        fn finish(mut self) -> ExitStatus {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(status) = self.0.try_wait().unwrap() {
                    return status;
                }
                assert!(Instant::now() < deadline, "marker test worker timed out");
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
    impl Drop for OwnedChild {
        fn drop(&mut self) {
            if self.0.try_wait().is_ok_and(|s| s.is_none()) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    #[test]
    #[ignore = "private subprocess worker; explicitly exercised by marker parent tests"]
    fn marker_worker() {
        let root = std::path::PathBuf::from(std::env::var_os("M2M_MARKER_TEST_ROOT").unwrap());
        let parent = std::env::var("M2M_MARKER_TEST_PARENT").unwrap();
        assert!(!parent.is_empty() && parent.bytes().all(|b| b.is_ascii_digit()));
        assert!(root
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix(&format!("m2m-persistence-unit-{parent}-"))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())));
        assert_eq!(
            root.parent(),
            Some(std::env::temp_dir().canonicalize().unwrap().as_path())
        );
        assert_eq!(root.canonicalize().unwrap(), root);
        let store = AuthorityMarkerStore::open(&root).unwrap();
        match std::env::var("M2M_MARKER_TEST_CASE").unwrap().as_str() {
            "busy" => assert!(matches!(
                store.acquire_owner(),
                Err(MarkerError::Repository(Error::Busy))
            )),
            "free" => {
                let _lease = store.acquire_owner().unwrap();
            }
            "pre-crash" | "post-crash" => {
                let mut lease = store.acquire_owner().unwrap();
                let token = lease.read().unwrap().unwrap().token().unwrap();
                lease.confirm_observed(&token).unwrap();
                if std::env::var("M2M_MARKER_TEST_CASE").unwrap() == "pre-crash" {
                    lease
                        .apply_with_hook(
                            &token,
                            true,
                            begin(),
                            |_| std::process::exit(75),
                            File::sync_all,
                        )
                        .unwrap();
                } else {
                    lease
                        .apply_with_hook(
                            &token,
                            true,
                            begin(),
                            |_| Ok(()),
                            |_| std::process::exit(76),
                        )
                        .unwrap();
                }
                unreachable!("worker exits at synthetic marker fault seam");
            }
            _ => panic!("unknown marker worker case"),
        }
    }
    #[test]
    fn real_process_owner_lock_and_crash_marker_recovery_never_falls_back() {
        let _serial = serialize_unit_test();
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let receipt = lease.initialize(true, &NativeObservation::Absent).unwrap();
        let lock_inode = fs::metadata(dir.0.join(OWNER_LOCK)).unwrap().ino();
        assert!(OwnedChild::start(&dir, "busy").finish().success());
        drop(lease);
        assert!(OwnedChild::start(&dir, "free").finish().success());
        let path = dir.0.join(MARKER);
        let previous = fs::read(&path).unwrap();
        assert_eq!(
            OwnedChild::start(&dir, "pre-crash").finish().code(),
            Some(75)
        );
        assert_eq!(fs::read(&path).unwrap(), previous);
        let mut lease = store.acquire_owner().unwrap();
        lease.confirm_observed(&receipt.token).unwrap();
        // Pre-rename marker orphan cannot be silently adopted or discarded.
        assert!(matches!(
            lease.apply(&receipt.token, true, begin()),
            Err(MarkerError::AlreadyExists)
        ));
        drop(lease);
        assert_eq!(
            fs::metadata(dir.0.join(OWNER_LOCK)).unwrap().ino(),
            lock_inode
        );
        let dir = TestDir::new();
        let store = AuthorityMarkerStore::open(&dir.0).unwrap();
        let mut lease = store.acquire_owner().unwrap();
        let receipt = lease.initialize(true, &NativeObservation::Absent).unwrap();
        drop(lease);
        assert_eq!(
            OwnedChild::start(&dir, "post-crash").finish().code(),
            Some(76)
        );
        let mut lease = store.acquire_owner().unwrap();
        let reopened = lease.read().unwrap().unwrap();
        assert_eq!(reopened.generation(), 2);
        assert!(matches!(reopened.phase(), JournalPhase::Preparing { .. }));
        assert!(matches!(
            lease.apply(&reopened.token().unwrap(), true, prepare()),
            Err(MarkerError::DurabilityUncertain)
        ));
        assert_eq!(
            lease
                .classify(true, &source(b"[]"), &NativeObservation::Absent, None)
                .unwrap(),
            RecoveryDecision::Blocked(ReconciliationReason::InterruptedMigration)
        );
        assert!(matches!(
            lease.apply(&receipt.token, true, reconcile()),
            Err(MarkerError::StaleMarker)
        ));
    }
}
