//! Linux Flatpak filesystem capabilities. Opening or publishing a document
//! uses a pinned directory FD, never an ambient pathname after admission.
//! Ordinary host file paths do not go through this module.
#[cfg(target_os = "linux")]
mod linux {
    use std::{
        collections::HashSet,
        ffi::{CString, OsStr},
        fs::{File, Metadata},
        io::{self, Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::{
                ffi::OsStrExt,
                fs::{FileExt, MetadataExt},
            },
        },
        path::{Component, Path, PathBuf},
        sync::Arc,
    };

    const RESOLVE: u64 =
        libc::RESOLVE_BENEATH | libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    const ABSOLUTE_RESOLVE: u64 = libc::RESOLVE_NO_SYMLINKS | libc::RESOLVE_NO_MAGICLINKS;
    const DIRECTORY: libc::c_int =
        libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    const INPUT: libc::c_int =
        libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    const INSPECT: libc::c_int = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;

    fn c_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::other("NUL in selected filename"))
    }
    fn openat2(dir: RawFd, path: &Path, flags: libc::c_int, resolve: u64) -> io::Result<File> {
        let path = c_path(path)?;
        // SAFETY: Linux open_how is a plain integer UAPI structure; all-zero
        // is valid and required for fields not explicitly selected. libc pins
        // the struct layout and syscall number for the actual architecture.
        let mut how: libc::open_how = unsafe { std::mem::zeroed() };
        how.flags = flags as u64;
        how.resolve = resolve;
        // SAFETY: borrowed C path and initialized open_how live for syscall.
        // On success the kernel returns a newly owned descriptor.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_openat2,
                dir,
                path.as_ptr(),
                &how,
                std::mem::size_of::<libc::open_how>(),
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful openat2 returned a new descriptor.
        Ok(unsafe { File::from_raw_fd(fd as RawFd) })
    }

    fn inode(m: &Metadata) -> (u64, u64) {
        (m.dev(), m.ino())
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Stamp {
        inode: (u64, u64),
        len: u64,
        modified: (i64, i64),
        changed: (i64, i64),
    }
    fn stamp(m: &Metadata) -> Stamp {
        Stamp {
            inode: inode(m),
            len: m.len(),
            modified: (m.mtime(), m.mtime_nsec()),
            changed: (m.ctime(), m.ctime_nsec()),
        }
    }
    fn relative(path: &Path, root: &Path) -> Result<PathBuf, String> {
        let rel = path
            .strip_prefix(root)
            .map_err(|_| "Select files inside the exact granted folder")?;
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("Invalid relative path inside granted folder".into());
        }
        Ok(rel.to_path_buf())
    }
    fn open_error(e: io::Error) -> String {
        format!("Scoped file access refused: {e}; choose an accessible folder (secure openat2 required)")
    }

    #[derive(Debug, Clone)]
    pub(crate) struct FolderGrant {
        root: PathBuf,
        fd: Arc<File>,
        identity: (u64, u64),
    }
    impl FolderGrant {
        pub(crate) fn from_selected(path: &Path) -> Result<Self, String> {
            if !path.is_absolute() {
                return Err("Choose an absolute local folder".into());
            }
            let root = path
                .canonicalize()
                .map_err(|e| format!("Folder access unavailable: {e}"))?;
            let before = std::fs::metadata(&root).map_err(|e| e.to_string())?;
            let fd =
                openat2(libc::AT_FDCWD, &root, DIRECTORY, ABSOLUTE_RESOLVE).map_err(open_error)?;
            let after = fd.metadata().map_err(|e| e.to_string())?;
            if !before.is_dir() || !after.is_dir() || inode(&before) != inode(&after) {
                return Err("The selected directory changed before its grant was pinned".into());
            }
            Ok(Self {
                root,
                fd: Arc::new(fd),
                identity: inode(&after),
            })
        }
        pub(crate) fn root(&self) -> &Path {
            &self.root
        }
        fn verify(&self) -> Result<(), String> {
            let current = openat2(libc::AT_FDCWD, &self.root, DIRECTORY, ABSOLUTE_RESOLVE)
                .map_err(open_error)?;
            let m = current.metadata().map_err(|e| e.to_string())?;
            if !m.is_dir() || inode(&m) != self.identity {
                return Err("The granted folder moved or changed; choose it again".into());
            }
            Ok(())
        }
        pub(crate) fn bind_inputs(&self, paths: &[PathBuf]) -> Result<ScopedInputs, String> {
            self.verify()?;
            if paths.is_empty() || paths.len() > 257 {
                return Err("Choose one model and no more than 256 companion files".into());
            }
            let mut seen = HashSet::new();
            let mut seen_inodes = HashSet::new();
            let mut files = Vec::with_capacity(paths.len());
            for path in paths {
                let rel = relative(path, &self.root)?;
                if rel.as_os_str().is_empty() || !seen.insert(rel.clone()) {
                    return Err(
                        "Selected files must be distinct files inside the granted folder".into(),
                    );
                }
                let fd = openat2(self.fd.as_raw_fd(), &rel, INPUT, RESOLVE).map_err(open_error)?;
                let meta = fd.metadata().map_err(|e| e.to_string())?;
                if !meta.is_file() || !seen_inodes.insert(inode(&meta)) {
                    return Err(
                        "Selected files must be distinct regular files (no symlinks)".into(),
                    );
                }
                files.push(ScopedInput {
                    logical: self.root.join(&rel),
                    relative: rel,
                    fd: Arc::new(fd),
                    expected: stamp(&meta),
                });
            }
            self.verify()?;
            Ok(ScopedInputs {
                grant: self.clone(),
                files,
            })
        }
        pub(crate) fn bind_destination(&self, path: &Path) -> Result<ScopedDestination, String> {
            self.verify()?;
            let rel = relative(path, &self.root)?;
            let name = rel
                .file_name()
                .ok_or("Missing destination filename")?
                .to_os_string();
            let parent = rel.parent().ok_or("Missing destination directory")?;
            let parent = if parent.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                parent.to_path_buf()
            };
            let fd =
                openat2(self.fd.as_raw_fd(), &parent, DIRECTORY, RESOLVE).map_err(open_error)?;
            let meta = fd.metadata().map_err(|e| e.to_string())?;
            let target = ScopedDestination {
                grant: self.clone(),
                logical: self.root.join(&rel),
                parent_relative: parent,
                parent_fd: Arc::new(fd),
                parent_identity: inode(&meta),
                name,
            };
            target.ensure_new()?;
            Ok(target)
        }
    }

    #[derive(Debug, Clone)]
    struct ScopedInput {
        logical: PathBuf,
        relative: PathBuf,
        fd: Arc<File>,
        expected: Stamp,
    }
    #[derive(Debug, Clone)]
    pub(crate) struct ScopedInputs {
        grant: FolderGrant,
        files: Vec<ScopedInput>,
    }
    impl ScopedInputs {
        pub(crate) fn paths(&self) -> Vec<PathBuf> {
            self.files.iter().map(|f| f.logical.clone()).collect()
        }
        fn check(&self, f: &ScopedInput) -> Result<(), String> {
            self.grant.verify()?;
            let actual = openat2(self.grant.fd.as_raw_fd(), &f.relative, INSPECT, RESOLVE)
                .map_err(open_error)?;
            let m = actual.metadata().map_err(|e| e.to_string())?;
            let retained = f.fd.metadata().map_err(|e| e.to_string())?;
            if !m.is_file() || stamp(&m) != f.expected || stamp(&retained) != f.expected {
                return Err("The selected file changed or moved; reopen the chooser".into());
            }
            Ok(())
        }
        pub(crate) fn read(&self, path: &Path, max: u64) -> Result<Vec<u8>, String> {
            let file = self
                .files
                .iter()
                .find(|f| f.logical == path)
                .ok_or("File was not explicitly selected")?;
            self.check(file)?;
            if file.expected.len == 0 || file.expected.len > max {
                return Err("Selected file is empty or exceeds the input budget".into());
            }
            let mut bytes = Vec::new();
            let mut block = [0u8; 64 * 1024];
            // Snapshot exact descriptor contents, independent of the ambient
            // pathname and shared offset. Check modification and revoke after
            // reading; no capability escapes into the parser.
            loop {
                let remaining = max.saturating_sub(bytes.len() as u64);
                let limit = block.len().min(remaining.saturating_add(1) as usize);
                let n = file
                    .fd
                    .read_at(&mut block[..limit], bytes.len() as u64)
                    .map_err(|e| format!("Scoped read refused: {e}"))?;
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&block[..n]);
                if bytes.len() as u64 > max {
                    return Err("Selected file grew beyond the input budget".into());
                }
            }
            self.check(file)?;
            if bytes.len() as u64 != file.expected.len {
                return Err("The selected file length changed while reading".into());
            }
            Ok(bytes)
        }
    }

    /// The chosen parent and filename are pinned at file-chooser acceptance.
    /// Flatpak scoped writes are strictly new-file-only. They never compare
    /// and then replace a potentially substituted existing file.
    #[derive(Debug, Clone)]
    pub(crate) struct ScopedDestination {
        grant: FolderGrant,
        logical: PathBuf,
        parent_relative: PathBuf,
        parent_fd: Arc<File>,
        parent_identity: (u64, u64),
        name: std::ffi::OsString,
    }
    impl ScopedDestination {
        pub(crate) fn path(&self) -> &Path {
            &self.logical
        }
        fn verify_parent(&self) -> Result<(), String> {
            self.grant.verify()?;
            let parent = openat2(
                self.grant.fd.as_raw_fd(),
                &self.parent_relative,
                DIRECTORY,
                RESOLVE,
            )
            .map_err(open_error)?;
            let meta = parent.metadata().map_err(|e| e.to_string())?;
            if !meta.is_dir() || inode(&meta) != self.parent_identity {
                return Err("The chosen destination folder moved or changed".into());
            }
            Ok(())
        }
        fn ensure_new(&self) -> Result<(), String> {
            self.verify_parent()?;
            match openat2(self.parent_fd.as_raw_fd(), Path::new(&self.name), INSPECT, RESOLVE) {
                Ok(_) => Err("Flatpak scoped export requires a new filename; existing destinations are never replaced".into()),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("Choose a new, accessible scoped filename: {e}")),
            }
        }
        pub(crate) fn with_extension(&self, ext: &str) -> Result<Self, String> {
            let mut result = self.clone();
            result.logical.set_extension(ext);
            result.name = result
                .logical
                .file_name()
                .ok_or("Invalid corrected filename")?
                .to_os_string();
            result.ensure_new()?;
            Ok(result)
        }
        fn temp_name() -> io::Result<CString> {
            let mut nonce = [0u8; 16];
            File::open("/dev/urandom")?.read_exact(&mut nonce)?;
            CString::new(format!(".m2m-save-{:032x}", u128::from_ne_bytes(nonce)))
                .map_err(io::Error::other)
        }
        fn temp_is_ours(&self, name: &CString, identity: (u64, u64)) -> bool {
            let name = Path::new(OsStr::from_bytes(name.as_bytes()));
            openat2(self.parent_fd.as_raw_fd(), name, INSPECT, RESOLVE)
                .and_then(|f| f.metadata())
                .is_ok_and(|m| m.is_file() && inode(&m) == identity)
        }
        fn clean_temp(&self, name: &CString, identity: (u64, u64)) -> io::Result<()> {
            if !self.temp_is_ours(name, identity) {
                return Err(io::Error::other(
                    "Temporary sibling changed; refusing to remove it",
                ));
            }
            // SAFETY: pinned directory fd and exact NUL-terminated single
            // component name. No recursive deletion and no symlink following.
            if unsafe { libc::unlinkat(self.parent_fd.as_raw_fd(), name.as_ptr(), 0) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        fn fd_link(&self, file: &File, destination: &CString) -> io::Result<()> {
            let empty = c"";
            // SAFETY: file is a retained descriptor for the exact written
            // inode; destination is one chosen basename in a retained parent.
            let rc = unsafe {
                libc::linkat(
                    file.as_raw_fd(),
                    empty.as_ptr(),
                    self.parent_fd.as_raw_fd(),
                    destination.as_ptr(),
                    libc::AT_EMPTY_PATH,
                )
            };
            if rc == 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if !unsupported_fd_link(&err) {
                return Err(err);
            }
            let procfd = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd()))
                .map_err(io::Error::other)?;
            // SAFETY: the source is our own live file descriptor's proc link,
            // not a user pathname. The output remains pinned parent/new only.
            let rc = unsafe {
                libc::linkat(
                    libc::AT_FDCWD,
                    procfd.as_ptr(),
                    self.parent_fd.as_raw_fd(),
                    destination.as_ptr(),
                    libc::AT_SYMLINK_FOLLOW,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        fn verified_result(&self, identity: (u64, u64)) -> Result<(), String> {
            self.verify_parent()?;
            let file = openat2(
                self.parent_fd.as_raw_fd(),
                Path::new(&self.name),
                INSPECT,
                RESOLVE,
            )
            .map_err(open_error)?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || inode(&meta) != identity {
                return Err("Published filename no longer identifies the written file; refusing to report success".into());
            }
            Ok(())
        }
        pub(crate) fn write_atomic(&self, bytes: &[u8]) -> Result<(), String> {
            self.ensure_new()?;
            let dest = c_path(Path::new(&self.name)).map_err(|e| e.to_string())?;
            let temp = Self::temp_name().map_err(|e| e.to_string())?;
            // SAFETY: exact pinned parent, securely random exclusive basename,
            // no symlink following; returned descriptor is newly owned.
            let fd = unsafe {
                libc::openat(
                    self.parent_fd.as_raw_fd(),
                    temp.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_NOFOLLOW
                        | libc::O_CLOEXEC,
                    0o600 as libc::mode_t,
                )
            };
            if fd < 0 {
                return Err(format!(
                    "Scoped temporary file refused: {}",
                    io::Error::last_os_error()
                ));
            }
            // SAFETY: successful openat returned a new descriptor.
            let mut file = unsafe { File::from_raw_fd(fd) };
            let identity = inode(&file.metadata().map_err(|e| e.to_string())?);
            let result = (|| -> Result<(), String> {
                file.write_all(bytes)
                    .and_then(|_| file.sync_all())
                    .map_err(|e| format!("Scoped save failed: {e}"))?;
                self.ensure_new()?;
                if !self.temp_is_ours(&temp, identity) {
                    return Err("Temporary sibling changed; refusing publication".into());
                }
                let exact = openat2(self.parent_fd.as_raw_fd(), Path::new(OsStr::from_bytes(temp.as_bytes())), INSPECT, RESOLVE).map_err(open_error)?;
                if inode(&exact.metadata().map_err(|e| e.to_string())?) != identity { return Err("Temporary sibling changed; refusing publication".into()); }
                match self.fd_link(&exact, &dest) {
                    Ok(()) => {
                        self.verified_result(identity)?;
                        self.clean_temp(&temp, identity).map_err(|e| {
                            format!("File published but temporary cleanup refused: {e}")
                        })?;
                    }
                    Err(e) if unsupported_fd_link(&e) => {
                        // FUSE may not support fd-bound hard links. A random
                        // exclusive sibling, checked inode and NOREPLACE
                        // rename inside the exact same pinned directory still
                        // cannot overwrite a racing target or follow links.
                        self.ensure_new()?;
                        if !self.temp_is_ours(&temp, identity) {
                            return Err("Temporary sibling changed; refusing publication".into());
                        }
                        // SAFETY: both single-component names relative to the
                        // sole retained parent fd; RENAME_NOREPLACE mandatory.
                        let rc = unsafe {
                            libc::renameat2(
                                self.parent_fd.as_raw_fd(),
                                temp.as_ptr(),
                                self.parent_fd.as_raw_fd(),
                                dest.as_ptr(),
                                libc::RENAME_NOREPLACE,
                            )
                        };
                        if rc != 0 {
                            return Err(format!(
                                "Atomic no-replace scoped save refused: {}",
                                io::Error::last_os_error()
                            ));
                        }
                        self.verified_result(identity)?;
                    }
                    Err(e) => return Err(format!("Atomic no-replace scoped save refused: {e}")),
                }
                Ok(())
            })();
            if result.is_err() && self.temp_is_ours(&temp, identity) {
                let _ = self.clean_temp(&temp, identity);
            }
            result
        }
    }
    fn unsupported_fd_link(err: &io::Error) -> bool {
        matches!(
            err.raw_os_error(),
            Some(
                libc::EPERM
                    | libc::ENOSYS
                    | libc::EOPNOTSUPP
                    | libc::EINVAL
                    | libc::EXDEV
                    | libc::ENOENT
            )
        )
    }
}
#[cfg(target_os = "linux")]
pub(crate) use linux::*;

// Flatpak is Linux-only; retain portable host compilation without invoking
// Linux syscalls elsewhere. These types cannot be admitted off Linux.
#[cfg(not(target_os = "linux"))]
mod unsupported {
    use std::path::{Path, PathBuf};
    #[derive(Debug, Clone)]
    pub(crate) struct FolderGrant;
    impl FolderGrant {
        pub(crate) fn from_selected(_: &Path) -> Result<Self, String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
        pub(crate) fn root(&self) -> &Path {
            Path::new("")
        }
        pub(crate) fn bind_inputs(&self, _: &[PathBuf]) -> Result<ScopedInputs, String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
        pub(crate) fn bind_destination(&self, _: &Path) -> Result<ScopedDestination, String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
    }
    #[derive(Debug, Clone)]
    pub(crate) struct ScopedInputs;
    impl ScopedInputs {
        pub(crate) fn paths(&self) -> Vec<PathBuf> {
            Vec::new()
        }
        pub(crate) fn read(&self, _: &Path, _: u64) -> Result<Vec<u8>, String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
    }
    #[derive(Debug, Clone)]
    pub(crate) struct ScopedDestination;
    impl ScopedDestination {
        pub(crate) fn path(&self) -> &Path {
            Path::new("")
        }
        pub(crate) fn with_extension(&self, _: &str) -> Result<Self, String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
        pub(crate) fn write_atomic(&self, _: &[u8]) -> Result<(), String> {
            Err("Scoped Flatpak folder access requires Linux".into())
        }
    }
}
#[cfg(not(target_os = "linux"))]
pub(crate) use unsupported::*;
