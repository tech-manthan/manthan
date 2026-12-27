// The TypeScript library against a real server (started by sdk/clients/tests/live.py).
// Skipped unless MANTHANSDK_LIVE_BASE_URL is set.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { before, describe, it } from 'node:test';

import {
  AuthenticationError,
  FeatureDisabledError,
  Manthan,
  NotFoundError,
  OPERATIONS,
  PermissionDeniedError,
} from '../src/index.ts';

const env = process.env;
const BASE = env.MANTHANSDK_LIVE_BASE_URL;
const MODEL = env.MANTHANSDK_LIVE_MODEL ?? '';
const EMBED = env.MANTHANSDK_LIVE_EMBED_MODEL ?? '';
const messages = [{ role: 'user' as const, content: 'Say hello in one word.' }];

describe('live', { skip: BASE ? false : 'no live server (run sdk/clients/tests/live.py)' }, () => {
  const key = new Manthan({ baseURL: `${BASE}/v1`, apiKey: env.MANTHANSDK_LIVE_API_KEY, timeout: 120_000 });
  const user = new Manthan({ baseURL: BASE });
  const admin = new Manthan({ baseURL: BASE });

  before(async () => {
    await user.auth.login({ email: env.MANTHANSDK_LIVE_USER_EMAIL!, password: env.MANTHANSDK_LIVE_USER_PASSWORD! });
    await admin.auth.login({ email: env.MANTHANSDK_LIVE_ADMIN_EMAIL!, password: env.MANTHANSDK_LIVE_ADMIN_PASSWORD! });
  });

  it('lists and retrieves models', async () => {
    const list = await key.models.list();
    assert.ok(list.data.some((m) => m.id === MODEL));
    assert.equal((await key.models.retrieve(MODEL)).id, MODEL);
  });

  it('chats', async () => {
    const reply = await key.chat.completions.create({ model: MODEL, messages, max_tokens: 16, temperature: 0 });
    assert.equal(reply.object, 'chat.completion');
    assert.ok(reply.choices[0]?.message.content);
    assert.ok((reply.usage?.total_tokens ?? 0) > 0);
  });

  it('streams a chat with usage', async () => {
    const stream = await key.chat.completions.create({
      model: MODEL,
      messages,
      max_tokens: 16,
      stream: true,
      stream_options: { include_usage: true },
    });
    assert.match(stream.httpResponse.headers.get('x-request-id') ?? '', /^req_/);
    let text = '';
    let usage = null;
    for await (const chunk of stream) {
      text += chunk.choices[0]?.delta.content ?? '';
      if (chunk.usage) usage = chunk.usage;
    }
    assert.ok(text);
    assert.ok(usage);
  });

  it('completes text, also streamed', async () => {
    const reply = await key.completions.create({ model: MODEL, prompt: 'The sky is', max_tokens: 8 });
    assert.ok(reply.choices[0]?.text);
    let text = '';
    for await (const c of await key.completions.create({ model: MODEL, prompt: 'One, two,', max_tokens: 8, stream: true })) {
      text += c.choices[0]?.text ?? '';
    }
    assert.ok(text);
  });

  it('embeds', { skip: EMBED ? false : 'no embedding model' }, async () => {
    const reply = await key.embeddings.create({ model: EMBED, input: ['hello', 'world'] });
    assert.equal(reply.data.length, 2);
    assert.ok((reply.data[0]!.embedding as number[]).length > 10);
  });

  it('raises typed errors', async () => {
    const e1 = await key.chat.completions.create({ model: 'no-such-model', messages }).catch((e: unknown) => e);
    assert.ok(e1 instanceof NotFoundError);
    assert.equal(e1.code, 'model_not_found');
    assert.match(e1.requestId ?? '', /^req_/);
    const bad = new Manthan({ baseURL: BASE, apiKey: `mk_live_${'x'.repeat(40)}`, maxRetries: 0 });
    const e2 = await bad.models.list().catch((e: unknown) => e);
    assert.ok(e2 instanceof AuthenticationError);
    assert.equal(e2.code, 'invalid_api_key');
    const e3 = await key.apiKeys.list().catch((e: unknown) => e);
    assert.ok(e3 instanceof PermissionDeniedError);
    assert.equal(e3.code, 'api_key_not_allowed');
  });

  it('reports placeholder routes as feature_disabled', async () => {
    assert.equal(OPERATIONS.get_auth_saml__provider__metadata.available, false);
    const e = await user.call('get_auth_saml__provider__metadata', { provider: 'x' }).catch((x: unknown) => x);
    assert.ok(e instanceof FeatureDisabledError, String(e));
    assert.equal(e.flag, OPERATIONS.get_auth_saml__provider__metadata.flags[0]);
  });

  it('reads the account and flags', async () => {
    const me = await key.me.retrieve();
    assert.equal(me.email, env.MANTHANSDK_LIVE_USER_EMAIL);
    assert.ok(me.plan.tokens_per_day >= 0);
    assert.ok(me.usage_today.total_tokens >= 0);
    assert.equal((await key.flags.list()).object, 'flags');
    assert.ok('password_login' in (await new Manthan({ baseURL: BASE }).auth.config()));
  });

  it('manages API keys', async () => {
    const created = await user.apiKeys.create({ name: 'ts-live' });
    assert.match(created.key, /^mk_live_/);
    const page = await user.apiKeys.list({ limit: 50 });
    assert.ok(page.data.some((k) => k.id === created.id));
    await user.apiKeys.revoke(created.id);
    const e = await new Manthan({ baseURL: BASE, apiKey: created.key, maxRetries: 0 }).models.list().catch((x: unknown) => x);
    assert.ok(e instanceof AuthenticationError);
  });

  it('refreshes and logs out', async () => {
    const c = new Manthan({ baseURL: BASE });
    await c.auth.login({ email: env.MANTHANSDK_LIVE_USER_EMAIL!, password: env.MANTHANSDK_LIVE_USER_PASSWORD! });
    const before = c.apiKey;
    await c.refresh();
    assert.notEqual(c.apiKey, before);
    assert.equal((await c.me.retrieve()).email, env.MANTHANSDK_LIVE_USER_EMAIL);
    await c.auth.logout();
  });

  it('serves the document the snapshot holds', async () => {
    const served = await user.request('GET', '/openapi.json');
    const snapshot = JSON.parse(readFileSync(new URL('../../openapi.json', import.meta.url), 'utf8'));
    assert.deepEqual(served, snapshot);
  });

  it('runs the admin API', async () => {
    const emails: string[] = [];
    for await (const u of admin.paginate<{ email: string }>('/admin/users', { limit: 1 })) emails.push(u.email);
    assert.ok(emails.includes(env.MANTHANSDK_LIVE_USER_EMAIL!));
    assert.ok('models' in (await admin.admin.stats()));
    assert.equal((await admin.admin.usage.summary({ group_by: 'model' })).object, 'list');
    assert.equal((await admin.admin.usage.events({ limit: 5 })).object, 'list');
    assert.equal((await admin.admin.audit({ limit: 5 })).object, 'list');
    assert.ok((await admin.admin.models.list()).data.some((m) => m.name === MODEL));
    assert.ok((await admin.admin.plans.list()).data.length > 0);
    const invite = await admin.admin.invites.create({ role: 'member', max_uses: 1 });
    assert.ok(invite.code);
    await admin.admin.invites.revoke(invite.id);
    const e = await user.admin.users.list().catch((x: unknown) => x);
    assert.ok(e instanceof PermissionDeniedError);
    assert.equal(e.code, 'admin_required');
  });

  it('switches a flag and reaches the catalog', async () => {
    const flag = 'models.catalog.enabled';
    assert.equal((await admin.admin.flags.retrieve(flag)).key, flag);
    const off = await admin.admin.catalog.curated().catch((x: unknown) => x);
    assert.ok(off instanceof FeatureDisabledError);
    await admin.admin.flags.setOverride(flag, { value: true, note: 'client live test' });
    try {
      assert.equal((await admin.admin.catalog.curated()).object, 'list');
    } finally {
      await admin.admin.flags.clearOverride(flag);
    }
    assert.ok('layers' in (await admin.admin.flags.explain(flag)));
  });
});
