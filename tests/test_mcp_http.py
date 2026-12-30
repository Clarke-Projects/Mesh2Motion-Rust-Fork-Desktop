"""Actual packaged-sidecar wire checks; requires M2M_TEST_MCP_BINARY."""

import http.client
import json
import os
import re
import secrets
import signal
import subprocess
import tempfile
from pathlib import Path

import pytest

BINARY = os.environ.get("M2M_TEST_MCP_BINARY")
pytestmark = pytest.mark.skipif(not BINARY, reason="set M2M_TEST_MCP_BINARY to the built sidecar")


def _message(body):
    return next(json.loads(line[5:].strip()) for line in body.splitlines() if line.startswith("data:") and line[5:].strip())


def test_actual_authenticated_sessions_and_stdio():
    assert BINARY is not None
    token = secrets.token_urlsafe(32)
    with tempfile.TemporaryDirectory() as temporary:
        env = os.environ.copy()
        env.pop("M2M_MCP_AUTOSTART_APP", None)
        env.update(M2M_MCP_HTTP_TOKEN=token, M2M_MCP_IPC_ENDPOINT=temporary + "/missing.sock")
        process = subprocess.Popen([BINARY, "--http-port", "0"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        try:
            assert process.stderr is not None
            port_match = re.search(r"listening=127\.0\.0\.1:(\d+)/mcp", process.stderr.readline())
            assert port_match is not None
            port = int(port_match.group(1))

            def request(method, body=None, *, auth=True, session=None, headers=None, path="/mcp"):
                request_headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
                if auth:
                    request_headers["Authorization"] = f"Bearer {token}"
                if session:
                    request_headers.update({"Mcp-Session-Id": session, "Mcp-Protocol-Version": "2025-11-25"})
                request_headers.update(headers or {})
                conn = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
                try:
                    conn.request(method, path, body=json.dumps(body) if body is not None else None, headers=request_headers)
                    result = conn.getresponse()
                    return result.status, result.headers, result.read().decode()
                finally:
                    conn.close()

            init = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "integration", "version": "1"}}}
            assert request("POST", init, auth=False)[0] == 401
            assert request("POST", init, headers={"Origin": "null"})[0] == 403
            assert request("POST", init, headers={"Host": "not-local.example"})[0] == 403
            assert request("POST", init, path="/anything")[0] == 404
            assert request("POST", {"x": "x" * (300 * 1024)})[0] == 413
            assert request("POST", {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})[0] == 400
            assert request("POST", init, headers={"Mcp-Protocol-Version": "2026-07-28"})[0] == 400

            def initialize():
                code, headers, body = request("POST", init)
                assert code == 200, body
                result = _message(body)["result"]
                assert result["protocolVersion"] == "2025-11-25"
                assert result["serverInfo"]["name"] == "mesh2motion-rust-fork-desktop-mcp"
                assert result["serverInfo"]["version"] == (Path(__file__).resolve().parents[1] / "VERSION").read_text().strip()
                session = headers["Mcp-Session-Id"]
                assert session
                assert request("POST", {"jsonrpc": "2.0", "method": "notifications/initialized"}, session=session)[0] == 202
                return session

            sessions = [initialize() for _ in range(8)]
            assert len(set(sessions)) == 8
            assert request("POST", init)[0] >= 400
            listing = {"jsonrpc": "2.0", "id": 2, "method": "tools/list"}
            code, _, body = request("POST", listing, session=sessions[0])
            assert code == 200
            http_names = sorted(tool["name"] for tool in _message(body)["result"]["tools"])
            source = (Path(__file__).resolve().parents[1] / 'crates/mcp-server/src/lib.rs').read_text()
            declared = re.search(r'pub const MCP_TOOL_NAMES: &\[&str\] = &\[(.*?)\];', source, re.DOTALL)
            assert declared is not None
            expected = sorted(re.findall(r'"([^"]+)"', declared.group(1)))
            assert len(expected) == 83
            assert http_names == expected
            assert "animation_library_import_glb" in http_names
            invalid = {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "animation_library_catalog", "arguments": {"limit": 0}}}
            code, _, body = request("POST", invalid, session=sessions[0])
            assert code == 200
            result = _message(body)["result"]
            envelope = result.get("structuredContent") or json.loads(result["content"][0]["text"])
            assert envelope["error"]["code"] == "BAD_REQUEST"
            assert request("POST", listing, session=sessions[0], headers={"Mcp-Protocol-Version": "2026-07-28"})[0] == 400
            assert request("DELETE", session=sessions[0])[0] in (200, 202)
            assert request("POST", listing, session=sessions[0])[0] == 404
            # Deleting one session doesn't affect the others, and frees capacity.
            assert request("POST", listing, session=sessions[1])[0] == 200
            sessions[0] = initialize()
            for session in sessions:
                assert request("DELETE", session=session)[0] in (200, 202)
            # Same sidecar, standard stdio transport, exact same inventory.
            messages = [init, {"jsonrpc": "2.0", "method": "notifications/initialized"}, listing]
            output = subprocess.run([BINARY], input="\n".join(json.dumps(m) for m in messages) + "\n", env=env, capture_output=True, text=True, timeout=12, check=True).stdout
            stdio_results = [json.loads(line) for line in output.splitlines() if line.strip()]
            stdio_listing = next(item for item in stdio_results if item.get("id") == 2)
            assert sorted(tool["name"] for tool in stdio_listing["result"]["tools"]) == http_names
        finally:
            process.send_signal(signal.SIGINT)
            try:
                process.wait(timeout=6)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()


def test_managed_sidecar_exits_when_parent_pipe_closes():
    assert BINARY is not None
    env = os.environ.copy()
    env.pop("M2M_MCP_AUTOSTART_APP", None)
    env["M2M_MCP_HTTP_TOKEN"] = secrets.token_urlsafe(32)
    with tempfile.TemporaryDirectory() as temporary:
        env["M2M_MCP_IPC_ENDPOINT"] = temporary + "/missing.sock"
        process = subprocess.Popen([BINARY, "--managed-http-port", "0"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            assert process.stdout is not None and process.stdin is not None
            ready = process.stdout.readline().strip()
            assert re.fullmatch(r"READY \d+", ready)
            port = int(ready.split()[1])
            # Colliding listeners must fail before claiming readiness.
            collision = subprocess.run([BINARY, "--http-port", str(port)], env=env, capture_output=True, timeout=5, check=False)
            assert collision.returncode != 0
            process.stdin.close()
            assert process.wait(timeout=8) == 0
            with pytest.raises(OSError):
                http.client.HTTPConnection("127.0.0.1", port, timeout=1).connect()
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
