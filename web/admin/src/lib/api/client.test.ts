import { describe, expect, it, vi } from 'vitest';
import { ApiClient, ApiError, readCsrfCookie, withQuery } from './client';
import type { TokenResponse } from './types';

function json(status: number, body: unknown, headers: Record<string, string> = {}): Response {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: { 'content-type': 'application/json', ...headers },
  });
}

const user = { id: 'usr_1', email: 'a@x.test', role: 'member' } as TokenResponse['user'];
const tokens = (n: number): TokenResponse => ({
  token_type: 'Bearer',
  access_token: `access-${n}`,
  expires_in: 900,
  csrf_token: `csrf-${n}`,
  user,
});
const expired = { error: { message: 'expired', type: 'authentication_error', code: 'access_token_expired', param: null } };

/** A fake server: access tokens `access-<n>` are valid only for the latest n. */
function server() {
  let current = 0;
  const calls: { url: string; init: RequestInit }[] = [];
  const fetchFn = vi.fn(async (url: string, init: RequestInit) => {
    calls.push({ url, init });
    await new Promise((r) => setTimeout(r, 5));
    const headers = init.headers as Record<string, string>;
    if (url === '/auth/login') {
      current += 1;
      return json(200, tokens(current));
    }
    if (url === '/auth/refresh') {
      current += 1;
      return json(200, tokens(current));
    }
    if (headers.authorization !== `Bearer access-${current}`) return json(401, expired);
    return json(200, { ok: true, url });
  });
  return { fetchFn, calls, expire: () => (current += 100) };
}

describe('ApiClient', () => {
  // Threat model T-CSRF-03 / GAP-29.
  it('spa_refresh_is_single_flight', async () => {
    const s = server();
    const c = new ApiClient(s.fetchFn, () => '', undefined);
    await c.login('a@x.test', 'pw');
    s.expire(); // every token now answers 401 access_token_expired
    const results = await Promise.all([1, 2, 3, 4, 5].map((i) => c.request<{ ok: boolean }>('GET', `/v1/me?i=${i}`)));
    expect(results.every((r) => r.ok)).toBe(true);
    expect(s.calls.filter((x) => x.url === '/auth/refresh')).toHaveLength(1);
  });

  it('serialises refreshes through a Web Lock when available', async () => {
    const s = server();
    const request = vi.fn((_name: string, _opts: unknown, cb: () => Promise<unknown>) => cb());
    const c = new ApiClient(s.fetchFn, () => '', { request } as unknown as LockManager);
    await c.refresh();
    expect(request).toHaveBeenCalledTimes(1);
    expect(request.mock.calls[0]?.[0]).toBe('manthan-refresh');
  });

  it('sends the CSRF cookie value as x-csrf-token on refresh, with a JSON body', async () => {
    const s = server();
    const c = new ApiClient(s.fetchFn, () => 'a=b; __Host-manthan_csrf=from-cookie-0123456789; c=d', undefined, () => 'https:');
    await c.refresh();
    const call = s.calls.find((x) => x.url === '/auth/refresh');
    const h = call?.init.headers as Record<string, string>;
    expect(h['x-csrf-token']).toBe('from-cookie-0123456789');
    expect(h['content-type']).toBe('application/json');
    expect(h.authorization).toBeUndefined();
    expect(call?.init.body).toBe('{}');
    expect(call?.init.credentials).toBe('same-origin');
  });

  it('keeps tokens out of browser storage', async () => {
    const set = vi.spyOn(Storage.prototype, 'setItem');
    const s = server();
    const c = new ApiClient(s.fetchFn, () => '', undefined);
    await c.login('a@x.test', 'pw');
    await c.refresh();
    expect(set).not.toHaveBeenCalled();
    expect(JSON.stringify(window.localStorage)).not.toContain('access-');
  });

  it('a failed refresh logs out locally and resolves null', async () => {
    const fetchFn = vi.fn(async () =>
      json(401, { error: { message: 'x', type: 'authentication_error', code: 'invalid_refresh_token', param: null } }),
    );
    const c = new ApiClient(fetchFn, () => '', undefined);
    const seen: unknown[] = [];
    c.onSession((u) => seen.push(u));
    expect(await c.refresh()).toBeNull();
    expect(c.loggedIn).toBe(false);
    expect(seen).toEqual([null]);
  });

  it('turns error bodies into ApiError', async () => {
    const fetchFn = vi.fn(async () =>
      json(429, { error: { message: 'Slow down.', type: 'rate_limit_error', code: 'too_many_attempts', param: null } }, { 'retry-after': '30' }),
    );
    const c = new ApiClient(fetchFn, () => '', undefined);
    const err = await c.request('POST', '/auth/login', { auth: false, body: {} }).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).code).toBe('too_many_attempts');
    expect((err as ApiError).retryAfter).toBe(30);
    expect((err as ApiError).message).toBe('Slow down.');
  });

  it('picks the CSRF cookie by exact name for the scheme, never by order', () => {
    const good = 'AbCdEfGhIjKlMnOpQrStUvWxYz012345-_';
    const both = `manthan_csrf=planted-by-sibling-0000; __Host-manthan_csrf=${good}`;
    expect(readCsrfCookie(both, 'https:')).toBe(good);
    expect(readCsrfCookie(`__Host-manthan_csrf=${good}; manthan_csrf=planted-by-sibling-0000`, 'https:')).toBe(good);
    // On https the unprefixed cookie alone is never used.
    expect(readCsrfCookie('manthan_csrf=planted-by-sibling-0000', 'https:')).toBeNull();
    // On loopback http only the unprefixed name exists.
    expect(readCsrfCookie(`__Host-manthan_csrf=x; manthan_csrf=${good}`, 'http:')).toBe(good);
    // Names that merely contain the cookie name do not match.
    expect(readCsrfCookie(`x__Host-manthan_csrf=${good}`, 'https:')).toBeNull();
  });

  it('treats a malformed CSRF value as absent, without throwing', () => {
    expect(readCsrfCookie('__Host-manthan_csrf=%E0%A4%A', 'https:')).toBeNull();
    expect(readCsrfCookie('__Host-manthan_csrf=has spaces and ; semis', 'https:')).toBeNull();
    expect(readCsrfCookie('__Host-manthan_csrf=', 'https:')).toBeNull();
    expect(readCsrfCookie('__Host-manthan_csrf=<script>alert(1)</script>', 'https:')).toBeNull();
  });

  it('falls back to the csrf_token of the last response when the cookie is unusable', async () => {
    const s = server();
    const c = new ApiClient(s.fetchFn, () => '__Host-manthan_csrf=%%%bad', undefined, () => 'https:');
    await c.login('a@x.test', 'pw');
    await c.refresh();
    const call = s.calls.find((x) => x.url === '/auth/refresh');
    expect((call?.init.headers as Record<string, string>)['x-csrf-token']).toBe('csrf-1');
  });

  it('helpers', () => {
    expect(readCsrfCookie('other=1', 'https:')).toBeNull();
    expect(withQuery('/admin/users', { q: 'a b', role: '', after: null, limit: 5 })).toBe('/admin/users?q=a+b&limit=5');
  });
});
