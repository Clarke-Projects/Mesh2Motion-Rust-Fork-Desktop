//! Typed Rust envelope for the reviewed authoring-bridge/v1 frontend protocol.
//! The IPC frame limit remains 256 KiB even though the initial provisional
//! TypeScript draft allowed 512 KiB.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use m2m_document::authoring_contract::{
    valid_authoring_deadline, valid_authoring_frame, valid_authoring_id_bytes,
};
pub use m2m_document::authoring_contract::{
    AuthoringOperation, AUTHORING_BRIDGE_PROTOCOL, MAX_AUTHORING_DEADLINE_MS,
    MAX_AUTHORING_ID_BYTES, MAX_AUTHORING_REQUEST_BYTES, MIN_AUTHORING_DEADLINE_MS,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoringRequest {
    pub protocol: String,
    pub request_id: String,
    pub session_id: String,
    /// Strictly increasing within a session; zero is reserved as invalid.
    pub sequence: u64,
    pub deadline_ms: u32,
    pub operation: AuthoringOperation,
    pub payload: Value,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoringError {
    pub code: AuthoringErrorCode,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AuthoringErrorCode {
    BadProtocol,
    UnknownOperation,
    BadRequest,
    StaleRevision,
    PayloadTooLarge,
    DeadlineExceeded,
    DuplicateRequestId,
    SessionConflict,
    RigUnavailable,
    RigMismatch,
    InvalidDocument,
    PreviewActive,
    ConfirmationRequired,
    ConfirmationDenied,
    ConfirmationExpired,
    CommitFailed,
    UndoFailed,
    Internal,
    AuthoringDisabled,
    AppDisconnected,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AuthoringResponse {
    pub protocol: String,
    pub request_id: String,
    pub session_id: String,
    pub sequence: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<AuthoringError>,
}

impl AuthoringRequest {
    pub fn validate(&self) -> Result<(), AuthoringError> {
        if self.protocol != AUTHORING_BRIDGE_PROTOCOL {
            return Err(self.error(AuthoringErrorCode::BadProtocol, "unsupported protocol"));
        }
        if self.operation == AuthoringOperation::Unknown {
            return Err(self.error(
                AuthoringErrorCode::UnknownOperation,
                "operation is not in the authoring-bridge/v1 allowlist",
            ));
        }
        if !valid_id(&self.request_id) || !valid_id(&self.session_id) || self.sequence == 0 {
            return Err(self.error(
                AuthoringErrorCode::BadRequest,
                "request/session IDs and sequence are invalid",
            ));
        }
        if !valid_authoring_deadline(f64::from(self.deadline_ms)) {
            return Err(self.error(
                AuthoringErrorCode::BadRequest,
                "deadline_ms is out of bounds",
            ));
        }
        if !self.payload.is_object() {
            return Err(self.error(
                AuthoringErrorCode::BadRequest,
                "payload must be a JSON object",
            ));
        }
        if !valid_authoring_frame(
            serde_json::to_vec(self)
                .map_err(|_| self.error(AuthoringErrorCode::BadRequest, "invalid payload"))?
                .len(),
        ) {
            return Err(self.error(
                AuthoringErrorCode::PayloadTooLarge,
                "request exceeds the 256 KiB IPC ceiling",
            ));
        }
        Ok(())
    }

    pub fn error(&self, code: AuthoringErrorCode, message: &str) -> AuthoringError {
        AuthoringError {
            code,
            message: message.to_owned(),
        }
    }

    pub fn error_response(&self, error: AuthoringError) -> AuthoringResponse {
        AuthoringResponse {
            protocol: AUTHORING_BRIDGE_PROTOCOL.to_owned(),
            request_id: self.request_id.clone(),
            session_id: self.session_id.clone(),
            sequence: self.sequence,
            ok: false,
            result: None,
            error: Some(error),
        }
    }

    pub fn success_response(&self, result: Value) -> AuthoringResponse {
        AuthoringResponse {
            protocol: AUTHORING_BRIDGE_PROTOCOL.to_owned(),
            request_id: self.request_id.clone(),
            session_id: self.session_id.clone(),
            sequence: self.sequence,
            ok: true,
            result: Some(result),
            error: None,
        }
    }
}

impl AuthoringResponse {
    pub fn validate_for(&self, request: &AuthoringRequest) -> bool {
        self.protocol == AUTHORING_BRIDGE_PROTOCOL
            && self.request_id == request.request_id
            && self.session_id == request.session_id
            && self.sequence == request.sequence
            && self.ok == self.result.is_some()
            && self.ok != self.error.is_some()
    }
}

fn valid_id(value: &str) -> bool {
    valid_authoring_id_bytes(value.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> AuthoringRequest {
        AuthoringRequest {
            protocol: AUTHORING_BRIDGE_PROTOCOL.into(),
            request_id: "request-1".into(),
            session_id: "session-1".into(),
            sequence: 1,
            deadline_ms: 30_000,
            operation: AuthoringOperation::DraftCreate,
            payload: json!({"document": {"schema_version": "animation-document/v1"}}),
        }
    }

    #[test]
    fn operation_names_are_closed_and_dot_cased() {
        let encoded = serde_json::to_string(&request()).unwrap();
        assert!(encoded.contains("\"operation\":\"draft.create\""));
        let invalid = encoded.replace("draft.create", "draft.exec");
        let unknown: AuthoringRequest = serde_json::from_str(&invalid).unwrap();
        assert_eq!(unknown.operation, AuthoringOperation::Unknown);
        assert_eq!(
            unknown.validate().unwrap_err().code,
            AuthoringErrorCode::UnknownOperation
        );
    }

    #[test]
    fn validates_protocol_ids_sequence_deadline_and_object_payload() {
        let mut value = request();
        assert!(value.validate().is_ok());
        value.protocol = "other/v1".into();
        assert_eq!(
            value.validate().unwrap_err().code,
            AuthoringErrorCode::BadProtocol
        );
        value = request();
        value.sequence = 0;
        assert_eq!(
            value.validate().unwrap_err().code,
            AuthoringErrorCode::BadRequest
        );
        value = request();
        value.deadline_ms = 99;
        assert_eq!(
            value.validate().unwrap_err().code,
            AuthoringErrorCode::BadRequest
        );
        value = request();
        value.payload = json!([]);
        assert_eq!(
            value.validate().unwrap_err().code,
            AuthoringErrorCode::BadRequest
        );
    }

    #[test]
    fn matches_frontend_envelope_id_bytes_and_closed_error_codes() {
        let mut oversized_utf8_id = request();
        oversized_utf8_id.request_id = "€".repeat(22);
        assert_eq!(
            oversized_utf8_id.validate().unwrap_err().code,
            AuthoringErrorCode::BadRequest
        );

        let mut envelope: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&request()).unwrap()).unwrap();
        envelope["unexpected"] = json!(true);
        assert!(serde_json::from_value::<AuthoringRequest>(envelope).is_err());

        assert_eq!(
            serde_json::to_value(AuthoringErrorCode::AuthoringDisabled).unwrap(),
            json!("AUTHORING_DISABLED")
        );
        assert_eq!(
            serde_json::to_value(AuthoringErrorCode::AppDisconnected).unwrap(),
            json!("APP_DISCONNECTED")
        );
    }

    #[test]
    fn rejects_oversized_serialized_request_at_the_transport_limit() {
        let mut value = request();
        value.payload = json!({"large": "x".repeat(MAX_AUTHORING_REQUEST_BYTES)});
        assert_eq!(
            value.validate().unwrap_err().code,
            AuthoringErrorCode::PayloadTooLarge
        );
    }

    /// Real private NativeActive SavedGet 1f88380 returned four changed
    /// binary64 rest coordinates after the host and standalone MCP parsers.
    /// Include the three extra drifts observed at the first parse boundary,
    /// and compare independent Rust decimal conversion bit-for-bit. The
    /// public synthetic motion keeps all seven exact coordinates from the
    /// frozen public Human rig-identity oracle, not the held creative clip.
    #[test]
    fn saved_document_wire_preserves_adversarial_rest_bits_and_digest_across_both_boundaries() {
        let oracle: Value = serde_json::from_str(include_str!(
            "../../m2m-document/tests/fixtures/js-wire-digest-oracle.json"
        ))
        .unwrap();
        let case = &oracle["cases"][0];
        let compact = case["compact"].as_str().unwrap();
        let digest = case["sha256"].as_str().unwrap();
        let raw = format!(
            r#"{{"protocol":"authoring-bridge/v1","request_id":"request-1","session_id":"session-1","sequence":1,"ok":true,"result":{{"document":{compact},"digest":"{digest}"}}}}"#
        );
        let known = [
            ("/rest_transforms/2/position/2", "-2.4459973380075446e-08"),
            ("/rest_transforms/7/position/2", "1.842063064583232e-09"),
            ("/rest_transforms/10/position/0", "-6.129900476103953e-10"),
            ("/rest_transforms/18/position/0", "1.2930035514502332e-09"),
            ("/rest_transforms/28/position/2", "-5.523674799501334e-08"),
            ("/rest_transforms/40/quaternion/1", "-5.424584031154947e-09"),
            ("/rest_transforms/65/position/0", "1.3821486205545241e-08"),
        ];
        let assert_bits = |document: &Value| {
            for (path, decimal) in known {
                let actual = document.pointer(path).unwrap().as_f64().unwrap();
                // std str::parse is independent of the serde_json parser.
                assert_eq!(
                    actual.to_bits(),
                    decimal.parse::<f64>().unwrap().to_bits(),
                    "{path}"
                );
            }
        };
        let mut request = request();
        request.operation = AuthoringOperation::SavedGet;
        request.payload =
            json!({"stored_id": "authored-authority-current", "expected_digest": digest});
        assert!(request.validate().is_ok());
        let host: AuthoringResponse = serde_json::from_str(&raw).unwrap();
        assert!(host.validate_for(&request));
        let result = host.result.as_ref().unwrap();
        assert_eq!(result["digest"], digest);
        assert_bits(&result["document"]);
        // Actual native IPC wrapper, then the standalone sidecar's typed read.
        let wire = serde_json::to_vec(&crate::ipc::IpcResponse::authoring(17, host)).unwrap();
        let sidecar: crate::ipc::IpcResponse = serde_json::from_slice(&wire).unwrap();
        assert_eq!(sidecar.request_id, 17);
        let response = sidecar.authoring_response.unwrap();
        assert!(response.validate_for(&request));
        let result = response.result.unwrap();
        assert_eq!(result["digest"], digest);
        assert_bits(&result["document"]);
        let received: Value = serde_json::from_str(compact).unwrap();
        assert_eq!(result["document"], received);
        // Typed domain conversion introduces no f64 drift either. Do not
        // hash Rust's object formatting as the frontend JSON.stringify digest.
        let typed: m2m_document::AnimationDocument =
            serde_json::from_value(result["document"].clone()).unwrap();
        let encoded = serde_json::to_string(&typed).unwrap();
        let roundtrip: m2m_document::AnimationDocument = serde_json::from_str(&encoded).unwrap();
        assert_eq!(typed, roundtrip);
        assert_bits(&serde_json::to_value(roundtrip).unwrap());
    }

    #[test]
    fn response_is_correlated_to_exact_request_identity_and_sequence() {
        let req = request();
        let response = req.success_response(json!({"active": true}));
        assert!(response.validate_for(&req));
        let mut replay = response;
        replay.sequence += 1;
        assert!(!replay.validate_for(&req));
    }
}
