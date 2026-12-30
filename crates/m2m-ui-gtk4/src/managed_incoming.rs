//! Session-owned exact managed GLB upload. The existing MCP sidecar alone
//! admits named owner-staged files; this host revalidates the wire metadata,
//! every chunk, SHA-256 and contained GLB before handing bytes to the loader.
use m2m_document::{
    managed_glb::{ImportKind, ManagedImportFormat, MAX_IMPORT_CHUNK},
    managed_transport::admit_import_chunk_for,
    managed_upload_policy::{validate_upload_metadata_for, UploadMetadata},
};
use mesh2motion_rust_fork_desktop_mcp::{AuthoringErrorCode as E, AuthoringRequest};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};
const TTL: Duration = Duration::from_secs(300);
fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
pub type ImportError = (E, String);
fn err(code: E, message: &str) -> ImportError {
    (code, message.into())
}
#[derive(Debug)]
pub struct Incoming {
    pub metadata: UploadMetadata,
    pub format: ManagedImportFormat,
    pub kind: ImportKind,
    pub rerig_geometry: bool,
    pub bytes: Vec<u8>,
}
struct Upload {
    owner: String,
    id: String,
    expires: Instant,
    data: Incoming,
}
#[derive(Default)]
pub struct ManagedIncoming {
    upload: Option<Upload>,
}
impl ManagedIncoming {
    pub fn active(&mut self) -> bool {
        if self
            .upload
            .as_ref()
            .is_some_and(|u| Instant::now() >= u.expires)
        {
            self.upload = None;
        }
        self.upload.is_some()
    }
    pub fn begin(&mut self, req: &AuthoringRequest, token: &str) -> Result<Value, ImportError> {
        if self.active() {
            return Err(err(E::SessionConflict, "An upload is already in progress"));
        }
        let p = &req.payload;
        let string = |key: &str| p[key].as_str().map(str::to_owned);
        let format = match p.get("source_format") {
            None => ManagedImportFormat::Glb,
            Some(v) if v.as_str() == Some("fbx") => ManagedImportFormat::Fbx,
            _ => return Err(err(E::BadRequest, "Unknown explicit managed import format")),
        };
        let kind = match req.operation {
            mesh2motion_rust_fork_desktop_mcp::AuthoringOperation::RiggingImportBegin => ImportKind::Model,
            mesh2motion_rust_fork_desktop_mcp::AuthoringOperation::LibraryImportBegin => ImportKind::Animation,
            _ => return Err(err(E::BadRequest, "Wrong managed upload begin operation")),
        };
        let rerig_geometry = match p.get("rerig_geometry") {
            None => false,
            Some(v) => v.as_bool().ok_or_else(|| err(E::BadRequest, "rerig_geometry must be a boolean"))?,
        };
        if rerig_geometry && (format != ManagedImportFormat::Glb || kind != ImportKind::Model) {
            return Err(err(E::BadRequest, "Geometry re-rig requires a GLB model in Create"));
        }
        let metadata = validate_upload_metadata_for(
            format,
            kind,
            false,
            string("file_name"),
            string("sha256"),
            p["byte_len"].as_u64().and_then(|n| usize::try_from(n).ok()),
            string("expected_state_token"),
            req.session_id.len(),
        )
        .map_err(|_| {
            err(
                E::BadRequest,
                "Invalid exact bounded managed upload metadata",
            )
        })?;
        if metadata.state_token != token {
            return Err(err(
                E::StaleRevision,
                "Read fresh target state before import",
            ));
        }
        let id = hash(
            format!(
                "{}:{}:{}:{}",
                req.session_id, req.request_id, req.sequence, metadata.sha256
            )
            .as_bytes(),
        );
        let total = metadata.byte_len;
        self.upload = Some(Upload {
            owner: req.session_id.clone(),
            id: id.clone(),
            expires: Instant::now() + TTL,
            data: Incoming {
                metadata,
                format,
                kind,
                rerig_geometry,
                bytes: Vec::with_capacity(total),
            },
        });
        Ok(
            json!({"artifact_id":id,"byte_len":total,"next_offset":0,"max_chunk_bytes":MAX_IMPORT_CHUNK}),
        )
    }
    fn owned(&mut self, req: &AuthoringRequest) -> Result<&mut Upload, ImportError> {
        self.active();
        self.upload
            .as_mut()
            .filter(|u| {
                u.owner == req.session_id
                    && req.payload["artifact_id"].as_str() == Some(u.id.as_str())
            })
            .ok_or_else(|| {
                err(
                    E::SessionConflict,
                    "Unknown, expired or other-session managed upload",
                )
            })
    }
    pub fn chunk(&mut self, req: &AuthoringRequest) -> Result<Value, ImportError> {
        let offset = req.payload["offset"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| err(E::BadRequest, "Invalid chunk offset"))?;
        let text = req.payload["bytes_base64"]
            .as_str()
            .ok_or_else(|| err(E::BadRequest, "Missing exact encoded chunk"))?;
        let u = self.owned(req)?;
        let total = u.data.metadata.byte_len;
        let receipt = admit_import_chunk_for(u.data.format, u.data.kind, total, u.data.bytes.len(), offset as f64, text)
            .map_err(|_| err(E::BadRequest, "Invalid managed upload chunk or sequence"))?;
        u.data.bytes.extend(receipt.bytes);
        Ok(
            json!({"artifact_id":u.id,"next_offset":receipt.next_offset,"complete":receipt.next_offset==total}),
        )
    }
    pub fn take(
        &mut self,
        req: &AuthoringRequest,
        token: &str,
        kind: ImportKind,
    ) -> Result<Incoming, ImportError> {
        let u = self.owned(req)?;
        if u.data.kind != kind {
            return Err(err(E::InvalidDocument, "Managed upload kind does not match begin"));
        }
        if u.data.metadata.state_token != token {
            return Err(err(
                E::StaleRevision,
                "Target changed during managed upload",
            ));
        }
        if u.data.bytes.len() != u.data.metadata.byte_len
            || hash(&u.data.bytes) != u.data.metadata.sha256
        {
            return Err(err(E::InvalidDocument, "Upload length or SHA-256 mismatch"));
        }
        u.data
            .format
            .validate_payload(&u.data.bytes, kind)
            .map_err(|e| err(E::InvalidDocument, &e))?;
        Ok(self.upload.take().expect("validated owner upload").data)
    }
    pub fn abort(&mut self, req: &AuthoringRequest) -> bool {
        if self.owned(req).is_ok() {
            self.upload = None;
            true
        } else {
            false
        }
    }
    pub fn cancel_session(&mut self, session: &str) {
        self.active();
        if self.upload.as_ref().is_some_and(|u| u.owner == session) {
            self.upload = None;
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use mesh2motion_rust_fork_desktop_mcp::{AuthoringOperation as Op, AUTHORING_BRIDGE_PROTOCOL};
    fn req(session: &str, op: Op, payload: Value) -> AuthoringRequest {
        AuthoringRequest {
            protocol: AUTHORING_BRIDGE_PROTOCOL.into(),
            request_id: "upload-test".into(),
            session_id: session.into(),
            sequence: 1,
            deadline_ms: 1000,
            operation: op,
            payload,
        }
    }
    #[test]
    fn exact_source_chunks_and_session_boundary() {
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../native-assets/assets/human/model.glb"),
        )
        .unwrap();
        let token = "1".repeat(64);
        let mut s = ManagedIncoming::default();
        let r=s.begin(&req("a",Op::RiggingImportBegin,json!({"file_name":"human.glb","sha256":hash(&bytes),"byte_len":bytes.len(),"expected_state_token":token})),&token).unwrap();
        let id = r["artifact_id"].clone();
        for (i, c) in bytes.chunks(MAX_IMPORT_CHUNK).enumerate() {
            let data = json!({"artifact_id":id,"offset":i*MAX_IMPORT_CHUNK,"bytes_base64":m2m_document::managed_transport::encode_base64(c)});
            assert_eq!(
                s.chunk(&req("b", Op::RiggingImportChunk, data.clone()))
                    .unwrap_err()
                    .0,
                E::SessionConflict
            );
            s.chunk(&req("a", Op::RiggingImportChunk, data)).unwrap();
        }
        let end = req("a", Op::RiggingImportFinish, json!({"artifact_id":id}));
        assert_eq!(
            s.take(&end, &"2".repeat(64), ImportKind::Model)
                .unwrap_err()
                .0,
            E::StaleRevision
        );
        assert_eq!(
            s.take(&end, &token, ImportKind::Model).unwrap().bytes,
            bytes
        );
        assert!(!s.active());
    }
    #[test]
    fn rerig_mode_is_glb_model_only_and_bound_at_begin() {
        let token = "1".repeat(64);
        let mut p = json!({"file_name":"model.glb","sha256":"a".repeat(64),"byte_len":31_097_928,"expected_state_token":token,"rerig_geometry":true});
        let mut s = ManagedIncoming::default();
        assert_eq!(s.begin(&req("a",Op::LibraryImportBegin,p.clone()), &token).unwrap_err().0,E::BadRequest);
        assert!(!s.active());
        let mut fbx = p.clone();fbx["file_name"] = json!("model.fbx");fbx["source_format"] = json!("fbx");fbx["byte_len"]=json!(1000);
        assert_eq!(s.begin(&req("a",Op::RiggingImportBegin,fbx),&token).unwrap_err().0,E::BadRequest);
        p["rerig_geometry"]=json!("true");
        assert_eq!(s.begin(&req("a",Op::RiggingImportBegin,p),&token).unwrap_err().0,E::BadRequest);
        assert!(!s.active());
    }


    #[test]
    fn exact_fbx_staged_model_and_retained_source() {
        let bytes = include_bytes!(
            "../../m2m-fbx-transfer/tests/fixtures/generic-skin-dual-quaternion.fbx"
        );
        let token = "1".repeat(64);
        let mut s = ManagedIncoming::default();
        let mut p = json!({"file_name":"model.fbx","sha256":hash(bytes),"byte_len":bytes.len(),"expected_state_token":token});
        assert_eq!(
            s.begin(&req("a", Op::RiggingImportBegin, p.clone()), &token)
                .unwrap_err()
                .0,
            E::BadRequest
        );
        p["source_format"] = json!("fbx");
        let mut wrong = p.clone();
        wrong["file_name"] = json!("model.glb");
        assert_eq!(
            s.begin(&req("a", Op::RiggingImportBegin, wrong), &token)
                .unwrap_err()
                .0,
            E::BadRequest
        );
        let id = s
            .begin(&req("a", Op::RiggingImportBegin, p), &token)
            .unwrap()["artifact_id"]
            .clone();
        for (i, c) in bytes.chunks(MAX_IMPORT_CHUNK).enumerate() {
            let data = json!({"artifact_id":id,"offset":i*MAX_IMPORT_CHUNK,"bytes_base64":m2m_document::managed_transport::encode_base64(c)});
            assert_eq!(
                s.chunk(&req("b", Op::RiggingImportChunk, data.clone()))
                    .unwrap_err()
                    .0,
                E::SessionConflict
            );
            s.chunk(&req("a", Op::RiggingImportChunk, data)).unwrap();
        }
        let end = req("a", Op::RiggingImportFinish, json!({"artifact_id":id}));
        assert_eq!(
            s.take(&end, &"2".repeat(64), ImportKind::Model)
                .unwrap_err()
                .0,
            E::StaleRevision
        );
        assert_eq!(
            s.take(&end, &token, ImportKind::Animation).unwrap_err().0,
            E::InvalidDocument
        );
        let incoming = s.take(&end, &token, ImportKind::Model).unwrap();
        assert_eq!(incoming.format, ManagedImportFormat::Fbx);
        assert_eq!(incoming.bytes, bytes);
        let private =
            crate::remix_core::PrivateClip::new_for_import(&incoming.bytes, incoming.format)
                .unwrap();
        let path = private.path().to_owned();
        let mut model = crate::import_scene::ImportedModel::open_selected_for_retarget(
            std::slice::from_ref(&path),
        )
        .unwrap();
        assert!(model.nonordinary_fbx().is_some());
        model.retain_managed_source(private).unwrap();
        assert_eq!(model.preview_path(), path);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        drop(model);
        assert!(!path.exists());
        assert!(!s.active());
    }
}
