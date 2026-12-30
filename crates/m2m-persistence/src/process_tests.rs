//! Real OS-process persistence tests. Compiled ONLY into the crate test binary.
use super::*;
use crate::tests_support::TestDir;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const ROOT_ENV: &str = "M2M_PERSISTENCE_TEST_PROCESS_ROOT";
const PARENT_ENV: &str = "M2M_PERSISTENCE_TEST_PROCESS_PARENT";
const CASE_ENV: &str = "M2M_PERSISTENCE_TEST_PROCESS_CASE";
const WORKER: &str = "process_tests::synthetic_worker";
const ORIGINAL: &[u8] = b"  []\n";
const WINNER: &[u8] = b"[] ";
const LOSER: &[u8] = b" []";

fn await_condition(mut test: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !test() {
        assert!(Instant::now() < deadline, "private worker timed out");
        thread::sleep(Duration::from_millis(10));
    }
}

fn marker(root: &Path, name: &str) {
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(root.join(name))
        .unwrap();
    f.write_all(b"synthetic-private-test").unwrap();
    f.sync_all().unwrap();
}

struct OwnedChild(Child);
impl OwnedChild {
    fn start(root: &TestDir, case: &str) -> Self {
        Self(
            Command::new(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", WORKER, "--test-threads=1"])
                .env(ROOT_ENV, &root.0)
                .env(PARENT_ENV, std::process::id().to_string())
                .env(CASE_ENV, case)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        )
    }
    fn finish(mut self) -> ExitStatus {
        let mut status = None;
        await_condition(|| {
            status = self.0.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap()
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.0.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn worker_root() -> PathBuf {
    let root = PathBuf::from(std::env::var_os(ROOT_ENV).expect("test-only worker root"));
    let parent = std::env::var(PARENT_ENV).expect("test-only worker parent");
    assert!(parent.bytes().all(|b| b.is_ascii_digit()) && !parent.is_empty());
    let name = root.file_name().unwrap().to_str().unwrap();
    let prefix = format!("m2m-persistence-unit-{parent}-");
    assert!(name
        .strip_prefix(&prefix)
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())));
    assert_eq!(
        root.parent(),
        Some(std::env::temp_dir().canonicalize().unwrap().as_path())
    );
    assert_eq!(root.canonicalize().unwrap(), root);
    let mode = fs::symlink_metadata(&root).unwrap();
    assert!(mode.is_dir() && mode.permissions().mode() & 0o777 == 0o700);
    root
}

fn token1() -> RevisionToken {
    RevisionToken {
        revision: 1,
        payload_sha256: digest(ORIGINAL),
    }
}

// Explicitly ignored by normal tests; invoked by parent only with fixed
// synthetic cases. No production command or arbitrary source payload.
#[test]
#[ignore = "private subprocess worker; exercised by the parent process tests"]
fn synthetic_worker() {
    let root = worker_root();
    let repo = Repository::open(&root).unwrap();
    let case = std::env::var(CASE_ENV).unwrap();
    match case.as_str() {
        "pre-crash" => {
            repo.replace_with_hook(
                &token1(),
                WINNER,
                |_| std::process::exit(73),
                File::sync_all,
            )
            .unwrap();
            unreachable!("worker exits before rename")
        }
        "post-crash" => {
            repo.replace_with_hook(&token1(), WINNER, |_| Ok(()), |_| std::process::exit(74))
                .unwrap();
            unreachable!("worker exits after rename")
        }
        "hold-replace" => {
            let receipt = repo
                .replace_with_hook(
                    &token1(),
                    WINNER,
                    |_| {
                        marker(&root, "winner-holds-lock");
                        await_condition(|| root.join("release-winner").is_file());
                        Ok(())
                    },
                    File::sync_all,
                )
                .unwrap();
            assert_eq!(receipt.token.revision, 2);
            assert_eq!(receipt.durability, Durability::Synced);
        }
        "busy-replace" => assert!(matches!(repo.replace(&token1(), LOSER), Err(Error::Busy))),
        "stale-replace" => {
            assert!(matches!(
                repo.replace(&token1(), LOSER),
                Err(Error::StaleRevision)
            ));
            assert!(matches!(
                repo.restore_original(&token1()),
                Err(Error::StaleRevision)
            ));
        }
        "init-a" | "init-b" => {
            marker(
                &root,
                if case == "init-a" {
                    "ready-a"
                } else {
                    "ready-b"
                },
            );
            await_condition(|| root.join("init-start").is_file());
            let bytes = if case == "init-a" { WINNER } else { LOSER };
            match repo.initialize_legacy(bytes) {
                Ok(receipt) => {
                    assert_eq!(receipt.token.revision, 1);
                    marker(
                        &root,
                        if case == "init-a" {
                            "init-a-won"
                        } else {
                            "init-b-won"
                        },
                    );
                }
                Err(Error::Busy | Error::AlreadyInitialized) => (),
                Err(e) => panic!("unexpected synthetic initializer failure: {e}"),
            }
        }
        _ => panic!("unknown synthetic worker case"),
    }
}

#[test]
fn actual_process_death_before_rename_leaves_old_bytes_and_orphan_not_authoritative() {
    let _serial = crate::tests_support::serialize_unit_test();
    let root = TestDir::new();
    let repo = Repository::open(&root.0).unwrap();
    repo.initialize_legacy(ORIGINAL).unwrap();
    let path = root.0.join(FILE_NAME);
    let before = fs::read(&path).unwrap();
    let inode = fs::metadata(&path).unwrap().ino();
    let child = OwnedChild::start(&root, "pre-crash");
    assert_eq!(child.finish().code(), Some(73));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    let orphan_count = fs::read_dir(&root.0)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")
        })
        .count();
    assert_eq!(orphan_count, 1);
    assert_eq!(repo.snapshot().unwrap().token, token1());
    // OS released the lock on process exit; only the validated current file is
    // used, not the complete staged orphan. Do not remove that orphan here.
    let receipt = repo.replace(&token1(), LOSER).unwrap();
    assert_eq!(receipt.token.revision, 2);
    let current = repo.snapshot().unwrap();
    assert_eq!(current.current_bytes(), LOSER);
    assert_eq!(current.original_bytes(), ORIGINAL);
    assert_eq!(
        fs::read_dir(&root.0)
            .unwrap()
            .filter(|e| e
                .as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp"))
            .count(),
        1
    );
}

#[test]
fn actual_process_death_after_rename_reopens_new_state_without_claiming_power_loss_durability() {
    let _serial = crate::tests_support::serialize_unit_test();
    let root = TestDir::new();
    let repo = Repository::open(&root.0).unwrap();
    repo.initialize_legacy(ORIGINAL).unwrap();
    let child = OwnedChild::start(&root, "post-crash");
    assert_eq!(child.finish().code(), Some(74));
    let actual = repo.snapshot().unwrap();
    assert_eq!(actual.token.revision, 2);
    assert_eq!(actual.current_bytes(), WINNER);
    assert_eq!(actual.original_bytes(), ORIGINAL);
    assert!(matches!(
        repo.restore_original(&token1()),
        Err(Error::StaleRevision)
    ));
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    // Explicit recovery synchronization of the containing directory, not an
    // assertion that an untested device power loss would have kept the rename.
    let confirmed = repo.confirm_observed(&actual.token).unwrap();
    assert_eq!(confirmed.snapshot().token, actual.token);
    assert_eq!(confirmed.snapshot().current_bytes(), WINNER);
    assert_eq!(confirmed.snapshot().original_bytes(), ORIGINAL);
}

#[test]
fn real_process_contention_and_stale_writer_preserve_exact_winner() {
    let _serial = crate::tests_support::serialize_unit_test();
    let root = TestDir::new();
    let repo = Repository::open(&root.0).unwrap();
    repo.initialize_legacy(ORIGINAL).unwrap();
    let lock_path = root.0.join(LOCK_NAME);
    let lock_inode = fs::metadata(&lock_path).unwrap().ino();
    let winner = OwnedChild::start(&root, "hold-replace");
    await_condition(|| root.0.join("winner-holds-lock").is_file());
    assert!(OwnedChild::start(&root, "busy-replace").finish().success());
    marker(&root.0, "release-winner");
    assert!(winner.finish().success());
    let file = root.0.join(FILE_NAME);
    let winning_bytes = fs::read(&file).unwrap();
    let winning_inode = fs::metadata(&file).unwrap().ino();
    assert!(OwnedChild::start(&root, "stale-replace").finish().success());
    assert_eq!(fs::read(&file).unwrap(), winning_bytes);
    assert_eq!(fs::metadata(&file).unwrap().ino(), winning_inode);
    assert_eq!(fs::metadata(lock_path).unwrap().ino(), lock_inode);
    let state = repo.snapshot().unwrap();
    assert_eq!(state.token.revision, 2);
    assert_eq!(state.current_bytes(), WINNER);
    assert_eq!(state.original_bytes(), ORIGINAL);
}

#[test]
fn real_process_concurrent_initializers_only_one_creates_revision_one() {
    let _serial = crate::tests_support::serialize_unit_test();
    let root = TestDir::new();
    let a = OwnedChild::start(&root, "init-a");
    let b = OwnedChild::start(&root, "init-b");
    await_condition(|| root.0.join("ready-a").is_file() && root.0.join("ready-b").is_file());
    marker(&root.0, "init-start");
    assert!(a.finish().success());
    assert!(b.finish().success());
    let a_won = root.0.join("init-a-won").is_file();
    let b_won = root.0.join("init-b-won").is_file();
    assert_ne!(a_won, b_won);
    let state = Repository::open(&root.0).unwrap().snapshot().unwrap();
    assert_eq!(state.token.revision, 1);
    assert_eq!(state.current_bytes(), if a_won { WINNER } else { LOSER });
    assert_eq!(state.original_bytes(), state.current_bytes());
}

#[test]
fn injected_enospc_before_rename_retains_old_file_and_allows_checked_retry() {
    let _serial = crate::tests_support::serialize_unit_test();
    let root = TestDir::new();
    let repo = Repository::open(&root.0).unwrap();
    let token = repo.initialize_legacy(ORIGINAL).unwrap().token;
    let file = root.0.join(FILE_NAME);
    let before = fs::read(&file).unwrap();
    let result = repo.replace_with_hook(
        &token,
        WINNER,
        |_| Err(Error::Io(io::Error::from_raw_os_error(28))),
        File::sync_all,
    );
    assert!(matches!(result, Err(Error::Io(e)) if e.raw_os_error() == Some(28)));
    assert_eq!(fs::read(file).unwrap(), before);
    assert_eq!(repo.snapshot().unwrap().token, token);
    assert_eq!(fs::read_dir(&root.0).unwrap().count(), 2);
    assert_eq!(repo.replace(&token, WINNER).unwrap().token.revision, 2);
}
