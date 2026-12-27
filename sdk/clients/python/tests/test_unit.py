"""Unit tests: a mocked transport, plus the real urllib transport against a loopback stub
server. No Manthan server, no network.

    python3 -m unittest discover -s sdk/clients/python/tests -p 'test_unit.py'
"""

import json
import os
import sys
import threading
import time
import unittest
from email.utils import formatdate
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import manthan  # noqa: E402
from manthan import (  # noqa: E402
    APIConnectionError,
    APIError,
    APITimeoutError,
    AuthenticationError,
    FeatureDisabledError,
    InternalServerError,
    Manthan,
    ManthanError,
    MockTransport,
    NotAvailableYetError,
    NotFoundError,
    RateLimitError,
    Response,
    SseDecoder,
)


def json_response(status, body, headers=None):
    h = {"content-type": "application/json", "x-request-id": "req_test", **(headers or {})}
    return Response(status, h, [b"" if body is None else json.dumps(body).encode()])


def error(status, code, type_, param=None, headers=None):
    return json_response(status, {"error": {"message": f"m {code}", "type": type_, "code": code,
                                            "param": param}}, headers)


def sse(*parts):
    return Response(200, {"content-type": "text/event-stream"}, [p.encode() for p in parts])


def chunk(content):
    return "data: " + json.dumps({"id": "c", "object": "chat.completion.chunk", "created": 1,
                                  "model": "m", "choices": [{"index": 0, "delta": {"content": content},
                                                             "finish_reason": None}]}) + "\n\n"


def client(handler, **kw):
    t = MockTransport(handler)
    c = Manthan(base_url="http://server.test/v1/", api_key="mk_live_x", transport=t, **kw)
    c._sleep = lambda s: None
    return c, t


class Configuration(unittest.TestCase):
    def test_needs_a_base_url_and_reads_the_environment(self):
        with mock.patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(ManthanError):
                Manthan()
        with mock.patch.dict(os.environ, {"MANTHANSDK_BASE_URL": "http://env.test",
                                          "MANTHANSDK_API_KEY": "mk_live_env"}):
            c = Manthan()
            self.assertEqual(c.base_url, "http://env.test")
            self.assertEqual(c.api_key, "mk_live_env")

    def test_sends_nothing_until_called(self):
        _, t = client(lambda r: json_response(200, {}))
        self.assertEqual(t.requests, [])

    def test_url_auth_user_agent_and_json(self):
        c, t = client(lambda r: json_response(200, {"object": "list", "data": []}))
        c.models.list()
        r = t.requests[0]
        self.assertEqual(r.url, "http://server.test/v1/models")
        self.assertEqual(r.headers["authorization"], "Bearer mk_live_x")
        self.assertTrue(r.headers["user-agent"].startswith("manthan-client-python/"))
        c.embeddings.create(model="e", input="hi", dimensions=None)
        self.assertEqual(t.requests[1].headers["content-type"], "application/json")
        self.assertEqual(json.loads(t.requests[1].body), {"model": "e", "input": "hi"})

    def test_path_and_query_encoding(self):
        c, t = client(lambda r: json_response(200, {"object": "list", "data": [], "has_more": False}))
        c.models.retrieve("a/b c")
        c.api_keys.list(limit=5)
        c.admin.users.list(include_deleted=True)
        self.assertEqual(t.requests[0].url, "http://server.test/v1/models/a%2Fb%20c")
        self.assertEqual(t.requests[1].url, "http://server.test/v1/me/api-keys?limit=5")
        self.assertEqual(t.requests[2].url, "http://server.test/admin/users?include_deleted=true")

    def test_responses_have_attribute_access(self):
        body = {"choices": [{"message": {"content": "hi"}}], "usage": {"total_tokens": 3}}
        c, _ = client(lambda r: json_response(200, body))
        reply = c.chat.completions.create(model="m", messages=[{"role": "user", "content": "x"}])
        self.assertEqual(reply.choices[0].message.content, "hi")
        self.assertEqual(reply["usage"]["total_tokens"], 3)
        self.assertIsInstance(reply, dict)
        self.assertEqual(json.loads(json.dumps(reply)), body)


class Errors(unittest.TestCase):
    def test_classes_follow_status_and_code(self):
        cases = [
            (error(404, "model_not_found", "not_found_error", "model"), NotFoundError),
            (error(401, "invalid_api_key", "authentication_error"), AuthenticationError),
            (error(403, "feature_disabled", "permission_error", "features.embeddings"), FeatureDisabledError),
            (error(501, "not_implemented", "server_error"), NotAvailableYetError),
        ]
        for res, cls in cases:
            c, _ = client(lambda r, res=res: res, max_retries=0)
            with self.assertRaises(cls) as ctx:
                c.models.list()
            e = ctx.exception
            self.assertIsInstance(e, APIError)
            self.assertEqual(e.request_id, "req_test")
            if isinstance(e, FeatureDisabledError):
                self.assertEqual(e.flag, "features.embeddings")
        self.assertEqual(e.code, "not_implemented")

    def test_body_that_is_not_json(self):
        c, _ = client(lambda r: Response(400, {}, [b"<html>no</html>"]))
        with self.assertRaises(APIError) as ctx:
            c.models.list()
        self.assertIsNone(ctx.exception.code)
        self.assertEqual(ctx.exception.body, "<html>no</html>")

    def test_error_code_table(self):
        self.assertEqual(manthan.ERROR_CODES["model_not_found"], (404, "not_found_error"))
        self.assertEqual(manthan.ERROR_CODES["not_implemented"][0], 501)


class Retries(unittest.TestCase):
    def test_429_then_success_honours_retry_after(self):
        seen = []
        c, t = client(lambda r: error(429, "rate_limited", "rate_limit_error", headers={"retry-after": "3"})
                      if len(t.requests) == 1 else json_response(200, {"object": "list", "data": []}))
        c._sleep = seen.append
        c.models.list()
        self.assertEqual(len(t.requests), 2)
        self.assertEqual(seen, [3.0])

    def test_5xx_until_max_retries(self):
        c, t = client(lambda r: error(503, "model_unavailable", "service_unavailable_error"), max_retries=2)
        with self.assertRaises(InternalServerError):
            c.models.list()
        self.assertEqual(len(t.requests), 3)

    def test_no_retry_for_400_404_501(self):
        for res in [error(400, "invalid_body", "invalid_request_error"),
                    error(404, "not_found", "not_found_error"),
                    error(501, "not_implemented", "server_error")]:
            c, t = client(lambda r, res=res: res)
            with self.assertRaises(APIError):
                c.models.list()
            self.assertEqual(len(t.requests), 1)

    def test_retry_after_on_the_error_and_delays(self):
        c, _ = client(lambda r: error(429, "tokens_per_day_exceeded", "rate_limit_error",
                                      headers={"retry-after": "7"}), max_retries=0)
        with self.assertRaises(RateLimitError) as ctx:
            c.models.list()
        self.assertEqual(ctx.exception.retry_after, 7.0)
        self.assertEqual(manthan.retry_delay(0, "999"), 60.0)
        self.assertTrue(0.7 < manthan.retry_delay(1, None) <= 1.0)
        self.assertGreater(manthan.parse_retry_after(formatdate(time.time() + 10, usegmt=True)), 8)
        self.assertIsNone(manthan.parse_retry_after("soon"))

    def test_connection_errors_are_retried(self):
        c, t = client(lambda r: APIConnectionError("down") if len(t.requests) == 1
                      else json_response(200, {"object": "list", "data": []}))
        c.models.list()
        self.assertEqual(len(t.requests), 2)


class Streaming(unittest.TestCase):
    def test_chunks_split_anywhere_comments_and_done(self):
        text = f": keep-alive\n\n{chunk('Hel')}: queue position=1 wait_ms=3\n\n{chunk('lo')}data: [DONE]\n\n{chunk('never')}"
        parts = [text[:7], text[7:50], text[50:51], text[51:]]
        c, t = client(lambda r: sse(*parts))
        out = "".join(ch.choices[0].delta.content or ""
                      for ch in c.chat.completions.create(model="m", messages=[], stream=True))
        self.assertEqual(out, "Hello")
        self.assertEqual(t.requests[0].headers["accept"], "text/event-stream")
        self.assertTrue(json.loads(t.requests[0].body)["stream"])

    def test_error_event(self):
        event = "data: " + json.dumps({"error": {"message": "waited", "type": "server_error",
                                                 "code": "queue_timeout", "param": None}}) + "\n\n"
        c, _ = client(lambda r: sse(chunk("x"), event))
        with self.assertRaises(APIError) as ctx:
            for _ in c.completions.create(model="m", prompt="p", stream=True):
                pass
        self.assertEqual(ctx.exception.code, "queue_timeout")
        self.assertEqual(ctx.exception.status, 504)
        self.assertTrue(ctx.exception.in_stream)

    def test_decoder_line_endings_bom_multiline_and_split_utf8(self):
        d = SseDecoder()
        raw = "\ufeffdata: a\r\ndata: é\r\r".encode()
        evs = d.push(raw[:14]) + d.push(raw[14:]) + d.push(b"event: x\ndata: c\n") + d.finish()
        self.assertEqual([(e.event, e.data) for e in evs], [(None, "a\né"), ("x", "c")])


class SignIn(unittest.TestCase):
    def test_login_and_one_refresh(self):
        def tokens(n):
            return {"token_type": "Bearer", "access_token": f"at{n}", "refresh_token": f"rt{n}",
                    "expires_in": 900, "user": {}}
        state = {"expired": True}

        def handler(r):
            if r.url.endswith("/auth/login"):
                return json_response(200, tokens(1))
            if r.url.endswith("/auth/refresh"):
                return json_response(200, tokens(2))
            if state["expired"] and r.headers.get("authorization") == "Bearer at1":
                state["expired"] = False
                return error(401, "access_token_expired", "authentication_error")
            return json_response(200, {"object": "list", "data": [], "has_more": False})

        t = MockTransport(handler)
        c = Manthan(base_url="http://server.test", transport=t)
        c.auth.login(email="a@example.test", password="pw")
        self.assertEqual(json.loads(t.requests[0].body)["token_delivery"], "body")
        c.api_keys.list()
        paths = [r.url.split("server.test")[1] for r in t.requests]
        self.assertEqual(paths, ["/auth/login", "/v1/me/api-keys", "/auth/refresh", "/v1/me/api-keys"])
        self.assertEqual(t.requests[3].headers["authorization"], "Bearer at2")


class Operations(unittest.TestCase):
    def test_paginate(self):
        def handler(r):
            if "after=usr_2" in r.url:
                return json_response(200, {"object": "list", "data": [{"id": "usr_3"}], "has_more": False})
            return json_response(200, {"object": "list", "data": [{"id": "usr_1"}, {"id": "usr_2"}],
                                       "has_more": True, "last_id": "usr_2"})
        c, t = client(handler)
        self.assertEqual([u.id for u in c.paginate("/admin/users", {"limit": 2})], ["usr_1", "usr_2", "usr_3"])
        self.assertEqual(len(t.requests), 2)

    def test_call_by_operation_id_and_placeholders(self):
        self.assertTrue(manthan.OPERATIONS["post_v1_chat_completions"]["available"])
        self.assertFalse(manthan.OPERATIONS["get_auth_saml__provider__metadata"]["available"])
        self.assertTrue(manthan.OPERATIONS["get_auth_saml__provider__metadata"]["flags"])
        c, t = client(lambda r: json_response(200, {"id": "org_1"}))
        c.call("get_v1_orgs__org_id_", {"org_id": "org_1"})
        self.assertEqual(t.requests[0].url, "http://server.test/v1/orgs/org_1")
        with self.assertRaises(ManthanError):
            c.call("get_v1_orgs__org_id_")

    def test_204(self):
        c, t = client(lambda r: Response(204, {}, []))
        self.assertIsNone(c.api_keys.revoke("key_1"))
        self.assertEqual(t.requests[0].method, "DELETE")


class _Stub(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        if self.path == "/slow":
            time.sleep(1.0)
        if self.path == "/v1/stall":
            self.send_response(200)
            self.send_header("content-type", "text/event-stream")
            self.end_headers()
            self.wfile.write(chunk("a").encode())
            self.wfile.flush()
            time.sleep(1.0)
            return
        status = 404 if self.path == "/missing" else 200
        body = json.dumps({"error": {"message": "no", "type": "not_found_error", "code": "not_found",
                                     "param": None}} if status == 404 else {"ok": True}).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        self.path = "/v1/stall"
        self.do_GET()


class RealTransport(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), _Stub)
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def test_json_and_error(self):
        c = Manthan(base_url=self.base, max_retries=0)
        self.assertTrue(c.request("GET", "/ok").ok)
        with self.assertRaises(NotFoundError):
            c.request("GET", "/missing")

    def test_timeout(self):
        c = Manthan(base_url=self.base, timeout=0.2, max_retries=0)
        with self.assertRaises(APITimeoutError):
            c.request("GET", "/slow")

    def test_stream_idle_timeout(self):
        c = Manthan(base_url=self.base, timeout=0.3, max_retries=0)
        got = []
        with self.assertRaises(APITimeoutError):
            for ch in c.chat.completions.create(model="m", messages=[], stream=True):
                got.append(ch.choices[0].delta.content)
        self.assertEqual(got, ["a"])

    def test_unreachable(self):
        c = Manthan(base_url="http://127.0.0.1:9", max_retries=0, timeout=2)
        with self.assertRaises(APIConnectionError):
            c.request("GET", "/x")


if __name__ == "__main__":
    unittest.main()
