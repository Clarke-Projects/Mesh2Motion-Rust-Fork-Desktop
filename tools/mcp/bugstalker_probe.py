"""Run a real BugStalker DAP breakpoint on a harmless sidecar argument error.

Invoke under an external timeout. Never attaches to the owner's application.
"""
import argparse
import json
import os
import subprocess
from pathlib import Path
from typing import IO, Any


def packet(stream: IO[bytes]) -> dict[str, Any]:
    headers = {}
    while True:
        line = stream.readline()
        if not line:
            raise EOFError("DAP connection ended")
        if not line.strip():
            break
        key, value = line.decode().split(":", 1)
        headers[key.lower()] = value.strip()
    count = int(headers["content-length"])
    data = bytearray()
    while len(data) < count:
        chunk = stream.read(count - len(data))
        if not chunk:
            raise EOFError("Incomplete DAP message")
        data.extend(chunk)
    message = json.loads(data)
    print("RECEIVED", json.dumps(message), flush=True)
    return message


def probe(binary: Path, source: Path) -> None:
    env = dict(os.environ)
    env.pop("M2M_MCP_AUTOSTART_APP", None)
    process = subprocess.Popen(
        ["/usr/bin/bs", "--dap-local", "--dap-oneshot"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        env=env, bufsize=0,
    )
    writer, reader, errors = process.stdin, process.stdout, process.stderr
    assert writer is not None and reader is not None and errors is not None
    sequence = 0

    def send(command: str, arguments: dict[str, Any]) -> int:
        nonlocal sequence
        sequence += 1
        data = json.dumps({
            "seq": sequence, "type": "request", "command": command, "arguments": arguments,
        }).encode()
        message = f"Content-Length: {len(data)}\r\n\r\n".encode() + data
        # The stream is unbuffered; handle a partial write explicitly.
        while message:
            count = writer.write(message)
            if not count:
                raise EOFError("Cannot write DAP request")
            message = message[count:]
        print("SENT", command, flush=True)
        return sequence

    def response(request_id: int) -> dict[str, Any]:
        for _ in range(100):
            message = packet(reader)
            if message.get("request_seq") == request_id:
                assert message.get("success"), message
                return message
        raise RuntimeError("DAP response missing")

    try:
        response(send("initialize", {
            "clientID": "m2m-qa", "adapterID": "bugstalker",
            "pathFormat": "path", "linesStartAt1": True, "columnsStartAt1": True,
        }))
        send("launch", {"program": str(binary), "args": ["--help"], "cwd": str(source.parent)})
        for _ in range(100):
            if packet(reader).get("event") == "initialized":
                break
        else:
            raise RuntimeError("DAP initialize event missing")
        line = next(
            index for index, value in enumerate(source.read_text().splitlines(), 1)
            if "return Err(io::Error::new(" in value
        )
        result = response(send("setBreakpoints", {
            "source": {"name": source.name, "path": str(source)},
            "breakpoints": [{"line": line}],
        }))
        assert result["body"]["breakpoints"][0]["verified"], result
        send("configurationDone", {})
        for _ in range(100):
            message = packet(reader)
            if message.get("event") == "stopped":
                thread = message["body"]["threadId"]
                if message["body"].get("reason") != "breakpoint":
                    send("continue", {"threadId": thread})
                    continue
                stack = response(send("stackTrace", {"threadId": thread, "startFrame": 0, "levels": 12}))
                assert any(
                    frame.get("source", {}).get("path") == str(source)
                    for frame in stack["body"]["stackFrames"]
                ), stack
                print("PASS actual Rust breakpoint and stack trace", flush=True)
                response(send("disconnect", {"terminateDebuggee": True}))
                return
            if message.get("event") in ("exited", "terminated"):
                raise RuntimeError("Debuggee exited before reaching breakpoint")
        raise RuntimeError("DAP breakpoint stop missing")
    finally:
        if process.poll() is None:
            process.terminate()
            try:
                process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()
        print("STDERR", errors.read().decode(errors="replace"), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("source", type=Path)
    args = parser.parse_args()
    probe(args.binary.resolve(strict=True), args.source.resolve(strict=True))
