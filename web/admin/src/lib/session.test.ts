import { afterEach, describe, expect, it, vi } from 'vitest';
import { session, signOut } from './session.svelte';

afterEach(() => {
  vi.unstubAllGlobals();
  session.signOutFailed = false;
});

describe('signOut', () => {
  it('reports a sign-out that did not reach the server, and clears it on a successful retry', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => Promise.reject(new TypeError('network down'))));
    expect(await signOut()).toBe(false);
    expect(session.signOutFailed).toBe(true);
    expect(session.user).toBeNull();

    vi.stubGlobal('fetch', vi.fn(async () => new Response(null, { status: 204 })));
    expect(await signOut()).toBe(true);
    expect(session.signOutFailed).toBe(false);
  });

  it('a 5xx answer also counts as not signed out on the server', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => new Response('{}', { status: 503 })));
    expect(await signOut()).toBe(false);
    expect(session.signOutFailed).toBe(true);
  });
});
