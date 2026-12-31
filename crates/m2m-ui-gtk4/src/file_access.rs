//! Flatpak-only two-stage file access. This layer does not construct or guess
//! document IDs. An accepted GTK SelectFolder is the only external directory
//! authority; actual portal availability and filesystem operations are still
//! required. Ordinary desktop keeps its original chooser type.
use crate::scoped_fs::{FolderGrant, ScopedDestination, ScopedInputs};
use gtk::{gio, prelude::*};
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
};
pub(crate) fn flatpak() -> bool {
    Path::new("/.flatpak-info").is_file()
}

// Unique nonreused tokens prevent stale cancellation from clearing a later
// scoped chooser. Accepted input/output carries its lease through worker I/O.
static ACTIVE: AtomicU64 = AtomicU64::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Debug)]
pub(crate) struct OperationLease(u64);
impl OperationLease {
    fn acquire() -> Result<Arc<Self>, String> {
        let mut current = NEXT.load(Ordering::Relaxed);
        let token = loop {
            let next = current
                .checked_add(1)
                .ok_or("File access transaction sequence exhausted")?;
            match NEXT.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break current,
                Err(observed) => current = observed,
            }
        };
        ACTIVE
            .compare_exchange(0, token, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Finish the current scoped file operation first")?;
        Ok(Arc::new(Self(token)))
    }
}
impl Drop for OperationLease {
    fn drop(&mut self) {
        let _ = ACTIVE.compare_exchange(self.0, 0, Ordering::AcqRel, Ordering::Acquire);
    }
}
#[derive(Debug, Clone)]
pub(crate) enum InputFiles {
    Host(Vec<PathBuf>),
    Scoped(ScopedInputs, Arc<OperationLease>),
}
impl InputFiles {
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        match self {
            Self::Host(paths) => paths.clone(),
            Self::Scoped(scope, _) => scope.paths(),
        }
    }
    pub(crate) fn scope(&self) -> Option<&ScopedInputs> {
        match self {
            Self::Host(_) => None,
            Self::Scoped(scope, _lease) => Some(scope),
        }
    }
}
#[derive(Debug, Clone)]
pub(crate) enum OutputFile {
    Host(PathBuf),
    Scoped(ScopedDestination, Arc<OperationLease>),
}
impl OutputFile {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Host(path) => path,
            Self::Scoped(destination, _) => destination.path(),
        }
    }
    pub(crate) fn scope(&self) -> Option<&ScopedDestination> {
        match self {
            Self::Host(_) => None,
            Self::Scoped(destination, _) => Some(destination),
        }
    }
    pub(crate) fn with_extension(&self, ext: &str) -> Result<Self, String> {
        match self {
            Self::Host(path) => {
                let mut path = path.clone();
                path.set_extension(ext);
                Ok(Self::Host(path))
            }
            Self::Scoped(destination, lease) => Ok(Self::Scoped(
                destination.with_extension(ext)?,
                lease.clone(),
            )),
        }
    }
}
/// An external URI is not a portal capability: only already-readable local
/// regular files are admitted. Pin the explicitly dropped model's parent
/// and exact selected file descriptors. Separate document IDs or symlink
/// escapes do not acquire a manufactured relative resource path.
pub(crate) fn checked_model_drop(paths: Vec<PathBuf>) -> Result<InputFiles, String> {
    if !flatpak() {
        return Ok(InputFiles::Host(paths));
    }
    let lease = OperationLease::acquire()?;
    accessible_local_drop(paths)
        .map(|scope| InputFiles::Scoped(scope, lease))
        .map_err(|error| format!("{error}. Use Choose folder to grant file access and select the model and companions."))
}
fn accessible_local_drop(paths: Vec<PathBuf>) -> Result<ScopedInputs, String> {
    if paths.is_empty() || paths.len() > 64 {
        return Err("Invalid dropped local file inventory".into());
    }
    let models = paths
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
    FolderGrant::from_selected(root)?.bind_inputs(&paths)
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
    parent: Option<gtk::Window>,
    inputs: Option<InputFiles>,
    output: Option<OutputFile>,
}
impl Selection {
    pub(crate) fn filter_name(&self) -> Option<&str> {
        self.filter_name.as_deref()
    }
    pub(crate) fn parent(&self) -> Option<gtk::Window> {
        self.parent.clone()
    }
    pub(crate) fn inputs(&self) -> Result<InputFiles, String> {
        self.inputs
            .clone()
            .ok_or_else(|| "No selected input files".into())
    }
    pub(crate) fn output(&self) -> Result<OutputFile, String> {
        self.output
            .clone()
            .ok_or_else(|| "No selected output filename".into())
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
            self.show_selection(None, None, current, finish, status);
            return;
        }
        if !current() || !matches!(&self.picker, Picker::Dialog(_)) {
            self.picker.close();
            finish_once(&finish, None);
            status.set_text("Operation changed; reopen the chooser");
            return;
        }
        let lease = match OperationLease::acquire() {
            Ok(lease) => lease,
            Err(error) => {
                self.picker.close();
                finish_once(&finish, None);
                status.set_text(&error);
                return;
            }
        };
        let title = if self.chooser.action() == gtk::FileChooserAction::Save {
            "Grant an export folder (new filename only)"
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
        let token = Rc::new(RefCell::new(Some(lease)));
        let keep = Rc::new(RefCell::new(Some(request.clone())));
        status.set_text("Choose a specific folder to grant file access");
        request.connect_response(move |d, response| {
            let browser = pending.borrow_mut().take();
            let Some(browser) = browser else { return; };
            let lease = token.borrow_mut().take();
            let Some(lease) = lease else { return; };
            let result = accepted_folder(response, current(), d.file().and_then(|f| f.path()))
                .and_then(|grant| {
                    if browser.chooser.set_current_folder(Some(&gio::File::for_path(grant.root())))
                        .map_err(|e| e.to_string())? {
                        Ok(grant)
                    } else {
                        Err("The selected directory could not be opened; grant an accessible folder".into())
                    }
                });
            d.destroy();
            keep.borrow_mut().take();
            match result {
                Ok(grant) => browser.show_selection(Some(grant), Some(lease), current.clone(), finish.clone(), status.clone()),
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
        lease: Option<Arc<OperationLease>>,
        current: Current,
        finish: Finish,
        status: gtk::Label,
    ) {
        let chooser = Rc::new(RefCell::new(Some(self.chooser)));
        let lease = Rc::new(RefCell::new(lease));
        let parent = self.parent.clone();
        let picker = Rc::new(RefCell::new(Some(self.picker)));
        let retained = picker.clone();
        let response = Rc::new(move |r: gtk::ResponseType| {
            if finish.borrow().is_none() {
                return;
            }
            let chooser = chooser.borrow_mut().take();
            let lease = lease.borrow_mut().take();
            let result = if r != gtk::ResponseType::Accept {
                Ok(None)
            } else if grant.is_some() && !current() {
                Err("Operation changed; reopen the chooser".to_owned())
            } else if let Some(chooser) = chooser {
                read_selection(&chooser, parent.clone(), grant.as_ref(), lease).map(Some)
            } else {
                Err("Chooser response no longer current".into())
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
    grant: Option<&FolderGrant>,
    lease: Option<Arc<OperationLease>>,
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
    let (inputs, output) = match (grant, lease) {
        (Some(grant), Some(lease)) if save => (
            None,
            Some(OutputFile::Scoped(
                grant.bind_destination(&paths[0])?,
                lease,
            )),
        ),
        (Some(grant), Some(lease)) => (
            Some(InputFiles::Scoped(grant.bind_inputs(&paths)?, lease)),
            None,
        ),
        (None, None) if !flatpak() && save => (None, Some(OutputFile::Host(paths[0].clone()))),
        (None, None) if !flatpak() => (Some(InputFiles::Host(paths)), None),
        _ => return Err("No current scoped folder capability".into()),
    };
    Ok(Selection {
        filter_name: chooser
            .filter()
            .and_then(|f| f.name())
            .map(|s| s.to_string()),
        parent,
        inputs,
        output,
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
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
        let selection = grant
            .bind_inputs(&[model.clone(), texture.clone()])
            .unwrap();
        assert_eq!(selection.paths(), vec![model.clone(), texture.clone()]);
        assert_eq!(selection.read(&texture, 64).unwrap(), b"x");
        assert!(grant.bind_inputs(&[model.clone(), model]).is_err());
        assert!(grant.bind_inputs(std::slice::from_ref(&outside)).is_err());
        let link = root.join("escape");
        symlink(&outside, &link).unwrap();
        assert!(grant.bind_inputs(std::slice::from_ref(&link)).is_err());
        assert!(grant.bind_destination(&link).is_err());
        let escape_dir = root.join("outside-folder");
        symlink(&temp.0, &escape_dir).unwrap();
        assert!(grant.bind_destination(&escape_dir.join("out.glb")).is_err());
        assert_eq!(
            grant
                .bind_destination(&nested.join("out.glb"))
                .unwrap()
                .path(),
            nested.join("out.glb")
        );
        assert!(grant.bind_destination(&temp.0.join("out.glb")).is_err());
        fs::rename(&root, temp.0.join("previous")).unwrap();
        fs::create_dir(&root).unwrap();
        assert!(grant.bind_destination(&root.join("changed.glb")).is_err());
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
        assert!(grant.bind_inputs(&[]).is_err());
        assert!(grant.bind_inputs(&vec![file; 258]).is_err());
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
            accessible_local_drop(vec![model.clone(), texture.clone()])
                .unwrap()
                .paths(),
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
        assert!(grant.bind_destination(&existing).is_err());
        let appeared = root.join("appeared.glb");
        let target = grant.bind_destination(&appeared).unwrap();
        fs::write(&appeared, b"racing content").unwrap();
        assert!(target.write_atomic(&model).is_err());
        assert_eq!(fs::read(&appeared).unwrap(), b"racing content");
        assert!(grant.bind_destination(&temp.0.join("outside.glb")).is_err());
        let target = root.join("new.glb");
        grant
            .bind_destination(&target)
            .unwrap()
            .write_atomic(&model)
            .unwrap();
        assert_eq!(fs::read(&target).unwrap(), model);
        assert!(fs::read_dir(&root).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".m2m-save-")));
    }
    #[test]
    fn scoped_worker_refuses_parent_or_input_swaps_after_selection() {
        let temp = Temp::new();
        let root = temp.0.join("grant");
        let nested = root.join("subdir");
        fs::create_dir_all(&nested).unwrap();
        let source = nested.join("model.gltf");
        fs::write(&source, b"authorised").unwrap();
        let outside = temp.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("model.gltf"), b"unrelated").unwrap();
        let grant = FolderGrant::from_selected(&root).unwrap();
        let inputs = grant.bind_inputs(std::slice::from_ref(&source)).unwrap();
        assert_eq!(inputs.read(&source, 64).unwrap(), b"authorised");
        let dest = nested.join("new.glb");
        let output = grant.bind_destination(&dest).unwrap();
        fs::rename(&source, nested.join("original.gltf")).unwrap();
        fs::write(&source, b"replacement").unwrap();
        assert!(inputs.read(&source, 64).is_err());
        fs::remove_file(&source).unwrap();
        fs::rename(nested.join("original.gltf"), &source).unwrap();
        fs::rename(&nested, root.join("previous")).unwrap();
        symlink(&outside, &nested).unwrap();
        assert!(inputs.read(&source, 64).is_err());
        assert!(output.write_atomic(b"never publish").is_err());
        assert!(!outside.join("new.glb").exists());
    }
    static LEASE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn actual_scoped_glb_and_nested_gltf_worker_snapshot_and_format_save() {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let _serial = LEASE_TEST.lock().unwrap();
        let lease = OperationLease::acquire().unwrap();
        let temp = Temp::new();
        let root = temp.0.join("granted");
        fs::create_dir_all(root.join("nested")).unwrap();
        let raw = fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../native-assets/assets/human/model.glb"),
        )
        .unwrap();
        let model = root.join("original.glb");
        fs::write(&model, &raw).unwrap();
        let grant = FolderGrant::from_selected(&root).unwrap();
        let files = InputFiles::Scoped(
            grant.bind_inputs(std::slice::from_ref(&model)).unwrap(),
            lease.clone(),
        );
        let imported = crate::import_scene::ImportedModel::open_input_files(&files, false).unwrap();
        assert_eq!(imported.path, model);
        assert_ne!(imported.preview_path(), model);
        assert_eq!(fs::read(imported.preview_path()).unwrap(), raw);
        let mut gltf: serde_json::Value =
            serde_json::from_slice(&crate::full_glb_export::gltf_json(&raw).unwrap()).unwrap();
        let data = gltf["buffers"][0]["uri"]
            .as_str()
            .unwrap()
            .split_once(',')
            .unwrap()
            .1;
        let bin = STANDARD.decode(data).unwrap();
        gltf["buffers"][0]["uri"] = serde_json::json!("nested/mesh.bin");
        let text = root.join("external.gltf");
        let companion = root.join("nested/mesh.bin");
        fs::write(&text, serde_json::to_vec(&gltf).unwrap()).unwrap();
        fs::write(&companion, &bin).unwrap();
        let selected = InputFiles::Scoped(
            grant
                .bind_inputs(&[text.clone(), companion.clone()])
                .unwrap(),
            lease.clone(),
        );
        let contained =
            crate::import_scene::ImportedModel::open_input_files(&selected, false).unwrap();
        assert_eq!(contained.stats, imported.stats);
        let missing = InputFiles::Scoped(
            grant.bind_inputs(std::slice::from_ref(&text)).unwrap(),
            lease.clone(),
        );
        assert!(crate::import_scene::ImportedModel::open_input_files(&missing, false).is_err());
        fs::write(&companion, b"changed after admission").unwrap();
        assert!(crate::import_scene::ImportedModel::open_input_files(&selected, false).is_err());
        let target = OutputFile::Scoped(
            grant.bind_destination(&root.join("export.glb")).unwrap(),
            lease,
        );
        let target = target.with_extension("gltf").unwrap();
        crate::full_glb_export::write_selected_output(&target, &raw, None).unwrap();
        assert!(crate::full_glb_export::write_selected_output(&target, &raw, None).is_err());
        assert_eq!(
            fs::read(target.path()).unwrap(),
            crate::full_glb_export::gltf_json(&raw).unwrap()
        );
    }
    #[test]
    fn unique_scoped_operation_lease_cannot_be_released_by_previous_token() {
        let _serial = LEASE_TEST.lock().unwrap();
        let first = OperationLease::acquire().unwrap();
        let worker = first.clone();
        drop(first);
        assert!(OperationLease::acquire().is_err());
        let old_token = worker.0;
        drop(worker);
        let next = OperationLease::acquire().unwrap();
        assert_ne!(old_token, next.0);
        assert!(ACTIVE
            .compare_exchange(old_token, 0, Ordering::AcqRel, Ordering::Acquire)
            .is_err());
        assert!(OperationLease::acquire().is_err());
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
