"""The HTTP layer: a small request/response shape and the default transport on ``urllib``.

A transport is any callable ``(Request) -> Response``; tests pass their own (see
``MockTransport``). The default honours the usual proxy environment variables and sends nothing
but the requests you make.
"""

from __future__ import annotations

import socket
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from typing import Callable, Dict, Iterable, Iterator, List, Optional, Union

from ._errors import APIConnectionError, APITimeoutError

__all__ = ["Request", "Response", "Transport", "UrllibTransport", "MockTransport"]

#: Bytes read per step of a stream.
_CHUNK = 16 * 1024


@dataclass
class Request:
    """One HTTP request."""

    method: str
    url: str
    headers: Dict[str, str]
    body: Optional[bytes]
    #: Seconds for connecting and for each read.
    timeout: float


@dataclass
class Response:
    """One HTTP response. ``chunks`` yields the body; read it once."""

    status: int
    #: Lower-case header names.
    headers: Dict[str, str]
    chunks: Iterable[bytes] = field(default_factory=list)
    close: Callable[[], None] = lambda: None

    def read(self) -> bytes:
        try:
            return b"".join(self.chunks)
        finally:
            self.close()


Transport = Callable[[Request], Response]


def _headers(msg) -> Dict[str, str]:
    return {k.lower(): v for k, v in msg.items()}


def _iter(resp) -> Iterator[bytes]:
    try:
        while True:
            try:
                chunk = resp.read1(_CHUNK) if hasattr(resp, "read1") else resp.read(_CHUNK)
            except (socket.timeout, TimeoutError) as e:
                raise APITimeoutError("no data within the timeout") from e
            except OSError as e:
                raise APIConnectionError(f"the connection broke: {e}") from e
            if not chunk:
                return
            yield chunk
    finally:
        resp.close()


class UrllibTransport:
    """The default transport (standard library only)."""

    def __init__(self) -> None:
        self._opener = urllib.request.build_opener()

    def __call__(self, request: Request) -> Response:
        req = urllib.request.Request(request.url, data=request.body, method=request.method,
                                     headers=request.headers)
        try:
            resp = self._opener.open(req, timeout=request.timeout)
        except urllib.error.HTTPError as e:
            return Response(e.code, _headers(e.headers), _iter(e), e.close)
        except urllib.error.URLError as e:
            if isinstance(e.reason, (socket.timeout, TimeoutError)):
                raise APITimeoutError(f"no answer within {request.timeout} s") from e
            raise APIConnectionError(f"could not reach the server: {e.reason}") from e
        except (socket.timeout, TimeoutError) as e:
            raise APITimeoutError(f"no answer within {request.timeout} s") from e
        except OSError as e:
            raise APIConnectionError(f"could not reach the server: {e}") from e
        return Response(resp.status, _headers(resp.headers), _iter(resp), resp.close)


Handler = Callable[[Request], Union[Response, Exception]]


class MockTransport:
    """A transport for tests: ``handler(request)`` returns a Response or an exception to raise.

    Every request is kept in ``requests``.
    """

    def __init__(self, handler: Handler) -> None:
        self.handler = handler
        self.requests: List[Request] = []

    def __call__(self, request: Request) -> Response:
        self.requests.append(request)
        result = self.handler(request)
        if isinstance(result, Exception):
            raise result
        return result
