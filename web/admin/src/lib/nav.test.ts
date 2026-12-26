import { describe, expect, it } from 'vitest';
import { fragmentParams, isUnder, resolveTarget, routeOf, safeNext } from './nav';

const ORIGIN = 'https://manthan.example.ts.net';

describe('safeNext', () => {
  // Threat model T-UI-03.
  it('spa_login_redirect_accepts_only_relative_paths', () => {
    const evil = [
      '//evil.example',
      '//evil.example/ui/admin',
      'https://evil.example',
      'https://evil.example/ui/',
      '/\\evil.example',
      '\\\\evil.example',
      'javascript:alert(1)',
      ' javascript:alert(1)',
      '/ui/../admin/users',
      '/admin/users',
      '/uix/account',
      'ui/account',
      '/ui/\taccount',
      `${ORIGIN}/ui/account`,
      'data:text/html,hi',
      '',
      null,
      undefined,
    ];
    for (const raw of evil) expect(safeNext(raw, '/ui', ORIGIN), String(raw)).toBe('/ui/');
  });

  it('keeps relative paths under the base, with query and fragment', () => {
    expect(safeNext('/ui/admin/users', '/ui', ORIGIN)).toBe('/ui/admin/users');
    expect(safeNext('/ui/device?user_code=WDJB-MJHT', '/ui', ORIGIN)).toBe('/ui/device?user_code=WDJB-MJHT');
    expect(safeNext('/ui', '/ui', ORIGIN)).toBe('/ui');
    expect(safeNext('/console/account', '/console', ORIGIN)).toBe('/console/account');
  });
});

describe('safeNext never returns a protocol-relative path', () => {
  it('rejects // after resolution, and backslashes', () => {
    for (const raw of ['/ui//evil.example', '/ui/%2F%2Fevil', '/ui/a\\b']) {
      const out = safeNext(raw, '/ui', ORIGIN);
      expect(out.startsWith('//'), raw).toBe(false);
      expect(out.includes('\\'), raw).toBe(false);
    }
    // `/.//evil` resolves to the pathname `//evil`, which a browser reads as a host.
    expect(safeNext('/.//evil.example', '', ORIGIN)).toBe('/');
    expect(safeNext('//evil.example', '', ORIGIN)).toBe('/');
  });
});

describe('resolveTarget', () => {
  it('does not prefix a path already under the base, whatever its query or fragment', () => {
    expect(resolveTarget('/ui?x=1', '/ui', ORIGIN)).toBe('/ui?x=1');
    expect(resolveTarget('/ui#top', '/ui', ORIGIN)).toBe('/ui#top');
    expect(resolveTarget('/ui/account?welcome=verify', '/ui', ORIGIN)).toBe('/ui/account?welcome=verify');
  });

  it('prefixes app routes', () => {
    expect(resolveTarget('/admin/users?q=a', '/ui', ORIGIN)).toBe('/ui/admin/users?q=a');
    expect(resolveTarget('/login?next=%2Fui%2Fadmin', '/ui', ORIGIN)).toBe('/ui/login?next=%2Fui%2Fadmin');
    expect(resolveTarget('/uix', '/ui', ORIGIN)).toBe('/ui/uix');
    expect(resolveTarget('/account', '', ORIGIN)).toBe('/account');
  });
});

describe('routeOf', () => {
  it('strips the base and trailing slashes', () => {
    expect(routeOf('/ui', '/ui')).toBe('/');
    expect(routeOf('/ui/', '/ui')).toBe('/');
    expect(routeOf('/ui/admin/users/', '/ui')).toBe('/admin/users');
    expect(routeOf('/other', '/ui')).toBeNull();
    expect(routeOf('/uix', '/ui')).toBeNull();
  });
});

describe('fragmentParams', () => {
  it('reads secrets from the fragment', () => {
    expect(fragmentParams('#invite=mki_abc').get('invite')).toBe('mki_abc');
    expect(fragmentParams('#token=t1&x=2').get('token')).toBe('t1');
    expect(fragmentParams('').get('token')).toBeNull();
  });
});

describe('safeNext with the web chat', () => {
  const ORIGIN2 = 'https://manthan.test';
  it('accepts paths under the chat base only when it is named', () => {
    expect(safeNext('/chat/c/cnv_1', '/ui', ORIGIN2)).toBe('/ui/');
    expect(safeNext('/chat/c/cnv_1', '/ui', ORIGIN2, ['/chat'])).toBe('/chat/c/cnv_1');
    expect(safeNext('/chatty', '/ui', ORIGIN2, ['/chat'])).toBe('/ui/');
    expect(safeNext('//evil.example/chat', '/ui', ORIGIN2, ['/chat'])).toBe('/ui/');
    expect(isUnder('/chat/c/1?x=1', '/chat')).toBe(true);
    expect(isUnder('/ui/keys', '/chat')).toBe(false);
    expect(isUnder('/chat', '')).toBe(false);
  });
});
