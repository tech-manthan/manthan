"""Client library for the Manthan agent's app-server (docs/specs/app-server.md)."""

from .client import (
    AgentClient,
    ApprovalHandler,
    ConnectionClosed,
    InputHandler,
    RpcError,
    TurnResult,
)
from .generated import ERROR_CODES, EVENT_TYPES, METHODS, PROTOCOL_VERSION

__all__ = [
    "AgentClient",
    "ApprovalHandler",
    "ConnectionClosed",
    "ERROR_CODES",
    "EVENT_TYPES",
    "InputHandler",
    "METHODS",
    "PROTOCOL_VERSION",
    "RpcError",
    "TurnResult",
]
