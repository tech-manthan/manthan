"""The Python library against a real server (started by sdk/clients/tests/live.py).

Skipped unless MANTHANSDK_LIVE_BASE_URL is set.
"""

import json
import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

import manthan  # noqa: E402
from manthan import (  # noqa: E402
    AuthenticationError,
    FeatureDisabledError,
    Manthan,
    NotFoundError,
    PermissionDeniedError,
)

ENV = os.environ
BASE = ENV.get("MANTHANSDK_LIVE_BASE_URL")
MODEL = ENV.get("MANTHANSDK_LIVE_MODEL", "")
EMBED = ENV.get("MANTHANSDK_LIVE_EMBED_MODEL", "")
MESSAGES = [{"role": "user", "content": "Say hello in one word."}]


@unittest.skipUnless(BASE, "no live server (run sdk/clients/tests/live.py)")
class Live(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.key = Manthan(base_url=BASE + "/v1", api_key=ENV["MANTHANSDK_LIVE_API_KEY"], timeout=120)
        cls.user = Manthan(base_url=BASE, timeout=60)
        cls.user.auth.login(email=ENV["MANTHANSDK_LIVE_USER_EMAIL"],
                            password=ENV["MANTHANSDK_LIVE_USER_PASSWORD"])
        cls.admin = Manthan(base_url=BASE, timeout=60)
        cls.admin.auth.login(email=ENV["MANTHANSDK_LIVE_ADMIN_EMAIL"],
                             password=ENV["MANTHANSDK_LIVE_ADMIN_PASSWORD"])

    # -- OpenAI-shaped -------------------------------------------------------------------------

    def test_models(self):
        ids = [m.id for m in self.key.models.list().data]
        self.assertIn(MODEL, ids)
        self.assertEqual(self.key.models.retrieve(MODEL).id, MODEL)

    def test_chat(self):
        reply = self.key.chat.completions.create(model=MODEL, messages=MESSAGES, max_tokens=16,
                                                 temperature=0)
        self.assertEqual(reply.object, "chat.completion")
        self.assertTrue(reply.choices[0].message.content)
        self.assertGreater(reply.usage.total_tokens, 0)

    def test_chat_stream_with_usage(self):
        text, usage = "", None
        with self.key.chat.completions.create(model=MODEL, messages=MESSAGES, max_tokens=16,
                                              stream=True, stream_options={"include_usage": True}) as stream:
            self.assertTrue(stream.headers.get("x-request-id", "").startswith("req_"))
            for chunk in stream:
                if chunk.choices:
                    text += chunk.choices[0].delta.get("content") or ""
                if chunk.get("usage"):
                    usage = chunk.usage
        self.assertTrue(text)
        self.assertIsNotNone(usage)

    def test_completions(self):
        reply = self.key.completions.create(model=MODEL, prompt="The sky is", max_tokens=8)
        self.assertTrue(reply.choices[0].text)
        parts = [c.choices[0].text for c in self.key.completions.create(
            model=MODEL, prompt="One, two,", max_tokens=8, stream=True) if c.choices]
        self.assertTrue("".join(parts))

    @unittest.skipUnless(EMBED, "no embedding model")
    def test_embeddings(self):
        reply = self.key.embeddings.create(model=EMBED, input=["hello", "world"])
        self.assertEqual(len(reply.data), 2)
        self.assertGreater(len(reply.data[0].embedding), 10)

    # -- errors --------------------------------------------------------------------------------

    def test_unknown_model(self):
        with self.assertRaises(NotFoundError) as ctx:
            self.key.chat.completions.create(model="no-such-model", messages=MESSAGES)
        self.assertEqual(ctx.exception.code, "model_not_found")
        self.assertTrue(ctx.exception.request_id.startswith("req_"))

    def test_bad_key(self):
        bad = Manthan(base_url=BASE, api_key="mk_live_" + "x" * 40, max_retries=0)
        with self.assertRaises(AuthenticationError) as ctx:
            bad.models.list()
        self.assertEqual(ctx.exception.code, "invalid_api_key")

    def test_key_cannot_manage_keys(self):
        with self.assertRaises(PermissionDeniedError) as ctx:
            self.key.api_keys.list()
        self.assertEqual(ctx.exception.code, "api_key_not_allowed")

    def test_placeholder_route_is_feature_disabled(self):
        self.assertFalse(manthan.OPERATIONS["get_auth_saml__provider__metadata"]["available"])
        with self.assertRaises(FeatureDisabledError) as ctx:
            self.user.call("get_auth_saml__provider__metadata", {"provider": "x"})
        self.assertEqual(ctx.exception.flag, manthan.OPERATIONS["get_auth_saml__provider__metadata"]["flags"][0])

    # -- the caller's own ----------------------------------------------------------------------

    def test_me_and_flags(self):
        me = self.key.me.retrieve()
        self.assertEqual(me.email, ENV["MANTHANSDK_LIVE_USER_EMAIL"])
        self.assertIn("tokens_per_day", me.plan)
        self.assertIn("total_tokens", me.usage_today)
        self.assertEqual(self.key.flags.list().object, "flags")

    def test_api_keys(self):
        created = self.user.api_keys.create(name="py-live")
        self.assertTrue(created.key.startswith("mk_live_"))
        ids = [k.id for k in self.user.api_keys.list(limit=50).data]
        self.assertIn(created.id, ids)
        self.assertIsNone(self.user.api_keys.revoke(created.id))
        with self.assertRaises(AuthenticationError):
            Manthan(base_url=BASE, api_key=created.key, max_retries=0).models.list()

    def test_refresh(self):
        c = Manthan(base_url=BASE)
        c.auth.login(email=ENV["MANTHANSDK_LIVE_USER_EMAIL"], password=ENV["MANTHANSDK_LIVE_USER_PASSWORD"])
        before = c.api_key
        c.refresh()
        self.assertNotEqual(c.api_key, before)
        self.assertEqual(c.me.retrieve().email, ENV["MANTHANSDK_LIVE_USER_EMAIL"])
        c.auth.logout()

    def test_public(self):
        anonymous = Manthan(base_url=BASE)
        self.assertIn("password_login", anonymous.auth.config())

    def test_snapshot_matches_the_served_document(self):
        snapshot = Path(__file__).resolve().parents[2] / "openapi.json"
        served = self.user.request("GET", "/openapi.json")
        self.assertEqual(json.loads(json.dumps(served)), json.loads(snapshot.read_text()))

    # -- admin ---------------------------------------------------------------------------------

    def test_admin_people_usage_stats(self):
        emails = [u.email for u in self.admin.paginate("/admin/users", {"limit": 1})]
        self.assertIn(ENV["MANTHANSDK_LIVE_USER_EMAIL"], emails)
        self.assertIn("models", self.admin.admin.stats())
        self.assertEqual(self.admin.admin.usage.summary(group_by="model").object, "list")
        self.assertEqual(self.admin.admin.usage.events(limit=5).object, "list")
        self.assertEqual(self.admin.admin.audit(limit=5).object, "list")
        names = [m.name for m in self.admin.admin.models.list().data]
        self.assertIn(MODEL, names)
        self.assertTrue(self.admin.admin.plans.list().data)

    def test_admin_invites(self):
        invite = self.admin.admin.invites.create(role="member", max_uses=1)
        self.assertTrue(invite.code)
        self.assertIsNone(self.admin.admin.invites.revoke(invite.id))

    def test_admin_flags_and_catalog(self):
        key = "models.catalog.enabled"
        self.assertEqual(self.admin.admin.flags.retrieve(key).key, key)
        with self.assertRaises(FeatureDisabledError):
            self.admin.admin.catalog.curated()
        self.admin.admin.flags.set_override(key, True, note="client live test")
        try:
            self.assertEqual(self.admin.admin.catalog.curated().object, "list")
        finally:
            self.admin.admin.flags.clear_override(key)
        self.assertIn("layers", self.admin.admin.flags.explain(key))

    def test_admin_needs_admin(self):
        with self.assertRaises(PermissionDeniedError) as ctx:
            self.user.admin.users.list()
        self.assertEqual(ctx.exception.code, "admin_required")


if __name__ == "__main__":
    unittest.main()
