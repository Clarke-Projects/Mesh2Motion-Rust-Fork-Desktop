//! Standalone native authored-library repository foundation.
//! No application routing, profile discovery, rig remapping or owner writes.
#![forbid(unsafe_code)]

#[cfg(not(unix))]
compile_error!(
    "m2m-persistence is not qualified for non-Unix private-directory and atomic-lock semantics"
);

pub mod authority;
pub mod authority_marker;
mod native_edit_journal;
pub mod native_preflight;
pub mod native_transaction;
pub use native_transaction::delete_exact_record_bytes;

use m2m_document::AnimationDocument;
use serde::{
    de::{self, SeqAccess, Visitor},
    Deserialize, Deserializer, Serialize,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

pub const LEGACY_STORAGE_KEY: &str = "m2m.authored-animations.v1";
pub const REPOSITORY_SCHEMA: &str = "m2m-native-authored-library/v1";
pub const MAX_CLIPS: usize = 20;
pub const MAX_LIBRARY_BYTES: usize = 4 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 1024;
const MAX_FILE_BYTES: usize = MAX_HEADER_BYTES + 2 * MAX_LIBRARY_BYTES;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const FILE_NAME: &str = "authored-library.v1";
const LOCK_NAME: &str = ".authored-library.lock";
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum Error {
    InvalidLegacy(String),
    InvalidRepository(String),
    TooLarge,
    TooManyClips,
    AlreadyInitialized,
    Missing,
    StaleRevision,
    Busy,
    UnsafePath,
    DurabilityUncertain,
    Io(io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLegacy(reason) => write!(f, "INVALID_LEGACY: {reason}"),
            Self::InvalidRepository(reason) => write!(f, "INVALID_REPOSITORY: {reason}"),
            Self::TooLarge => f.write_str("LIBRARY_LIMIT: payload exceeds 4 MiB"),
            Self::TooManyClips => f.write_str("LIBRARY_LIMIT: more than 20 records"),
            Self::AlreadyInitialized => f.write_str("ALREADY_INITIALIZED"),
            Self::Missing => f.write_str("MISSING_REPOSITORY"),
            Self::StaleRevision => f.write_str("STALE_REVISION"),
            Self::Busy => f.write_str("REPOSITORY_BUSY"),
            Self::UnsafePath => f.write_str(
                "UNSAFE_PATH: private canonical directory and regular private files required",
            ),
            Self::DurabilityUncertain => f.write_str(
                "DURABILITY_UNCERTAIN: repository must be re-observed before proceeding",
            ),
            Self::Io(error) => write!(f, "IO: {error}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Required nullable field, not silently confused with a missing field by serde.
fn required_source_name<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer)
}

/// Exact known localStorage v1 metadata. The repository never reserializes
/// this DTO to write a payload: caller's original JSON bytes are authoritative.
/// No live rig compatibility is asserted, even for known rig identifiers.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StoredEntry {
    pub id: String,
    pub document: AnimationDocument,
    #[serde(deserialize_with = "required_source_name")]
    pub source_name: Option<String>,
    pub saved_at: u64,
    pub preview_frames: Option<Vec<String>>,
    pub preview_version: Option<u64>,
    pub document_digest: Option<String>,
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn is_hex_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix("authored-").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix.len() <= 120
            && suffix
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Parse every record, or fail the entire candidate. No filtering, remapping,
/// preview stripping, replacing same-name clips, or silently skipping unknown
/// formats. The caller retains the exact input on error. Intrinsic document
/// validation uses its own serialized catalog only, not a real live skeleton.
struct BoundedEntries(Vec<StoredEntry>);

impl<'de> Deserialize<'de> for BoundedEntries {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BoundedVisitor;
        impl<'de> Visitor<'de> for BoundedVisitor {
            type Value = BoundedEntries;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("array containing at most 20 authored records")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while entries.len() < MAX_CLIPS {
                    let next = seq.next_element::<StoredEntry>().map_err(|error| {
                        de::Error::custom(format!("record {}: {error}", entries.len()))
                    })?;
                    match next {
                        Some(entry) => entries.push(entry),
                        None => return Ok(BoundedEntries(entries)),
                    }
                }
                if seq.next_element::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::custom("library contains more than 20 clips"));
                }
                Ok(BoundedEntries(entries))
            }
        }
        deserializer.deserialize_seq(BoundedVisitor)
    }
}

pub fn parse_legacy(bytes: &[u8]) -> Result<Vec<StoredEntry>, Error> {
    if bytes.len() > MAX_LIBRARY_BYTES {
        return Err(Error::TooLarge);
    }
    let BoundedEntries(entries) = serde_json::from_slice(bytes).map_err(|error| {
        if error
            .to_string()
            .starts_with("library contains more than 20 clips")
        {
            Error::TooManyClips
        } else {
            Error::InvalidLegacy(format!("full library JSON shape: {error}"))
        }
    })?;
    let mut ids = BTreeSet::new();
    for (index, entry) in entries.iter().enumerate() {
        let invalid = |reason: &str| Error::InvalidLegacy(format!("record {index}: {reason}"));
        if !valid_id(&entry.id) {
            return Err(invalid("invalid stable authored ID"));
        }
        if !ids.insert(&entry.id) {
            return Err(invalid("duplicate stable authored ID"));
        }
        if entry.saved_at > MAX_SAFE_INTEGER
            || entry.preview_version.is_some_and(|v| v > MAX_SAFE_INTEGER)
        {
            return Err(invalid(
                "timestamp or preview version is not a JSON-safe integer",
            ));
        }
        if entry
            .document_digest
            .as_deref()
            .is_some_and(|d| !is_hex_digest(d))
        {
            return Err(invalid("invalid historical document_digest"));
        }
        if entry.preview_frames.as_ref().is_some_and(|frames| {
            frames.iter().any(|frame| {
                frame
                    .strip_prefix("data:image/png;base64,")
                    .is_none_or(|encoded| {
                        encoded.is_empty()
                            || !encoded.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=')
                            })
                    })
            })
        }) {
            return Err(invalid(
                "preview must be embedded PNG data, not a path or URL",
            ));
        }
        entry
            .document
            .validate(&entry.document.rig.fingerprint, &entry.document.bones)
            .map_err(|errors| {
                invalid(&format!(
                    "intrinsic document validation: {}",
                    errors.join("; ")
                ))
            })?;
    }
    Ok(entries)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RevisionToken {
    pub revision: u64,
    /// SHA-256 of exact library bytes, NOT JavaScript's per-document digest.
    pub payload_sha256: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub token: RevisionToken,
    pub entries: Vec<StoredEntry>,
    current_bytes: Vec<u8>,
    original_bytes: Vec<u8>,
}

impl Snapshot {
    pub fn current_bytes(&self) -> &[u8] {
        &self.current_bytes
    }

    /// The immutable original legacy value, including original whitespace and
    /// order, retained through every successful native replacement.
    pub fn original_bytes(&self) -> &[u8] {
        &self.original_bytes
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Durability {
    Synced,
    /// Atomic rename has succeeded. Directory sync failed afterwards; reporting
    /// a failed mutation would encourage a dangerous stale retry.
    ReplacedButDirectorySyncFailed,
}

#[derive(Clone, Debug)]
pub struct CommitReceipt {
    pub token: RevisionToken,
    pub durability: Durability,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Header {
    schema: String,
    revision: u64,
    original_len: usize,
    original_sha256: String,
    current_len: usize,
    current_sha256: String,
}

impl Header {
    fn from_snapshot(snapshot: &Snapshot) -> Self {
        Self {
            schema: REPOSITORY_SCHEMA.to_owned(),
            revision: snapshot.token.revision,
            original_len: snapshot.original_bytes.len(),
            original_sha256: digest(&snapshot.original_bytes),
            current_len: snapshot.current_bytes.len(),
            current_sha256: snapshot.token.payload_sha256.clone(),
        }
    }
}

// One JSON metadata line + raw original bytes + raw current bytes. Both
// content digests and lengths are verified before any native read or write.
fn decode(bytes: &[u8]) -> Result<Snapshot, Error> {
    let bad = |reason: &str| Error::InvalidRepository(reason.to_owned());
    let separator = bytes
        .iter()
        .take(MAX_HEADER_BYTES)
        .position(|b| *b == b'\n')
        .ok_or_else(|| bad("missing bounded metadata header"))?;
    let header: Header = serde_json::from_slice(&bytes[..separator])
        .map_err(|error| bad(&format!("header: {error}")))?;
    if header.schema != REPOSITORY_SCHEMA
        || header.revision == 0
        || header.revision > MAX_SAFE_INTEGER
        || header.original_len > MAX_LIBRARY_BYTES
        || header.current_len > MAX_LIBRARY_BYTES
        || !is_hex_digest(&header.original_sha256)
        || !is_hex_digest(&header.current_sha256)
    {
        return Err(bad("invalid schema, revision, digest or size"));
    }
    let payload = &bytes[separator + 1..];
    if payload.len() != header.original_len + header.current_len {
        return Err(bad("payload length mismatch"));
    }
    let (original, current) = payload.split_at(header.original_len);
    if digest(original) != header.original_sha256 || digest(current) != header.current_sha256 {
        return Err(bad("payload digest mismatch"));
    }
    parse_legacy(original)?;
    let entries = parse_legacy(current)?;
    Ok(Snapshot {
        token: RevisionToken {
            revision: header.revision,
            payload_sha256: header.current_sha256,
        },
        entries,
        current_bytes: current.to_vec(),
        original_bytes: original.to_vec(),
    })
}

fn same_inode(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

fn private_regular(metadata: &Metadata, owner: u32) -> bool {
    metadata.is_file()
        && metadata.uid() == owner
        && metadata.mode() & 0o077 == 0
        && metadata.nlink() == 1
}

fn same_metadata(a: &Metadata, b: &Metadata) -> bool {
    same_inode(a, b)
        && a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
        && a.mode() == b.mode()
        && a.uid() == b.uid()
        && a.nlink() == b.nlink()
}

/// An independently verified exact snapshot after synchronization of the
/// actual observed file and containing directory under the repository lock.
/// This is historical evidence of a successful observation, not a held lock,
/// fresh mutation capability, or claim about an untested device power loss.
#[derive(Debug)]
pub struct ConfirmedSnapshot(Snapshot);
impl ConfirmedSnapshot {
    pub fn snapshot(&self) -> &Snapshot {
        &self.0
    }

    pub fn into_snapshot(self) -> Snapshot {
        self.0
    }
}

/// Owns a fixed repository filename in an explicitly provided existing,
/// private, canonical directory. Does not discover or create an owner profile.
pub struct Repository {
    root: PathBuf,
    root_identity: Metadata,
}

impl Repository {
    pub fn open(root: &Path) -> Result<Self, Error> {
        if !root.is_absolute() || root.canonicalize()? != root {
            return Err(Error::UnsafePath);
        }
        let root_identity = fs::symlink_metadata(root)?;
        if !root_identity.is_dir() || root_identity.permissions().mode() & 0o077 != 0 {
            return Err(Error::UnsafePath);
        }
        Ok(Self {
            root: root.to_owned(),
            root_identity,
        })
    }

    fn assert_root(&self) -> Result<(), Error> {
        let current = fs::symlink_metadata(&self.root)?;
        if !current.is_dir()
            || current.permissions().mode() & 0o077 != 0
            || !same_inode(&current, &self.root_identity)
            || self.root.canonicalize()? != self.root
        {
            return Err(Error::UnsafePath);
        }
        Ok(())
    }

    fn verify_open_file(&self, path: &Path, file: &File) -> Result<Metadata, Error> {
        let named = fs::symlink_metadata(path)?;
        let opened = file.metadata()?;
        if !private_regular(&named, self.root_identity.uid())
            || !private_regular(&opened, self.root_identity.uid())
            || !same_inode(&named, &opened)
        {
            return Err(Error::UnsafePath);
        }
        Ok(opened)
    }

    fn lock(&self) -> Result<File, Error> {
        self.assert_root()?;
        let path = self.root.join(LOCK_NAME);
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
                if !private_regular(&meta, self.root_identity.uid()) {
                    return Err(Error::UnsafePath);
                }
                // Read-only open would fail exclusive locking portability; no
                // truncation or modification of existing lock data.
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(error) => return Err(error.into()),
        };
        self.verify_open_file(&path, &file)?;
        match file.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Err(Error::Busy),
            Err(TryLockError::Error(error)) => return Err(Error::Io(error)),
        }
        self.verify_open_file(&path, &file)?;
        // Persistent lock inode is deliberately never unlinked, otherwise two
        // cooperating processes could lock different files with the same name.
        Ok(file)
    }

    fn read_locked(&self) -> Result<(Snapshot, Metadata), Error> {
        self.assert_root()?;
        let path = self.root.join(FILE_NAME);
        let named = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Error::Missing),
            Err(error) => return Err(error.into()),
        };
        if !private_regular(&named, self.root_identity.uid()) {
            return Err(Error::UnsafePath);
        }
        if named.len() > MAX_FILE_BYTES as u64 {
            return Err(Error::TooLarge);
        }
        let mut file = File::open(&path)?;
        let before = self.verify_open_file(&path, &file)?;
        if !same_inode(&named, &before) || named.len() != before.len() {
            return Err(Error::UnsafePath);
        }
        let mut bytes = Vec::with_capacity(before.len() as usize);
        Read::by_ref(&mut file)
            .take((MAX_FILE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        let after = self.verify_open_file(&path, &file)?;
        if bytes.len() as u64 != before.len()
            || before.len() != after.len()
            || before.mtime() != after.mtime()
            || before.mtime_nsec() != after.mtime_nsec()
            || before.ctime() != after.ctime()
            || before.ctime_nsec() != after.ctime_nsec()
        {
            return Err(Error::StaleRevision);
        }
        Ok((decode(&bytes)?, before))
    }

    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let _lock = self.lock()?;
        self.read_locked().map(|(snapshot, _)| snapshot)
    }

    /// Re-establish durability of the actually observed repository after a
    /// restart or uncertain rename, with no mutation/revision increment.
    /// Exact expected token, inode and complete original/current bytes must
    /// remain unchanged throughout the synchronized observation. No missing
    /// file reconstruction, no automatic retry, no authority transition.
    pub fn confirm_observed(&self, expected: &RevisionToken) -> Result<ConfirmedSnapshot, Error> {
        self.confirm_observed_with_sync(expected, File::sync_all)
    }

    fn confirm_observed_with_sync(
        &self,
        expected: &RevisionToken,
        sync_directory: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<ConfirmedSnapshot, Error> {
        let lock = self.lock()?;
        let (before, identity) = self.read_locked()?;
        if &before.token != expected {
            return Err(Error::StaleRevision);
        }
        let directory = File::open(&self.root)?;
        if !same_inode(&directory.metadata()?, &self.root_identity) {
            return Err(Error::UnsafePath);
        }
        let path = self.root.join(FILE_NAME);
        let file = File::open(&path)?;
        if !same_metadata(&identity, &self.verify_open_file(&path, &file)?) {
            return Err(Error::StaleRevision);
        }
        // Confirm even if the data file was replaced by a separately written
        // valid envelope after restart; syncing the directory alone is not
        // proof that the exact file data was synced by that writer.
        file.sync_all().map_err(|_| Error::DurabilityUncertain)?;
        sync_directory(&directory).map_err(|_| Error::DurabilityUncertain)?;
        self.assert_root()?;
        self.verify_open_file(&self.root.join(LOCK_NAME), &lock)?;
        if !same_metadata(&identity, &self.verify_open_file(&path, &file)?) {
            return Err(Error::StaleRevision);
        }
        let (after, after_identity) = self.read_locked()?;
        if &after.token != expected
            || before.current_bytes() != after.current_bytes()
            || before.original_bytes() != after.original_bytes()
            || !same_metadata(&identity, &after_identity)
        {
            return Err(Error::StaleRevision);
        }
        self.assert_root()?;
        self.verify_open_file(&self.root.join(LOCK_NAME), &lock)?;
        Ok(ConfirmedSnapshot(after))
    }

    /// One-time create from an explicitly staged legacy value. Existing native
    /// repository (even a damaged one) is never replaced by migration.
    pub fn initialize_legacy(&self, raw: &[u8]) -> Result<CommitReceipt, Error> {
        let entries = parse_legacy(raw)?;
        let lock = self.lock()?;
        match fs::symlink_metadata(self.root.join(FILE_NAME)) {
            Ok(_) => return Err(Error::AlreadyInitialized),
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
        let snapshot = Snapshot {
            token: RevisionToken {
                revision: 1,
                payload_sha256: digest(raw),
            },
            entries,
            current_bytes: raw.to_vec(),
            original_bytes: raw.to_vec(),
        };
        self.write_locked(&lock, None, &snapshot, |_| Ok(()), File::sync_all)
    }

    /// Replace the entire exact payload only against an observed revision AND
    /// digest, holding the same advisory lock across read, token check and rename.
    pub fn replace(&self, expected: &RevisionToken, raw: &[u8]) -> Result<CommitReceipt, Error> {
        self.replace_with_hook(expected, raw, |_| Ok(()), File::sync_all)
    }

    fn replace_with_hook(
        &self,
        expected: &RevisionToken,
        raw: &[u8],
        hook: impl FnOnce(&Path) -> Result<(), Error>,
        sync_directory: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<CommitReceipt, Error> {
        let entries = parse_legacy(raw)?;
        let lock = self.lock()?;
        let (previous, identity) = self.read_locked()?;
        if previous.token != *expected || expected.revision >= MAX_SAFE_INTEGER {
            return Err(Error::StaleRevision);
        }
        let snapshot = Snapshot {
            token: RevisionToken {
                revision: expected.revision + 1,
                payload_sha256: digest(raw),
            },
            entries,
            current_bytes: raw.to_vec(),
            original_bytes: previous.original_bytes,
        };
        self.write_locked(&lock, Some(&identity), &snapshot, hook, sync_directory)
    }

    /// Explicit compensation as a new checked revision; never deletes native
    /// state or rolls back a later unrelated writer.
    pub fn restore_original(&self, expected: &RevisionToken) -> Result<CommitReceipt, Error> {
        let snapshot = self.snapshot()?;
        if snapshot.token != *expected {
            return Err(Error::StaleRevision);
        }
        self.replace(expected, snapshot.original_bytes())
    }

    fn write_locked(
        &self,
        lock: &File,
        previous: Option<&Metadata>,
        snapshot: &Snapshot,
        before_rename: impl FnOnce(&Path) -> Result<(), Error>,
        sync_directory: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<CommitReceipt, Error> {
        self.assert_root()?;
        let directory = File::open(&self.root)?;
        if !same_inode(&directory.metadata()?, &self.root_identity) {
            return Err(Error::UnsafePath);
        }
        let header = serde_json::to_vec(&Header::from_snapshot(snapshot))
            .map_err(|e| Error::InvalidRepository(e.to_string()))?;
        if header.len() + 1 > MAX_HEADER_BYTES {
            return Err(Error::TooLarge);
        }
        let (mut output, mut temporary) = (0..32)
            .find_map(|_| {
                let sequence = TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
                let name = format!(".authored-library.{}.{}.tmp", std::process::id(), sequence);
                let path = self.root.join(name);
                match OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                {
                    Ok(file) => match file.metadata() {
                        Ok(identity) => Some(Ok((
                            file,
                            TempFile {
                                path,
                                identity,
                                consumed: false,
                            },
                        ))),
                        Err(error) => Some(Err(Error::Io(error))),
                    },
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => None,
                    Err(error) => Some(Err(Error::Io(error))),
                }
            })
            .ok_or(Error::Busy)??;
        self.verify_open_file(&temporary.path, &output)?;
        output.write_all(&header)?;
        output.write_all(b"\n")?;
        output.write_all(snapshot.original_bytes())?;
        output.write_all(snapshot.current_bytes())?;
        output.flush()?;
        output.sync_all()?;
        before_rename(&temporary.path)?;
        self.assert_root()?;
        self.verify_open_file(&self.root.join(LOCK_NAME), lock)?;
        let staged = self.verify_open_file(&temporary.path, &output)?;
        let length =
            header.len() + 1 + snapshot.original_bytes.len() + snapshot.current_bytes.len();
        if staged.len() != length as u64 {
            return Err(Error::StaleRevision);
        }
        let mut expected = Sha256::new();
        expected.update(&header);
        expected.update(b"\n");
        expected.update(snapshot.original_bytes());
        expected.update(snapshot.current_bytes());
        output.seek(SeekFrom::Start(0))?;
        let mut actual = Sha256::new();
        let mut chunk = [0; 16 * 1024];
        let mut remaining = length;
        while remaining != 0 {
            let count = remaining.min(chunk.len());
            output.read_exact(&mut chunk[..count])?;
            actual.update(&chunk[..count]);
            remaining -= count;
        }
        let after_read = self.verify_open_file(&temporary.path, &output)?;
        if actual.finalize() != expected.finalize()
            || staged.len() != after_read.len()
            || staged.mtime() != after_read.mtime()
            || staged.mtime_nsec() != after_read.mtime_nsec()
            || staged.ctime() != after_read.ctime()
            || staged.ctime_nsec() != after_read.ctime_nsec()
        {
            return Err(Error::StaleRevision);
        }
        let path = self.root.join(FILE_NAME);
        match (previous, fs::symlink_metadata(&path)) {
            (None, Err(error)) if error.kind() == io::ErrorKind::NotFound => (),
            (Some(old), Ok(current))
                if private_regular(&current, self.root_identity.uid())
                    && same_inode(old, &current)
                    && old.len() == current.len()
                    && old.mtime() == current.mtime()
                    && old.mtime_nsec() == current.mtime_nsec()
                    && old.ctime() == current.ctime()
                    && old.ctime_nsec() == current.ctime_nsec() => {}
            _ => return Err(Error::StaleRevision),
        }
        // No delete-first step. Old file remains intact for every prior error.
        fs::rename(&temporary.path, &path)?;
        temporary.consumed = true;
        let durability = match sync_directory(&directory) {
            Ok(()) => Durability::Synced,
            Err(_) => Durability::ReplacedButDirectorySyncFailed,
        };
        Ok(CommitReceipt {
            token: snapshot.token.clone(),
            durability,
        })
    }
}

/// Removes only our unique temporary name after precommit failure. Rename
/// consumes that name on success; a permanent lock never uses this guard.
struct TempFile {
    path: PathBuf,
    identity: Metadata,
    consumed: bool,
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.consumed
            && fs::symlink_metadata(&self.path)
                .is_ok_and(|meta| same_inode(&meta, &self.identity) && meta.is_file())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pre_rename_error_retains_exact_previous_file_and_original_migration() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"  []\n").unwrap();
        let path = root.0.join(FILE_NAME);
        let before = fs::read(&path).unwrap();
        let result = repo.replace_with_hook(
            &first.token,
            b"[]",
            |_| {
                Err(Error::Io(io::Error::other(
                    "injected immediately before rename",
                )))
            },
            File::sync_all,
        );
        assert!(matches!(result, Err(Error::Io(_))));
        assert_eq!(fs::read(path).unwrap(), before);
        assert_eq!(repo.snapshot().unwrap().original_bytes(), b"  []\n");
        assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    }
    #[test]
    fn temporary_tampering_is_refused_before_replacement() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"[]").unwrap();
        let data = root.0.join(FILE_NAME);
        let before = fs::read(&data).unwrap();
        let result = repo.replace_with_hook(
            &first.token,
            b" []",
            |path| {
                let mut file = OpenOptions::new().write(true).open(path)?;
                file.write_all(b"X")?;
                Ok(())
            },
            File::sync_all,
        );
        assert!(matches!(result, Err(Error::StaleRevision)));
        assert_eq!(fs::read(data).unwrap(), before);
        assert_eq!(repo.snapshot().unwrap().token, first.token);
    }

    #[test]
    fn post_rename_directory_sync_failure_reports_committed_new_state() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"[]").unwrap();
        let receipt = repo
            .replace_with_hook(
                &first.token,
                b" []",
                |_| Ok(()),
                |_| {
                    Err(io::Error::other(
                        "injected post-rename directory sync failure",
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            receipt.durability,
            Durability::ReplacedButDirectorySyncFailed
        );
        let actual = repo.snapshot().unwrap();
        assert_eq!(actual.token, receipt.token);
        assert_eq!(actual.token.revision, 2);
        assert_eq!(actual.current_bytes(), b" []");
        assert_eq!(actual.original_bytes(), b"[]");
        assert!(matches!(
            repo.confirm_observed(&first.token),
            Err(Error::StaleRevision)
        ));
        assert!(matches!(
            repo.confirm_observed_with_sync(&receipt.token, |_| Err(io::Error::other(
                "repeat sync refusal"
            ))),
            Err(Error::DurabilityUncertain)
        ));
        let confirmed = repo
            .confirm_observed(&receipt.token)
            .unwrap()
            .into_snapshot();
        assert_eq!(confirmed.token, actual.token);
        assert_eq!(confirmed.current_bytes(), actual.current_bytes());
        assert_eq!(confirmed.original_bytes(), actual.original_bytes());
        assert!(matches!(
            repo.replace(&first.token, b"[]"),
            Err(Error::StaleRevision)
        ));
    }

    #[test]
    fn exact_confirmation_holds_repo_lock_and_keeps_bytes_inode_and_revision() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"  []").unwrap();
        let second = repo.replace(&first.token, b"[]\n").unwrap();
        let path = root.0.join(FILE_NAME);
        let before = fs::read(&path).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let lock_inode = fs::metadata(root.0.join(LOCK_NAME)).unwrap().ino();
        let same_revision_wrong_digest = RevisionToken {
            revision: second.token.revision,
            payload_sha256: first.token.payload_sha256.clone(),
        };
        assert!(matches!(
            repo.confirm_observed_with_sync(&same_revision_wrong_digest, |_| panic!(
                "stale confirmation must not sync"
            )),
            Err(Error::StaleRevision)
        ));
        let actual = repo
            .confirm_observed_with_sync(&second.token, |dir| {
                assert!(matches!(repo.snapshot(), Err(Error::Busy)));
                assert!(matches!(
                    repo.replace(&second.token, b" []"),
                    Err(Error::Busy)
                ));
                dir.sync_all()
            })
            .unwrap()
            .into_snapshot();
        assert_eq!(actual.token, second.token);
        assert_eq!(actual.current_bytes(), b"[]\n");
        assert_eq!(actual.original_bytes(), b"  []");
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(
            fs::metadata(root.0.join(LOCK_NAME)).unwrap().ino(),
            lock_inode
        );
    }

    #[test]
    fn confirmation_refuses_same_bytes_different_inode_during_sync() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"[]").unwrap();
        let path = root.0.join(FILE_NAME);
        let before = fs::read(&path).unwrap();
        let inode = fs::metadata(&path).unwrap().ino();
        let result = repo.confirm_observed_with_sync(&first.token, |dir| {
            let alternative = root.0.join("synthetic-same-bytes");
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&alternative)?;
            file.write_all(&before)?;
            file.sync_all()?;
            fs::rename(alternative, &path)?;
            dir.sync_all()
        });
        // The uncoordinated replacement is not undone (even though its bytes
        // are identical). Refuse to attest the replaced inode as the original.
        assert!(matches!(
            result,
            Err(Error::UnsafePath | Error::StaleRevision)
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_ne!(fs::metadata(&path).unwrap().ino(), inode);
        assert_eq!(repo.snapshot().unwrap().token, first.token);
    }

    #[test]
    fn confirmation_refuses_corrupt_or_missing_data_without_reconstruction() {
        let _serial = crate::tests_support::serialize_unit_test();
        let root = crate::tests_support::TestDir::new();
        let repo = Repository::open(&root.0).unwrap();
        let first = repo.initialize_legacy(b"[]").unwrap();
        let path = root.0.join(FILE_NAME);
        fs::write(&path, b"invalid envelope").unwrap();
        assert!(matches!(
            repo.confirm_observed(&first.token),
            Err(Error::InvalidRepository(_))
        ));
        assert_eq!(fs::read(&path).unwrap(), b"invalid envelope");
        fs::remove_file(&path).unwrap();
        assert!(matches!(
            repo.confirm_observed(&first.token),
            Err(Error::Missing)
        ));
        assert!(!path.exists());
    }
}

#[cfg(test)]
mod process_tests;

#[cfg(test)]
mod tests_support {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    // Spawning child test processes in a different harness thread can briefly
    // inherit unrelated advisory lock descriptors before exec closes them.
    // Serialize the parent unit tests, not the workers within a race test.
    // Production still refuses a genuinely busy lock instead of retrying.
    static SERIAL_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());
    pub fn serialize_unit_test() -> std::sync::MutexGuard<'static, ()> {
        SERIAL_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub struct TestDir(pub PathBuf);
    impl TestDir {
        pub fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "m2m-persistence-unit-{}-{}",
                std::process::id(),
                TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed),
            ));
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
