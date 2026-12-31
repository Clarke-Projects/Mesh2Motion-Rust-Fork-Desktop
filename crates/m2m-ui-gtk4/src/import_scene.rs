//! Normal native model ingest for both rigging tabs. The existing bounded
//! Rust GLB scene and normal FBX editor route own decoding and validation.
//! Keep the complete source data; never substitute flattened preview geometry
//! for the authoritative import. File IO accepts only the user-selected path.
use m2m_fbx_transfer::editor_route::EditorFbxScene;
use m2m_glb_scene::{decode, ImportLimits};
use m2m_scene::{Affine64, NodeId, ValidatedScene};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};
const MAX_INPUT: u64 = 64 * 1024 * 1024;
/// This is the interactive local desktop import policy, not the managed
/// network/import size limits. Keep the GLB 64 MiB input cap and all other
/// strict scene quotas; allow full-resolution authored 8K textures within
/// the shared native renderer aggregate budget.
pub(crate) fn desktop_glb_limits() -> ImportLimits {
    let mut limits = ImportLimits::default();
    limits.scene.image_pixels =
        mesh2motion_rust_fork_desktop_wgpu_renderer::DESKTOP_IMAGE_PIXEL_LIMIT;
    limits
}
#[derive(Debug)]
pub enum SourceScene {
    Glb(ValidatedScene),
    Fbx(EditorFbxScene),
}
#[derive(Debug, Clone, PartialEq)]
pub struct ModelStats {
    pub nodes: usize,
    pub meshes: usize,
    pub triangles: usize,
    pub skins: usize,
    pub bones: usize,
    pub animations: usize,
    pub bounds: [[f64; 3]; 2],
}
#[derive(Debug)]
pub struct ImportedModel {
    pub path: PathBuf,
    contained: Option<crate::remix_core::PrivateClip>,
    nonordinary_fbx: Option<m2m_fbx_transfer::editor_route::AuthenticatedRetargetFbx>,
    material_source_fbx: Option<m2m_fbx_transfer::editor_route::AuthenticatedOrdinaryMaterialFbx>,
    pub selected_paths: Vec<PathBuf>,
    pub source: SourceScene,
    pub stats: ModelStats,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ImportBone {
    pub id: u32,
    pub name: String,
    pub parent: Option<u32>,
    pub world: Affine64,
}
#[derive(Clone, Debug)]
pub struct MeshData {
    pub positions: Vec<[f64; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
}
pub(crate) fn read(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let m = f.metadata().map_err(|e| e.to_string())?;
    if !m.is_file() || m.len() == 0 || m.len() > max {
        return Err("Model file is empty, not regular, or exceeds input budget".into());
    }
    let mut b = Vec::new();
    f.take(max + 1)
        .read_to_end(&mut b)
        .map_err(|e| e.to_string())?;
    if b.len() as u64 > max {
        return Err("Model file grew beyond budget".into());
    }
    Ok(b)
}
fn update_bounds(bounds: &mut [[f64; 3]; 2], p: [f64; 3]) -> Result<(), String> {
    if !p.iter().all(|v| v.is_finite()) {
        return Err("Nonfinite model bounds".into());
    }
    for (i, v) in p.into_iter().enumerate() {
        bounds[0][i] = bounds[0][i].min(v);
        bounds[1][i] = bounds[1][i].max(v);
    }
    Ok(())
}
pub(crate) fn fbx_world(g: &m2m_fbx_transfer::StaticTransfer) -> Result<Vec<Affine64>, String> {
    let mut out = vec![None; g.nodes.len()];
    for index in 0..g.nodes.len() {
        let mut chain = Vec::new();
        let mut active = HashSet::new();
        let mut current = Some(index);
        let mut base = Affine64::IDENTITY;
        while let Some(n) = current {
            if let Some(m) = out.get(n).ok_or("FBX node index")? {
                base = *m;
                break;
            }
            if !active.insert(n) {
                return Err("FBX node cycle".into());
            }
            let node = g.nodes.get(n).ok_or("FBX node missing")?;
            chain.push(n);
            current = node.parent;
        }
        for n in chain.into_iter().rev() {
            base = base.compose(Affine64(g.nodes[n].local));
            if !base.finite() {
                return Err("Nonfinite FBX transform".into());
            }
            out[n] = Some(base);
        }
    }
    out.into_iter()
        .map(|m| m.ok_or_else(|| "Missing FBX world transform".into()))
        .collect()
}
fn stats(source: &SourceScene) -> Result<ModelStats, String> {
    let mut b = [[f64::INFINITY; 3], [f64::NEG_INFINITY; 3]];
    let (nodes, meshes, triangles, skins, bones, animations) = match source {
        SourceScene::Glb(scene) => {
            let s = scene.scene();
            let mut triangles = 0usize;
            for (node_index, node) in s.nodes.iter().enumerate() {
                let Some(ins) = &node.instance else { continue };
                let mat = scene
                    .geometry_world(NodeId::new(node_index as u32))
                    .ok_or("GLB geometry transform")?;
                for p in &s.meshes[ins.mesh.index()].primitives {
                    let mesh = &s.primitives[p.index()];
                    triangles = triangles
                        .checked_add(mesh.triangles.len())
                        .ok_or("Triangle count overflow")?;
                    for (i, &v) in mesh.positions.iter().enumerate() {
                        let v = if ins.binding.is_none() && !mesh.morph_targets.is_empty() {
                            scene
                                .morph_point(NodeId::new(node_index as u32), *p, i)
                                .map_err(|e| e.to_string())?
                        } else {
                            v
                        };
                        update_bounds(&mut b, mat.transform_point(v))?;
                    }
                }
            }
            let bones = s
                .skins
                .iter()
                .flat_map(|x| x.joints.iter())
                .collect::<HashSet<_>>()
                .len();
            (
                s.nodes.len(),
                s.meshes.len(),
                triangles,
                s.skins.len(),
                bones,
                s.clips.len(),
            )
        }
        SourceScene::Fbx(fbx) => {
            let geo = fbx.geometry();
            let world = fbx_world(geo)?;
            let mut triangles = 0usize;
            for (i, n) in geo.nodes.iter().enumerate() {
                let Some(mesh) = n.mesh else { continue };
                let t = world[i].compose(Affine64(
                    n.geometry_to_node
                        .ok_or("FBX geometry attachment missing")?,
                ));
                let source_mesh = geo.meshes.get(mesh).ok_or("FBX mesh missing")?;
                for p in &source_mesh.primitives {
                    if p.positions.len() % 3 != 0 {
                        return Err("FBX triangle extent".into());
                    }
                    triangles = triangles
                        .checked_add(p.positions.len() / 3)
                        .ok_or("Triangle count overflow")?;
                    for (i, &v) in p.positions.iter().enumerate() {
                        let v = if let Some(weights) = &source_mesh.default_morph_weights {
                            if weights.len() != p.morph_targets.len() {
                                return Err("Source morph extent".into());
                            }
                            m2m_scene::evaluate_morph_deltas(
                                v,
                                weights
                                    .iter()
                                    .zip(&p.morph_targets)
                                    .map(|(&w, m)| (w, m.positions.as_ref().map(|r| r[i]))),
                            )
                            .ok_or("Nonfinite source morph bounds")?
                        } else {
                            v
                        };
                        update_bounds(&mut b, t.transform_point(v))?;
                    }
                }
            }
            let (skins, bones, animations) = match fbx {
                EditorFbxScene::Skin(s) => (
                    s.bindings.len(),
                    s.bindings
                        .iter()
                        .flat_map(|s| s.joints.iter())
                        .collect::<HashSet<_>>()
                        .len(),
                    s.clips.len(),
                ),
                EditorFbxScene::GenericStatic(s) => (0, 0, s.clips.len()),
                _ => (0, 0, 0),
            };
            (
                geo.nodes.len(),
                geo.meshes.len(),
                triangles,
                skins,
                bones,
                animations,
            )
        }
    };
    if triangles == 0 || !b.iter().flatten().all(|v| v.is_finite()) {
        return Err("No usable source mesh geometry".into());
    }
    Ok(ModelStats {
        nodes,
        meshes,
        triangles,
        skins,
        bones,
        animations,
        bounds: b,
    })
}
pub(crate) struct SelectedInputs {
    pub path: PathBuf,
    pub absolute: PathBuf,
    pub extension: String,
    pub resources: std::collections::BTreeMap<String, Vec<u8>>,
    scoped_raw: Option<Vec<u8>>,
    scoped: bool,
}
impl SelectedInputs {
    pub(crate) fn model_bytes(&mut self, max: u64) -> Result<Vec<u8>, String> {
        if self.scoped {
            let raw = self.scoped_raw.take().ok_or("Scoped source bytes already consumed")?;
            if raw.is_empty() || raw.len() as u64 > max {
                return Err("Scoped model exceeds input bounds".into());
            }
            Ok(raw)
        } else {
            // Host route retains its original path-based read.
            read(&self.absolute, max)
        }
    }
}
pub(crate) fn selected_inputs(paths: &[PathBuf]) -> Result<SelectedInputs, String> {
    use std::collections::BTreeMap;
    if paths.is_empty() || paths.len() > 257 {
        return Err("Select one model and its explicit local resources".into());
    }
    let ext = |p: &Path| {
        p.extension()
            .and_then(|v| v.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    let models = paths
        .iter()
        .filter(|p| matches!(ext(p).as_str(), "glb" | "gltf" | "fbx"))
        .collect::<Vec<_>>();
    if models.len() != 1 {
        return Err("Select exactly one FBX, GLB or glTF model".into());
    }
    let path = models[0];
    let absolute = path.canonicalize().map_err(|e| e.to_string())?;
    let parent = absolute
        .parent()
        .ok_or("Selected model directory missing")?;
    let mut selected = BTreeMap::new();
    let mut total = 0usize;
    for p in paths.iter().filter(|p| *p != path) {
        let c = p.canonicalize().map_err(|e| e.to_string())?;
        let name = c
            .strip_prefix(parent)
            .map_err(|_| "Select companion files within the model directory")?
            .to_str()
            .ok_or("Invalid companion filename")?
            .replace('\\', "/");
        let bytes = read(&c, MAX_INPUT)?;
        total = total
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_INPUT as usize)
            .ok_or("Selected companion budget exceeded")?;
        if selected.insert(name, bytes).is_some() {
            return Err("Duplicate selected resource name".into());
        }
    }
    Ok(SelectedInputs {
        path: path.to_path_buf(),
        absolute,
        extension: ext(path),
        resources: selected,
        scoped_raw: None,
        scoped: false,
    })
}
/// The exact admitted logical companion names are used as resource keys;
/// actual reads are bounded descriptor snapshots, never reopened by path.
pub(crate) fn selected_inputs_for(files: &crate::file_access::InputFiles) -> Result<SelectedInputs, String> {
    let paths = files.paths();
    let Some(scope) = files.scope() else { return selected_inputs(&paths); };
    if paths.is_empty() || paths.len() > 257 {
        return Err("Select one model and its explicit local resources".into());
    }
    let ext = |p: &Path| p.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    let models = paths.iter().filter(|p| matches!(ext(p).as_str(), "glb" | "gltf" | "fbx")).collect::<Vec<_>>();
    if models.len() != 1 {
        return Err("Select exactly one FBX, GLB or glTF model".into());
    }
    let path = models[0];
    let parent = path.parent().ok_or("Selected model directory missing")?;
    let mut resources = std::collections::BTreeMap::new();
    let mut total = 0usize;
    for companion in paths.iter().filter(|p| *p != path) {
        let logical = companion.strip_prefix(parent).map_err(|_| "Select companion files within the model directory")?
            .to_str().ok_or("Invalid companion filename")?;
        if logical.contains('\\') { return Err("A scoped companion filename cannot contain a literal backslash".into()); }
        let name = logical.to_owned();
        let bytes = scope.read(companion, MAX_INPUT)?;
        total = total.checked_add(bytes.len()).filter(|n| *n <= MAX_INPUT as usize)
            .ok_or("Selected companion budget exceeded")?;
        if resources.insert(name, bytes).is_some() { return Err("Duplicate selected resource name".into()); }
    }
    let extension = ext(path);
    let max = if extension == "fbx" { m2m_fbx_transfer::MAX_INPUT as u64 } else { MAX_INPUT };
    let raw = scope.read(path, max)?;
    Ok(SelectedInputs { path: path.clone(), absolute: path.clone(), extension, resources, scoped_raw: Some(raw), scoped: true })
}
pub(crate) fn fbx_request(
    raw: Vec<u8>,
    selected: std::collections::BTreeMap<String, Vec<u8>>,
) -> Vec<u8> {
    if selected.is_empty() {
        return raw;
    }
    let mut b = b"M2FBXDEP".to_vec();
    for n in [1u32, raw.len() as u32, selected.len() as u32] {
        b.extend(n.to_le_bytes());
    }
    b.extend(raw);
    for (name, data) in selected {
        b.extend((name.len() as u32).to_le_bytes());
        b.extend((data.len() as u32).to_le_bytes());
        b.extend(name.as_bytes());
        b.extend(data);
    }
    b
}
impl ImportedModel {
    pub fn open(path: &Path) -> Result<Self, String> {
        Self::open_selected(&[path.to_path_buf()])
    }
    pub fn open_selected(paths: &[PathBuf]) -> Result<Self, String> {
        Self::open_selected_for(paths, false)
    }
    /// The explicit target rig/Retarget entry point alone may receive a
    /// source-validated schema-4 FBX. Other rigging and animation routes stay
    /// on the ordinary import API.
    pub fn open_selected_for_retarget(paths: &[PathBuf]) -> Result<Self, String> {
        Self::open_selected_for(paths, true)
    }
    pub fn nonordinary_fbx(
        &self,
    ) -> Option<&m2m_fbx_transfer::editor_route::AuthenticatedRetargetFbx> {
        self.nonordinary_fbx.as_ref()
    }
    pub fn material_source_fbx(
        &self,
    ) -> Option<&m2m_fbx_transfer::editor_route::AuthenticatedOrdinaryMaterialFbx> {
        self.material_source_fbx.as_ref()
    }
    pub fn layered_fbx(
        &self,
    ) -> Option<&m2m_fbx_transfer::editor_route::AuthenticatedOrdinaryMaterialFbx> {
        self.material_source_fbx().filter(|a| a.is_layered())
    }
    pub fn can_convert_direct_material_to_glb(&self) -> bool {
        match &self.source {
            SourceScene::Fbx(EditorFbxScene::Skin(s)) => {
                s.legacy_materials.as_ref().is_some_and(|m| {
                    m.layered_resources.is_none()
                        && m.texture_views.iter().all(|v| {
                            if v.slot == "specularMap"
                                && m.materials.get(v.material).is_some_and(|m| m.lambert)
                            {
                                return false;
                            }
                            matches!(
                                v.slot,
                                "map" | "normalMap" | "aoMap" | "specularMap" | "emissiveMap"
                            )
                        })
                })
            }
            _ => false,
        }
    }
    pub fn requires_source_fbx(&self) -> bool {
        self.nonordinary_fbx.is_some() || self.material_source_fbx.is_some()
    }
    fn open_selected_for(paths: &[PathBuf], retarget: bool) -> Result<Self, String> {
        Self::open_inputs(selected_inputs(paths)?, paths.to_vec(), retarget, false)
    }
    pub(crate) fn open_input_files(files: &crate::file_access::InputFiles, retarget: bool) -> Result<Self, String> {
        Self::open_inputs(selected_inputs_for(files)?, files.paths(), retarget, files.scope().is_some())
    }
    fn open_inputs(mut inputs: SelectedInputs, paths: Vec<PathBuf>, retarget: bool, scoped: bool) -> Result<Self, String> {
        let path = inputs.path.clone();
        let extension = inputs.extension.clone();
        let selected = std::mem::take(&mut inputs.resources);
        let mut contained = None;
        let mut nonordinary_fbx = None;
        let mut material_source_fbx = None;
        let source = match extension.as_str() {
            "glb" => {
                if !selected.is_empty() {
                    return Err(
                        "GLB must be contained; extra selected resources are not consumed".into(),
                    );
                }
                let bytes = inputs.model_bytes(MAX_INPUT)?;
                let scene =
                    decode(&bytes, &desktop_glb_limits()).map_err(|e| format!("GLB: {e}"))?;
                // Preview and export operate on the exact accepted bytes, not a
                // potentially modified original file reopened after validation.
                contained = Some(crate::remix_core::PrivateClip::new(&bytes)?);
                SourceScene::Glb(scene)
            }
            "gltf" => {
                let bytes = crate::gltf_ingress::contain(&inputs.model_bytes(MAX_INPUT)?, &selected)?;
                let scene = decode(&bytes, &desktop_glb_limits())
                    .map_err(|e| format!("Contained glTF: {e}"))?;
                contained = Some(crate::remix_core::PrivateClip::new(&bytes)?);
                SourceScene::Glb(scene)
            }
            "fbx" => {
                let raw = inputs.model_bytes(m2m_fbx_transfer::MAX_INPUT as u64)?;
                if scoped {
                    // The imported FBX may be reopened for preview/export.
                    // Preserve exact original accepted bytes privately, never
                    // reopen a path from an expired/replaced portal grant.
                    contained = Some(crate::remix_core::PrivateClip::new_for_import(
                        &raw, m2m_document::managed_glb::ManagedImportFormat::Fbx,
                    )?);
                }
                let request = fbx_request(raw, selected);
                if retarget {
                    match m2m_fbx_transfer::editor_route::decode_native_retarget_request(&request) {
                        Ok(source) => {
                            nonordinary_fbx = source.nonordinary;
                            material_source_fbx = source.material_source;
                            SourceScene::Fbx(source.scene)
                        }
                        Err(m2m_fbx_transfer::TransferError::Unsupported(
                            "animated morph weights require the dynamic native morph evaluator",
                        )) => {
                            let dto=m2m_fbx_transfer::editor_route::decode_native_animated_source_request(&request).map_err(|e|format!("FBX source animation: {e}"))?;
                            SourceScene::Fbx(EditorFbxScene::Skin(dto))
                        }
                        Err(e) => return Err(format!("FBX: {e}")),
                    }
                } else {
                    let model = m2m_fbx_transfer::editor_route::decode_native_static_editor_request(
                        &request,
                    );
                    SourceScene::Fbx(model.map_err(|e| format!("FBX: {e}"))?)
                }
            }
            _ => return Err("Select an FBX, GLB or glTF model".into()),
        };
        let stats = stats(&source)?;
        Ok(Self {
            path: path.to_path_buf(),
            contained,
            nonordinary_fbx,
            material_source_fbx,
            source,
            stats,
            selected_paths: paths,
        })
    }
    /// Explicit new-rig import: remove authored skin and animation references
    /// only from a new private GLB snapshot. Mesh attributes, node transforms,
    /// material resources and morph defaults remain exact. Compressed backing
    /// views are materialized only in this private editable snapshot.
    /// The original input and its original nine (or other) takes are untouched.
    pub fn into_geometry_for_rerig(mut self) -> Result<Self, String> {
        if self.stats.skins == 0 {
            return Ok(self);
        }
        if !matches!(&self.source, SourceScene::Glb(_)) {
            return Err(
                "Re-rigging authored FBX skins is not yet qualified; use Your Rigged Model".into(),
            );
        }
        let bytes = read(self.preview_path(), MAX_INPUT)?;
        let (mut doc, bin) = m2m_glb::materialize_contained_glb(&bytes, MAX_INPUT as usize)
            .map_err(|e| e.to_string())?;
        let root = doc.as_object_mut().ok_or("Malformed GLB document")?;
        root.remove("skins");
        root.remove("animations");
        if let Some(nodes) = root.get_mut("nodes") {
            for node in nodes.as_array_mut().ok_or("Malformed GLB nodes")? {
                node.as_object_mut()
                    .ok_or("Malformed GLB node")?
                    .remove("skin");
            }
        }
        if let Some(meshes) = root.get_mut("meshes") {
            for mesh in meshes.as_array_mut().ok_or("Malformed GLB meshes")? {
                for primitive in mesh["primitives"]
                    .as_array_mut()
                    .ok_or("Malformed GLB primitives")?
                {
                    let attributes = primitive["attributes"]
                        .as_object_mut()
                        .ok_or("Malformed GLB attributes")?;
                    attributes.retain(|name, _| {
                        !name.starts_with("JOINTS_") && !name.starts_with("WEIGHTS_")
                    });
                }
            }
        }
        let private_bytes = crate::full_glb_export::encode(&doc, &bin)?;
        let scene = decode(&private_bytes, &desktop_glb_limits())
            .map_err(|e| format!("Re-rig geometry copy: {e}"))?;
        let source = SourceScene::Glb(scene);
        let new_stats = stats(&source)?;
        if new_stats.skins != 0
            || new_stats.animations != 0
            || new_stats.triangles != self.stats.triangles
            || new_stats.meshes != self.stats.meshes
        {
            return Err("Re-rig geometry inventory changed unexpectedly".into());
        }
        self.contained = Some(crate::remix_core::PrivateClip::new(&private_bytes)?);
        self.source = source;
        self.stats = new_stats;
        Ok(self)
    }
    /// Retain the exact session-owned raw FBX until the accepted model is dropped.
    /// GLB already owns a separate snapshot created by the native loader.
    pub(crate) fn retain_managed_source(
        &mut self,
        private: crate::remix_core::PrivateClip,
    ) -> Result<(), String> {
        if self.path != private.path() {
            return Err("Managed model source path changed during admission".into());
        }
        if matches!(&self.source, SourceScene::Fbx(_)) {
            self.contained = Some(private);
        }
        Ok(())
    }
    pub fn preview_path(&self) -> &Path {
        self.contained
            .as_ref()
            .map(|f| f.path())
            .unwrap_or(&self.path)
    }
    /// Actual source joint graph for the native retarget mapper. Imported
    /// skeletons can contain non-bone ancestors; traverse to the nearest actual
    /// declared joint without fabricating a parent. Refuse ambiguous joint names.
    pub fn bones(&self) -> Result<Vec<ImportBone>, String> {
        let (names, parents, world, joints) = match &self.source {
            SourceScene::Glb(data) => {
                let s = data.scene();
                let names = s.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>();
                let parents = s
                    .nodes
                    .iter()
                    .map(|n| n.parent.map(|p| p.index()))
                    .collect::<Vec<_>>();
                let world = (0..s.nodes.len())
                    .map(|i| {
                        data.world(NodeId::new(i as u32))
                            .ok_or("Missing actual node world")
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let joints = s
                    .skins
                    .iter()
                    .flat_map(|s| s.joints.iter().map(|n| n.index()))
                    .collect::<HashSet<_>>();
                (names, parents, world, joints)
            }
            SourceScene::Fbx(fbx) => {
                let geo = fbx.geometry();
                let EditorFbxScene::Skin(s) = fbx else {
                    return Err("FBX has no admitted skin binding".into());
                };
                let names = geo.nodes.iter().map(|n| n.name.clone()).collect::<Vec<_>>();
                let parents = geo.nodes.iter().map(|n| n.parent).collect::<Vec<_>>();
                let world = fbx_world(geo)?;
                let joints = s
                    .bindings
                    .iter()
                    .flat_map(|b| b.joints.iter().copied())
                    .collect::<HashSet<_>>();
                (names, parents, world, joints)
            }
        };
        if joints.is_empty() {
            return Err("Source has no actual skin joints".into());
        }
        let mut sorted = joints.iter().copied().collect::<Vec<_>>();
        sorted.sort_unstable();
        let mut out = Vec::new();
        let mut used = HashSet::new();
        for i in sorted {
            let name = names.get(i).ok_or("Joint name out of bounds")?.clone();
            if name.is_empty() || !used.insert(name.clone()) {
                return Err("Ambiguous or missing joint name".into());
            }
            let mut parent = parents.get(i).copied().flatten();
            let mut seen = HashSet::new();
            while let Some(p) = parent {
                if !seen.insert(p) {
                    return Err("Joint parent cycle".into());
                }
                if joints.contains(&p) {
                    break;
                }
                parent = parents.get(p).copied().flatten();
            }
            out.push(ImportBone {
                id: u32::try_from(i).map_err(|_| "Joint index overflow")?,
                name,
                parent: parent.map(|p| p as u32),
                world: *world.get(i).ok_or("Joint world missing")?,
            });
        }
        Ok(out)
    }
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn unit(v: [f64; 3]) -> Result<[f64; 3], String> {
    let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    if !len.is_finite() || len <= 1e-14 {
        return Err("Degenerate source triangle or normal".into());
    }
    Ok(v.map(|x| x / len))
}
pub(crate) fn reflected_affine(world: Affine64) -> Result<bool, String> {
    let [a, d, g, b, e, h, c, f, i, ..] = world.0;
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if !det.is_finite() || det == 0. {
        return Err("Singular or nonfinite geometric orientation".into());
    }
    Ok(det < 0.)
}
fn normal(world: Affine64, n: [f64; 3]) -> Result<[f64; 3], String> {
    let m = world.inverse().ok_or("Singular preview transform")?.0;
    unit([
        m[0] * n[0] + m[1] * n[1] + m[2] * n[2],
        m[3] * n[0] + m[4] * n[1] + m[5] * n[2],
        m[6] * n[0] + m[7] * n[1] + m[8] * n[2],
    ])
}
fn append_triangle(
    mesh: &mut MeshData,
    points: [[f64; 3]; 3],
    normals: Option<[[f64; 3]; 3]>,
) -> Result<(), String> {
    if mesh.positions.len() > 1_000_000 - 3 {
        return Err("Native geometry preview exceeds vertex budget".into());
    }
    let n = if let Some(n) = normals {
        n
    } else {
        [unit(cross(sub(points[1], points[0]), sub(points[2], points[0])))?; 3]
    };
    let start = u32::try_from(mesh.positions.len()).map_err(|_| "Vertex extent")?;
    mesh.positions.extend(points);
    mesh.normals.extend(n);
    mesh.triangles.push([start, start + 1, start + 2]);
    Ok(())
}
impl ImportedModel {
    /// Exact world-space geometry-only view for the rigging workbench. Source
    /// materials, attributes and topology are retained intact in `source`, not
    /// replaced by this expanded render adapter. Export must independently
    /// qualify preservation of all source properties.
    pub fn geometry_preview(&self) -> Result<MeshData, String> {
        let mut mesh = MeshData {
            positions: vec![],
            normals: vec![],
            triangles: vec![],
        };
        match &self.source {
            SourceScene::Glb(scene) => {
                let s = scene.scene();
                for (i, node) in s.nodes.iter().enumerate() {
                    let Some(ins) = &node.instance else { continue };
                    let t = scene
                        .geometry_world(NodeId::new(i as u32))
                        .ok_or("GLB geometry transform")?;
                    let reflected = reflected_affine(t)?;
                    for p in &s.meshes[ins.mesh.index()].primitives {
                        let source = &s.primitives[p.index()];
                        for tri in &source.triangles {
                            let mut corner = tri.map(|c| c as usize);
                            if reflected {
                                corner.swap(1, 2);
                            }
                            let points = corner.map(|c| {
                                t.transform_point(
                                    source.positions[source.corner_to_position[c] as usize],
                                )
                            });
                            let normals = if let Some(values) = &source.corner_normals {
                                Some([
                                    normal(t, values[corner[0]])?,
                                    normal(t, values[corner[1]])?,
                                    normal(t, values[corner[2]])?,
                                ])
                            } else {
                                None
                            };
                            append_triangle(&mut mesh, points, normals)?;
                        }
                        // glTF unreferenced source attribute rows remain vertices
                        // without triangles. No face normal exists if the source
                        // omitted normals; match the zero unreferenced row.
                        for c in source.unreferenced_corners() {
                            if mesh.positions.len() >= 1_000_000 {
                                return Err("Native geometry preview exceeds vertex budget".into());
                            }
                            let p = t.transform_point(
                                source.positions[source.corner_to_position[c] as usize],
                            );
                            if p.iter().any(|v| !v.is_finite()) {
                                return Err("Nonfinite unreferenced source position".into());
                            }
                            let n = source
                                .corner_normals
                                .as_ref()
                                .map_or(Ok([0.; 3]), |v| normal(t, v[c]))?;
                            mesh.positions.push(p);
                            mesh.normals.push(n);
                        }
                    }
                }
            }
            SourceScene::Fbx(fbx) => {
                let geo = fbx.geometry();
                let world = fbx_world(geo)?;
                for (i, node) in geo.nodes.iter().enumerate() {
                    let Some(m) = node.mesh else { continue };
                    let t = world[i].compose(Affine64(
                        node.geometry_to_node
                            .ok_or("FBX geometry attachment missing")?,
                    ));
                    let reflected = reflected_affine(t)?;
                    let order = if reflected { [0, 2, 1] } else { [0, 1, 2] };
                    for p in &geo.meshes.get(m).ok_or("FBX mesh missing")?.primitives {
                        for (j, tri) in p.positions.as_chunks::<3>().0.iter().enumerate() {
                            let pts = order.map(|i| t.transform_point(tri[i]));
                            let n = if let Some(values) = &p.normals {
                                let at = j * 3;
                                Some([
                                    normal(
                                        t,
                                        *values.get(at + order[0]).ok_or("FBX normal extent")?,
                                    )?,
                                    normal(
                                        t,
                                        *values.get(at + order[1]).ok_or("FBX normal extent")?,
                                    )?,
                                    normal(
                                        t,
                                        *values.get(at + order[2]).ok_or("FBX normal extent")?,
                                    )?,
                                ])
                            } else {
                                None
                            };
                            append_triangle(&mut mesh, pts, n)?;
                        }
                    }
                }
            }
        }
        if mesh.triangles.is_empty() {
            return Err("No triangles for native geometry preview".into());
        }
        Ok(mesh)
    }
}

impl ImportedModel {
    pub fn node_parent(&self, index: usize) -> Result<Option<usize>, String> {
        match &self.source {
            SourceScene::Glb(scene) => Ok(scene
                .scene()
                .nodes
                .get(index)
                .ok_or("GLB node out of bounds")?
                .parent
                .map(|p| p.index())),
            SourceScene::Fbx(fbx) => Ok(fbx
                .geometry()
                .nodes
                .get(index)
                .ok_or("FBX node out of bounds")?
                .parent),
        }
    }
    pub fn node_world(&self, index: usize) -> Result<Affine64, String> {
        match &self.source {
            SourceScene::Glb(scene) => scene
                .world(NodeId::new(
                    u32::try_from(index).map_err(|_| "GLB node range")?,
                ))
                .ok_or_else(|| "Missing GLB node world".into()),
            SourceScene::Fbx(fbx) => fbx_world(fbx.geometry())?
                .get(index)
                .copied()
                .ok_or_else(|| "Missing FBX node world".into()),
        }
    }
}

#[cfg(test)]
mod retarget_source_mode_tests {
    use super::*;
    #[test]
    fn exact_local_retarget_mode_sources_are_retained_not_reopened() {
        use m2m_fbx_transfer::editor_route::RetargetSkinMode;
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../m2m-fbx-transfer/tests/fixtures");
        for (file, mode) in [
            ("generic-skin-total-one.fbx", RetargetSkinMode::TotalOne),
            (
                "generic-skin-additive-order.fbx",
                RetargetSkinMode::AdditiveOrdered,
            ),
            (
                "generic-skin-dual-quaternion.fbx",
                RetargetSkinMode::DualQuaternion,
            ),
            (
                "generic-skin-blend-dual-linear.fbx",
                RetargetSkinMode::Blend,
            ),
        ] {
            let path = fixtures.join(file);
            assert!(ImportedModel::open(&path).is_err());
            let model =
                ImportedModel::open_selected_for_retarget(std::slice::from_ref(&path)).unwrap();
            let auth = model.nonordinary_fbx().unwrap();
            assert_eq!(auth.mode(), mode);
            assert_eq!(auth.source_bytes(), std::fs::read(&path).unwrap());
            assert_eq!(model.stats.skins, 1);
            assert_eq!(model.bones().unwrap().len(), 2);
            let SourceScene::Fbx(EditorFbxScene::Skin(s)) = &model.source else {
                panic!()
            };
            assert_eq!(s.schema_version, 4);
            assert_eq!(auth.attachment().node, s.bindings[0].node);
        }
        for file in [
            "generic-textured-skin.fbx",
            "generic-textured-skin-associate.fbx",
        ] {
            let path = fixtures.join(file);
            let model =
                ImportedModel::open_selected_for_retarget(std::slice::from_ref(&path)).unwrap();
            assert!(model.nonordinary_fbx().is_none());
            assert_eq!(model.stats, ImportedModel::open(&path).unwrap().stats);
        }
    }
}
