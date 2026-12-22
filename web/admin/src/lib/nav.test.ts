import { describe, expect, it } from 'vitest';
import { fragmentParams, routeOf, safeNext } from './nav';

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
