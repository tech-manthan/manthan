"""Server-sent events: an incremental decoder and the ``Stream`` that chat and completion calls
return with ``stream=True``."""

from __future__ import annotations

import codecs
import json
from typing import Generic, Iterator, List, NamedTuple, Optional, TypeVar

from ._errors import APIConnectionError, error_from_event
from ._object import wrap
from ._transport import Response

__all__ = ["SseEvent", "SseDecoder", "Stream"]

#: Longest line or event accepted (the server's own frames are far smaller).
MAX_EVENT_BYTES = 4 * 1024 * 1024

T = TypeVar("T")


class SseEvent(NamedTuple):
    """One decoded event."""

    event: Optional[str]
    data: str


class SseDecoder:
    """Incremental SSE decoder. Lines end at LF, CR LF or CR; comments (keep-alives, queue
    positions) are dropped; ``data:`` lines of one event are joined with LF."""

    def __init__(self) -> None:
        self._utf8 = codecs.getincrementaldecoder("utf-8")()
        self._line = ""
        self._data: Optional[List[str]] = None
        self._event: Optional[str] = None
        self._after_cr = False
        self._started = False

    def push(self, chunk: bytes) -> List[SseEvent]:
        """Feeds bytes and returns the events they complete."""
        try:
            text = self._utf8.decode(chunk)
        except UnicodeDecodeError as e:
            raise APIConnectionError("the stream is not UTF-8") from e
        out: List[SseEvent] = []
        i = 0
        while i < len(text):
            if self._after_cr and text[i] == "\n":
                self._after_cr = False
                i += 1
                continue
            self._after_cr = False
            j = i
            while j < len(text) and text[j] not in "\r\n":
                j += 1
            self._line += text[i:j]
            if len(self._line) > MAX_EVENT_BYTES:
                raise APIConnectionError("stream event too long")
            if j == len(text):
                break
            self._after_cr = text[j] == "\r"
            i = j + 1
            ev = self._end_line()
            if ev is not None:
                out.append(ev)
        return out

    def finish(self) -> List[SseEvent]:
        """The body ended: deliver a last event even without its closing blank line."""
        out = self.push(b"")
        if self._line:
            ev = self._end_line()
            if ev is not None:
                out.append(ev)
        ev = self._end_line()
        if ev is not None:
            out.append(ev)
        return out

    def _end_line(self) -> Optional[SseEvent]:
        line, self._line = self._line, ""
        if not self._started:
            self._started = True
            line = line.lstrip("\ufeff")
        if line == "":
            data, event = self._data, self._event
            self._data, self._event = None, None
            return None if data is None else SseEvent(event, "\n".join(data))
        if line.startswith(":"):
            return None
        name, _, value = line.partition(":")
        if value.startswith(" "):
            value = value[1:]
        if name == "data":
            if self._data is None:
                self._data = []
            self._data.append(value)
            if sum(len(s) for s in self._data) > MAX_EVENT_BYTES:
                raise APIConnectionError("stream event too long")
        elif name == "event":
            self._event = value
        return None


class Stream(Generic[T]):
    """A stream of parsed events; iterate it, or use it as a context manager.

    ``close()`` stops early (the server then cancels the generation). An ``{"error": ...}``
    event raises an ``APIError`` with ``in_stream=True``. Each wait for more bytes is bounded by
    the client's ``timeout``.
    """

    def __init__(self, response: Response) -> None:
        self.response = response
        self._consumed = False

    @property
    def headers(self):
        """Response headers (``x-request-id``, ``x-manthan-model``, ...)."""
        return self.response.headers

    def __iter__(self) -> Iterator[T]:
        if self._consumed:
            raise RuntimeError("a stream can be iterated only once")
        self._consumed = True
        decoder = SseDecoder()
        try:
            chunks = iter(self.response.chunks)
            while True:
                chunk = next(chunks, None)
                events = decoder.finish() if chunk is None else decoder.push(chunk)
                for ev in events:
                    if ev.data == "[DONE]":
                        return
                    try:
                        parsed = json.loads(ev.data)
                    except ValueError as e:
                        raise APIConnectionError("the stream sent an event that is not JSON") from e
                    if isinstance(parsed, dict) and "error" in parsed:
                        raise error_from_event(parsed)
                    yield wrap(parsed)
                if chunk is None:
                    return
        finally:
            self.close()

    def close(self) -> None:
        """Closes the connection."""
        self.response.close()

    def __enter__(self) -> "Stream[T]":
        return self

    def __exit__(self, *exc) -> None:
        self.close()
