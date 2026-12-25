"""The client: configuration, the request core (auth, timeouts, retries with backoff honouring
Retry-After, typed errors, one token refresh) and the resource tree. No telemetry: the only
requests it sends are the ones you call."""

from __future__ import annotations

import email.utils
import json
import os
import random
import re
import time
import urllib.parse
from typing import Any, Dict, Iterator, Mapping, Optional

from ._errors import APIConnectionError, ManthanError, error_from_response
from ._generated import OPERATIONS
from ._object import wrap
from ._resources import (
    Admin,
    ApiKeys,
    Auth,
    Chat,
    Completions,
    Embeddings,
    Flags,
    Invites,
    Me,
    Models,
    Public,
)
from ._streaming import Stream
from ._transport import Request, Response, Transport, UrllibTransport

__all__ = ["Manthan", "ENV_BASE_URL", "ENV_API_KEY", "VERSION"]

#: Environment variable with the server address, read when ``base_url`` is not given.
ENV_BASE_URL = "MANTHANSDK_BASE_URL"
#: Environment variable with the API key, read when ``api_key`` is not given.
ENV_API_KEY = "MANTHANSDK_API_KEY"
#: The library version, sent in ``user-agent``.
VERSION = "0.0.0"

_NOT_GIVEN: Any = object()


def parse_retry_after(value: Optional[str], now: Optional[float] = None) -> Optional[float]:
    """Seconds of a ``Retry-After`` header (delta seconds or an HTTP date), or None."""
    if value is None or not value.strip():
        return None
    try:
        return max(0.0, float(value))
    except ValueError:
        pass
    try:
        when = email.utils.parsedate_to_datetime(value).timestamp()
    except (TypeError, ValueError):
        return None
    return max(0.0, when - (time.time() if now is None else now))


def retry_delay(attempt: int, retry_after: Optional[str]) -> float:
    """Seconds before retry ``attempt`` (0-based): Retry-After if given (at most 60), else backoff."""
    s = parse_retry_after(retry_after)
    if s is not None:
        return min(s, 60.0)
    return min(0.5 * 2**attempt, 8.0) * (1 - random.random() * 0.25)


def retryable(status: int) -> bool:
    """Statuses worth retrying: 429 and 5xx except 501."""
    return status == 429 or (status >= 500 and status != 501)


class Manthan:
    """The Manthan Server client.

    ``base_url`` is the server's address (its ``public_url``); a trailing ``/v1`` is dropped, so
    the base URL of an OpenAI-style configuration works too. ``api_key`` is an API key
    (``mk_live_...``) or an access token. Both fall back to the environment variables
    ``MANTHANSDK_BASE_URL`` and ``MANTHANSDK_API_KEY``.

    ``timeout`` is in seconds, for connecting and for each read (for streams: each wait for more
    bytes). ``max_retries`` retries 429, 5xx (except 501) and connection errors.
    """

    def __init__(
        self,
        *,
        api_key: Optional[str] = None,
        base_url: Optional[str] = None,
        timeout: float = 600.0,
        max_retries: int = 2,
        default_headers: Optional[Mapping[str, str]] = None,
        transport: Optional[Transport] = None,
    ) -> None:
        base = base_url or os.environ.get(ENV_BASE_URL)
        if not base:
            raise ManthanError(f"no server address: pass base_url or set {ENV_BASE_URL}")
        base = base.rstrip("/")
        if base.endswith("/v1"):
            base = base[:-3]
        self.base_url = base
        self.api_key = api_key or os.environ.get(ENV_API_KEY) or None
        #: The refresh token after ``auth.login``, used once when an access token expires.
        self.refresh_token: Optional[str] = None
        self.timeout = timeout
        self.max_retries = max_retries
        self.default_headers = dict(default_headers or {})
        self._transport: Transport = transport or UrllibTransport()
        self._sleep = time.sleep

        self.chat = Chat(self)
        self.completions = Completions(self)
        self.embeddings = Embeddings(self)
        self.models = Models(self)
        self.me = Me(self)
        self.api_keys = ApiKeys(self)
        self.invites = Invites(self)
        self.flags = Flags(self)
        self.auth = Auth(self)
        self.public = Public(self)
        self.admin = Admin(self)

    # -- requests ------------------------------------------------------------------------------

    def url(self, path: str, query: Optional[Mapping[str, Any]] = None) -> str:
        """The URL of a path and query (None values are left out)."""
        url = self.base_url + (path if path.startswith("/") else "/" + path)
        pairs = [(k, _query_value(v)) for k, v in (query or {}).items() if v is not None]
        return url + ("?" + urllib.parse.urlencode(pairs) if pairs else "")

    def request(
        self,
        method: str,
        path: str,
        *,
        body: Any = None,
        query: Optional[Mapping[str, Any]] = None,
        headers: Optional[Mapping[str, str]] = None,
        timeout: Optional[float] = None,
        max_retries: Optional[int] = None,
    ) -> Any:
        """A JSON request: the parsed body (None for 204), with attribute access."""
        resp = self._send(method, path, body, query, headers, timeout, max_retries)
        raw = resp.read()
        if resp.status == 204 or not raw:
            return None
        try:
            return wrap(json.loads(raw))
        except ValueError as e:
            raise APIConnectionError("the server sent a body that is not JSON") from e

    def stream(
        self,
        method: str,
        path: str,
        *,
        body: Any = None,
        query: Optional[Mapping[str, Any]] = None,
        headers: Optional[Mapping[str, str]] = None,
        timeout: Optional[float] = None,
        max_retries: Optional[int] = None,
    ) -> Stream[Any]:
        """A streaming request: returns once the response headers arrived."""
        h = {"accept": "text/event-stream", **(headers or {})}
        return Stream(self._send(method, path, body, query, h, timeout, max_retries))

    def paginate(self, path: str, query: Optional[Mapping[str, Any]] = None) -> Iterator[Any]:
        """Every item of a list endpoint, following ``last_id`` page by page."""
        q = dict(query or {})
        while True:
            page = self.request("GET", path, query=q)
            yield from page["data"]
            if not page.get("has_more") or not page.get("last_id"):
                return
            q["after"] = page["last_id"]

    def call(self, operation_id: str, path_params: Optional[Mapping[str, str]] = None,
             **options: Any) -> Any:
        """Calls any operation of the HTTP API by its id (see ``manthan.OPERATIONS``).

        ``{name}`` segments of the path come from ``path_params``; ``options`` are those of
        :meth:`request`. Operations with ``available: False`` are placeholders on the server:
        they answer 403 ``feature_disabled`` or 501 for now.
        """
        op = OPERATIONS.get(operation_id)
        if op is None:
            raise ManthanError(f"unknown operation {operation_id!r}")
        params = dict(path_params or {})

        def fill(m: "re.Match[str]") -> str:
            name = m.group(1)
            if name not in params:
                raise ManthanError(f"{operation_id}: missing path parameter {name}")
            return urllib.parse.quote(str(params[name]), safe="")

        path = re.sub(r"\{([^}]+)\}", fill, op["path"])
        return self.request(op["method"], path, **options)

    def _headers(self, extra: Optional[Mapping[str, str]], json_body: bool) -> Dict[str, str]:
        h = {"user-agent": f"manthan-client-python/{VERSION}", "accept": "application/json"}
        h.update({k.lower(): v for k, v in self.default_headers.items()})
        if json_body:
            h["content-type"] = "application/json"
        if self.api_key:
            h["authorization"] = f"Bearer {self.api_key}"
        h.update({k.lower(): v for k, v in (extra or {}).items()})
        return h

    def _send(self, method, path, body, query, headers, timeout, max_retries) -> Response:
        retries = self.max_retries if max_retries is None else max_retries
        data = None if body is None else json.dumps(body).encode()
        url = self.url(path, query)
        refreshed = False
        attempt = 0
        while True:
            request = Request(method, url, self._headers(headers, data is not None), data,
                              self.timeout if timeout is None else timeout)
            try:
                resp = self._transport(request)
            except APIConnectionError:
                if attempt < retries:
                    self._sleep(retry_delay(attempt, None))
                    attempt += 1
                    continue
                raise
            if 200 <= resp.status < 300:
                return resp
            error = error_from_response(resp.status, resp.headers, resp.read())
            if (error.status == 401 and error.code == "access_token_expired"
                    and self.refresh_token and not refreshed and path != "/auth/refresh"):
                refreshed = True
                self.refresh()
                continue
            if retryable(resp.status) and attempt < retries:
                self._sleep(retry_delay(attempt, resp.headers.get("retry-after")))
                attempt += 1
                continue
            raise error

    # -- tokens --------------------------------------------------------------------------------

    def refresh(self) -> Any:
        """Exchanges the refresh token for a new access token (and refresh token)."""
        if not self.refresh_token:
            raise ManthanError("no refresh token: sign in with auth.login first")
        tokens = self.request("POST", "/auth/refresh", max_retries=0,
                              body={"refresh_token": self.refresh_token, "token_delivery": "body"})
        self.use_tokens(tokens)
        return tokens

    def use_tokens(self, tokens: Mapping[str, Any]) -> None:
        """Uses the tokens of a sign-in or refresh for the next requests."""
        self.api_key = tokens["access_token"]
        self.refresh_token = tokens.get("refresh_token") or self.refresh_token

    def __repr__(self) -> str:
        return f"Manthan(base_url={self.base_url!r})"


def _query_value(v: Any) -> str:
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)
