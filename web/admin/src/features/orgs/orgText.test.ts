import { describe, expect, it } from 'vitest';
import { ApiError } from '../../lib/api/client';
import { assignable, canManage, mayAssign, orgErrorText, slugFrom, validSlug } from './orgText';

describe('organisation roles', () => {
  it('follows the role table: viewers and members change nothing, admins manage up to admin', () => {
    expect(canManage('viewer')).toBe(false);
    expect(canManage('member')).toBe(false);
    expect(canManage('admin')).toBe(true);
    expect(canManage('owner')).toBe(true);
    expect(canManage(undefined)).toBe(false);
  });

  it('lets only owners make or touch owners, and nobody give a role above their own', () => {
    expect(mayAssign('admin', 'member', 'admin')).toBe(true);
    expect(mayAssign('admin', 'member', 'owner')).toBe(false);
    expect(mayAssign('admin', 'owner', 'member')).toBe(false);
    expect(mayAssign('owner', 'owner', 'admin')).toBe(true);
    expect(mayAssign('member', null, 'viewer')).toBe(false);
    expect(mayAssign(null, null, 'viewer')).toBe(false);
    expect(assignable('admin', null)).toEqual(['admin', 'member', 'viewer']);
    expect(assignable('owner', null)).toEqual(['owner', 'admin', 'member', 'viewer']);
    expect(assignable('admin', 'owner')).toEqual([]);
    expect(assignable('viewer', 'viewer')).toEqual([]);
  });
});

describe('slugs and errors', () => {
  it('checks and suggests short names', () => {
    expect(validSlug('acme')).toBe(true);
    expect(validSlug('a')).toBe(false);
    expect(validSlug('Acme')).toBe(false);
    expect(validSlug('acme_ltd')).toBe(false);
    expect(validSlug('x'.repeat(41))).toBe(false);
    expect(slugFrom('  Acme Ltd. (UK) ')).toBe('acme-ltd-uk');
    expect(slugFrom('Café Team')).toBe('cafe-team');
  });

  it('says the common refusals plainly', () => {
    expect(orgErrorText(new ApiError(409, { code: 'last_owner', message: 'x', param: null }))).toContain('at least one owner');
    expect(orgErrorText(new ApiError(403, { code: 'feature_disabled', message: 'x', param: 'orgs.scim.enabled' }))).toContain('orgs.scim.enabled');
    expect(orgErrorText(new ApiError(403, { code: 'feature_disabled', message: 'x', param: 'orgs.enabled' }))).toContain('orgs.enabled');
    expect(orgErrorText(new Error('Plain.'))).toBe('Plain.');
  });
});
