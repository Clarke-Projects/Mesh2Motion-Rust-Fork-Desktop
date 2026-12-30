//! Durable pending edit artifact under the actual lifetime authority lease.
//! Native repository and authority marker retain their formats. Any pending
//! file or orphan staging artifact blocks ordinary authority classification,
//! marker transitions and ordinary native bind. No automatic replay.
use crate::{
    authority::JournalToken,
    authority_marker::{AuthorityLease, MarkerError},
    digest, is_hex_digest, private_regular, same_inode, same_metadata, Error, RevisionToken,
    Snapshot, MAX_LIBRARY_BYTES, MAX_SAFE_INTEGER,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

const NAME: &str = "authored-library-pending-edit.v1";
const PREFIX: &str = ".authored-library-pending-edit.";
const MAX_HEADER: usize = 4096;
const MAX_FILE: usize = MAX_HEADER + 1 + 2 * MAX_LIBRARY_BYTES;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn is_edit_artifact(name: &str) -> bool {
    name == NAME || (name.starts_with(PREFIX) && name.ends_with(".tmp"))
}
pub(crate) fn artifacts_present(lease: &AuthorityLease<'_>) -> Result<bool, MarkerError> {
    lease.check()?;
    for item in fs::read_dir(&lease.guard().root)? {
        if is_edit_artifact(&item?.file_name().to_string_lossy()) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Header {
    pub version: u8,
    pub original_lease: String,
    pub marker: JournalToken,
    pub before: RevisionToken,
    pub after: RevisionToken,
    pub record_id: String,
    pub document_digest: String,
    pub before_len: usize,
    pub after_len: usize,
    pub compensation: Option<RevisionToken>,
}

#[derive(Clone, Debug)]
pub(crate) struct Edit {
    pub header: Header,
    pub before_raw: Vec<u8>,
    pub after_raw: Vec<u8>,
}
impl Edit {
    pub(crate) fn token(&self) -> Result<String, MarkerError> {
        Ok(digest(&self.encode()?))
    }
    fn validate(&self) -> Result<(), MarkerError> {
        let h = &self.header;
        let valid_token = |t: &RevisionToken| {
            (1..=MAX_SAFE_INTEGER).contains(&t.revision) && is_hex_digest(&t.payload_sha256)
        };
        if h.version != 1
            || h.original_lease.len() != 32
            || !h
                .original_lease
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            || !(1..=MAX_SAFE_INTEGER).contains(&h.marker.generation)
            || !is_hex_digest(&h.marker.encoded_sha256)
            || !valid_token(&h.before)
            || !valid_token(&h.after)
            || h.before.revision.checked_add(1) != Some(h.after.revision)
            || !is_hex_digest(&h.document_digest)
            || h.before_len != self.before_raw.len()
            || h.after_len != self.after_raw.len()
            || h.before_len > MAX_LIBRARY_BYTES
            || h.after_len > MAX_LIBRARY_BYTES
            || digest(&self.before_raw) != h.before.payload_sha256
            || digest(&self.after_raw) != h.after.payload_sha256
            || h.compensation.as_ref().is_some_and(|c| {
                !valid_token(c)
                    || h.after.revision.checked_add(1) != Some(c.revision)
                    || c.payload_sha256 != h.before.payload_sha256
            })
        {
            return Err(MarkerError::InvalidMarker);
        }
        // Recompute typed original delete; arbitrary candidate raw content is
        // never accepted merely because its header digest is consistent.
        let after = crate::native_transaction::delete_exact_record_bytes(
            &self.before_raw,
            &h.record_id,
            &h.document_digest,
        )
        .map_err(|_| MarkerError::InvalidMarker)?;
        if after != self.after_raw {
            return Err(MarkerError::InvalidMarker);
        }
        Ok(())
    }
    fn encode(&self) -> Result<Vec<u8>, MarkerError> {
        self.validate()?;
        let mut bytes = serde_json::to_vec(&self.header).map_err(|_| MarkerError::InvalidMarker)?;
        if bytes.len() > MAX_HEADER {
            return Err(MarkerError::InvalidMarker);
        }
        bytes.push(b'\n');
        bytes.extend(&self.before_raw);
        bytes.extend(&self.after_raw);
        Ok(bytes)
    }
    fn decode(bytes: &[u8]) -> Result<Self, MarkerError> {
        if bytes.len() > MAX_FILE {
            return Err(MarkerError::InvalidMarker);
        }
        let split = bytes
            .iter()
            .position(|b| *b == b'\n')
            .ok_or(MarkerError::InvalidMarker)?;
        if split > MAX_HEADER {
            return Err(MarkerError::InvalidMarker);
        }
        let header: Header =
            serde_json::from_slice(&bytes[..split]).map_err(|_| MarkerError::InvalidMarker)?;
        let raw = &bytes[split + 1..];
        if header.before_len.checked_add(header.after_len) != Some(raw.len()) {
            return Err(MarkerError::InvalidMarker);
        }
        let result = Self {
            before_raw: raw[..header.before_len].to_vec(),
            after_raw: raw[header.before_len..].to_vec(),
            header,
        };
        if result.encode()? != bytes {
            return Err(MarkerError::InvalidMarker);
        }
        Ok(result)
    }
}

struct Observed {
    edit: Edit,
    bytes: Vec<u8>,
    identity: Metadata,
}
fn check_no_orphans(lease: &AuthorityLease<'_>) -> Result<(), MarkerError> {
    lease.check()?;
    for item in fs::read_dir(&lease.guard().root)? {
        let name = item?.file_name();
        let name = name.to_string_lossy();
        if name != NAME && is_edit_artifact(&name) {
            return Err(MarkerError::PendingNativeEdit);
        }
    }
    Ok(())
}
fn read(lease: &AuthorityLease<'_>) -> Result<Option<Observed>, MarkerError> {
    check_no_orphans(lease)?;
    let repo = lease.guard();
    let path = repo.root.join(NAME);
    let named = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !private_regular(&named, repo.root_identity.uid())
        || named.permissions().mode() & 0o777 != 0o600
        || named.len() > MAX_FILE as u64
    {
        return Err(MarkerError::InvalidMarker);
    }
    let mut file = File::open(&path)?;
    let before = repo.verify_open_file(&path, &file)?;
    if !same_metadata(&named, &before) {
        return Err(MarkerError::StaleMarker);
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    (&mut file)
        .take((MAX_FILE + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 != before.len()
        || !same_metadata(&before, &repo.verify_open_file(&path, &file)?)
    {
        return Err(MarkerError::StaleMarker);
    }
    let edit = Edit::decode(&bytes)?;
    lease.check()?;
    Ok(Some(Observed {
        edit,
        bytes,
        identity: before,
    }))
}

/// Reconfirm exact file, inode, bytes and directory durability under the new
/// owner's lifetime lease. A changed artifact never becomes a retry permit.
pub(crate) fn confirm(lease: &AuthorityLease<'_>) -> Result<Option<Edit>, MarkerError> {
    let Some(prior) = read(lease)? else {
        return Ok(None);
    };
    let repo = lease.guard();
    let path = repo.root.join(NAME);
    let file = File::open(&path)?;
    let dir = File::open(&repo.root)?;
    if !same_metadata(&prior.identity, &repo.verify_open_file(&path, &file)?)
        || !same_inode(&dir.metadata()?, &repo.root_identity)
    {
        return Err(MarkerError::StaleMarker);
    }
    file.sync_all()
        .map_err(|_| MarkerError::DurabilityUncertain)?;
    dir.sync_all()
        .map_err(|_| MarkerError::DurabilityUncertain)?;
    let after = read(lease)?.ok_or(MarkerError::Missing)?;
    if !same_metadata(&prior.identity, &after.identity) || prior.bytes != after.bytes {
        return Err(MarkerError::StaleMarker);
    }
    Ok(Some(after.edit))
}

/// Atomic create or exact-token replacement (compensation intent only). All
/// previous bytes survive pre-rename errors. After rename sync uncertainty
/// leaves the artifact present and caller must re-observe, never mutate native.
pub(crate) fn persist(
    lease: &AuthorityLease<'_>,
    expected: Option<&str>,
    edit: &Edit,
) -> Result<String, MarkerError> {
    persist_with_sync(lease, expected, edit, File::sync_all)
}
#[cfg(test)]
pub(crate) fn inject_post_rename_sync_failure(
    lease: &AuthorityLease<'_>,
    edit: &Edit,
) -> Result<String, MarkerError> {
    persist_with_sync(lease, None, edit, |_| {
        Err(io::Error::other(
            "injected journal post-rename sync failure",
        ))
    })
}

fn persist_with_sync(
    lease: &AuthorityLease<'_>,
    expected: Option<&str>,
    edit: &Edit,
    sync: impl FnOnce(&File) -> io::Result<()>,
) -> Result<String, MarkerError> {
    let prior = read(lease)?;
    match (&prior, expected) {
        (None, None) => {}
        (Some(actual), Some(sha)) if digest(&actual.bytes) == sha => {}
        _ => return Err(MarkerError::StaleMarker),
    }
    if edit.header.original_lease != lease.lease_id() {
        return Err(MarkerError::StaleMarker);
    }
    match &prior {
        None if edit.header.compensation.is_none() => {}
        Some(old)
            if old.edit.header.compensation.is_none() && edit.header.compensation.is_some() =>
        {
            let mut initial = edit.header.clone();
            initial.compensation = None;
            if initial != old.edit.header
                || edit.before_raw != old.edit.before_raw
                || edit.after_raw != old.edit.after_raw
            {
                return Err(MarkerError::InvalidMarker);
            }
        }
        _ => return Err(MarkerError::InvalidMarker),
    }
    let repo = lease.guard();
    let dir = File::open(&repo.root)?;
    if !same_inode(&dir.metadata()?, &repo.root_identity) {
        return Err(Error::UnsafePath.into());
    }
    let bytes = edit.encode()?;
    let token = digest(&bytes);
    let tmp = repo.root.join(format!(
        "{PREFIX}{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .read(true)
        .mode(0o600)
        .open(&tmp)?;
    let mut cleanup = crate::TempFile {
        path: tmp.clone(),
        identity: file.metadata()?,
        consumed: false,
    };
    file.write_all(&bytes)?;
    file.sync_all()?;
    let meta = repo.verify_open_file(&tmp, &file)?;
    let actual = fs::read(&tmp)?;
    if bytes != actual || !same_metadata(&meta, &repo.verify_open_file(&tmp, &file)?) {
        return Err(MarkerError::StaleMarker);
    }
    lease.check()?;
    let path = repo.root.join(NAME);
    match (&prior, fs::symlink_metadata(&path)) {
        (None, Err(e)) if e.kind() == io::ErrorKind::NotFound => {}
        (Some(old), Ok(now)) if same_metadata(&old.identity, &now) => {}
        _ => return Err(MarkerError::StaleMarker),
    }
    fs::rename(&tmp, &path)?;
    cleanup.consumed = true;
    sync(&dir).map_err(|_| MarkerError::DurabilityUncertain)?;
    let confirmed = confirm(lease)?.ok_or(MarkerError::Missing)?;
    if confirmed.token()? != token {
        return Err(MarkerError::StaleMarker);
    }
    Ok(token)
}

/// Clearing is allowed only after adapter has independently reprojected the
/// exact observed repository state. Removing an uncertain artifact is never a
/// native payload mutation. If directory sync fails, the lease must not admit
/// new work until explicit reconciliation/reopen proves the actual state.
pub(crate) fn clear(
    lease: &AuthorityLease<'_>,
    expected: &str,
    native: &Snapshot,
) -> Result<(), MarkerError> {
    let prior = read(lease)?.ok_or(MarkerError::Missing)?;
    if digest(&prior.bytes) != expected {
        return Err(MarkerError::StaleMarker);
    }
    let repo = lease.guard();
    // Recheck actual repository under its own short CAS lock and retain the
    // lock through journal unlink+directory sync. A cooperating out-of-band
    // repository writer cannot advance between the final check and clear.
    let lock = repo.lock()?;
    let (observed, _) = repo.read_locked()?;
    if observed.token != native.token
        || observed.current_bytes() != native.current_bytes()
        || observed.original_bytes() != native.original_bytes()
    {
        return Err(Error::StaleRevision.into());
    }
    let dir = File::open(&repo.root)?;
    let path = repo.root.join(NAME);
    if !same_inode(&dir.metadata()?, &repo.root_identity) {
        return Err(Error::UnsafePath.into());
    }
    lease.check()?;
    if !same_metadata(&prior.identity, &fs::symlink_metadata(&path)?) {
        return Err(MarkerError::StaleMarker);
    }
    fs::remove_file(path)?;
    dir.sync_all()
        .map_err(|_| MarkerError::DurabilityUncertain)?;
    repo.verify_open_file(&repo.root.join(crate::LOCK_NAME), &lock)?;
    let (after, _) = repo.read_locked()?;
    if after.token != native.token
        || after.current_bytes() != native.current_bytes()
        || after.original_bytes() != native.original_bytes()
    {
        return Err(Error::StaleRevision.into());
    }
    if artifacts_present(lease)? {
        return Err(MarkerError::PendingNativeEdit);
    }
    Ok(())
}
