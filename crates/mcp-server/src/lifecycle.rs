//! The desktop owns the local HTTP sidecar and its ephemeral secret. Only the
//! explicit copy-config command exposes the secret; status and logs never do.
use serde_json::{json, Value};
use std::{
    io::Read,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

pub struct ManagedHttp {
    child: Child,
    control: Option<ChildStdin>,
    pub port: u16,
    pub token: String,
}

impl ManagedHttp {
    pub fn start(binary: &Path, endpoint: &str, port: u16) -> Result<Self, String> {
        if !binary.is_absolute() || !binary.is_file() || port == 0 {
            return Err("MCP_HTTP_INVALID_PATH_OR_PORT".into());
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|_| "MCP_HTTP_RANDOM_UNAVAILABLE")?;
        let token = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut child = Command::new(binary)
            .args(["--managed-http-port", &port.to_string()])
            .env_remove("M2M_MCP_AUTOSTART_APP")
            .env("M2M_MCP_IPC_ENDPOINT", endpoint)
            .env("M2M_MCP_HTTP_TOKEN", &token)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "MCP_HTTP_SPAWN_FAILED")?;
        let control = child.stdin.take();
        let mut process = Self {
            child,
            control,
            port,
            token,
        };
        let stdout = process
            .child
            .stdout
            .take()
            .ok_or("MCP_HTTP_READY_PIPE_MISSING")?;
        let (sender, receiver) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            use std::io::BufRead;
            let mut line = String::new();
            let result = std::io::BufReader::new(stdout.take(128))
                .read_line(&mut line)
                .map(|_| line);
            let _ = sender.send(result);
        });
        let expected = format!("READY {port}");
        match receiver.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(line)) if line.trim_end() == expected && process.alive() => Ok(process),
            _ => Err("MCP_HTTP_START_FAILED_OR_PORT_IN_USE".into()),
        }
    }
    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
    pub fn endpoint(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }
    pub fn config(&self) -> Value {
        json!({"mcpServers":{"mesh2motion-rust-fork-desktop":{"url": self.endpoint(), "headers":{"Authorization": format!("Bearer {}", self.token)}}}})
    }
}
impl Drop for ManagedHttp {
    fn drop(&mut self) {
        drop(self.control.take());
        let deadline = Instant::now() + Duration::from_secs(6);
        while self.alive() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        if self.alive() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

#[cfg(feature = "desktop-http-probe")]
async fn sse_json(mut response: reqwest::Response, id: u64) -> Result<Value, String> {
    if !response.status().is_success() {
        return Err("MCP_HTTP_PROTOCOL_STATUS".into());
    }
    let mut buffer = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "MCP_HTTP_READ_FAILED")? {
        if buffer.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err("MCP_HTTP_RESPONSE_TOO_LARGE".into());
        }
        buffer.extend_from_slice(&chunk);
        // Scan complete SSE lines. A blank priming event isn't a JSON result.
        for line in buffer
            .split_inclusive(|b| *b == b'\n')
            .filter(|line| line.ends_with(b"\n"))
        {
            if let Some(data) = line.strip_prefix(b"data:") {
                if let Ok(value) = serde_json::from_slice::<Value>(data) {
                    if value.get("id").and_then(Value::as_u64) == Some(id) {
                        return Ok(value);
                    }
                }
            }
        }
    }
    Err("MCP_HTTP_RESPONSE_MISSING".into())
}

/// Verify the packaged executable over real standard MCP stdio, not just
/// its private IPC socket. A bounded reader and child guard prevent hangs.
pub fn stdio_probe(binary: &Path, endpoint: &str) -> Result<(), String> {
    use std::io::{BufRead, Write};
    struct ProbeChild(Child);
    impl Drop for ProbeChild {
        fn drop(&mut self) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while matches!(self.0.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if matches!(self.0.try_wait(), Ok(None)) {
                let _ = self.0.kill();
            }
            let _ = self.0.wait();
        }
    }
    let mut child = ProbeChild(
        Command::new(binary)
            .env_remove("M2M_MCP_AUTOSTART_APP")
            .env_remove("M2M_MCP_HTTP_TOKEN")
            .env("M2M_MCP_IPC_ENDPOINT", endpoint)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "MCP_STDIO_SPAWN_FAILED")?,
    );
    let mut input = child.0.stdin.take().ok_or("MCP_STDIO_INPUT_MISSING")?;
    let stdout = child.0.stdout.take().ok_or("MCP_STDIO_OUTPUT_MISSING")?;
    let (sender, receiver) = mpsc::sync_channel::<Value>(8);
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        loop {
            let mut line = Vec::new();
            let Ok(size) = reader
                .by_ref()
                .take(2 * 1024 * 1024 + 1)
                .read_until(b'\n', &mut line)
            else {
                break;
            };
            if size == 0 || size > 2 * 1024 * 1024 || !line.ends_with(b"\n") {
                break;
            }
            let Ok(value) = serde_json::from_slice::<Value>(&line) else {
                break;
            };
            if sender.send(value).is_err() {
                break;
            }
        }
    });
    let mut send = |body: Value, id: Option<u64>| -> Result<Value, String> {
        writeln!(input, "{body}")
            .and_then(|()| input.flush())
            .map_err(|_| "MCP_STDIO_WRITE_FAILED")?;
        let Some(id) = id else {
            return Ok(Value::Null);
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let response = receiver
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|_| "MCP_STDIO_READ_FAILED")?;
            if response.get("id").and_then(Value::as_u64) == Some(id) {
                return Ok(response);
            }
        }
        Err("MCP_STDIO_RESPONSE_MISSING".into())
    };
    let init = send(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Mesh2Motion desktop test","version":"1"}}}),
        Some(1),
    )?;
    if init
        .pointer("/result/protocolVersion")
        .and_then(Value::as_str)
        != Some("2025-11-25")
    {
        return Err("MCP_STDIO_NEGOTIATION_FAILED".into());
    }
    send(
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        None,
    )?;
    let list = send(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        Some(2),
    )?;
    let mut actual = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .ok_or("MCP_STDIO_TOOL_LIST_MISSING")?
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str))
        .collect::<Vec<_>>();
    let mut expected = crate::MCP_TOOL_NAMES.to_vec();
    actual.sort_unstable();
    expected.sort_unstable();
    if actual != expected {
        return Err("MCP_STDIO_TOOL_INVENTORY_MISMATCH".into());
    }
    let status = send(
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"application_get_status","arguments":{}}}),
        Some(3),
    )?;
    let envelope = status
        .pointer("/result/structuredContent")
        .cloned()
        .or_else(|| {
            status
                .pointer("/result/content/0/text")
                .and_then(Value::as_str)
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
        });
    if !envelope.is_some_and(|value| value.get("ok").and_then(Value::as_bool) == Some(true)) {
        return Err("MCP_STDIO_APP_NOT_READY".into());
    }
    drop(input);
    Ok(())
}

/// Test actual MCP negotiation and tool discovery, not merely an open socket.
/// No path or URL is supplied by the frontend and no redirect/proxy can leak
/// the ephemeral token. The live application status is checked through MCP.
#[cfg(feature = "desktop-http-probe")]
pub async fn probe(port: u16, token: &str) -> Result<(), String> {
    let url = format!("http://127.0.0.1:{port}/mcp");
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| "MCP_HTTP_CLIENT_FAILED")?;
    let init = client.post(&url).bearer_auth(token).header("Accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Mesh2Motion desktop test","version":"1"}}}))
        .send().await.map_err(|_| "MCP_HTTP_UNREACHABLE")?;
    let session = init
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .ok_or("MCP_HTTP_SESSION_MISSING")?
        .to_owned();
    let result = async {
        let response = sse_json(init, 1).await?;
        if response.pointer("/result/protocolVersion").and_then(Value::as_str) != Some("2025-11-25") { return Err("MCP_HTTP_NEGOTIATION_FAILED".into()); }
        let post = |body: Value| client.post(&url).bearer_auth(token).header("Accept", "application/json, text/event-stream")
            .header("Mcp-Session-Id", &session).header("Mcp-Protocol-Version", "2025-11-25").json(&body);
        let ready = post(json!({"jsonrpc":"2.0","method":"notifications/initialized"})).send().await.map_err(|_| "MCP_HTTP_INITIALIZATION_FAILED")?;
        if !ready.status().is_success() { return Err("MCP_HTTP_INITIALIZATION_FAILED".into()); }
        let response = sse_json(post(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"})).send().await.map_err(|_| "MCP_HTTP_LIST_FAILED")?, 2).await?;
        let mut actual = response.pointer("/result/tools").and_then(Value::as_array).ok_or("MCP_HTTP_TOOL_LIST_MISSING")?.iter()
            .filter_map(|tool| tool.get("name").and_then(Value::as_str)).collect::<Vec<_>>();
        let mut expected = crate::MCP_TOOL_NAMES.to_vec();
        actual.sort_unstable(); expected.sort_unstable();
        if actual != expected { return Err("MCP_HTTP_TOOL_INVENTORY_MISMATCH".into()); }
        let response = sse_json(post(json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"application_get_status","arguments":{}}})).send().await.map_err(|_| "MCP_HTTP_STATUS_FAILED")?, 3).await?;
        let envelope = response.pointer("/result/structuredContent").cloned().or_else(|| response.pointer("/result/content/0/text").and_then(Value::as_str).and_then(|text| serde_json::from_str::<Value>(text).ok()));
        if !envelope.is_some_and(|value| value.get("ok").and_then(Value::as_bool) == Some(true)) { return Err("MCP_HTTP_APP_NOT_READY".into()); }
        Ok(())
    }.await;
    let _ = client
        .delete(&url)
        .bearer_auth(token)
        .header("Mcp-Session-Id", &session)
        .header("Mcp-Protocol-Version", "2025-11-25")
        .send()
        .await;
    result
}

#[cfg(all(test, target_os = "linux", feature = "desktop-http-probe"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires built sidecar and explicitly disposable XDG runtime directory"]
    fn managed_http_probes_the_real_ipc_host_and_stops() {
        let binary = std::env::var_os("M2M_TEST_MCP_BINARY").expect("built sidecar path");
        let runtime = std::env::var("XDG_RUNTIME_DIR").expect("private test runtime");
        assert!(runtime.starts_with("/tmp/m2m-mcp-http-native-"));
        let store = crate::SnapshotStore::default();
        let host = crate::McpHost::start(store.clone()).unwrap();
        let port = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let process =
            ManagedHttp::start(Path::new(&binary), &host.endpoint().to_string_lossy(), port)
                .unwrap();
        let date = Command::new("date")
            .args(["-u", "+%Y-%m-%dT%H:%M:%SZ"])
            .output()
            .unwrap();
        assert!(date.status.success());
        store.publish_json(json!({
            "meta":{"schemaVersion":"1.0","sequence":1,"capturedAt":String::from_utf8(date.stdout).unwrap().trim(),"ageMs":0},
            "application":{"phase":"ready","page":"explore","version":"0.1.10","build":"native-http-fixture","uptimeMs":1000,"diagnosticsEnabled":false},
            "renderer":{"created":true,"contextLost":false,"loopState":{"active":true,"stopped":false,"consecutiveFailures":0},"canvas":{"width":640,"height":480}},
            "rigs":[], "animations":[],
            "scene":{"processStep":"load-model","model":{"loaded":false,"meshCount":0,"vertexCount":0,"triangleCount":0},"skeleton":{"loaded":false,"skeletonType":"human","boneCount":0},"animations":{"loadedCount":0},"camera":{"position":[0,0,0]},"objectCount":0}
        })).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(probe(port, &process.token))
            .unwrap();
        stdio_probe(Path::new(&binary), &host.endpoint().to_string_lossy()).unwrap();
        assert!(process
            .config()
            .pointer("/mcpServers/mesh2motion-rust-fork-desktop/headers/Authorization")
            .and_then(Value::as_str)
            .is_some_and(|value| value.starts_with("Bearer ")));
        assert!(
            ManagedHttp::start(Path::new(&binary), &host.endpoint().to_string_lossy(), port)
                .is_err()
        );
        drop(process);
        assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    }
}

/// Run the actual authenticated HTTP probe in the same packaged sidecar,
/// without loading an HTTP client stack into the GTK/WGPU process.
pub fn probe_process(binary: &Path, port: u16, token: &str) -> Result<(), String> {
    if !binary.is_absolute() || !binary.is_file() || port == 0 || token.len() != 64 {
        return Err("MCP_HTTP_INVALID_PROBE".into());
    }
    let mut child = Command::new(binary)
        .args(["--probe-http-port", &port.to_string()])
        .env_remove("M2M_MCP_AUTOSTART_APP")
        .env("M2M_MCP_HTTP_TOKEN", token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "MCP_HTTP_PROBE_SPAWN_FAILED")?;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err("MCP_HTTP_PROBE_REFUSED".into())
                }
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("MCP_HTTP_PROBE_TIMEOUT".into());
            }
        }
    }
}
