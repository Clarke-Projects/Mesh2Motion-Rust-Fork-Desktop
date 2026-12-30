//! Pure bounded upload control; actual byte allocation/copy/loader and time
//! sampling remain the host's responsibility.
use crate::managed_glb::{ImportKind, ManagedImportFormat, MAX_IMPORT_BYTES};

pub const UPLOAD_TTL_MS: f64 = 300_000.0;
pub const MAX_SESSION_UNITS: usize = 256_000;
const MAX_SAFE_NUMBER: f64 = 9_007_199_254_740_991.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadMetadata {
    pub file_name: String,
    pub sha256: String,
    pub byte_len: usize,
    pub state_token: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadControlError {
    Conflict,
    Metadata,
    Identity,
}
pub fn valid_lower_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub fn validate_upload_metadata(
    occupied: bool,
    file_name: Option<String>,
    sha256: Option<String>,
    byte_len: Option<usize>,
    state_token: Option<String>,
    session_units: usize,
) -> Result<UploadMetadata, UploadControlError> {
    validate_upload_metadata_with_limit(
        ManagedImportFormat::Glb,
        MAX_IMPORT_BYTES,
        occupied,
        file_name,
        sha256,
        byte_len,
        state_token,
        session_units,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn validate_upload_metadata_for(
    format: ManagedImportFormat,
    kind: ImportKind,
    occupied: bool,
    file_name: Option<String>,
    sha256: Option<String>,
    byte_len: Option<usize>,
    state_token: Option<String>,
    session_units: usize,
) -> Result<UploadMetadata, UploadControlError> {
    validate_upload_metadata_with_limit(format, format.max_import_bytes(kind), occupied, file_name, sha256, byte_len, state_token, session_units)
}

#[allow(clippy::too_many_arguments)]
fn validate_upload_metadata_with_limit(
    format: ManagedImportFormat, max_bytes: usize, occupied: bool,
    file_name: Option<String>, sha256: Option<String>, byte_len: Option<usize>,
    state_token: Option<String>, session_units: usize,
) -> Result<UploadMetadata, UploadControlError> {
    if occupied {
        return Err(UploadControlError::Conflict);
    }
    let file_name = file_name
        .filter(|s| format.valid_file_name(s))
        .ok_or(UploadControlError::Metadata)?;
    let sha256 = sha256
        .filter(|s| valid_lower_digest(s))
        .ok_or(UploadControlError::Metadata)?;
    let state_token = state_token
        .filter(|s| valid_lower_digest(s))
        .ok_or(UploadControlError::Metadata)?;
    let min_bytes = match format {
        ManagedImportFormat::Glb => 20,
        ManagedImportFormat::Fbx => 27,
    };
    let byte_len = byte_len
        .filter(|n| (min_bytes..=max_bytes).contains(n))
        .ok_or(UploadControlError::Metadata)?;
    if session_units > MAX_SESSION_UNITS {
        return Err(UploadControlError::Metadata);
    }
    Ok(UploadMetadata {
        file_name,
        sha256,
        byte_len,
        state_token,
    })
}
#[derive(Debug, PartialEq, Eq)]
pub struct UploadIdentity {
    pub artifact_id: String,
    pub sequence: u64,
}
fn base36(mut n: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    if n == 0 {
        return "0".to_owned();
    }
    let mut result = Vec::new();
    while n > 0 {
        result.push(DIGITS[(n % 36) as usize]);
        n /= 36;
    }
    result.reverse();
    String::from_utf8(result).expect("ASCII base36")
}
pub fn upload_identity(
    now: f64,
    previous_sequence: f64,
) -> Result<UploadIdentity, UploadControlError> {
    if !now.is_finite()
        || now.fract() != 0.0
        || now.abs() > MAX_SAFE_NUMBER
        || !previous_sequence.is_finite()
        || previous_sequence.fract() != 0.0
        || !(0.0..MAX_SAFE_NUMBER).contains(&previous_sequence)
    {
        return Err(UploadControlError::Identity);
    }
    let next = previous_sequence as u64 + 1;
    let magnitude = base36((now as i64).unsigned_abs());
    let sign = if now < 0.0 { "-" } else { "" };
    Ok(UploadIdentity {
        artifact_id: format!("import-{sign}{magnitude}-{}", base36(next)),
        sequence: next,
    })
}
pub fn expiry_at(now: f64) -> f64 {
    now + UPLOAD_TTL_MS
}
pub fn is_expired(expires_at: f64, now: f64) -> bool {
    expires_at <= now
}
pub fn session_matches(current: &[u16], requested: &[u16]) -> bool {
    current.len() <= MAX_SESSION_UNITS && current == requested
}
pub fn artifact_matches(
    current_session: &[u16],
    requested_session: &[u16],
    current_id: &[u16],
    requested_id: &[u16],
) -> bool {
    session_matches(current_session, requested_session) && current_id == requested_id
}
pub fn upload_complete(total: usize, received: usize) -> bool {
    (20..=MAX_IMPORT_BYTES).contains(&total) && total == received
}
pub fn digest_matches(expected: &str, observed: &str) -> bool {
    valid_lower_digest(expected) && expected == observed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_id_and_time_boundaries() {
        assert_eq!(upload_identity(0.0, 0.0).unwrap().artifact_id, "import-0-1");
        assert_eq!(
            upload_identity(-0.0, 35.0).unwrap().artifact_id,
            "import-0-10"
        );
        assert_eq!(
            upload_identity(-36.0, 0.0).unwrap().artifact_id,
            "import--10-1"
        );
        assert_eq!(
            upload_identity(36.0, 36.0).unwrap().artifact_id,
            "import-10-11"
        );
        assert!(upload_identity(f64::NAN, 0.0).is_err());
        assert!(upload_identity(0.0, MAX_SAFE_NUMBER).is_err());
        assert_eq!(expiry_at(10.0), 300010.0);
        assert!(!is_expired(300010.0, 300009.0));
        assert!(is_expired(300010.0, 300010.0));
        assert!(!is_expired(f64::NAN, 300010.0));
    }
    #[test]
    fn exact_owner_identity_and_digest() {
        let session = [0xd800, 0, 0xdb80, 0xdc00];
        assert!(artifact_matches(&session, &session, &[65], &[65]));
        assert!(!artifact_matches(
            &session,
            &[0xfffd, 0, 0xdb80, 0xdc00],
            &[65],
            &[65]
        ));
        assert!(!artifact_matches(&session, &session, &[65], &[66]));
        assert!(digest_matches(&"a".repeat(64), &"a".repeat(64)));
        assert!(!digest_matches(&"A".repeat(64), &"A".repeat(64)));
        assert!(!upload_complete(20, 19));
        assert!(upload_complete(20, 20));
        assert!(!upload_complete(MAX_IMPORT_BYTES + 1, MAX_IMPORT_BYTES + 1));
    }
    #[test]
    fn bounded_metadata_conflict_precedes_admission() {
        let args = || {
            (
                Some("X.GLB".to_owned()),
                Some("a".repeat(64)),
                Some(20),
                Some("b".repeat(64)),
            )
        };
        let (f, s, n, t) = args();
        assert_eq!(
            validate_upload_metadata(false, f, s, n, t, 4)
                .unwrap()
                .file_name,
            "X.GLB"
        );
        assert_eq!(
            validate_upload_metadata(true, None, None, None, None, usize::MAX),
            Err(UploadControlError::Conflict)
        );
        let (f, s, n, t) = args();
        assert_eq!(
            validate_upload_metadata(false, f, s, n, t, MAX_SESSION_UNITS + 1),
            Err(UploadControlError::Metadata)
        );
        let (f, s, _, t) = args();
        assert_eq!(
            validate_upload_metadata(false, f, s, Some(19), t, 4),
            Err(UploadControlError::Metadata)
        );
    }
}
