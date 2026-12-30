use m2m_persistence::{
    parse_legacy, Durability, Error, Repository, RevisionToken, MAX_CLIPS, MAX_LIBRARY_BYTES,
};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};

const CURRENT: &str = include_str!(
    "../../m2m-document/tests/fixtures/owned-animation-documents/current.animation-document.json"
);
const LEGACY: &str = include_str!(
    "../../m2m-document/tests/fixtures/owned-animation-documents/legacy.animation-document.json"
);
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

struct TestDir(PathBuf);
impl TestDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "m2m-persistence-integration-{}-{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed),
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

fn entry(doc: &str, id: &str) -> Value {
    json!({
        "id": id,
        "document": serde_json::from_str::<Value>(doc).unwrap(),
        "source_name": "Imported from /example/mesh.glb",
        "saved_at": 1_798_211_600_000_u64,
        "preview_frames": ["data:image/png;base64,OLD"],
        "preview_version": 2,
        "document_digest": "a".repeat(64)
    })
}

fn raw(entries: &[Value]) -> Vec<u8> {
    serde_json::to_string_pretty(entries).unwrap().into_bytes()
}

#[test]
fn exact_metadata_and_raw_original_survive_multiple_reopen_replacements_and_rollback() {
    let dir = TestDir::new();
    let repo = Repository::open(&dir.0).unwrap();
    let mut legacy = entry(LEGACY, "authored-legacy-01");
    legacy["source_name"] = Value::Null;
    let original_doc = entry(CURRENT, "authored-native-02");
    let mut input = b"  \n".to_vec();
    input.extend(raw(&[legacy.clone(), original_doc.clone()]));
    input.extend(b" \n");
    let first = repo.initialize_legacy(&input).unwrap();
    assert_eq!(first.token.revision, 1);
    assert_eq!(first.durability, Durability::Synced);
    let reopened = Repository::open(&dir.0).unwrap();
    let initial = reopened.snapshot().unwrap();
    assert_eq!(initial.current_bytes(), input);
    assert_eq!(initial.original_bytes(), input);
    assert_eq!(initial.entries[0].id, "authored-legacy-01");
    assert_eq!(initial.entries[0].source_name, None);
    assert_eq!(initial.entries[0].document.rest_transforms, None);
    assert_eq!(
        initial.entries[1].source_name.as_deref(),
        Some("Imported from /example/mesh.glb")
    );
    assert_eq!(initial.entries[1].saved_at, 1_798_211_600_000);
    assert_eq!(initial.entries[1].preview_version, Some(2));
    assert_eq!(
        initial.entries[1].preview_frames.as_ref().unwrap()[0],
        "data:image/png;base64,OLD"
    );
    assert_eq!(
        initial.entries[1].document_digest.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert_eq!(
        initial.entries[1]
            .document
            .rest_transforms
            .as_ref()
            .unwrap()
            .len(),
        66
    );
    // Duplicate name is not duplicate ID and not a reason to silently replace.
    let mut modified_doc = original_doc.clone();
    modified_doc["document"]["clip"]["name"] = legacy["document"]["clip"]["name"].clone();
    modified_doc["document"]["revision"] = json!(20);
    let next = raw(&[legacy, modified_doc]);
    let second = reopened.replace(&first.token, &next).unwrap();
    assert_eq!(second.token.revision, 2);
    let third = reopened.replace(&second.token, b"[]").unwrap();
    let last = Repository::open(&dir.0).unwrap().snapshot().unwrap();
    assert_eq!(last.token, third.token);
    assert!(last.entries.is_empty());
    assert_eq!(last.current_bytes(), b"[]");
    assert_eq!(last.original_bytes(), input);
    assert!(matches!(
        reopened.restore_original(&first.token),
        Err(Error::StaleRevision)
    ));
    let restored = reopened.restore_original(&third.token).unwrap();
    assert_eq!(restored.token.revision, 4);
    let last = reopened.snapshot().unwrap();
    assert_eq!(last.original_bytes(), input);
    assert_eq!(last.current_bytes(), input);
    assert_eq!(last.entries, initial.entries);
}

#[test]
fn unknown_rig_retained_but_never_remapped_and_unknown_fields_refuse() {
    let mut unfamiliar = entry(CURRENT, "authored-future-1");
    unfamiliar["document"]["rig"]["identifier"] = json!("future-rig");
    let parsed = parse_legacy(&raw(&[unfamiliar.clone()])).unwrap();
    assert_eq!(parsed[0].document.rig.identifier, "future-rig");
    assert_eq!(parsed[0].document.bones[0].id, "human:bone:000");
    unfamiliar["new_metadata"] = json!({"unknown":true});
    assert!(matches!(
        parse_legacy(&raw(&[unfamiliar])),
        Err(Error::InvalidLegacy(_))
    ));
}

#[test]
fn malformed_duplicate_traversal_and_external_preview_fail_closed() {
    let good = entry(CURRENT, "authored-safe-1");
    let mut bad = good.clone();
    bad["id"] = json!("authored-../../outside");
    assert!(matches!(
        parse_legacy(&raw(&[bad])),
        Err(Error::InvalidLegacy(_))
    ));
    assert!(matches!(
        parse_legacy(&raw(&[good.clone(), good.clone()])),
        Err(Error::InvalidLegacy(_))
    ));
    let mut bad = good.clone();
    bad["preview_frames"] = json!(["https://example.invalid/a.png"]);
    assert!(matches!(
        parse_legacy(&raw(&[bad])),
        Err(Error::InvalidLegacy(_))
    ));
    let mut bad = good.clone();
    bad["document"]["channels"][0]["keyframes"][0]["values"] = json!([99]);
    assert!(matches!(
        parse_legacy(&raw(&[bad])),
        Err(Error::InvalidLegacy(_))
    ));
    let mut bad = good.clone();
    bad.as_object_mut().unwrap().remove("source_name");
    assert!(matches!(
        parse_legacy(&raw(&[bad])),
        Err(Error::InvalidLegacy(_))
    ));
    assert!(matches!(
        parse_legacy(b"not-json"),
        Err(Error::InvalidLegacy(_))
    ));
    let duplicate_key = format!(
        "[{{\"id\":\"authored-duplicate\",{}",
        &serde_json::to_string(&good).unwrap()[1..]
    ) + "]";
    assert!(matches!(
        parse_legacy(duplicate_key.as_bytes()),
        Err(Error::InvalidLegacy(_))
    ));
}

#[test]
fn bounds_are_hard_and_failures_preserve_bytes() {
    let dir = TestDir::new();
    let repo = Repository::open(&dir.0).unwrap();
    let first = repo.initialize_legacy(b"[]").unwrap();
    let datafile = dir.0.join("authored-library.v1");
    let before = fs::read(&datafile).unwrap();
    let entries: Vec<Value> = (0..=MAX_CLIPS)
        .map(|index| entry(LEGACY, &format!("authored-{index}")))
        .collect();
    assert!(matches!(
        repo.replace(&first.token, &raw(&entries)),
        Err(Error::TooManyClips)
    ));
    assert!(matches!(
        repo.replace(&first.token, &vec![b' '; MAX_LIBRARY_BYTES + 1]),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        repo.replace(&first.token, b"{}"),
        Err(Error::InvalidLegacy(_))
    ));
    let fake = RevisionToken {
        revision: 1,
        payload_sha256: "0".repeat(64),
    };
    assert!(matches!(
        repo.replace(&fake, b" [ ] "),
        Err(Error::StaleRevision)
    ));
    assert!(matches!(
        repo.initialize_legacy(b" [ ] "),
        Err(Error::AlreadyInitialized)
    ));
    assert_eq!(fs::read(datafile).unwrap(), before);
    assert_eq!(repo.snapshot().unwrap().token, first.token);
}

#[test]
fn stale_and_concurrent_writers_cannot_clobber_new_revision() {
    let dir = TestDir::new();
    let repo = Repository::open(&dir.0).unwrap();
    let first = repo.initialize_legacy(b"[]").unwrap();
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|index| {
            let path = dir.0.clone();
            let token = first.token.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let repository = Repository::open(&path).unwrap();
                let bytes = if index == 0 {
                    b" []".as_slice()
                } else {
                    b"[] ".as_slice()
                };
                barrier.wait();
                repository.replace(&token, bytes)
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results
        .iter()
        .any(|r| matches!(r, Err(Error::Busy | Error::StaleRevision))));
    let final_snapshot = repo.snapshot().unwrap();
    assert_eq!(final_snapshot.token.revision, 2);
    assert!(matches!(
        repo.replace(&first.token, b"[]"),
        Err(Error::StaleRevision)
    ));
    assert_eq!(repo.snapshot().unwrap().token, final_snapshot.token);
    assert_eq!(final_snapshot.original_bytes(), b"[]");
}

#[test]
fn private_canonical_dir_and_symlinked_lock_or_payload_rejected() {
    let root = TestDir::new();
    let external = TestDir::new();
    let untouched = external.0.join("outside");
    fs::write(&untouched, b"private sentinel").unwrap();
    fs::set_permissions(&untouched, fs::Permissions::from_mode(0o600)).unwrap();
    let alias = root.0.join("alias");
    symlink(&external.0, &alias).unwrap();
    assert!(matches!(Repository::open(&alias), Err(Error::UnsafePath)));
    let repo = Repository::open(&root.0).unwrap();
    let lock = root.0.join(".authored-library.lock");
    symlink(&untouched, &lock).unwrap();
    assert!(matches!(
        repo.initialize_legacy(b"[]"),
        Err(Error::UnsafePath)
    ));
    fs::remove_file(lock).unwrap();
    let data = root.0.join("authored-library.v1");
    symlink(&untouched, &data).unwrap();
    assert!(matches!(repo.snapshot(), Err(Error::UnsafePath)));
    assert!(matches!(
        repo.initialize_legacy(b"[]"),
        Err(Error::AlreadyInitialized)
    ));
    assert_eq!(fs::read(&untouched).unwrap(), b"private sentinel");
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(Repository::open(&root.0), Err(Error::UnsafePath)));
    fs::set_permissions(&root.0, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn corrupt_existing_repository_is_never_reinitialized_or_silently_repaired() {
    let dir = TestDir::new();
    let repo = Repository::open(&dir.0).unwrap();
    let initial = repo.initialize_legacy(b"[]").unwrap();
    let path = dir.0.join("authored-library.v1");
    let mut bytes = fs::read(&path).unwrap();
    *bytes.last_mut().unwrap() = b' ';
    fs::write(&path, &bytes).unwrap();
    assert!(matches!(repo.snapshot(), Err(Error::InvalidRepository(_))));
    assert!(matches!(
        repo.replace(&initial.token, b"[]"),
        Err(Error::InvalidRepository(_))
    ));
    assert!(matches!(
        repo.initialize_legacy(b"[]"),
        Err(Error::AlreadyInitialized)
    ));
    assert_eq!(fs::read(path).unwrap(), bytes);
}
