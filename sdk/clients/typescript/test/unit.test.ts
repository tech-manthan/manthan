// Unit tests with a fake `fetch`: no server, no network.

import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import {
  APIConnectionError,
  APIError,
  APITimeoutError,
  AuthenticationError,
  ERROR_CODES,
  FeatureDisabledError,
  InternalServerError,
  Manthan,
  ManthanError,
  NotAvailableYetError,
  NotFoundError,
  OPERATIONS,
  RateLimitError,
  SseDecoder,
  parseRetryAfter,
  retryDelayMs,
} from '../src/index.ts';

interface Seen {
  method: string;
  url: string;
  headers: Headers;
  body: unknown;
}

type Handler = (req: Seen, n: number) => Response | Promise<Response>;

function fake(handler: Handler): { fetch: typeof fetch; seen: Seen[] } {
  const seen: Seen[] = [];
  const f = (async (input: RequestInfo | URL, init?: RequestInit) => {
    const req: Seen = {
      method: init?.method ?? 'GET',
      url: String(input),
      headers: new Headers(init?.headers),
      body: typeof init?.body === 'string' ? JSON.parse(init.body) : undefined,
    };
    seen.push(req);
    const signal = init?.signal;
    const res = handler(req, seen.length);
    if (!signal) return res;
    return await new Promise<Response>((resolve, reject) => {
      signal.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')), { once: true });
      Promise.resolve(res).then(resolve, reject);
    });
  }) as typeof fetch;
  return { fetch: f, seen };
}

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(status === 204 ? null : JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json', 'x-request-id': 'req_test', ...headers },
  });
}

function err(status: number, code: string, type: string, param: string | null = null, headers = {}): Response {
  return json(status, { error: { message: `m ${code}`, type, code, param } }, headers);
}

function sse(parts: string[]): Response {
  const enc = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(c) {
      for (const p of parts) c.enqueue(enc.encode(p));
      c.close();
    },
  });
  return new Response(body, { status: 200, headers: { 'content-type': 'text/event-stream' } });
}

function client(f: typeof fetch, extra: Record<string, unknown> = {}): Manthan {
  return new Manthan({ baseURL: 'http://server.test/v1/', apiKey: 'mk_live_x', fetch: f, ...extra });
}

const chunk = (content: string) =>
  `data: ${JSON.stringify({ id: 'c', object: 'chat.completion.chunk', created: 1, model: 'm', choices: [{ index: 0, delta: { content }, finish_reason: null }] })}\n\n`;

describe('configuration', () => {
  it('needs a base URL and reads the environment', () => {
    const saved = { ...process.env };
    delete process.env.MANTHANSDK_BASE_URL;
    assert.throws(() => new Manthan({ fetch: fake(() => json(200, {})).fetch }), ManthanError);
    process.env.MANTHANSDK_BASE_URL = 'http://env.test';
    process.env.MANTHANSDK_API_KEY = 'mk_live_env';
    const c = new Manthan({ fetch: fake(() => json(200, {})).fetch });
    assert.equal(c.baseURL, 'http://env.test');
    assert.equal(c.apiKey, 'mk_live_env');
    process.env = saved;
  });

  it('sends nothing until called (no telemetry)', () => {
    const { fetch, seen } = fake(() => json(200, {}));
    client(fetch);
    assert.equal(seen.length, 0);
  });

  it('drops a trailing /v1 and sends the key, user agent and JSON', async () => {
    const { fetch, seen } = fake(() => json(200, { object: 'list', data: [] }));
    await client(fetch).models.list();
    assert.equal(seen[0]!.url, 'http://server.test/v1/models');
    assert.equal(seen[0]!.headers.get('authorization'), 'Bearer mk_live_x');
    assert.match(seen[0]!.headers.get('user-agent') ?? '', /^manthan-client-typescript\//);
    await client(fetch).embeddings.create({ model: 'e', input: 'hi' });
    assert.equal(seen[1]!.headers.get('content-type'), 'application/json');
    assert.deepEqual(seen[1]!.body, { model: 'e', input: 'hi' });
  });

  it('encodes path segments and query values', async () => {
    const { fetch, seen } = fake(() => json(200, { object: 'list', data: [], has_more: false }));
    const c = client(fetch);
    await c.models.retrieve('a/b c');
    await c.apiKeys.list({ limit: 5, after: undefined });
    assert.equal(seen[0]!.url, 'http://server.test/v1/models/a%2Fb%20c');
    assert.equal(seen[1]!.url, 'http://server.test/v1/me/api-keys?limit=5');
  });
});

describe('errors', () => {
  it('maps status and code to classes', async () => {
    const cases: [Response, Function, string][] = [
      [err(404, 'model_not_found', 'not_found_error', 'model'), NotFoundError, 'model_not_found'],
      [err(401, 'invalid_api_key', 'authentication_error'), AuthenticationError, 'invalid_api_key'],
      [err(403, 'feature_disabled', 'permission_error', 'features.embeddings'), FeatureDisabledError, 'feature_disabled'],
      [err(501, 'not_implemented', 'server_error'), NotAvailableYetError, 'not_implemented'],
    ];
    for (const [res, cls, code] of cases) {
      const { fetch } = fake(() => res.clone());
      const e = await client(fetch, { maxRetries: 0 }).models.list().catch((x: unknown) => x);
      assert.ok(e instanceof cls, `${code}: ${String(e)}`);
      assert.ok(e instanceof APIError);
      assert.equal((e as APIError).code, code);
      assert.equal((e as APIError).requestId, 'req_test');
      if (e instanceof FeatureDisabledError) assert.equal(e.flag, 'features.embeddings');
    }
  });

  it('keeps a body that is not JSON', async () => {
    const { fetch } = fake(() => new Response('<html>bad gateway</html>', { status: 400 }));
    const e = (await client(fetch).models.list().catch((x: unknown) => x)) as APIError;
    assert.equal(e.status, 400);
    assert.equal(e.code, null);
    assert.equal(e.body, '<html>bad gateway</html>');
  });

  it('has the error-code table of the server', () => {
    assert.deepEqual(ERROR_CODES.model_not_found, { status: 404, type: 'not_found_error' });
    assert.equal(ERROR_CODES.not_implemented.status, 501);
  });
});

describe('retries', () => {
  it('retries 429 honouring Retry-After, then succeeds', async () => {
    const { fetch, seen } = fake((_, n) =>
      n === 1 ? err(429, 'rate_limited', 'rate_limit_error', null, { 'retry-after': '0' }) : json(200, { object: 'list', data: [] }),
    );
    const started = Date.now();
    await client(fetch).models.list();
    assert.equal(seen.length, 2);
    assert.ok(Date.now() - started < 400, 'Retry-After: 0 means no backoff');
  });

  it('retries 5xx up to maxRetries and then throws', async () => {
    const { fetch, seen } = fake(() => err(503, 'model_unavailable', 'service_unavailable_error', null, { 'retry-after': '0' }));
    const e = await client(fetch, { maxRetries: 2 }).models.list().catch((x: unknown) => x);
    assert.ok(e instanceof InternalServerError);
    assert.equal(seen.length, 3);
  });

  it('does not retry 400, 404 or 501', async () => {
    for (const res of [err(400, 'invalid_body', 'invalid_request_error'), err(404, 'not_found', 'not_found_error'), err(501, 'not_implemented', 'server_error')]) {
      const { fetch, seen } = fake(() => res.clone());
      await client(fetch).models.list().catch(() => undefined);
      assert.equal(seen.length, 1);
    }
  });

  it('surfaces Retry-After on the error', async () => {
    const { fetch } = fake(() => err(429, 'tokens_per_day_exceeded', 'rate_limit_error', null, { 'retry-after': '7' }));
    const e = (await client(fetch, { maxRetries: 0 }).models.list().catch((x: unknown) => x)) as RateLimitError;
    assert.ok(e instanceof RateLimitError);
    assert.equal(e.retryAfter, 7);
  });

  it('computes delays', () => {
    assert.equal(retryDelayMs(0, '3'), 3000);
    assert.equal(retryDelayMs(0, '999'), 60000);
    const d = retryDelayMs(1, null);
    assert.ok(d > 700 && d <= 1000, String(d));
    assert.equal(parseRetryAfter(new Date(Date.now() + 10_000).toUTCString())! > 8, true);
    assert.equal(parseRetryAfter('soon'), null);
  });

  it('retries connection errors', async () => {
    const { fetch, seen } = fake((_, n) => {
      if (n === 1) throw new TypeError('fetch failed');
      return json(200, { object: 'list', data: [] });
    });
    await client(fetch).models.list();
    assert.equal(seen.length, 2);
    const { fetch: down } = fake(() => {
      throw new TypeError('fetch failed');
    });
    const e = await client(down, { maxRetries: 0 }).models.list().catch((x: unknown) => x);
    assert.ok(e instanceof APIConnectionError);
  });
});

describe('timeouts', () => {
  it('times out a request that never answers', async () => {
    const { fetch } = fake(() => new Promise<Response>(() => undefined));
    const e = await client(fetch, { timeout: 30, maxRetries: 0 }).models.list().catch((x: unknown) => x);
    assert.ok(e instanceof APITimeoutError, String(e));
  });

  it('times out a stream that stops sending', async () => {
    const { fetch } = fake(
      () =>
        new Response(
          new ReadableStream<Uint8Array>({
            start(c) {
              c.enqueue(new TextEncoder().encode(chunk('a')));
            },
          }),
          { status: 200 },
        ),
    );
    const stream = await client(fetch, { timeout: 50 }).chat.completions.create({ model: 'm', messages: [], stream: true });
    const got: string[] = [];
    const e = await (async () => {
      for await (const c of stream) got.push(c.choices[0]?.delta.content ?? '');
    })().catch((x: unknown) => x);
    assert.deepEqual(got, ['a']);
    assert.ok(e instanceof APITimeoutError, String(e));
  });
});

describe('streaming', () => {
  it('decodes chunks split anywhere, skips comments, stops at [DONE]', async () => {
    const text = `: keep-alive\n\n${chunk('Hel')}: queue position=1 wait_ms=3\n\n${chunk('lo')}data: [DONE]\n\n${chunk('never')}`;
    const parts = [text.slice(0, 7), text.slice(7, 50), text.slice(50, 51), text.slice(51)];
    const { fetch, seen } = fake(() => sse(parts));
    const stream = await client(fetch).chat.completions.create({ model: 'm', messages: [{ role: 'user', content: 'hi' }], stream: true });
    let out = '';
    for await (const c of stream) out += c.choices[0]?.delta.content ?? '';
    assert.equal(out, 'Hello');
    assert.equal(seen[0]!.headers.get('accept'), 'text/event-stream');
    assert.equal((seen[0]!.body as { stream: boolean }).stream, true);
  });

  it('throws an error event as an APIError with its code status', async () => {
    const event = `data: ${JSON.stringify({ error: { message: 'waited too long', type: 'server_error', code: 'queue_timeout', param: null } })}\n\n`;
    const { fetch } = fake(() => sse([chunk('x'), event]));
    const stream = await client(fetch).completions.create({ model: 'm', prompt: 'p', stream: true });
    const e = await (async () => {
      for await (const _ of stream) void _;
    })().catch((x: unknown) => x);
    assert.ok(e instanceof APIError);
    assert.equal((e as APIError).code, 'queue_timeout');
    assert.equal((e as APIError).status, 504);
    assert.equal((e as APIError).inStream, true);
  });

  it('handles CR, CRLF, a BOM and multi-line data', () => {
    const d = new SseDecoder();
    const evs = [...d.push('\uFEFFdata: a\r\ndata: b\r\r'), ...d.push('event: x\ndata: c\n'), ...d.finish()];
    assert.deepEqual(evs, [
      { event: null, data: 'a\nb' },
      { event: 'x', data: 'c' },
    ]);
  });
});

describe('sign-in', () => {
  it('logs in, uses the token and refreshes it once when it expires', async () => {
    const tokens = (n: number) => ({ token_type: 'Bearer', access_token: `at${n}`, refresh_token: `rt${n}`, expires_in: 900, user: {} });
    let expired = true;
    const { fetch, seen } = fake((req) => {
      if (req.url.endsWith('/auth/login')) return json(200, tokens(1));
      if (req.url.endsWith('/auth/refresh')) return json(200, tokens(2));
      if (expired && req.headers.get('authorization') === 'Bearer at1') {
        expired = false;
        return err(401, 'access_token_expired', 'authentication_error');
      }
      return json(200, { object: 'list', data: [], has_more: false });
    });
    const c = new Manthan({ baseURL: 'http://server.test', fetch });
    await c.auth.login({ email: 'a@example.test', password: 'pw' });
    assert.deepEqual(seen[0]!.body, { email: 'a@example.test', password: 'pw', token_delivery: 'body' });
    await c.apiKeys.list();
    assert.deepEqual(seen.map((s) => new URL(s.url).pathname), ['/auth/login', '/v1/me/api-keys', '/auth/refresh', '/v1/me/api-keys']);
    assert.equal(seen[3]!.headers.get('authorization'), 'Bearer at2');
    assert.deepEqual(seen[2]!.body, { refresh_token: 'rt1', token_delivery: 'body' });
  });
});

describe('pagination and operations', () => {
  it('follows last_id', async () => {
    const { fetch, seen } = fake((req) =>
      new URL(req.url).searchParams.get('after') === 'usr_2'
        ? json(200, { object: 'list', data: [{ id: 'usr_3' }], has_more: false, last_id: 'usr_3' })
        : json(200, { object: 'list', data: [{ id: 'usr_1' }, { id: 'usr_2' }], has_more: true, last_id: 'usr_2' }),
    );
    const ids: string[] = [];
    for await (const u of client(fetch).paginate<{ id: string }>('/admin/users', { limit: 2 })) ids.push(u.id);
    assert.deepEqual(ids, ['usr_1', 'usr_2', 'usr_3']);
    assert.equal(seen.length, 2);
  });

  it('calls any operation by id and marks placeholders', async () => {
    assert.equal(OPERATIONS.post_v1_chat_completions.available, true);
    assert.equal(OPERATIONS.get_auth_saml__provider__metadata.available, false);
    assert.ok(OPERATIONS.get_auth_saml__provider__metadata.flags.length > 0);
    const { fetch, seen } = fake(() => json(200, { id: 'org_1' }));
    await client(fetch).call('get_v1_orgs__org_id_', { org_id: 'org_1' });
    assert.equal(seen[0]!.url, 'http://server.test/v1/orgs/org_1');
    assert.throws(() => client(fetch).call('get_v1_orgs__org_id_'), ManthanError);
  });

  it('answers 204 with undefined', async () => {
    const { fetch, seen } = fake(() => json(204, null));
    assert.equal(await client(fetch).apiKeys.revoke('key_1'), undefined);
    assert.equal(seen[0]!.method, 'DELETE');
  });
});
