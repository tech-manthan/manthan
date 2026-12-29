"""End to end: the real `manthan app-server` binary driven through this client, with a local
mock of an OpenAI-compatible model server (no network, no real model).

The binary: `MANTHAN_BIN`, else `$CARGO_TARGET_DIR/debug/manthan`, else
`<repo>/target/debug/manthan`. Without one the test is skipped, except under `CI`."""

from __future__ import annotations

import asyncio
import json
import os
import pathlib
import shutil
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from manthan_agent import AgentClient, RpcError  # noqa: E402

ROOT = pathlib.Path(__file__).resolve().parents[4]


def binary() -> str | None:
    candidates = [
        os.environ.get("MANTHAN_BIN"),
        os.path.join(os.environ["CARGO_TARGET_DIR"], "debug", "manthan") if os.environ.get("CARGO_TARGET_DIR") else None,
        str(ROOT / "target" / "debug" / "manthan"),
    ]
    return next((c for c in candidates if c and os.path.exists(c)), None)


def chunk(delta: dict, finish: str | None = None) -> str:
    body = {"id": "chatcmpl-test", "object": "chat.completion.chunk", "created": 1, "model": "tiny",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
    return f"data: {json.dumps(body)}\n\n"


USAGE = "data: " + json.dumps({"id": "chatcmpl-test", "object": "chat.completion.chunk", "created": 1, "model": "tiny",
                               "choices": [], "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}}) + "\n\n"


def sse_text(text: str) -> str:
    out = chunk({"role": "assistant", "content": ""})
    for word in text.split(" "):
        out += chunk({"content": word + " "})
    return out + chunk({}, "stop") + USAGE + "data: [DONE]\n\n"


def sse_tool_call(call_id: str, name: str, args: dict) -> str:
    out = chunk({"role": "assistant", "content": None})
    out += chunk({"tool_calls": [{"index": 0, "id": call_id, "type": "function",
                                  "function": {"name": name, "arguments": json.dumps(args)}}]})
    return out + chunk({}, "tool_calls") + USAGE + "data: [DONE]\n\n"


class MockModel:
    """Serves the scripted streams in order on 127.0.0.1."""

    def __init__(self, replies: list[str]) -> None:
        self.replies = list(replies)
        self.requests: list[dict] = []
        model = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self) -> None:  # noqa: N802 - the http.server name
                length = int(self.headers.get("content-length", "0"))
                model.requests.append(json.loads(self.rfile.read(length) or b"{}"))
                if not self.path.endswith("/chat/completions") or not model.replies:
                    self.send_response(500)
                    self.end_headers()
                    return
                body = model.replies.pop(0).encode()
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.send_header("content-length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_args: object) -> None:
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


CONFIG = """model = {{ provider = "local", model = "tiny" }}

[providers.local]
kind = "openai-compatible"
base_url = "{url}/v1"
max_retries = 0
first_byte_timeout = 10

[providers.local.models.tiny]
context_window = 8192
max_output_tokens = 1024
tool_calling = true

[store]
sync_transcripts = false

[app_server]
enabled = true
"""


class EndToEnd(unittest.IsolatedAsyncioTestCase):
    async def test_full_turn_with_an_approval(self) -> None:
        bin_path = binary()
        if bin_path is None:
            if os.environ.get("CI"):
                self.fail("no manthan binary: set MANTHAN_BIN or run `cargo build -p manthan-cli`")
            self.skipTest("no manthan binary (set MANTHAN_BIN or run `cargo build -p manthan-cli`)")
        model = MockModel([
            sse_tool_call("call_1", "read", {"path": "notes.txt"}),
            sse_tool_call("call_2", "bash", {"command": "rm notes.txt"}),
            sse_text("I read the notes and removed them."),
        ])
        self.addCleanup(model.close)
        base = pathlib.Path(tempfile.mkdtemp(prefix="manthan-agent-py-")).resolve()
        self.addCleanup(shutil.rmtree, base, True)
        home, repo = base / "home", base / "repo"
        (home / ".manthan").mkdir(parents=True)
        (repo / ".git").mkdir(parents=True)
        (repo / "notes.txt").write_text("the answer is 42\n")
        (home / ".manthan" / "config.toml").write_text(CONFIG.format(url=model.url))

        approvals: list[dict] = []

        async def allow(params: dict) -> dict:
            approvals.append(params)
            return {"decision": {"type": "allow_once"}}

        env = {"PATH": os.environ.get("PATH", ""), "HOME": str(home), "MANTHAN_CLI_HOME": str(home / ".manthan"), "NO_COLOR": "1"}
        client = await AgentClient.spawn(command=bin_path, cwd=repo, env=env, on_approval=allow,
                                         client_info={"name": "py-e2e", "version": "0"})
        try:
            self.assertEqual(client.server["protocol_version"], "1.0")
            opened = await client.start_thread(repo)
            thread_id = opened["thread"]["id"]
            result = await asyncio.wait_for(client.run_turn(thread_id, "Read the notes, then delete them."), 30)
            self.assertEqual(result.status, "completed")
            types = [e["event"]["type"] for e in result.events]
            self.assertEqual(types[0], "turn_started")
            self.assertIn("approval_requested", types)
            seqs = [e["seq"] for e in result.events]
            self.assertEqual(seqs, list(range(seqs[0], seqs[0] + len(seqs))))
            self.assertEqual([a["request"]["prompt"]["tool"] for a in approvals], ["bash"])
            self.assertFalse((repo / "notes.txt").exists())
            self.assertEqual(len(model.requests), 3)

            listed = await client.request("thread/list", {})
            self.assertEqual(listed["threads"][0]["id"], thread_id)
            read = await client.request("thread/read", {"thread_id": thread_id})
            self.assertEqual(read["turns"][0]["status"], "completed")
            with self.assertRaises(RpcError) as caught:
                await client.request("thread/read", {"thread_id": "thr_01kd7jw400e008000000000001"})
            self.assertEqual(caught.exception.code_name, "thread_not_found")
        finally:
            await asyncio.wait_for(client.close(), 20)
        self.assertEqual(client.returncode, 0)


if __name__ == "__main__":
    unittest.main()
