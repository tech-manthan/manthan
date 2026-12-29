"""The client against a scripted server over a socket pair (standard library only)."""

from __future__ import annotations

import asyncio
import json
import pathlib
import socket
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from manthan_agent import ERROR_CODES, EVENT_TYPES, METHODS, PROTOCOL_VERSION  # noqa: E402
from manthan_agent import AgentClient, ConnectionClosed, RpcError  # noqa: E402
from manthan_agent import generated  # noqa: E402

THREAD = "thr_01kd7jw400e008000000000001"
FIXTURES = pathlib.Path(__file__).resolve().parents[4] / "crates" / "manthan-agent-protocol" / "tests" / "fixtures"


class FakeServer:
    """The server's end of the pair."""

    def __init__(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.reader = reader
        self.writer = writer

    async def next(self) -> dict:
        line = await asyncio.wait_for(self.reader.readline(), 5)
        if not line:
            raise AssertionError("the client closed")
        return json.loads(line)

    def send(self, message: dict) -> None:
        self.writer.write((json.dumps({"jsonrpc": "2.0", **message}) + "\n").encode())

    def raw(self, text: str) -> None:
        self.writer.write(text.encode())

    async def handshake(self) -> dict:
        init = await self.next()
        assert init["method"] == "initialize", init
        self.send({"id": init["id"], "result": {"protocol_version": "1.0", "server_info": {"name": "manthan", "version": "t"}, "home": "/h"}})
        done = await self.next()
        assert done["method"] == "initialized", done
        return init

    def event(self, seq: int, event: dict, thread: str = THREAD) -> None:
        self.send({"method": "thread/event", "params": {"thread_id": thread, "seq": seq, "at": 1, "event": event}})


OPEN: list = []


async def pair() -> tuple[asyncio.StreamReader, asyncio.StreamWriter, FakeServer]:
    a, b = socket.socketpair()
    client_reader, client_writer = await asyncio.open_connection(sock=a)
    server_reader, server_writer = await asyncio.open_connection(sock=b)
    OPEN.extend([client_writer, server_writer])
    return client_reader, client_writer, FakeServer(server_reader, server_writer)


async def connected(**options) -> tuple[AgentClient, FakeServer, dict]:
    reader, writer, server = await pair()
    connecting = asyncio.ensure_future(AgentClient.connect(reader, writer, **options))
    init = await server.handshake()
    return await connecting, server, init


class ClientTests(unittest.IsolatedAsyncioTestCase):
    async def asyncTearDown(self) -> None:
        while OPEN:
            writer = OPEN.pop()
            writer.close()
            try:
                await writer.wait_closed()
            except (ConnectionError, OSError):
                pass
        await asyncio.sleep(0)

    async def test_handshake_sends_version_and_capabilities(self) -> None:
        async def allow(_params: dict) -> dict:
            return {"decision": {"type": "allow_once"}}

        client, _, init = await connected(on_approval=allow, opt_out_events=["item_delta"])
        self.assertEqual(init["params"]["protocol_version"], PROTOCOL_VERSION)
        self.assertEqual(init["params"]["capabilities"], {"approvals": True, "input_requests": False, "opt_out_events": ["item_delta"]})
        self.assertEqual(client.server["home"], "/h")

    async def test_refused_handshake_raises(self) -> None:
        reader, writer, server = await pair()
        connecting = asyncio.ensure_future(AgentClient.connect(reader, writer))
        init = await server.next()
        server.send({"id": init["id"], "error": {"code": ERROR_CODES["unsupported_version"], "message": "no", "data": {"server": "2.0"}}})
        with self.assertRaises(RpcError) as caught:
            await connecting
        self.assertEqual(caught.exception.code_name, "unsupported_version")
        self.assertEqual(caught.exception.data, {"server": "2.0"})

    async def test_answers_match_requests_and_garbage_is_ignored(self) -> None:
        client, server, _ = await connected()
        listing = asyncio.ensure_future(client.request("thread/list", {}))
        reading = asyncio.ensure_future(client.request("thread/read", {"thread_id": THREAD}))
        a = await server.next()
        b = await server.next()
        server.raw("not json\n[1]\n")
        server.send({"id": 999, "result": {}})
        server.send({"id": b["id"], "error": {"code": -32003, "message": "gone"}})
        server.send({"id": a["id"], "result": {"threads": []}})
        self.assertEqual(await listing, {"threads": []})
        with self.assertRaises(RpcError) as caught:
            await reading
        self.assertEqual(caught.exception.code_name, "thread_not_found")
        self.assertIsNone(RpcError(-1, "x").code_name)

    async def test_cancelling_a_request_sends_cancel(self) -> None:
        client, server, _ = await connected()
        slow = asyncio.ensure_future(client.request("thread/list", {}))
        sent = await server.next()
        slow.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await slow
        cancel = await server.next()
        self.assertEqual(cancel, {"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": sent["id"]}})

    async def test_run_turn_collects_events_and_answers_approvals(self) -> None:
        seen = []

        async def allow(params: dict) -> dict:
            seen.append(params["request"]["prompt"]["tool"])
            return {"decision": {"type": "allow_once"}}

        client, server, _ = await connected(on_approval=allow)
        turn = asyncio.ensure_future(client.run_turn(THREAD, "hello"))
        start = await server.next()
        self.assertEqual(start["params"], {"thread_id": THREAD, "input": {"content": [{"type": "text", "text": "hello"}]}})
        server.event(0, {"type": "thread_started", "thread": {}})
        server.send({"id": start["id"], "result": {}})
        server.event(1, {"type": "turn_started"})
        server.send({"id": "srv-1", "method": "approval/request", "params": {"request": {"prompt": {"tool": "bash"}}}})
        answer = await server.next()
        self.assertEqual(answer, {"jsonrpc": "2.0", "id": "srv-1", "result": {"decision": {"type": "allow_once"}}})
        server.event(5, {"type": "warning", "message": "x"}, thread="thr_other")
        server.event(2, {"type": "turn_completed", "status": "completed"})
        result = await turn
        self.assertEqual(result.status, "completed")
        self.assertEqual([e["seq"] for e in result.events], [1, 2])
        self.assertEqual(seen, ["bash"])

    async def test_withdrawn_requests_cancel_the_handler_and_failures_answer_errors(self) -> None:
        cancelled = asyncio.Event()

        async def wait_forever(_params: dict) -> dict:
            try:
                await asyncio.sleep(3600)
            finally:
                cancelled.set()
            return {}

        async def fail(_params: dict) -> dict:
            raise RuntimeError("no user here")

        _client, server, _ = await connected(on_approval=wait_forever, on_input=fail)
        server.send({"id": "srv-1", "method": "approval/request", "params": {}})
        await asyncio.sleep(0.05)
        server.send({"method": "$/cancelRequest", "params": {"id": "srv-1"}})
        server.send({"id": "srv-2", "method": "input/request", "params": {}})
        answer = await server.next()
        self.assertEqual(answer["id"], "srv-2")
        self.assertEqual(answer["error"], {"code": ERROR_CODES["internal_error"], "message": "no user here"})
        await asyncio.wait_for(cancelled.wait(), 5)
        server.send({"id": 3, "method": "other/thing", "params": {}})
        unknown = await server.next()
        self.assertEqual(unknown["error"]["code"], ERROR_CODES["method_not_found"])

    async def test_a_closed_connection_fails_pending_requests_and_ends_streams(self) -> None:
        client, server, _ = await connected()
        async with client.events(THREAD) as stream:
            pending = asyncio.ensure_future(client.request("thread/list", {}))
            await server.next()
            server.writer.close()
            with self.assertRaises(ConnectionClosed):
                await pending
            self.assertEqual([e async for e in stream], [])
        with self.assertRaises(ConnectionClosed):
            await client.request("thread/list", {})
        await client.close()


class GeneratedTests(unittest.TestCase):
    def test_constants_match_the_committed_schema(self) -> None:
        schema = json.loads((pathlib.Path(__file__).resolve().parents[2] / "schema" / "app-server.v1.json").read_text())
        self.assertEqual(schema["x-manthan-protocol-version"], PROTOCOL_VERSION)
        self.assertEqual([m["name"] for m in schema["x-manthan-methods"]], [m["name"] for m in METHODS])
        self.assertEqual(schema["x-manthan-error-codes"], ERROR_CODES)

    def test_every_fixture_variant_is_known(self) -> None:
        for file, known in [
            ("ops.json", generated.OP_TYPES),
            ("approval-decisions.json", generated.APPROVAL_DECISION_TYPES),
            ("targets.json", generated.PERMISSION_TARGET_TYPES),
            ("user-content.json", generated.USER_CONTENT_TYPES),
        ]:
            for value in json.loads((FIXTURES / file).read_text()):
                self.assertIn(value["type"], known, file)
        for line in (FIXTURES / "events.jsonl").read_text().splitlines():
            if line.strip():
                self.assertIn(json.loads(line)["event"]["type"], EVENT_TYPES)
        for item in json.loads((FIXTURES / "turn.json").read_text())["items"]:
            self.assertIn(item["type"], generated.ITEM_TYPES)


if __name__ == "__main__":
    unittest.main()
