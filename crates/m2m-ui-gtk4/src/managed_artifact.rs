//! Immutable, session-owned native GLB snapshots for the existing verified MCP
//! sidecar transfer. The host never writes the user destination: the sidecar
//! validates length, SHA-256, animation count and skin before no-overwrite write.
use base64::{engine::general_purpose::STANDARD, Engine};
use mesh2motion_rust_fork_desktop_mcp::{
    AuthoringErrorCode as E, AuthoringRequest, MAX_EXPORT_BYTES, MAX_EXPORT_CHUNK,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
const TTL: Duration = Duration::from_secs(75);
fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub type ExportError = (E, String);
fn err(code: E, message: &str) -> ExportError {
    (code, message.into())
}
pub struct ExportSnapshot {
    pub bytes: Vec<u8>,
    pub contents: String,
    pub bone_naming: String,
    pub animation_ids: Vec<String>,
    pub animation_count: usize,
}
struct Artifact {
    owner: String,
    id: String,
    expires: Instant,
    bytes: Vec<u8>,
    next: usize,
}
#[derive(Default)]
pub struct ManagedArtifacts {
    artifact: Option<Artifact>,
}
impl ManagedArtifacts {
    pub fn prune(&mut self) {
        if self
            .artifact
            .as_ref()
            .is_some_and(|a| Instant::now() >= a.expires)
        {
            self.artifact = None;
        }
    }
    pub fn cancel_session(&mut self, session: &str) {
        self.prune();
        if self.artifact.as_ref().is_some_and(|a| a.owner == session) {
            self.artifact = None;
        }
    }
    pub fn prepare(
        &mut self,
        req: &AuthoringRequest,
        snapshot: ExportSnapshot,
    ) -> Result<Value, ExportError> {
        self.prepare_with_fbx_preset(req, snapshot, None)
    }
    /// The private worker has re-read the actual encoded FBX and counted its
    /// valid full-model animations; the sidecar independently repeats this
    /// verification before publishing any file.
    pub(crate) fn prepare_with_fbx_preset(
        &mut self,
        req: &AuthoringRequest,
        snapshot: ExportSnapshot,
        fbx_preset: Option<&str>,
    ) -> Result<Value, ExportError> {
        self.prune();
        if self.artifact.is_some() {
            return Err(err(
                E::SessionConflict,
                "An existing managed export must be released or expire",
            ));
        }
        if !(20..=MAX_EXPORT_BYTES).contains(&snapshot.bytes.len()) {
            return Err(err(
                E::PayloadTooLarge,
                "Managed export exceeds its 32 MiB bound",
            ));
        }
        let count_valid = snapshot.animation_count >= snapshot.animation_ids.len()
            && snapshot.animation_count <= snapshot.animation_ids.len().saturating_mul(2);
        if let Some(preset) = fbx_preset {
            if !matches!(preset, "unity" | "unreal" | "source-skin")
                || snapshot.contents != "full"
                || !crate::full_glb_export::is_native_fbx(&snapshot.bytes)
                || !count_valid
                || snapshot.animation_count == 0
            {
                return Err(err(
                    E::InvalidDocument,
                    "Incomplete actual full-model FBX artifact",
                ));
            }
        } else {
            let parsed = m2m_glb::parse_glb(&snapshot.bytes)
                .map_err(|e| err(E::InvalidDocument, &e.to_string()))?;
            let animations = parsed.json()["animations"]
                .as_array()
                .ok_or_else(|| err(E::InvalidDocument, "Missing export animations"))?;
            if animations.len() != snapshot.animation_count
                || !count_valid
                || animations
                    .iter()
                    .any(|a| a["channels"].as_array().is_none_or(Vec::is_empty))
            {
                return Err(err(
                    E::InvalidDocument,
                    "Incomplete actual exported animation inventory",
                ));
            }
        }
        let digest = hash(&snapshot.bytes);
        let id = hash(
            format!(
                "{}:{}:{}:{digest}",
                req.session_id, req.request_id, req.sequence
            )
            .as_bytes(),
        );
        let mut response = json!({"artifact_id":id,"byte_len":snapshot.bytes.len(),"sha256":digest,"max_chunk_bytes":MAX_EXPORT_CHUNK,"format":"glb","contents":snapshot.contents,"bone_naming":snapshot.bone_naming,"animation_ids":snapshot.animation_ids});
        if let Some(preset) = fbx_preset {
            response["format"] = json!("fbx");
            response["fbx_preset"] = json!(preset);
        }
        self.artifact = Some(Artifact {
            owner: req.session_id.clone(),
            id,
            expires: Instant::now() + TTL,
            bytes: snapshot.bytes,
            next: 0,
        });
        Ok(response)
    }
    fn owned(&mut self, req: &AuthoringRequest) -> Result<&mut Artifact, ExportError> {
        self.prune();
        self.artifact
            .as_mut()
            .filter(|a| {
                a.owner == req.session_id
                    && req.payload["artifact_id"].as_str() == Some(a.id.as_str())
            })
            .ok_or_else(|| {
                err(
                    E::SessionConflict,
                    "Managed export is expired, unknown or owned by another session",
                )
            })
    }
    pub fn chunk(&mut self, req: &AuthoringRequest) -> Result<Value, ExportError> {
        let offset = req.payload["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| err(E::BadRequest, "Invalid exact export chunk offset"))?;
        let max = req.payload["max_bytes"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_EXPORT_CHUNK).contains(n))
            .ok_or_else(|| err(E::BadRequest, "Invalid bounded export chunk size"))?;
        let a = self.owned(req)?;
        if offset != a.next || offset >= a.bytes.len() {
            return Err(err(
                E::BadRequest,
                "Managed export chunks require the exact next offset",
            ));
        }
        let end = offset + max.min(a.bytes.len() - offset);
        let result = json!({"artifact_id":a.id,"offset":offset,"next_offset":(end<a.bytes.len()).then_some(end),"total_bytes":a.bytes.len(),"bytes_base64":STANDARD.encode(&a.bytes[offset..end])});
        a.next = end;
        Ok(result)
    }
    pub fn release(&mut self, req: &AuthoringRequest) -> Result<Value, ExportError> {
        self.owned(req)?;
        self.artifact = None;
        Ok(json!({"released":true}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use mesh2motion_rust_fork_desktop_mcp::{AuthoringOperation, AUTHORING_BRIDGE_PROTOCOL};
    fn request(session: &str, op: AuthoringOperation, payload: Value) -> AuthoringRequest {
        AuthoringRequest {
            protocol: AUTHORING_BRIDGE_PROTOCOL.into(),
            request_id: "export-test".into(),
            session_id: session.into(),
            sequence: 1,
            deadline_ms: 1000,
            operation: op,
            payload,
        }
    }
    #[test]
    fn exact_artifact_chunks_are_owned_bounded_and_released() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native-assets");
        let source = std::fs::read(root.join("assets/human/animations/bow.glb")).unwrap();
        let mut store = ManagedArtifacts::default();
        let prepare = request("owner", AuthoringOperation::ExportPrepare, json!({}));
        let data = store
            .prepare(
                &prepare,
                ExportSnapshot {
                    bytes: source.clone(),
                    contents: "skeleton".into(),
                    bone_naming: "default".into(),
                    animation_count: 1,
                    animation_ids: vec!["Bow".into()],
                },
            )
            .unwrap();
        assert_eq!(data["sha256"], hash(&source));
        let id = data["artifact_id"].clone();
        let bad = request(
            "other",
            AuthoringOperation::ExportChunk,
            json!({"artifact_id":id,"offset":0,"max_bytes":MAX_EXPORT_CHUNK}),
        );
        assert_eq!(store.chunk(&bad).unwrap_err().0, E::SessionConflict);
        let out_of_order = request(
            "owner",
            AuthoringOperation::ExportChunk,
            json!({"artifact_id":id,"offset":1,"max_bytes":MAX_EXPORT_CHUNK}),
        );
        assert_eq!(store.chunk(&out_of_order).unwrap_err().0, E::BadRequest);
        let mut restored = Vec::new();
        while restored.len() < source.len() {
            let req = request(
                "owner",
                AuthoringOperation::ExportChunk,
                json!({"artifact_id":id,"offset":restored.len(),"max_bytes":MAX_EXPORT_CHUNK}),
            );
            let data = store.chunk(&req).unwrap();
            restored.extend(
                STANDARD
                    .decode(data["bytes_base64"].as_str().unwrap())
                    .unwrap(),
            );
        }
        assert_eq!(restored, source);
        let release = request(
            "owner",
            AuthoringOperation::ExportRelease,
            json!({"artifact_id":id}),
        );
        assert!(store.release(&release).unwrap()["released"]
            .as_bool()
            .unwrap());
        assert_eq!(store.release(&release).unwrap_err().0, E::SessionConflict);
    }
}
