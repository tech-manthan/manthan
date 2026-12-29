"""The app-server client: the handshake, requests, events and answers to the server's own
requests (approvals, questions), over asyncio streams. One JSON-RPC message per line."""

from __future__ import annotations

import asyncio
import contextlib
import json
import os
from collections.abc import AsyncIterator, Awaitable, Callable, Mapping, Sequence
from dataclasses import dataclass, field
from typing import Any

from .generated import ERROR_CODES, PROTOCOL_VERSION

ApprovalHandler = Callable[[dict[str, Any]], Awaitable[dict[str, Any]]]
"""Answers `approval/request` params with an `ApprovalRequestResult`. Cancelled (the task) when
the server withdraws the request."""

InputHandler = Callable[[dict[str, Any]], Awaitable[dict[str, Any]]]
"""Answers `input/request` params with an `InputRequestResult`. Cancelled when withdrawn."""

# Lines can carry whole transcripts; the server's limit is 16 MiB.
_LINE_LIMIT = 16 * 1024 * 1024 + 1


class RpcError(Exception):
    """The server answered a request with an error."""

    def __init__(self, code: int, message: str, data: Any = None) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.data = data

    @property
    def code_name(self) -> str | None:
        """The code's name (`thread_not_found`, ...), or None for one this version does not know."""
        for name, code in ERROR_CODES.items():
            if code == self.code:
                return name
        return None


class ConnectionClosed(Exception):
    """The connection closed before the answer came."""


@dataclass
class TurnResult:
    """The end of a turn run with `AgentClient.run_turn`."""

    status: str
    events: list[dict[str, Any]] = field(default_factory=list)


class AgentClient:
    """A client of one app-server connection. Use `spawn`, `connect_unix` or `connect`."""

    def __init__(
        self,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        *,
        on_approval: ApprovalHandler | None = None,
        on_input: InputHandler | None = None,
        process: asyncio.subprocess.Process | None = None,
    ) -> None:
        self._reader = reader
        self._writer = writer
        self._on_approval = on_approval
        self._on_input = on_input
        self._process = process
        self._next_id = 0
        self._pending: dict[Any, asyncio.Future[Any]] = {}
        self._answering: dict[Any, asyncio.Task[None]] = {}
        self._queues: list[tuple[str | None, asyncio.Queue[dict[str, Any] | None]]] = []
        self._closed: BaseException | None = None
        self._read_task = asyncio.ensure_future(self._read())
        self.server: dict[str, Any] | None = None
        """What `initialize` answered."""

    # ----- connecting -----

    @classmethod
    async def connect(
        cls,
        reader: asyncio.StreamReader,
        writer: asyncio.StreamWriter,
        *,
        client_info: Mapping[str, str] | None = None,
        on_approval: ApprovalHandler | None = None,
        on_input: InputHandler | None = None,
        opt_out_events: Sequence[str] = (),
        process: asyncio.subprocess.Process | None = None,
    ) -> AgentClient:
        """Connects over a stream pair and runs the handshake."""
        client = cls(reader, writer, on_approval=on_approval, on_input=on_input, process=process)
        capabilities: dict[str, Any] = {
            "approvals": on_approval is not None,
            "input_requests": on_input is not None,
        }
        if opt_out_events:
            capabilities["opt_out_events"] = list(opt_out_events)
        try:
            client.server = await client.request(
                "initialize",
                {
                    "client_info": dict(client_info or {"name": "manthan-agent", "version": "0.0.0"}),
                    "protocol_version": PROTOCOL_VERSION,
                    "capabilities": capabilities,
                },
            )
        except BaseException:
            await client._abort()
            raise
        await client.notify("initialized", {})
        return client

    @classmethod
    async def spawn(
        cls,
        *,
        command: str = "manthan",
        args: Sequence[str] = (),
        cwd: str | os.PathLike[str] | None = None,
        env: Mapping[str, str] | None = None,
        **options: Any,
    ) -> AgentClient:
        """Starts `manthan app-server` (stdio) and connects to it. Its stderr is inherited."""
        process = await asyncio.create_subprocess_exec(
            command,
            "app-server",
            *args,
            cwd=cwd,
            env=dict(env) if env is not None else None,
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            limit=_LINE_LIMIT,
        )
        assert process.stdin is not None and process.stdout is not None
        # The writer side of a subprocess pipe is a StreamWriter already.
        return await cls.connect(process.stdout, process.stdin, process=process, **options)

    @classmethod
    async def connect_unix(cls, path: str | os.PathLike[str], **options: Any) -> AgentClient:
        """Connects to `manthan app-server --listen unix:<path>`."""
        reader, writer = await asyncio.open_unix_connection(os.fspath(path), limit=_LINE_LIMIT)
        return await cls.connect(reader, writer, **options)

    # ----- requests -----

    async def request(self, method: str, params: Any = None) -> Any:
        """Sends a request and returns its result; raises `RpcError` on an error answer.
        Cancelling the awaiting task sends `$/cancelRequest`."""
        if self._closed is not None:
            raise ConnectionClosed(str(self._closed)) from self._closed
        self._next_id += 1
        request_id = self._next_id
        future: asyncio.Future[Any] = asyncio.get_running_loop().create_future()
        self._pending[request_id] = future
        message: dict[str, Any] = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = params
        await self._send(message)
        try:
            return await future
        except asyncio.CancelledError:
            if self._pending.pop(request_id, None) is not None:
                with contextlib.suppress(Exception):
                    await self._send({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": request_id}})
            raise

    async def notify(self, method: str, params: Any = None) -> None:
        """Sends a notification."""
        message: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        await self._send(message)

    async def start_thread(self, cwd: str | os.PathLike[str], **params: Any) -> dict[str, Any]:
        """`thread/start`; returns `ThreadOpened`."""
        return await self.request("thread/start", {"cwd": os.fspath(cwd), **params})

    async def run_turn(self, thread_id: str, text: str | Mapping[str, Any]) -> TurnResult:
        """Starts a turn and waits for its `turn_completed`, collecting the thread's events
        from `turn_started` on. Approvals and questions go to the handlers."""
        user_input = {"content": [{"type": "text", "text": text}]} if isinstance(text, str) else dict(text)
        events: list[dict[str, Any]] = []
        async with self.events(thread_id) as stream:
            await self.request("turn/start", {"thread_id": thread_id, "input": user_input})
            async for envelope in stream:
                event = envelope.get("event", {})
                if not events and event.get("type") != "turn_started":
                    continue  # queued before this turn, like a new thread's `thread_started`
                events.append(envelope)
                if event.get("type") == "turn_completed":
                    return TurnResult(status=str(event.get("status")), events=events)
        raise ConnectionClosed("the connection closed during the turn")

    def events(self, thread_id: str | None = None) -> _EventStream:
        """The events of `thread_id` (or of every thread) from now on: `async with
        client.events(t) as stream: async for envelope in stream: ...`."""
        return _EventStream(self, thread_id)

    async def close(self) -> None:
        """Sends `shutdown`, closes the connection and waits for a spawned server to exit."""
        if self._closed is None:
            with contextlib.suppress(RpcError, ConnectionClosed):
                await self.request("shutdown", {})
        await self._abort()
        if self._process is not None:
            await self._process.wait()

    @property
    def returncode(self) -> int | None:
        """The spawned server's exit code, once it exited."""
        return self._process.returncode if self._process is not None else None

    async def __aenter__(self) -> AgentClient:
        return self

    async def __aexit__(self, *exc: object) -> None:
        await self.close()

    # ----- internals -----

    async def _abort(self) -> None:
        with contextlib.suppress(Exception):
            self._writer.close()
        with contextlib.suppress(Exception):
            await self._writer.wait_closed()
        with contextlib.suppress(Exception):
            await self._read_task
        self._shut(ConnectionClosed("closed"))

    async def _send(self, message: dict[str, Any]) -> None:
        if self._closed is not None:
            raise ConnectionClosed(str(self._closed))
        line = json.dumps(message, separators=(",", ":"), ensure_ascii=False) + "\n"
        try:
            self._writer.write(line.encode())
            await self._writer.drain()
        except (ConnectionError, RuntimeError) as e:
            self._shut(e)
            raise ConnectionClosed(str(e)) from e

    async def _read(self) -> None:
        try:
            while True:
                line = await self._reader.readline()
                if not line:
                    break
                try:
                    message = json.loads(line)
                except ValueError:
                    continue
                if isinstance(message, dict) and message.get("jsonrpc") == "2.0":
                    self._dispatch(message)
        except (ConnectionError, ValueError, asyncio.LimitOverrunError) as e:
            self._shut(e)
        finally:
            self._shut(ConnectionClosed("the app-server connection closed"))

    def _shut(self, error: BaseException) -> None:
        if self._closed is not None:
            return
        self._closed = error
        for future in self._pending.values():
            if not future.done():
                future.set_exception(ConnectionClosed(str(error)))
        self._pending.clear()
        for task in self._answering.values():
            task.cancel()
        self._answering.clear()
        for _, queue in self._queues:
            queue.put_nowait(None)

    def _dispatch(self, m: dict[str, Any]) -> None:
        method = m.get("method")
        message_id = m.get("id")
        if method is None:
            future = self._pending.pop(message_id, None) if message_id is not None else None
            if future is None or future.done():
                return
            error = m.get("error")
            if isinstance(error, dict):
                future.set_exception(
                    RpcError(int(error.get("code", 0)), str(error.get("message", "")), error.get("data"))
                )
            else:
                future.set_result(m.get("result"))
            return
        if message_id is None:
            self._on_notification(str(method), m.get("params"))
        else:
            task = asyncio.ensure_future(self._on_request(message_id, str(method), m.get("params")))
            self._answering[message_id] = task
            task.add_done_callback(lambda _t, i=message_id: self._answering.pop(i, None))

    def _on_notification(self, method: str, params: Any) -> None:
        if method == "thread/event" and isinstance(params, dict):
            for thread_id, queue in self._queues:
                if thread_id is None or params.get("thread_id") == thread_id:
                    queue.put_nowait(params)
        elif method == "$/cancelRequest" and isinstance(params, dict):
            task = self._answering.pop(params.get("id"), None)
            if task is not None:
                task.cancel()

    async def _on_request(self, request_id: Any, method: str, params: Any) -> None:
        handler = {"approval/request": self._on_approval, "input/request": self._on_input}.get(method)
        if handler is None:
            await self._answer_error(request_id, ERROR_CODES["method_not_found"], f"this client does not handle {method}")
            return
        try:
            result = await handler(params if isinstance(params, dict) else {})
        except asyncio.CancelledError:
            return  # withdrawn: no answer
        except Exception as e:  # noqa: BLE001 - any handler failure becomes an error answer
            await self._answer_error(request_id, ERROR_CODES["internal_error"], str(e) or type(e).__name__)
            return
        with contextlib.suppress(ConnectionClosed):
            await self._send({"jsonrpc": "2.0", "id": request_id, "result": result})

    async def _answer_error(self, request_id: Any, code: int, message: str) -> None:
        with contextlib.suppress(ConnectionClosed):
            await self._send({"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message}})


class _EventStream:
    """An async iterator over event envelopes, registered while its `async with` is open."""

    def __init__(self, client: AgentClient, thread_id: str | None) -> None:
        self._client = client
        self._entry: tuple[str | None, asyncio.Queue[dict[str, Any] | None]] = (thread_id, asyncio.Queue())

    async def __aenter__(self) -> _EventStream:
        self._client._queues.append(self._entry)
        if self._client._closed is not None:
            self._entry[1].put_nowait(None)
        return self

    async def __aexit__(self, *exc: object) -> None:
        with contextlib.suppress(ValueError):
            self._client._queues.remove(self._entry)

    def __aiter__(self) -> AsyncIterator[dict[str, Any]]:
        return self

    async def __anext__(self) -> dict[str, Any]:
        item = await self._entry[1].get()
        if item is None:
            self._entry[1].put_nowait(None)  # stay ended
            raise StopAsyncIteration
        return item
