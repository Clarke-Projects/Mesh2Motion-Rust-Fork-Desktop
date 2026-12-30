//! Pure ZIP-import resource boundary — M2M-035 ledger row 181
//! (`lib/processes/load-model/ZipResourceGuard.ts`).
//!
//! Frozen oracle: `coordination/reports/M2M-035-BATCH1/FROZEN_ORACLE_BATCH1_20261227.json`
//! (`zip_guard` section) — captured from the ACTUAL TS class with `URL.createObjectURL`
//! spied to observe blob mime/size/identity: 27 resolution decisions, memoization,
//! inline-data acceptance, sticky first failure, dispose semantics, error truncation.
//!
//! PURE CORE (this module): alias construction, document-relative resolution with
//! `..`/`.`/percent-decoding rules, scheme/root/control refusals, data-URI inline
//! acceptance (mime allowlist + base64 + size limits), the mime table, memoization,
//! sticky `failure`, dispose bookkeeping, and the pure ZIP entry-path rules.
//!
//! ADAPTER-SIDE (documented, not ported): `Blob` construction, `URL.createObjectURL` /
//! `revokeObjectURL` (browser APIs) and JSZip iteration. The split:
//! - `resolve` returns `CreateBlob { key, mime }` → the adapter reads `files[key]`,
//!   builds the Blob, calls `createObjectURL`, then `register_owned_url(url)`.
//! - `resolve` returns `Cached { key, mime }` → the adapter returns the SAME owned URL
//!   from its key→url map (TS memoization returned the identical owned URL — oracle).
//! - `dispose` returns the owned URLs to revoke (TS revoked inside dispose).
//!
//! Frozen SEMANTICS (oracle-backed):
//! - Resolution is DOCUMENT-RELATIVE ONLY: `exactPath` starts at the document's
//!   directory, so a full-path URL (`models/textures/x.png` for document
//!   `models/model.gltf`) double-prefixes to `models/models/textures/x.png`, misses
//!   the exact lookup and falls through to basename-alias resolution (the oracle's
//!   first sticky failure is exactly this path going ambiguous).
//! - Ambiguity: >1 distinct archive paths for the basename aliases →
//!   `is ambiguous in archive`; 0 → `is missing from archive`.
//! - Error messages truncate the resource at 256 UTF-16 code units (JS `slice(0, 256)`;
//!   Rust truncates at a char boundary — a split surrogate pair would differ, paths
//!   are ASCII in practice).
//! - `has_ascii_control` covers U+0000..U+001F ONLY — DEL (0x7F) is NOT refused.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// TS `MAX_INLINE_DECODED_BYTES`.
pub const MAX_INLINE_DECODED_BYTES: usize = 16 * 1024 * 1024;
/// `Math.ceil(MAX / 3) * 4` — the base64 payload ceiling.
const INLINE_DATA_MAX_B64_LEN: usize = MAX_INLINE_DECODED_BYTES.div_ceil(3) * 4;
/// `Math.ceil(MAX / 3) * 4 + 128` — the whole data-URL length ceiling.
pub const INLINE_URL_MAX_LENGTH: usize = INLINE_DATA_MAX_B64_LEN + 128;

/// TS `ZipResourceError`: `name = 'ZipResourceError'`,
/// `message = "ZIP resource <reason>: <resource.slice(0, 256)>"`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipResourceError {
    pub resource: String,
    pub reason: &'static str,
}

impl ZipResourceError {
    /// The TS `error.name` value.
    pub const NAME: &'static str = "ZipResourceError";
}

impl fmt::Display for ZipResourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ZIP resource {}: {}",
            self.reason,
            truncate_utf16_units(&self.resource, 256)
        )
    }
}

impl std::error::Error for ZipResourceError {}

/// JS `slice(0, max_units)` over UTF-16 code units, at a char boundary (see module docs).
fn truncate_utf16_units(value: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (index, ch) in value.char_indices() {
        let width = ch.len_utf16();
        if units + width > max_units {
            return &value[..index];
        }
        units += width;
    }
    value
}

/// TS `hasAsciiControl`: U+0000..U+001F only (DEL 0x7F is NOT included — oracle).
pub fn has_ascii_control(value: &str) -> bool {
    value.chars().any(|ch| (ch as u32) <= 0x1f)
}

/// TS `decodeURIComponent` semantics: `%XX` → byte, UTF-8 decode, `None` on malformed
/// percent escapes or invalid UTF-8 (TS throws `URIError`).
fn decode_uri_component(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = (bytes[i + 1] as char).to_digit(16)?;
            let lo = (bytes[i + 2] as char).to_digit(16)?;
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// TS `/^[A-Za-z][A-Za-z0-9+.-]*:/` — any URI scheme (this also catches `C:\...`).
fn has_uri_scheme(url: &str) -> bool {
    let mut chars = url.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for ch in chars {
        if ch == ':' {
            return true;
        }
        if !(ch.is_ascii_alphanumeric() || ch == '+' || ch == '.' || ch == '-') {
            return false;
        }
    }
    false
}

/// TS mime table by trailing extension (case-insensitive).
fn mime_for_name(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gltf") {
        "application/json"
    } else if lower.ends_with(".dae") {
        "model/vnd.collada+xml"
    } else {
        "application/octet-stream"
    }
}

/// One resolved archive member: the archive key and the blob mime for the adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub key: String,
    pub mime: &'static str,
}

/// The pure resolution decision (see module docs for the adapter split).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveOutcome {
    /// An owned or previously accepted inline URL — pass through unchanged.
    Passthrough(String),
    /// A validated inline data URI — the adapter passes it through as-is.
    InlineAccepted(String),
    /// First resolution of a key: the adapter creates the Blob + object URL and
    /// registers it via [`ZipResourceGuard::register_owned_url`].
    CreateBlob(Resolution),
    /// A previously resolved key: the adapter returns the SAME owned URL from its
    /// key→url map (TS memoization identity — oracle).
    Cached(Resolution),
}

/// Immutable metadata-only index used by the live browser resource adapter.
/// Actual archive bytes and blob URLs remain owned by the browser.
#[derive(Clone, Debug)]
pub struct ZipResourceIndex {
    paths: BTreeSet<String>,
    document_path: String,
    aliases: BTreeMap<String, BTreeSet<String>>,
}

impl ZipResourceIndex {
    pub fn new(paths: BTreeSet<String>, document_path: &str) -> Self {
        let mut aliases: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for path in &paths {
            let basename = path.rsplit('/').next().unwrap_or(path.as_str());
            let decoded = decode_uri_component(basename).unwrap_or_else(|| basename.to_string());
            for alias in [
                basename.to_string(),
                basename.to_lowercase(),
                decoded.clone(),
                decoded.to_lowercase(),
            ] {
                aliases.entry(alias).or_default().insert(path.clone());
            }
        }
        Self {
            paths,
            document_path: document_path.to_string(),
            aliases,
        }
    }
    pub fn resolve_path(&self, url: &str) -> Result<Resolution, &'static str> {
        if has_uri_scheme(url)
            || url.starts_with('/')
            || url.starts_with('\\')
            || url.contains('\\')
            || has_ascii_control(url)
        {
            return Err("must be contained in the archive");
        }

        let clean = url.split(['?', '#']).next().unwrap_or(url);
        let parts: Vec<&str> = clean.split('/').collect();
        let doc_parts: Vec<&str> = self.document_path.split('/').collect();
        let mut exact_path: Vec<String> = doc_parts[..doc_parts.len().saturating_sub(1)]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let mut decoded_parts: Vec<String> = Vec::with_capacity(parts.len());
        for part in &parts {
            let decoded = match decode_uri_component(part) {
                Some(decoded) => decoded,
                None => return Err("has malformed URI encoding"),
            };
            if decoded.contains('\\')
                || decoded.contains('/')
                || has_ascii_control(&decoded)
                || decoded.contains(':')
            {
                return Err("has invalid URI filename");
            }
            if decoded == ".." {
                if exact_path.is_empty() {
                    return Err("escapes the archive root");
                }
                exact_path.pop();
            } else if decoded != "." && !decoded.is_empty() {
                exact_path.push(decoded.clone());
            }
            decoded_parts.push(decoded);
        }
        let name = parts[parts.len() - 1];
        let decoded = decoded_parts.last().cloned().unwrap_or_default();

        let exact = exact_path.join("/");
        let key = if self.paths.contains(&exact) {
            Some(exact)
        } else {
            // Only an unambiguous legacy basename alias may stand in; never silently
            // overwrite (TS comment).
            let mut candidates: BTreeSet<String> = BTreeSet::new();
            for alias in [
                name.to_string(),
                name.to_lowercase(),
                decoded.clone(),
                decoded.to_lowercase(),
            ] {
                if let Some(paths) = self.aliases.get(&alias) {
                    candidates.extend(paths.iter().cloned());
                }
            }
            if candidates.len() > 1 {
                return Err("is ambiguous in archive");
            }
            candidates.into_iter().next()
        };
        let key = match key {
            Some(key) => key,
            None => return Err("is missing from archive"),
        };
        Ok(Resolution {
            key,
            mime: mime_for_name(name),
        })
    }
}

/// Safe ASCII prefix test on arbitrary UTF-8 inputs. Never slice a string at
/// a guessed byte boundary before the prefix has been established.
pub fn is_inline_data(url: &str) -> bool {
    url.as_bytes()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"data:"))
}

/// Pure mirror of the TS `ZipResourceGuard` resolution core.
#[derive(Clone, Debug)]
pub struct ZipResourceGuard {
    files: BTreeMap<String, Vec<u8>>,
    index: ZipResourceIndex,
    resolved: BTreeMap<String, Resolution>,
    inline_urls: BTreeSet<String>,
    owned_urls: BTreeSet<String>,
    failure: Option<ZipResourceError>,
    disposed: bool,
}
impl ZipResourceGuard {
    pub fn new(files: BTreeMap<String, Vec<u8>>, document_path: &str) -> Self {
        let index = ZipResourceIndex::new(files.keys().cloned().collect(), document_path);
        Self {
            files,
            index,
            resolved: BTreeMap::new(),
            inline_urls: BTreeSet::new(),
            owned_urls: BTreeSet::new(),
            failure: None,
            disposed: false,
        }
    }

    fn fail(&mut self, resource: &str, reason: &'static str) -> ZipResourceError {
        let error = ZipResourceError {
            resource: resource.to_string(),
            reason,
        };
        self.failure.get_or_insert_with(|| error.clone());
        error
    }

    /// The sticky FIRST failure (TS `getError`).
    pub fn get_error(&self) -> Option<&ZipResourceError> {
        self.failure.as_ref()
    }

    /// TS `ownBlob` entry check: refused with resource `blob` once the guard is closed.
    /// The adapter calls this BEFORE `URL.createObjectURL`.
    pub fn begin_own(&mut self) -> Result<(), ZipResourceError> {
        if self.disposed {
            Err(self.fail("blob", "guard is closed"))
        } else {
            Ok(())
        }
    }

    /// The adapter registers a created object URL (TS `ownBlob` added it to ownedUrls).
    pub fn register_owned_url(&mut self, url: &str) {
        self.owned_urls.insert(url.to_string());
    }

    /// TS `resolve` (pure core). See module docs for the Blob/URL adapter split.
    pub fn resolve(&mut self, url: &str) -> Result<ResolveOutcome, ZipResourceError> {
        if self.disposed {
            return Err(self.fail(url, "guard is closed"));
        }
        if self.owned_urls.contains(url) || self.inline_urls.contains(url) {
            return Ok(ResolveOutcome::Passthrough(url.to_string()));
        }
        // /^data:/i — case-insensitive scheme prefix.
        if is_inline_data(url) {
            return self.resolve_inline_data(url);
        }
        let resolution = self
            .index
            .resolve_path(url)
            .map_err(|reason| self.fail(url, reason))?;
        let key = resolution.key.clone();
        if let Some(resolution) = self.resolved.get(&key) {
            return Ok(ResolveOutcome::Cached(resolution.clone()));
        }
        self.resolved.insert(key, resolution.clone());
        Ok(ResolveOutcome::CreateBlob(resolution))
    }

    fn resolve_inline_data(&mut self, url: &str) -> Result<ResolveOutcome, ZipResourceError> {
        validate_inline_data(url).map_err(|reason| self.fail(url, reason))?;
        self.inline_urls.insert(url.to_string());
        Ok(ResolveOutcome::InlineAccepted(url.to_string()))
    }

    /// TS `dispose`: refuses further use and returns the owned URLs for the adapter
    /// to revoke (TS revoked them inside dispose). The sticky failure survives.
    pub fn dispose(&mut self) -> Vec<String> {
        self.disposed = true;
        let owned: Vec<String> = self.owned_urls.iter().cloned().collect();
        self.owned_urls.clear();
        self.inline_urls.clear();
        self.resolved.clear();
        owned
    }

    /// Archive bytes for a resolved key (the adapter reads these to build the Blob).
    pub fn file_bytes(&self, key: &str) -> Option<&[u8]> {
        self.files.get(key).map(Vec::as_slice)
    }
}

/// Validate an inline URL without storing or copying the payload. Live host only
/// passes through on this receipt and owns the accepted URL identity.
pub fn validate_inline_data(url: &str) -> Result<(), &'static str> {
    if !is_inline_data(url) {
        return Err("has unsupported inline data");
    }
    if url.encode_utf16().count() > INLINE_URL_MAX_LENGTH {
        return Err("has oversized inline data");
    }
    let rest = &url[5..];
    let parsed = rest.find(';').map(|semi| {
        let (mime_part, after_semi) = (&rest[..semi], &rest[semi + 1..]);
        let payload = if after_semi
            .as_bytes()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"base64,"))
        {
            Some(&after_semi[7..])
        } else {
            None
        };
        (mime_part, payload)
    });
    let Some((mime_part, Some(payload))) = parsed else {
        return Err("has unsupported inline data");
    };
    let allowed = matches!(
        mime_part.to_ascii_lowercase().as_str(),
        "application/octet-stream"
            | "application/gltf-buffer"
            | "image/png"
            | "image/jpeg"
            | "image/webp"
            | "image/avif"
    );
    if !allowed {
        return Err("has unsupported inline data");
    }
    // Payload charset [A-Za-z0-9+/]* then ={0,2} (full match).
    let pad_start = payload.find('=').unwrap_or(payload.len());
    let body = &payload[..pad_start];
    let padding = &payload[pad_start..];
    let charset_ok = body
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '+' || ch == '/');
    let padding_ok = padding.is_empty() || padding == "=" || padding == "==";
    if !charset_ok || !padding_ok {
        return Err("has unsupported inline data");
    }
    if !payload.len().is_multiple_of(4) || payload.len() > INLINE_DATA_MAX_B64_LEN {
        return Err("has invalid or oversized inline data");
    }
    let pad_count = if padding.ends_with("==") {
        2
    } else if padding.ends_with('=') {
        1
    } else {
        0
    };
    if payload.len() / 4 * 3 - pad_count > MAX_INLINE_DECODED_BYTES {
        return Err("has oversized inline data");
    }
    Ok(())
}

/// TS `/^[A-Za-z]:/` — a Windows drive-letter prefix.
fn has_windows_drive(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic()) && chars.next() == Some(':')
}

/// Pure rules of TS `buildZipResourceMap`'s per-entry validation (the JSZip iteration
/// itself is adapter-side; the extension regex filter is the adapter's concern).
pub fn validate_zip_entry_path(
    name: &str,
    unsafe_original_name: Option<&str>,
    unix_permissions: Option<u32>,
) -> Result<(), ZipResourceError> {
    if let Some(original) = unsafe_original_name {
        if original != name {
            return Err(ZipResourceError {
                resource: original.to_string(),
                reason: "has unsafe archive entry path",
            });
        }
    }
    if name.starts_with('/')
        || has_windows_drive(name)
        || name.contains('\\')
        || has_ascii_control(name)
    {
        return Err(ZipResourceError {
            resource: name.to_string(),
            reason: "has unsafe archive entry path",
        });
    }
    if let Some(permissions) = unix_permissions {
        if (permissions & 0o170000) == 0o120000 {
            return Err(ZipResourceError {
                resource: name.to_string(),
                reason: "is an unsupported archive symlink",
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unicode_prefix_boundaries_without_panicking() {
        let index = ZipResourceIndex::new(BTreeSet::new(), "models/model.gltf");
        assert!(!is_inline_data("abcdé"));
        assert!(index.resolve_path("abcdé").is_err());
        assert_eq!(
            validate_inline_data("data:image/png;abcdefé,AAAA"),
            Err("has unsupported inline data")
        );
        assert_eq!(
            validate_inline_data("data:image/png;base64,AAAé"),
            Err("has unsupported inline data")
        );
        assert_eq!(validate_inline_data("DATA:image/png;BASE64,AA=="), Ok(()));
    }

    fn files() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            ("models/model.gltf".to_string(), vec![11u8; 11]),
            ("models/textures/diffuse.png".to_string(), vec![7u8; 7]),
            ("models/textures/diffuse.webp".to_string(), vec![5u8; 5]),
            (
                "models/textures/legacy/diffuse.png".to_string(),
                vec![23u8; 23],
            ),
            ("models/textures/hero.JPEG".to_string(), vec![9u8; 9]),
            ("models/textures/anim.gltf".to_string(), vec![3u8; 3]),
            ("models/mesh.dae".to_string(), vec![13u8; 13]),
            ("nested/only.bin".to_string(), vec![17u8; 17]),
        ])
    }

    fn guard() -> ZipResourceGuard {
        ZipResourceGuard::new(files(), "models/model.gltf")
    }

    /// Oracle: message format + 256-unit truncation (300 x's → 256).
    #[test]
    fn error_display_and_truncation_match_oracle() {
        let error = ZipResourceError {
            resource: "x".repeat(300),
            reason: "is missing from archive",
        };
        let message = error.to_string();
        assert!(message.starts_with("ZIP resource is missing from archive: xxx"));
        assert_eq!(
            message.len(),
            "ZIP resource is missing from archive: ".len() + 256
        );
        assert_eq!(ZipResourceError::NAME, "ZipResourceError");
    }

    /// Oracle: control chars U+0000..U+001F refused; DEL (0x7F) NOT refused.
    #[test]
    fn ascii_control_boundary() {
        assert!(has_ascii_control("a\u{1f}b"));
        assert!(!has_ascii_control("a\u{20}b"));
        assert!(
            !has_ascii_control("a\u{7f}b"),
            "DEL is not a control refusal in the TS guard"
        );
        assert!(has_ascii_control("\u{0}"));
    }

    #[test]
    fn percent_decoding_semantics() {
        assert_eq!(decode_uri_component("%2e%2e").as_deref(), Some(".."));
        assert_eq!(
            decode_uri_component("diffuse.png").as_deref(),
            Some("diffuse.png")
        );
        assert_eq!(decode_uri_component("%C3%A9").as_deref(), Some("é"));
        assert_eq!(decode_uri_component("%zz"), None);
        assert_eq!(decode_uri_component("%2"), None);
    }

    /// Oracle: document-relative exact hits carry the mime table (png/jpeg-uppercase/
    /// gltf→json/dae/bin→octet).
    #[test]
    fn document_relative_resolution_and_mime_table() {
        let mut guard = guard();
        for (url, key, mime) in [
            (
                "textures/diffuse.png",
                "models/textures/diffuse.png",
                "image/png",
            ),
            (
                "textures/hero.JPEG",
                "models/textures/hero.JPEG",
                "image/jpeg",
            ),
            (
                "textures/anim.gltf",
                "models/textures/anim.gltf",
                "application/json",
            ),
            ("mesh.dae", "models/mesh.dae", "model/vnd.collada+xml"),
            (
                "nested/only.bin",
                "nested/only.bin",
                "application/octet-stream",
            ),
            (
                "textures/diffuse.webp",
                "models/textures/diffuse.webp",
                "image/webp",
            ),
        ] {
            match guard.resolve(url).expect("resolves") {
                ResolveOutcome::CreateBlob(resolution) => {
                    assert_eq!(resolution.key, key, "{url}");
                    assert_eq!(resolution.mime, mime, "{url}");
                }
                other => panic!("{url} expected CreateBlob, got {other:?}"),
            }
        }
    }

    /// Oracle: full-path URLs double-prefix (document-relative-only semantics) and
    /// fall through to basename aliases — ambiguous with a duplicate basename.
    #[test]
    fn full_path_falls_through_to_aliases() {
        let mut guard = guard();
        let error = guard
            .resolve("models/textures/diffuse.png")
            .expect_err("ambiguous via alias");
        assert_eq!(
            error.to_string(),
            "ZIP resource is ambiguous in archive: models/textures/diffuse.png"
        );
        // Single-candidate legacy alias resolves.
        match guard.resolve("only.bin").expect("alias resolves") {
            ResolveOutcome::CreateBlob(resolution) => assert_eq!(resolution.key, "nested/only.bin"),
            other => panic!("{other:?}"),
        }
        // Partial-path mismatch → alias → ambiguous.
        let error = guard.resolve("legacy/diffuse.png").expect_err("ambiguous");
        assert_eq!(
            error.to_string(),
            "ZIP resource is ambiguous in archive: legacy/diffuse.png"
        );
    }

    /// Oracle: ambiguity / missing / traversal / root-escape / malformed encoding.
    #[test]
    fn refusal_messages_match_oracle() {
        let mut guard = guard();
        let cases = [
            (
                "diffuse.png",
                "ZIP resource is ambiguous in archive: diffuse.png",
            ),
            (
                "../secret.txt",
                "ZIP resource is missing from archive: ../secret.txt",
            ),
            ("../../x", "ZIP resource escapes the archive root: ../../x"),
            ("%zz", "ZIP resource has malformed URI encoding: %zz"),
            (
                "models/\u{1}x/diffuse.png",
                "ZIP resource must be contained in the archive: models/\u{1}x/diffuse.png",
            ),
            (
                "http://evil/x.png",
                "ZIP resource must be contained in the archive: http://evil/x.png",
            ),
            (
                "//host/x.png",
                "ZIP resource must be contained in the archive: //host/x.png",
            ),
            (
                "C:\\x.png",
                "ZIP resource must be contained in the archive: C:\\x.png",
            ),
            (
                "models\\diffuse.png",
                "ZIP resource must be contained in the archive: models\\diffuse.png",
            ),
        ];
        for (url, expected) in cases {
            let error = guard.resolve(url).expect_err("refused");
            assert_eq!(error.to_string(), expected, "{url}");
        }
    }

    /// Dot-segment and encoded-dotdot resolution (both land on nested/only.bin).
    #[test]
    fn dot_segment_resolution() {
        let mut guard = guard();
        match guard
            .resolve("models/../nested/only.bin")
            .expect("resolves")
        {
            ResolveOutcome::CreateBlob(resolution) => assert_eq!(resolution.key, "nested/only.bin"),
            other => panic!("{other:?}"),
        }
        // Same key, now memoized: Cached (the adapter returns the same owned URL).
        match guard.resolve("%2e%2e/nested/only.bin").expect("resolves") {
            ResolveOutcome::Cached(resolution) => assert_eq!(resolution.key, "nested/only.bin"),
            other => panic!("{other:?}"),
        }
        // Query/fragment stripped before splitting; still memoized.
        match guard
            .resolve("nested/only.bin?raw=1#frag")
            .expect("resolves")
        {
            ResolveOutcome::Cached(resolution) => assert_eq!(resolution.key, "nested/only.bin"),
            other => panic!("{other:?}"),
        }
    }

    /// Oracle: data-URI acceptance (valid mimes incl. uppercase scheme), refusals.
    #[test]
    fn inline_data_uris_match_oracle() {
        let mut guard = guard();
        for url in [
            "data:image/png;base64,AAAA",
            "data:application/octet-stream;base64,AA==",
            "data:application/gltf-buffer;base64,AAA=",
            "data:image/jpeg;base64,AAAA",
            "DATA:image/png;base64,AAAA",
        ] {
            assert_eq!(
                guard.resolve(url).expect("accepted"),
                ResolveOutcome::InlineAccepted(url.to_string()),
                "{url}"
            );
        }
        let refusals = [
            ("data:text/html;base64,AAAA", "has unsupported inline data"),
            (
                "data:image/png;base64,AAA",
                "has invalid or oversized inline data",
            ),
            (
                "data:image/png;base64,not!valid",
                "has unsupported inline data",
            ),
            (
                "data:image/png;base64,AAAA=",
                "has invalid or oversized inline data",
            ), // regex OK, fails %4 length check
        ];
        for (url, reason) in refusals {
            let error = guard.resolve(url).expect_err("refused");
            assert_eq!(error.reason, reason, "{url}");
        }
        // Oversized payload (passes the URL-length ceiling, fails the payload ceiling).
        let oversized = format!(
            "data:image/png;base64,{}",
            "A".repeat(INLINE_DATA_MAX_B64_LEN + 4)
        );
        let error = guard.resolve(&oversized).expect_err("oversized");
        assert_eq!(error.reason, "has invalid or oversized inline data");
    }

    /// Oracle: memoization — a second resolve of the same key is Cached with the
    /// same key/mime (the adapter returns the same owned URL).
    #[test]
    fn memoization_returns_cached_resolution() {
        let mut guard = guard();
        let first = guard.resolve("textures/diffuse.webp").expect("resolves");
        let second = guard.resolve("textures/diffuse.webp").expect("resolves");
        // Memoization: same resolution (key + mime) — the adapter maps both to the
        // SAME owned URL (TS returned the identical URL string).
        match (first, second) {
            (ResolveOutcome::CreateBlob(created), ResolveOutcome::Cached(cached)) => {
                assert_eq!(created.key, cached.key);
                assert_eq!(created.mime, cached.mime);
                assert_eq!(cached.key, "models/textures/diffuse.webp");
            }
            (a, b) => panic!("memoized identity broken: {a:?} vs {b:?}"),
        }
    }

    /// Oracle: owned + inline passthrough; dispose semantics; sticky first failure.
    #[test]
    fn passthrough_dispose_and_sticky_failure() {
        let mut guard = guard();
        guard.resolve("textures/diffuse.png").expect("resolves");
        guard.register_owned_url("blob:owned-1");
        assert_eq!(
            guard.resolve("blob:owned-1").expect("passthrough"),
            ResolveOutcome::Passthrough("blob:owned-1".into())
        );
        guard.resolve("data:image/png;base64,AAAA").expect("inline");
        assert!(matches!(
            guard
                .resolve("data:image/png;base64,AAAA")
                .expect("inline passthrough"),
            ResolveOutcome::Passthrough(_)
        ));

        // Trigger failures; the FIRST is sticky.
        let _ = guard.resolve("../../x");
        let _ = guard.resolve("diffuse.png");
        assert_eq!(
            guard.get_error().map(|e| e.to_string()),
            Some("ZIP resource escapes the archive root: ../../x".to_string())
        );

        let revoked = guard.dispose();
        assert!(revoked.contains(&"blob:owned-1".to_string()));
        let error = guard.resolve("nested/only.bin").expect_err("closed");
        assert_eq!(
            error.to_string(),
            "ZIP resource guard is closed: nested/only.bin"
        );
        // Sticky failure survives dispose (oracle: get_error still reports the first).
        assert_eq!(
            guard.get_error().map(|e| e.to_string()),
            Some("ZIP resource escapes the archive root: ../../x".to_string())
        );
        // begin_own after dispose fails with resource 'blob' (oracle own_blob message).
        let error = guard.begin_own().expect_err("closed");
        assert_eq!(error.to_string(), "ZIP resource guard is closed: blob");
    }

    /// Oracle: pure ZIP entry-path rules (unsafeOriginalName mismatch, leading slash,
    /// drive letter, backslash, control chars, symlink bits).
    #[test]
    fn zip_entry_path_validation() {
        assert!(validate_zip_entry_path("models/x.png", None, None).is_ok());
        assert!(
            validate_zip_entry_path("models/x.png", Some("models/x.png"), Some(0o100644)).is_ok()
        );
        let error =
            validate_zip_entry_path("models/x.png", Some("other.png"), None).expect_err("mismatch");
        assert_eq!(
            error.to_string(),
            "ZIP resource has unsafe archive entry path: other.png"
        );
        for name in [
            "/abs/x.png",
            "C:\\x.png",
            "models\\x.png",
            "models/\u{1}x.png",
        ] {
            let error = validate_zip_entry_path(name, None, None).expect_err("unsafe");
            assert_eq!(error.reason, "has unsafe archive entry path", "{name}");
        }
        let error = validate_zip_entry_path("link", None, Some(0o120777)).expect_err("symlink");
        assert_eq!(error.reason, "is an unsupported archive symlink");
        // Regular dirs/files pass the bit test.
        assert!(validate_zip_entry_path("dir", None, Some(0o040755)).is_ok());
        assert!(validate_zip_entry_path("file", None, Some(0o100644)).is_ok());
    }
}
