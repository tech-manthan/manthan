"""Manthan client library for Python.

    from manthan import Manthan

    client = Manthan(base_url="https://your-server", api_key="mk_live_...")
    reply = client.chat.completions.create(
        model="main-chat", messages=[{"role": "user", "content": "Hi"}]
    )
    print(reply.choices[0].message.content)

Standard library only; no telemetry.
"""

from ._client import ENV_API_KEY, ENV_BASE_URL, VERSION, Manthan, parse_retry_after, retry_delay, retryable
from ._errors import (
    APIConnectionError,
    APIError,
    APITimeoutError,
    AuthenticationError,
    BadRequestError,
    ConflictError,
    FeatureDisabledError,
    InternalServerError,
    ManthanError,
    NotAvailableYetError,
    NotFoundError,
    PermissionDeniedError,
    RateLimitError,
    ServiceUnavailableError,
    UnprocessableEntityError,
)
from ._generated import ERROR_CODES, OPERATIONS
from ._object import ManthanList, ManthanObject
from ._streaming import SseDecoder, SseEvent, Stream
from ._transport import MockTransport, Request, Response, Transport, UrllibTransport

__version__ = VERSION

__all__ = [
    "Manthan",
    "ENV_API_KEY",
    "ENV_BASE_URL",
    "VERSION",
    "ERROR_CODES",
    "OPERATIONS",
    "parse_retry_after",
    "retry_delay",
    "retryable",
    "Stream",
    "SseDecoder",
    "SseEvent",
    "ManthanObject",
    "ManthanList",
    "Request",
    "Response",
    "Transport",
    "UrllibTransport",
    "MockTransport",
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
