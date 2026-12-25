"""Typed errors.

The class follows the HTTP status (as in the OpenAI library); ``code`` is the server's stable
error code, so callers can branch on it (``except NotFoundError as e: if e.code == ...``).
"""

from __future__ import annotations

import json
from typing import Any, Mapping, Optional

from ._generated import ERROR_CODES

__all__ = [
    "ManthanError",
    "APIError",
    "BadRequestError",
    "AuthenticationError",
    "PermissionDeniedError",
    "FeatureDisabledError",
    "NotFoundError",
    "ConflictError",
    "UnprocessableEntityError",
    "RateLimitError",
    "InternalServerError",
    "NotAvailableYetError",
    "ServiceUnavailableError",
    "APIConnectionError",
    "APITimeoutError",
]


class ManthanError(Exception):
    """The base of every error this library raises."""


class APIError(ManthanError):
    """The server answered with an error status, or sent an error inside a stream."""

    def __init__(
        self,
        status: int,
        message: str,
        *,
        code: Optional[str] = None,
        type: Optional[str] = None,
        param: Optional[str] = None,
        headers: Optional[Mapping[str, str]] = None,
        body: Any = None,
        in_stream: bool = False,
    ) -> None:
        super().__init__(message)
        #: HTTP status; for an error inside a stream, the status its code stands for.
        self.status = status
        self.message = message
        #: Stable error code such as ``model_not_found``; None for a body without one.
        self.code = code
        #: Error type such as ``not_found_error``.
        self.type = type
        #: The request field the error is about, as a JSON path.
        self.param = param
        #: Response headers, lower-case names (empty for an error inside a stream).
        self.headers = dict(headers or {})
        #: ``x-request-id`` of the response (quote it when reporting a problem).
        self.request_id = self.headers.get("x-request-id")
        #: The parsed body, or its text when it was not JSON.
        self.body = body
        #: True when the error arrived inside a stream, after the response had started.
        self.in_stream = in_stream

    def __str__(self) -> str:
        code = f" {self.code}" if self.code else ""
        return f"{self.status}{code}: {self.message}"


class BadRequestError(APIError):
    """400 (and 413, 415, 421)."""


class AuthenticationError(APIError):
    """401: missing, invalid or expired credentials."""


class PermissionDeniedError(APIError):
    """403: signed in, but not allowed."""


class FeatureDisabledError(PermissionDeniedError):
    """403 ``feature_disabled``: a flag turns the route or capability off; ``flag`` names it."""

    @property
    def flag(self) -> Optional[str]:
        return self.param


class NotFoundError(APIError):
    """404."""


class ConflictError(APIError):
    """409."""


class UnprocessableEntityError(APIError):
    """422."""


class RateLimitError(APIError):
    """429: a rate, quota, concurrency or queue limit."""

    @property
    def retry_after(self) -> Optional[float]:
        """Seconds from ``Retry-After``, when the server sent it."""
        try:
            return float(self.headers.get("retry-after", ""))
        except ValueError:
            return None


class InternalServerError(APIError):
    """5xx."""


class NotAvailableYetError(InternalServerError):
    """501 ``not_implemented``: the server has this route, but the feature is not built yet."""


class ServiceUnavailableError(InternalServerError):
    """503: maintenance, not ready, or the model is not available right now."""


class APIConnectionError(ManthanError):
    """The server could not be reached, or the connection broke."""


class APITimeoutError(APIConnectionError):
    """The request (or, for a stream, the wait for the next bytes) took longer than ``timeout``."""


def _class_for(status: int, code: Optional[str]) -> type:
    if status == 403 and code == "feature_disabled":
        return FeatureDisabledError
    table = {
        501: NotAvailableYetError,
        503: ServiceUnavailableError,
        401: AuthenticationError,
        403: PermissionDeniedError,
        404: NotFoundError,
        409: ConflictError,
        422: UnprocessableEntityError,
        429: RateLimitError,
    }
    if status in table:
        return table[status]
    if status >= 500:
        return InternalServerError
    if 400 <= status < 500:
        return BadRequestError
    return APIError


def _text(value: Any) -> Optional[str]:
    return value if isinstance(value, str) else None


def _details(body: Any, fallback: str) -> dict:
    """Reads ``{"error": {message, type, code, param}}``, or the RFC 6749 shape."""
    if isinstance(body, dict) and "error" in body:
        err = body["error"]
        if isinstance(err, dict):
            return {
                "message": _text(err.get("message")) or fallback,
                "type": _text(err.get("type")),
                "code": _text(err.get("code")),
                "param": _text(err.get("param")),
            }
        if isinstance(err, str):
            desc = _text(body.get("error_description"))
            return {"message": desc or err, "type": None, "code": err, "param": None}
    return {"message": fallback, "type": None, "code": None, "param": None}


def error_from_response(status: int, headers: Mapping[str, str], raw: bytes) -> APIError:
    """The error for an HTTP response."""
    text = raw.decode("utf-8", "replace")
    body: Any = text
    try:
        body = json.loads(text) if text else None
    except ValueError:
        pass
    d = _details(body, f"HTTP {status}")
    cls = _class_for(status, d["code"])
    return cls(status, d["message"], code=d["code"], type=d["type"], param=d["param"],
               headers=headers, body=body)


def error_from_event(body: Any) -> APIError:
    """The error for an ``{"error": ...}`` event inside a stream."""
    d = _details(body, "The stream failed.")
    status = ERROR_CODES.get(d["code"] or "", (500, ""))[0]
    cls = _class_for(status, d["code"])
    return cls(status, d["message"], code=d["code"], type=d["type"], param=d["param"],
               body=body, in_stream=True)
