"""The resource tree: the OpenAI-shaped calls (chat, completions, embeddings, models), the
caller's own resources (account, API keys, invites, flags, sign-in, public info) and the admin
API. Request fields are keyword arguments, named as in the HTTP API; responses are dicts with
attribute access (``manthan.types`` describes them).

Every method also takes ``extra_headers`` (e.g. ``{"x-manthan-org": "org_..."}``), ``timeout``
and ``max_retries``.
"""

from __future__ import annotations

import urllib.parse
from typing import TYPE_CHECKING, Any, Dict, Iterable, Optional, Union

if TYPE_CHECKING:
    from ._client import Manthan
    from ._streaming import Stream
    from .types import (
        AdminModel,
        AdminStats,
        AdminUser,
        AuthConfig,
        ChatCompletion,
        ChatCompletionChunk,
        ChatMessage,
        ClientFlags,
        CreatedApiKey,
        CreatedInvite,
        EmbeddingResponse,
        FlagExplanation,
        FlagRule,
        FlagView,
        Model,
        ModelAlias,
        ModelList,
        Page,
        Plan,
        PublicInfo,
        TextCompletion,
        TokenResponse,
        User,
        WaitlistEntry,
    )

__all__ = ["Resource"]


def _seg(value: str) -> str:
    return urllib.parse.quote(str(value), safe="")


def _opts(extra_headers=None, timeout=None, max_retries=None) -> Dict[str, Any]:
    return {"headers": extra_headers, "timeout": timeout, "max_retries": max_retries}


def _body(params: Dict[str, Any]) -> Dict[str, Any]:
    """Drops arguments left at None, so the server applies its defaults."""
    return {k: v for k, v in params.items() if v is not None}


class Resource:
    """A resource bound to a client."""

    def __init__(self, client: "Manthan") -> None:
        self._client = client

    def _get(self, path: str, query: Optional[Dict[str, Any]] = None, **o: Any) -> Any:
        return self._client.request("GET", path, query=query, **_opts(**o))

    def _post(self, path: str, body: Any = None, **o: Any) -> Any:
        return self._client.request("POST", path, body={} if body is None else body, **_opts(**o))

    def _put(self, path: str, body: Any, **o: Any) -> Any:
        return self._client.request("PUT", path, body=body, **_opts(**o))

    def _patch(self, path: str, body: Any, **o: Any) -> Any:
        return self._client.request("PATCH", path, body=body, **_opts(**o))

    def _delete(self, path: str, **o: Any) -> Any:
        return self._client.request("DELETE", path, **_opts(**o))


# ---------------------------------------------------------------------------------------------
# OpenAI-shaped


class ChatCompletions(Resource):
    """``client.chat.completions``: ``POST /v1/chat/completions``."""

    def create(
        self,
        *,
        model: str,
        messages: Iterable["ChatMessage"],
        stream: bool = False,
        extra_headers: Optional[Dict[str, str]] = None,
        timeout: Optional[float] = None,
        max_retries: Optional[int] = None,
        **params: Any,
    ) -> Union["ChatCompletion", "Stream[ChatCompletionChunk]"]:
        """A chat completion; with ``stream=True``, a :class:`Stream` of chunks.

        Other fields of the request (``temperature``, ``max_tokens``, ``tools``,
        ``response_format``, ``stream_options``, ...) are keyword arguments.
        """
        body = _body({"model": model, "messages": list(messages), **params})
        o = _opts(extra_headers, timeout, max_retries)
        if stream:
            return self._client.stream("POST", "/v1/chat/completions", body={**body, "stream": True}, **o)
        return self._client.request("POST", "/v1/chat/completions", body=body, **o)


class Chat(Resource):
    """``client.chat``."""

    def __init__(self, client: "Manthan") -> None:
        super().__init__(client)
        self.completions = ChatCompletions(client)


class Completions(Resource):
    """``client.completions``: ``POST /v1/completions`` (legacy text completions)."""

    def create(
        self,
        *,
        model: str,
        prompt: Any,
        stream: bool = False,
        extra_headers: Optional[Dict[str, str]] = None,
        timeout: Optional[float] = None,
        max_retries: Optional[int] = None,
        **params: Any,
    ) -> Union["TextCompletion", "Stream[TextCompletion]"]:
        """A text completion; with ``stream=True``, a :class:`Stream` of partial completions."""
        body = _body({"model": model, "prompt": prompt, **params})
        o = _opts(extra_headers, timeout, max_retries)
        if stream:
            return self._client.stream("POST", "/v1/completions", body={**body, "stream": True}, **o)
        return self._client.request("POST", "/v1/completions", body=body, **o)


class Embeddings(Resource):
    """``client.embeddings``: ``POST /v1/embeddings``."""

    def create(self, *, model: str, input: Any, extra_headers=None, timeout=None,
               max_retries=None, **params: Any) -> "EmbeddingResponse":
        """Embeds one input or a list of inputs."""
        return self._post("/v1/embeddings", _body({"model": model, "input": input, **params}),
                          extra_headers=extra_headers, timeout=timeout, max_retries=max_retries)


class Models(Resource):
    """``client.models``: the models the caller may use."""

    def list(self, **o: Any) -> "ModelList":
        """``GET /v1/models``."""
        return self._get("/v1/models", **o)

    def retrieve(self, model: str, **o: Any) -> "Model":
        """``GET /v1/models/{model}``."""
        return self._get(f"/v1/models/{_seg(model)}", **o)


# ---------------------------------------------------------------------------------------------
# The caller's own


class Me(Resource):
    """``client.me``: the caller's account, plan, limits and today's usage."""

    def retrieve(self, **o: Any) -> "User":
        """``GET /v1/me``: includes ``plan`` (the limits) and ``usage_today``."""
        return self._get("/v1/me", **o)


class ApiKeys(Resource):
    """``client.api_keys``: the caller's own API keys (needs a signed-in session, not a key)."""

    def list(self, *, limit: Optional[int] = None, after: Optional[str] = None, **o: Any) -> "Page":
        """``GET /v1/me/api-keys``."""
        return self._get("/v1/me/api-keys", {"limit": limit, "after": after}, **o)

    def create(self, *, name: str, extra_headers=None, timeout=None, max_retries=None,
               **params: Any) -> "CreatedApiKey":
        """``POST /v1/me/api-keys``: the answer carries the secret ``key``, shown only once.

        Other fields: ``scopes``, ``expires_in_days``, ``priority``, ``current_password``.
        """
        return self._post("/v1/me/api-keys", _body({"name": name, **params}),
                          extra_headers=extra_headers, timeout=timeout, max_retries=max_retries)

    def revoke(self, key_id: str, **o: Any) -> None:
        """``DELETE /v1/me/api-keys/{key_id}``."""
        return self._delete(f"/v1/me/api-keys/{_seg(key_id)}", **o)


class Invites(Resource):
    """``client.invites``: invites the caller made."""

    def list(self, *, limit: Optional[int] = None, after: Optional[str] = None, **o: Any) -> "Page":
        """``GET /v1/me/invites``."""
        return self._get("/v1/me/invites", {"limit": limit, "after": after}, **o)

    def create(self, *, extra_headers=None, timeout=None, max_retries=None,
               **params: Any) -> "CreatedInvite":
        """``POST /v1/me/invites``: the answer carries the ``code`` and ``url``, shown only once."""
        return self._post("/v1/me/invites", _body(params), extra_headers=extra_headers,
                          timeout=timeout, max_retries=max_retries)

    def revoke(self, invite_id: str, **o: Any) -> None:
        """``DELETE /v1/me/invites/{invite_id}``."""
        return self._delete(f"/v1/me/invites/{_seg(invite_id)}", **o)


class Flags(Resource):
    """``client.flags``: the client-visible feature flags, evaluated for the caller."""

    def list(self, **o: Any) -> "ClientFlags":
        """``GET /v1/flags``."""
        return self._get("/v1/flags", **o)


class Auth(Resource):
    """``client.auth``: password sign-in for scripts that need a session (keys, admin)."""

    def login(self, *, email: str, password: str, **o: Any) -> "TokenResponse":
        """``POST /auth/login`` with the tokens in the body. On success the client uses the
        access token from then on, and refreshes it once when it expires."""
        tokens = self._post("/auth/login", {"email": email, "password": password,
                                            "token_delivery": "body"}, **o)
        self._client.use_tokens(tokens)
        return tokens

    def refresh(self) -> "TokenResponse":
        """``POST /auth/refresh``."""
        return self._client.refresh()

    def logout(self, **o: Any) -> None:
        """``POST /auth/logout``: ends the session of the refresh token."""
        token = self._client.refresh_token
        self._post("/auth/logout", {"refresh_token": token} if token else {}, **o)
        self._client.refresh_token = None
        self._client.api_key = None

    def config(self, **o: Any) -> "AuthConfig":
        """``GET /auth/config``: how people can sign up and sign in."""
        return self._get("/auth/config", **o)


class Public(Resource):
    """``client.public``: what the server shows everyone."""

    def info(self, **o: Any) -> "PublicInfo":
        """``GET /public/info``: the front page data (needs the front page switched on)."""
        return self._get("/public/info", **o)


# ---------------------------------------------------------------------------------------------
# Admin (every call needs an admin's signed-in session; API keys are refused there)


def _page(limit: Optional[int], after: Optional[str], filters: Dict[str, Any]) -> Dict[str, Any]:
    return {"limit": limit, "after": after, **filters}


class AdminUsers(Resource):
    """``client.admin.users``."""

    def list(self, *, limit=None, after=None, **filters: Any) -> "Page":
        """Filters: ``q``, ``role``, ``status``, ``plan``, ``include_deleted``."""
        return self._get("/admin/users", _page(limit, after, filters))

    def create(self, **body: Any) -> "AdminUser":
        """Fields: ``email``, ``display_name``, ``role``, ``plan``, ``password``, ..."""
        return self._post("/admin/users", _body(body))

    def retrieve(self, user_id: str) -> "AdminUser":
        return self._get(f"/admin/users/{_seg(user_id)}")

    def update(self, user_id: str, **body: Any) -> "AdminUser":
        return self._patch(f"/admin/users/{_seg(user_id)}", body)

    def delete(self, user_id: str) -> None:
        """Soft delete: revokes the user's sessions and keys."""
        return self._delete(f"/admin/users/{_seg(user_id)}")

    def revoke_sessions(self, user_id: str) -> Any:
        return self._post(f"/admin/users/{_seg(user_id)}/revoke-sessions")

    def password_reset(self, user_id: str) -> None:
        """Mails a password reset link."""
        return self._post(f"/admin/users/{_seg(user_id)}/password-reset")

    def anonymise(self, user_id: str) -> None:
        """Erases the user's personal data (cannot be undone)."""
        return self._post(f"/admin/users/{_seg(user_id)}/anonymise")

    def api_keys(self, user_id: str, *, limit=None, after=None) -> "Page":
        return self._get(f"/admin/users/{_seg(user_id)}/api-keys", _page(limit, after, {}))


class AdminApiKeys(Resource):
    """``client.admin.api_keys``."""

    def revoke(self, key_id: str) -> None:
        return self._delete(f"/admin/api-keys/{_seg(key_id)}")


class AdminInvites(Resource):
    """``client.admin.invites``."""

    def list(self, *, limit=None, after=None, **filters: Any) -> "Page":
        return self._get("/admin/invites", _page(limit, after, filters))

    def create(self, **body: Any) -> "CreatedInvite":
        return self._post("/admin/invites", _body(body))

    def retrieve(self, invite_id: str) -> Any:
        return self._get(f"/admin/invites/{_seg(invite_id)}")

    def revoke(self, invite_id: str) -> None:
        return self._delete(f"/admin/invites/{_seg(invite_id)}")


class AdminWaitlist(Resource):
    """``client.admin.waitlist``."""

    def list(self, *, limit=None, after=None, **filters: Any) -> "Page":
        return self._get("/admin/waitlist", _page(limit, after, filters))

    def approve(self, entry_id: str, **body: Any) -> "WaitlistEntry":
        return self._post(f"/admin/waitlist/{_seg(entry_id)}/approve", _body(body))

    def deny(self, entry_id: str, **body: Any) -> "WaitlistEntry":
        return self._post(f"/admin/waitlist/{_seg(entry_id)}/deny", _body(body))


class AdminModels(Resource):
    """``client.admin.models``: registered models and their runtime state."""

    def list(self, **filters: Any) -> Any:
        return self._get("/admin/models", filters)

    def create(self, **body: Any) -> "AdminModel":
        return self._post("/admin/models", _body(body))

    def retrieve(self, model_id: str) -> "AdminModel":
        return self._get(f"/admin/models/{_seg(model_id)}")

    def update(self, model_id: str, **body: Any) -> "AdminModel":
        return self._patch(f"/admin/models/{_seg(model_id)}", body)

    def delete(self, model_id: str) -> None:
        return self._delete(f"/admin/models/{_seg(model_id)}")

    def load(self, model_id: str) -> "AdminModel":
        return self._post(f"/admin/models/{_seg(model_id)}/load")

    def unload(self, model_id: str, *, force: bool = False) -> "AdminModel":
        return self._post(f"/admin/models/{_seg(model_id)}/unload", {"force": force})


class AdminAliases(Resource):
    """``client.admin.aliases``: model aliases."""

    def list(self) -> Any:
        return self._get("/admin/model-aliases")

    def set(self, alias: str, model: str) -> "ModelAlias":
        """Creates or retargets an alias."""
        return self._put(f"/admin/model-aliases/{_seg(alias)}", {"model": model})

    def delete(self, alias: str) -> None:
        return self._delete(f"/admin/model-aliases/{_seg(alias)}")


class AdminPlans(Resource):
    """``client.admin.plans``: plans and their quotas."""

    def list(self) -> Any:
        return self._get("/admin/plans")

    def create(self, **body: Any) -> "Plan":
        return self._post("/admin/plans", _body(body))

    def retrieve(self, plan_id: str) -> "Plan":
        return self._get(f"/admin/plans/{_seg(plan_id)}")

    def update(self, plan_id: str, **body: Any) -> "Plan":
        return self._patch(f"/admin/plans/{_seg(plan_id)}", body)

    def delete(self, plan_id: str) -> None:
        return self._delete(f"/admin/plans/{_seg(plan_id)}")


class AdminFlags(Resource):
    """``client.admin.flags``: every flag, overrides, rules and history."""

    def list(self, *, prefix: Optional[str] = None) -> Any:
        return self._get("/admin/flags", {"prefix": prefix})

    def retrieve(self, key: str) -> "FlagView":
        return self._get(f"/admin/flags/{_seg(key)}")

    def set_override(self, key: str, value: Any, *, note: str = "") -> "FlagView":
        return self._put(f"/admin/flags/{_seg(key)}/override", {"value": value, "note": note})

    def clear_override(self, key: str) -> "FlagView":
        return self._delete(f"/admin/flags/{_seg(key)}/override")

    def explain(self, key: str, *, user: Optional[str] = None) -> "FlagExplanation":
        """How a flag resolves, optionally for one user (``usr_...`` or email)."""
        return self._get(f"/admin/flags/{_seg(key)}/explain", {"user": user})

    def create_rule(self, key: str, **body: Any) -> "FlagRule":
        """Fields: ``match``, ``value``, ``priority``, ``enabled``, ``description``."""
        return self._post(f"/admin/flags/{_seg(key)}/rules", body)

    def update_rule(self, key: str, rule_id: str, **body: Any) -> "FlagRule":
        return self._patch(f"/admin/flags/{_seg(key)}/rules/{_seg(rule_id)}", body)

    def delete_rule(self, key: str, rule_id: str) -> None:
        return self._delete(f"/admin/flags/{_seg(key)}/rules/{_seg(rule_id)}")

    def history(self, key: str, *, limit=None, after=None) -> "Page":
        return self._get(f"/admin/flags/{_seg(key)}/history", _page(limit, after, {}))


class AdminUsage(Resource):
    """``client.admin.usage``: usage totals and single requests."""

    def summary(self, **query: Any) -> "Page":
        """Totals by ``group_by`` (``day``, ``user``, ``model``, ``api_key``); ``from``/``to``
        in Unix seconds (pass ``**{"from": t}``), ``user``, ``model``."""
        return self._get("/admin/usage", query)

    def events(self, *, limit=None, after=None, **filters: Any) -> "Page":
        """Single requests; filters ``user``, ``model``, ``status``, ``from``, ``to``."""
        return self._get("/admin/usage/events", _page(limit, after, filters))


class AdminCatalog(Resource):
    """``client.admin.catalog``: Hugging Face search and install, Ollama import."""

    def curated(self) -> Any:
        return self._get("/admin/catalog/curated")

    def search(self, q: str, *, limit: Optional[int] = None) -> Any:
        return self._get("/admin/catalog/search", {"q": q, "limit": limit})

    def repo_files(self, owner: str, repo: str, **query: Any) -> Any:
        return self._get(f"/admin/catalog/repos/{_seg(owner)}/{_seg(repo)}/files", query)

    def create_download(self, **body: Any) -> Any:
        """Starts a download; ``accept_license=True`` is required."""
        return self._post("/admin/catalog/downloads", _body(body))

    def list_downloads(self, *, limit=None, after=None, **filters: Any) -> "Page":
        return self._get("/admin/catalog/downloads", _page(limit, after, filters))

    def retrieve_download(self, download_id: str) -> Any:
        return self._get(f"/admin/catalog/downloads/{_seg(download_id)}")

    def cancel_download(self, download_id: str) -> Any:
        return self._delete(f"/admin/catalog/downloads/{_seg(download_id)}")

    def ollama(self) -> Any:
        return self._get("/admin/catalog/ollama")

    def ollama_import(self, **body: Any) -> Any:
        return self._post("/admin/catalog/ollama/import", _body(body))


class Admin(Resource):
    """``client.admin``: the admin API (``/admin/*``)."""

    def __init__(self, client: "Manthan") -> None:
        super().__init__(client)
        self.users = AdminUsers(client)
        self.api_keys = AdminApiKeys(client)
        self.invites = AdminInvites(client)
        self.waitlist = AdminWaitlist(client)
        self.models = AdminModels(client)
        self.aliases = AdminAliases(client)
        self.plans = AdminPlans(client)
        self.flags = AdminFlags(client)
        self.usage = AdminUsage(client)
        self.catalog = AdminCatalog(client)

    def audit(self, *, limit=None, after=None, **filters: Any) -> "Page":
        """``GET /admin/audit``."""
        return self._get("/admin/audit", _page(limit, after, filters))

    def stats(self) -> "AdminStats":
        """``GET /admin/stats``."""
        return self._get("/admin/stats")

