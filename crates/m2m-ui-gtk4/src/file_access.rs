//! Flatpak-only two-stage file access. This layer does not construct or guess
//! document IDs. An accepted GTK SelectFolder is the only external directory
//! authority; actual portal availability and filesystem operations are still
//! required. Ordinary desktop keeps its original chooser type.
use gtk::{gio, prelude::*};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    cell::RefCell,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
};

pub(crate) fn flatpak() -> bool {
    Path::new("/.flatpak-info").is_file()
}

#[derive(Clone, Debug)]
pub(crate) struct FolderGrant {
    root: PathBuf,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}
impl FolderGrant {
    pub(crate) fn from_selected(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err("Choose an absolute local folder".into());
        }
        let root = path
            .canonicalize()
            .map_err(|e| format!("Folder access unavailable: {e}"))?;
        let meta = fs::metadata(&root).map_err(|e| e.to_string())?;
        if !meta.is_dir() {
            return Err("The selected portal document is not a directory".into());
        }
        Ok(Self {
            root,
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
        })
    }

    fn verify(&self) -> Result<(), String> {
        let path = self
            .root
            .canonicalize()
            .map_err(|e| format!("Folder grant unavailable: {e}"))?;
        let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        let same_identity = meta.dev() == self.dev && meta.ino() == self.ino;
        #[cfg(not(unix))]
        let same_identity = true;
        if path != self.root || !meta.is_dir() || !same_identity {
            return Err("The selected folder changed; choose it again".into());
        }
        Ok(())
    }

    pub(crate) fn inputs(&self, paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
        self.verify()?;
        if paths.is_empty() || paths.len() > 257 {
            return Err("Choose one model and no more than 256 companion files".into());
        }
        let mut seen = HashSet::new();
        let mut result = Vec::with_capacity(paths.len());
        for path in paths {
            if !path.is_absolute() {
                return Err("Choose local files inside the selected folder".into());
            }
            let actual = path
                .canonicalize()
                .map_err(|e| format!("Selected file unavailable: {e}"))?;
            if !actual.starts_with(&self.root) || !actual.is_file() || !seen.insert(actual.clone())
            {
                return Err(
                    "Selected files must be distinct regular files inside the granted folder"
                        .into(),
                );
            }
            result.push(actual);
        }
        self.verify()?;
        Ok(result)
    }

    pub(crate) fn destination(&self, path: &Path) -> Result<PathBuf, String> {
        self.verify()?;
        if !path.is_absolute() {
            return Err("Choose a local filename inside the selected folder".into());
        }
        let name = path.file_name().ok_or("Missing destination filename")?;
        let parent = path
            .parent()
            .ok_or("Missing destination directory")?
            .canonicalize()
            .map_err(|e| format!("Destination folder unavailable: {e}"))?;
        if !parent.starts_with(&self.root) || !parent.is_dir() {
            return Err("The destination must remain inside the granted folder".into());
        }
        let actual = parent.join(name);
        match fs::symlink_metadata(&actual) {
            Ok(meta) if !meta.file_type().is_file() => {
                return Err("Refusing to replace a symlink or non-file destination".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
        self.verify()?;
        Ok(actual)
    }
}

/// A dropped URI is not a portal capability: only already-readable local
/// regular files are accepted in Flatpak. Canonicalization and existing
/// importer validation preserve companion paths instead of inventing common
/// roots from unrelated document IDs.
pub(crate) fn checked_model_drop(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if !flatpak() {
        return Ok(paths);
    }
    accessible_local_drop(paths).map_err(|error| {
        format!(
            "{error}. Use Choose folder to grant file access and select the model and companions."
        )
    })
}

fn accessible_local_drop(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() || paths.len() > 64 {
        return Err("Invalid dropped local file inventory".into());
    }
    let mut canonical = Vec::with_capacity(paths.len());
    let mut seen = HashSet::new();
    for path in paths {
        if !path.is_absolute() {
            return Err("Only absolute local files may be dropped".into());
        }
        let path = path
            .canonicalize()
            .map_err(|e| format!("Dropped file is not accessible: {e}"))?;
        if !path.is_file() || !seen.insert(path.clone()) {
            return Err("Dropped files must be distinct accessible regular files".into());
        }
        fs::File::open(&path).map_err(|e| format!("Dropped file is not readable: {e}"))?;
        canonical.push(path);
    }
    let models = canonical
        .iter()
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                ["glb", "fbx", "gltf"]
                    .iter()
                    .any(|x| ext.eq_ignore_ascii_case(x))
            })
        })
        .collect::<Vec<_>>();
    if models.len() != 1 {
        return Err("Drop exactly one supported model".into());
    }
    let root = models[0]
        .parent()
        .ok_or("Missing dropped model directory")?;
    if canonical.iter().any(|p| !p.starts_with(root)) {
        return Err(
            "Dropped companion files do not share the model's canonical parent directory".into(),
        );
    }
    Ok(canonical)
}

fn accepted_folder(
    response: gtk::ResponseType,
    current: bool,
    path: Option<PathBuf>,
) -> Result<FolderGrant, String> {
    if response != gtk::ResponseType::Accept {
        Err("Folder access cancelled".into())
    } else if !current {
        Err("Operation changed; reopen the chooser".into())
    } else {
        path.ok_or_else(|| "No local folder granted".to_owned())
            .and_then(|path| FolderGrant::from_selected(&path))
    }
}

enum Picker {
    Dialog(gtk::FileChooserDialog),
    Native(gtk::FileChooserNative),
}
impl Picker {
    fn close(&self) {
        match self {
            Self::Dialog(d) => d.close(),
            Self::Native(d) => d.destroy(),
        }
    }
}

pub(crate) struct Browser {
    picker: Picker,
    chooser: gtk::FileChooser,
    parent: Option<gtk::Window>,
}
pub(crate) struct Selection {
    filter_name: Option<String>,
    save: bool,
    parent: Option<gtk::Window>,
    paths: Vec<PathBuf>,
    grant: Option<FolderGrant>,
}
impl Selection {
    pub(crate) fn filter_name(&self) -> Option<&str> {
        self.filter_name.as_deref()
    }
    pub(crate) fn parent(&self) -> Option<gtk::Window> {
        self.parent.clone()
    }
    pub(crate) fn grant(&self) -> Option<FolderGrant> {
        self.grant.clone()
    }
    pub(crate) fn paths(&self) -> Result<Vec<PathBuf>, String> {
        match &self.grant {
            Some(grant) => grant.inputs(&self.paths),
            None => Ok(self.paths.clone()),
        }
    }
    pub(crate) fn path(&self) -> Result<PathBuf, String> {
        let path = self.paths.first().ok_or("No selected file")?;
        match &self.grant {
            Some(grant) if self.save => grant.destination(path),
            Some(grant) => grant
                .inputs(std::slice::from_ref(path))
                .map(|paths| paths[0].clone()),
            None => Ok(path.clone()),
        }
    }
}

type Current = Rc<dyn Fn() -> bool>;
type Finish = Rc<RefCell<Option<Box<dyn FnOnce(Option<Selection>)>>>>;
fn finish_once(finish: &Finish, selection: Option<Selection>) {
    let callback = finish.borrow_mut().take();
    if let Some(callback) = callback {
        callback(selection);
    }
}
impl Browser {
    pub(crate) fn in_process(dlg: gtk::FileChooserDialog) -> Self {
        Self {
            chooser: dlg.clone().upcast(),
            parent: dlg.transient_for(),
            picker: Picker::Dialog(dlg),
        }
    }

    /// Retain the actual host Native chooser where it was already used.
    /// Flatpak's second stage must be in-process, not another document grant
    /// that might place each companion under unrelated portal IDs.
    pub(crate) fn native(
        title: &str,
        parent: Option<&gtk::Window>,
        action: gtk::FileChooserAction,
        accept: &str,
        cancel: &str,
    ) -> Self {
        if flatpak() {
            let dlg = gtk::FileChooserDialog::new(
                Some(title),
                parent,
                action,
                &[
                    (cancel, gtk::ResponseType::Cancel),
                    (accept, gtk::ResponseType::Accept),
                ],
            );
            dlg.set_modal(true);
            dlg.set_default_size(850, 580);
            Self::in_process(dlg)
        } else {
            let dlg = gtk::FileChooserNative::new(
                Some(title),
                parent,
                action,
                Some(accept),
                Some(cancel),
            );
            Self {
                chooser: dlg.clone().upcast(),
                parent: dlg.transient_for(),
                picker: Picker::Native(dlg),
            }
        }
    }
    pub(crate) fn chooser(&self) -> &gtk::FileChooser {
        &self.chooser
    }

    pub(crate) fn run(
        self,
        status: &gtk::Label,
        current: impl Fn() -> bool + 'static,
        finish: impl FnOnce(Option<Selection>) + 'static,
    ) {
        let current: Current = Rc::new(current);
        let finish: Finish = Rc::new(RefCell::new(Some(Box::new(finish))));
        let status = status.clone();
        if !flatpak() {
            self.show_selection(None, current, finish, status);
            return;
        }
        if !current() || !matches!(&self.picker, Picker::Dialog(_)) {
            self.picker.close();
            finish_once(&finish, None);
            status.set_text("Operation changed; reopen the chooser");
            return;
        }
        let title = if self.chooser.action() == gtk::FileChooserAction::Save {
            "Grant access to a specific export folder"
        } else {
            "Grant access to the folder containing the model and companions"
        };
        let request = gtk::FileChooserNative::new(
            Some(title),
            self.parent.as_ref(),
            gtk::FileChooserAction::SelectFolder,
            Some("Choose folder"),
            Some("Cancel"),
        );
        request.set_modal(true);
        request.set_select_multiple(false);
        // Keep both dialogs until the native folder request returns. The
        // signal closure drops its own references at response, including
        // cancellation/stale-state refusal; no inactive ref cycle.
        let pending = Rc::new(RefCell::new(Some(self)));
        let keep = Rc::new(RefCell::new(Some(request.clone())));
        status.set_text("Choose a specific folder to grant file access");
        request.connect_response(move |d, response| {
            let browser = pending.borrow_mut().take();
            let Some(browser) = browser else { return; };
            let result = accepted_folder(response, current(), d.file().and_then(|f| f.path()))
                .and_then(|grant| {
                    if browser.chooser.set_current_folder(Some(&gio::File::for_path(&grant.root)))
                        .map_err(|e| e.to_string())? {
                        Ok(grant)
                    } else {
                        Err("The selected directory could not be opened; grant an accessible folder".into())
                    }
                });
            d.destroy();
            keep.borrow_mut().take();
            match result {
                Ok(grant) => browser.show_selection(Some(grant), current.clone(), finish.clone(), status.clone()),
                Err(error) => {
                    browser.picker.close();
                    finish_once(&finish, None);
                    status.set_text(&error);
                }
            }
        });
        request.show();
    }

    fn show_selection(
        self,
        grant: Option<FolderGrant>,
        current: Current,
        finish: Finish,
        status: gtk::Label,
    ) {
        let chooser = self.chooser.clone();
        let parent = self.parent.clone();
        let picker = Rc::new(RefCell::new(Some(self.picker)));
        let retained = picker.clone();
        let response = Rc::new(move |r: gtk::ResponseType| {
            if finish.borrow().is_none() {
                return;
            }
            let result = if r != gtk::ResponseType::Accept {
                Ok(None)
            } else if grant.is_some() && !current() {
                Err("Operation changed; reopen the chooser".to_owned())
            } else {
                read_selection(&chooser, parent.clone(), grant.clone()).map(Some)
            };
            let (selection, error) = match result {
                Ok(selection) => (selection, None),
                Err(error) => (None, Some(error)),
            };
            // Consume callback before close; a synchronous secondary close
            // signal cannot replay the accepted operation.
            finish_once(&finish, selection);
            if let Some(p) = retained.borrow_mut().take() {
                p.close();
            }
            if let Some(error) = error {
                status.set_text(&error);
            }
        });
        // Do not hold a RefCell borrow while presenting: GTK can deliver a
        // response synchronously on some backends.
        enum Show {
            Dialog(gtk::FileChooserDialog),
            Native(gtk::FileChooserNative),
        }
        let show = match picker.borrow().as_ref().expect("unshown chooser") {
            Picker::Dialog(d) => Show::Dialog(d.clone()),
            Picker::Native(d) => Show::Native(d.clone()),
        };
        match show {
            Show::Dialog(d) => {
                d.connect_response(move |_, r| response(r));
                d.present();
            }
            Show::Native(d) => {
                d.connect_response(move |_, r| response(r));
                d.show();
            }
        }
    }
}

fn read_selection(
    chooser: &gtk::FileChooser,
    parent: Option<gtk::Window>,
    grant: Option<FolderGrant>,
) -> Result<Selection, String> {
    let save = chooser.action() == gtk::FileChooserAction::Save;
    let paths = if save {
        vec![chooser
            .file()
            .and_then(|f| f.path())
            .ok_or("No local export filename selected")?]
    } else {
        let files = chooser.files();
        (0..files.n_items())
            .map(|i| files.item(i)?.downcast::<gio::File>().ok()?.path())
            .collect::<Option<Vec<_>>>()
            .filter(|v| !v.is_empty())
            .ok_or("Choose local model and companion files")?
    };
    let paths = match &grant {
        Some(grant) if save => vec![grant.destination(&paths[0])?],
        Some(grant) => grant.inputs(&paths)?,
        None => paths,
    };
    Ok(Selection {
        filter_name: chooser
            .filter()
            .and_then(|f| f.name())
            .map(|s| s.to_string()),
        save,
        parent,
        paths,
        grant,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicU64, Ordering},
    };
    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "m2m-folder-scope-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
    #[test]
    fn exact_folder_scope_nested_companions_and_no_escape() {
        let temp = Temp::new();
        let root = temp.0.join("model-root");
        let nested = root.join("textures");
        fs::create_dir_all(&nested).unwrap();
        let model = root.join("model.gltf");
        let texture = nested.join("image.png");
        let outside = temp.0.join("external.bin");
        for path in [&model, &texture, &outside] {
            fs::write(path, b"x").unwrap();
        }
        let grant = FolderGrant::from_selected(&root).unwrap();
        assert_eq!(
            grant.inputs(&[model.clone(), texture.clone()]).unwrap(),
            vec![model.clone(), texture.clone()]
        );
        assert!(grant.inputs(&[model.clone(), model]).is_err());
        assert!(grant.inputs(std::slice::from_ref(&outside)).is_err());
        let link = root.join("escape");
        symlink(&outside, &link).unwrap();
        assert!(grant.inputs(std::slice::from_ref(&link)).is_err());
        assert!(grant.destination(&link).is_err());
        let escape_dir = root.join("outside-folder");
        symlink(&temp.0, &escape_dir).unwrap();
        assert!(grant.destination(&escape_dir.join("out.glb")).is_err());
        assert_eq!(
            grant.destination(&nested.join("out.glb")).unwrap(),
            nested.join("out.glb")
        );
        assert!(grant.destination(&temp.0.join("out.glb")).is_err());
        fs::rename(&root, temp.0.join("previous")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(grant.destination(&root.join("changed.glb")).is_err());
    }
    #[test]
    fn refused_empty_remote_missing_and_oversized_grants() {
        let temp = Temp::new();
        assert!(FolderGrant::from_selected(Path::new("remote")).is_err());
        assert!(FolderGrant::from_selected(&temp.0.join("missing")).is_err());
        let file = temp.0.join("file");
        fs::write(&file, b"x").unwrap();
        assert!(FolderGrant::from_selected(&file).is_err());
        let grant = FolderGrant::from_selected(&temp.0).unwrap();
        assert!(grant.inputs(&[]).is_err());
        assert!(grant.inputs(&vec![file; 258]).is_err());
    }
    #[test]
    fn cancelled_and_stale_folder_requests_never_establish_authority_or_finish_twice() {
        let temp = Temp::new();
        assert!(accepted_folder(gtk::ResponseType::Cancel, true, Some(temp.0.clone())).is_err());
        assert!(accepted_folder(gtk::ResponseType::Accept, false, Some(temp.0.clone())).is_err());
        assert!(accepted_folder(gtk::ResponseType::Accept, true, None).is_err());
        assert!(accepted_folder(gtk::ResponseType::Accept, true, Some(temp.0.clone())).is_ok());
        let count = Rc::new(std::cell::Cell::new(0));
        let next = count.clone();
        let finish: Finish = Rc::new(RefCell::new(Some(Box::new(move |selection| {
            assert!(selection.is_none());
            next.set(next.get() + 1);
        }))));
        finish_once(&finish, None);
        finish_once(&finish, None);
        assert_eq!(count.get(), 1);
    }
    #[test]
    fn actual_readable_drop_keeps_nested_companion_paths_and_refuses_unrelated_roots() {
        let temp = Temp::new();
        let root = temp.0.join("granted");
        fs::create_dir_all(root.join("textures")).unwrap();
        let model = root.join("model.gltf");
        let texture = root.join("textures/image.png");
        let unrelated = temp.0.join("other.bin");
        for path in [&model, &texture, &unrelated] {
            fs::write(path, b"x").unwrap();
        }
        assert_eq!(
            accessible_local_drop(vec![model.clone(), texture.clone()]).unwrap(),
            vec![model.clone(), texture]
        );
        assert!(accessible_local_drop(vec![model.clone(), unrelated]).is_err());
        assert!(accessible_local_drop(vec![model.clone(), root.join("missing.bin")]).is_err());
        assert!(accessible_local_drop(vec![model.clone(), model]).is_err());
    }
    #[test]
    fn scoped_atomic_save_preserves_existing_destination_and_refuses_escape() {
        let temp = Temp::new();
        let root = temp.0.join("granted");
        fs::create_dir(&root).unwrap();
        let grant = FolderGrant::from_selected(&root).unwrap();
        let model = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../native-assets/assets/human/model.glb"),
        )
        .unwrap();
        let existing = root.join("existing.glb");
        fs::write(&existing, b"existing content").unwrap();
        assert!(
            crate::full_glb_export::write_new_seed_glb_scoped(&existing, &model, Some(&grant))
                .is_err()
        );
        assert_eq!(fs::read(&existing).unwrap(), b"existing content");
        let escaped = temp.0.join("outside.glb");
        assert!(crate::full_glb_export::write_selected_scoped(
            &escaped,
            &model,
            None,
            Some(&grant)
        )
        .is_err());
        assert!(!escaped.exists());
        let target = root.join("new.glb");
        crate::full_glb_export::write_new_seed_glb_scoped(&target, &model, Some(&grant)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), model);
        assert!(fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".m2m-save-")));
    }

    #[test]
    #[ignore = "requires an isolated real GTK desktop; never run on owner's active session"]
    fn actual_host_in_process_chooser_cancel_has_no_folder_stage() {
        assert!(!flatpak());
        gtk::init().unwrap();
        let parent = gtk::Window::new();
        let dialog = gtk::FileChooserDialog::new(
            Some("Exact host chooser"),
            Some(&parent),
            gtk::FileChooserAction::Open,
            &[
                ("Cancel", gtk::ResponseType::Cancel),
                ("Open", gtk::ResponseType::Accept),
            ],
        );
        let count = Rc::new(std::cell::Cell::new(0));
        let witness = count.clone();
        Browser::in_process(dialog.clone()).run(
            &gtk::Label::new(None),
            || panic!("ordinary chooser must bypass portal guard"),
            move |selection| {
                assert!(selection.is_none());
                witness.set(witness.get() + 1);
            },
        );
        dialog.response(gtk::ResponseType::Cancel);
        assert_eq!(count.get(), 1);
    }
}
