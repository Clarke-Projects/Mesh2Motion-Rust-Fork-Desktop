//! Explicitly enabled, authenticated loopback MCP transport. Animation drafts
//! belong to a negotiated session; never expose stateless editing.
use std::{borrow::Cow, convert::Infallible, io, sync::Arc, time::Duration};

use http_body_util::{combinators::BoxBody, BodyExt, Full, Limited};
use hyper::{
    body::{Bytes, Incoming},
    header,
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use mesh2motion_rust_fork_desktop_mcp::{IpcClient, Mesh2MotionMcp, MAX_AUTHORING_REQUEST_BYTES};
use rmcp::{
    model::{
        CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams,
        ProtocolVersion, ServerConfig, Tool,
    },
    service::RequestContext,
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
    ErrorData, RoleServer, ServerHandler,
};
use tokio::{
    net::TcpListener,
    sync::{OwnedSemaphorePermit, Semaphore},
};
use tokio_util::sync::CancellationToken;
use tower_service::Service;

const MAX_CONNECTIONS: usize = 32;
const MAX_SESSIONS: usize = 8;
const MAX_BODY_BYTES: usize = MAX_AUTHORING_REQUEST_BYTES + 32 * 1024;
const TOKEN_ENV: &str = "M2M_MCP_HTTP_TOKEN";
type HttpResponse = Response<BoxBody<Bytes, Infallible>>;

struct Session {
    mcp: Mesh2MotionMcp,
    permit: Option<OwnedSemaphorePermit>,
    used: std::sync::atomic::AtomicBool,
}
impl Drop for Session {
    fn drop(&mut self) {
        if self.used.load(std::sync::atomic::Ordering::Relaxed) {
            let mcp = self.mcp.clone();
            let permit = self.permit.take();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move {
                    // The native host cancels that session's captures on an accepted cancel.
                    // Release draft ownership first; explicitly dispose leftovers if needed.
                    mcp.cancel_authoring_session().await;
                    mcp.dispose_observation_captures().await;
                    drop(permit);
                });
            }
        }
    }
}
impl ServerHandler for Session {
    fn get_info(&self) -> ServerConfig {
        self.mcp.get_info()
    }
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(ProtocolVersion::known_up_to(&ProtocolVersion::V_2025_11_25))
    }
    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.mcp.get_tool(name)
    }
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        self.used.store(true, std::sync::atomic::Ordering::Relaxed);
        self.mcp.call_tool(request, context).await
    }
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        self.mcp.list_tools(request, context).await
    }
}

fn response(status: StatusCode, message: &'static str) -> HttpResponse {
    Response::builder()
        .status(status)
        .body(Full::new(Bytes::from_static(message.as_bytes())).boxed())
        .expect("fixed response")
}
fn valid_token(token: &str) -> bool {
    (32..=256).contains(&token.len())
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}
fn equal_secret(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y)) == 0
}
fn authorized(request: &Request<Incoming>, token: &str) -> bool {
    let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
    let Some(value) = values.next() else {
        return false;
    };
    values.next().is_none()
        && value
            .as_bytes()
            .strip_prefix(b"Bearer ")
            .is_some_and(|value| equal_secret(value, token.as_bytes()))
}
fn legacy_version(value: &str) -> bool {
    matches!(
        value,
        "2025-11-25" | "2025-06-18" | "2025-03-26" | "2024-11-05"
    )
}

async fn handle(
    mut service: StreamableHttpService<Session, LocalSessionManager>,
    request: Request<Incoming>,
    token: Arc<str>,
) -> Result<HttpResponse, Infallible> {
    if request.uri().path() != "/mcp" || request.uri().query().is_some() {
        return Ok(response(StatusCode::NOT_FOUND, "Not found"));
    }
    if !authorized(&request, &token) {
        return Ok(response(
            StatusCode::UNAUTHORIZED,
            "Bearer authentication required",
        ));
    }
    // Reject every browser origin, even a null origin. rmcp also checks Host.
    if request.headers().contains_key(header::ORIGIN) {
        return Ok(response(
            StatusCode::FORBIDDEN,
            "Browser origins are not supported",
        ));
    }
    if let Some(version) = request.headers().get("mcp-protocol-version") {
        if !version.to_str().is_ok_and(legacy_version) {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                "A session-based MCP protocol version is required",
            ));
        }
    }
    let (parts, body) = request.into_parts();
    let bytes = match tokio::time::timeout(
        Duration::from_secs(15),
        Limited::new(body, MAX_BODY_BYTES).collect(),
    )
    .await
    {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => {
            return Ok(response(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body exceeds limit or could not be read",
            ))
        }
        Err(_) => {
            return Ok(response(
                StatusCode::REQUEST_TIMEOUT,
                "Request body timed out",
            ))
        }
    };
    if parts.method == Method::POST {
        // The SDK also accepts the stateless 2026 draft. Reject discovery and
        // stateless metadata here, before it can create a fresh draft owner.
        let Ok(message) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return Ok(response(StatusCode::BAD_REQUEST, "Invalid JSON"));
        };
        let method = message.get("method").and_then(serde_json::Value::as_str);
        let meta = message.pointer("/params/_meta");
        if method == Some("server/discover")
            || meta.is_some_and(|m| {
                m.get("io.modelcontextprotocol/protocolVersion").is_some()
                    || m.get("io.modelcontextprotocol/clientCapabilities")
                        .is_some()
            })
        {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                "Stateless MCP is not supported",
            ));
        }
        if method != Some("initialize") && !parts.headers.contains_key("mcp-session-id") {
            return Ok(response(
                StatusCode::BAD_REQUEST,
                "Initialize a session first",
            ));
        }
    }
    // Remove credentials from the SDK request/extensions; keep only the local authorization gate.
    let mut request = Request::from_parts(parts, Full::new(bytes));
    request.headers_mut().remove(header::AUTHORIZATION);
    service.call(request).await
}

async fn shutdown_signal() -> io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}

pub async fn serve(port: u16, managed: bool) -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var(TOKEN_ENV).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "M2M_MCP_HTTP_TOKEN is required for HTTP",
        )
    })?;
    if !valid_token(&token) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "HTTP token must be 32–256 URL-safe characters",
        )
        .into());
    }
    let token: Arc<str> = token.into();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let port = listener.local_addr()?.port();
    let stop = CancellationToken::new();
    let connections = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let sessions = Arc::new(Semaphore::new(MAX_SESSIONS));
    let cleanup_slots = sessions.clone();
    let manager = Arc::new(LocalSessionManager::default());
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(true)
        .with_allowed_hosts([format!("127.0.0.1:{port}"), format!("localhost:{port}")])
        .enforce_origin_validation()
        .with_max_request_body_bytes(MAX_BODY_BYTES)
        .with_cancellation_token(stop.clone());
    let source = Arc::new(IpcClient::from_environment());
    let service = StreamableHttpService::new(
        move || {
            let permit = sessions
                .clone()
                .try_acquire_owned()
                .map_err(|_| io::Error::other("MCP session limit reached"))?;
            Ok(Session {
                mcp: Mesh2MotionMcp::new(source.clone()),
                permit: Some(permit),
                used: false.into(),
            })
        },
        manager,
        config,
    );
    eprintln!("M2M_MCP_HTTP listening=127.0.0.1:{port}/mcp");
    let (parent_stopped, mut parent_exit) = tokio::sync::oneshot::channel();
    // Managed process: the parent exclusively owns this pipe. EOF (including
    // parent crash/exit) shuts down this listener and its sessions gracefully.
    let _parent_sender = if managed {
        use std::io::{Read, Write};
        std::thread::spawn(move || {
            let _ = std::io::stdin().read(&mut [0u8; 1]);
            let _ = parent_stopped.send(());
        });
        println!("READY {port}");
        std::io::stdout().flush()?;
        None
    } else {
        Some(parent_stopped)
    };

    let shutdown = shutdown_signal();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            signal = &mut shutdown => { signal?; stop.cancel(); break; }
            _ = &mut parent_exit, if managed => { stop.cancel(); break; }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let Ok(permit) = connections.clone().try_acquire_owned() else { continue; };
                let service = service.clone(); let token = token.clone(); let stop = stop.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let conn = http1::Builder::new().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(10))
                        .serve_connection(TokioIo::new(stream), service_fn(move |request| handle(service.clone(), request, token.clone())));
                    tokio::select! {
                        _ = stop.cancelled() => {},
                        _ = tokio::time::timeout(Duration::from_secs(600), conn) => {},
                    }
                });
            }
        }
    }
    // Session drop releases its own authoring ownership and image captures.
    let _ = tokio::time::timeout(
        Duration::from_secs(5),
        cleanup_slots.acquire_many_owned(MAX_SESSIONS as u32),
    )
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secret_validation_and_comparison() {
        assert!(!valid_token("short"));
        assert!(!valid_token(&"x ".repeat(32)));
        assert!(valid_token(&"a".repeat(32)));
        assert!(!equal_secret(b"abc", b"abd"));
        assert!(equal_secret(b"abc", b"abc"));
        assert!(!legacy_version("2026-07-28"));
    }
}
