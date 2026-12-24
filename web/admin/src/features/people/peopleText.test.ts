import { describe, expect, it } from 'vitest';
import { initials, inviteStatusText, parseEmails, userChanges } from './peopleText';

describe('people helpers', () => {
  it('makes initials from a name or an email', () => {
    expect(initials('Priya Nair', 'p@x.test')).toBe('PN');
    expect(initials('', 'test@test.com')).toBe('T');
    expect(initials('  ', '')).toBe('?');
  });

  it('reads a list of addresses, keeping the bad ones apart', () => {
    expect(parseEmails('a@x.test, b@x.test\nA@x.test\n\nnot-an-email')).toEqual({ emails: ['a@x.test', 'b@x.test'], bad: ['not-an-email'] });
  });

  it('puts only changed fields in the PATCH', () => {
    expect(userChanges({ role: 'member', plan: 'free' }, { role: 'admin', plan: 'free' })).toEqual({ role: 'admin' });
    expect(userChanges({ role: 'member', plan: 'free' }, { role: 'member', plan: 'free' })).toEqual({});
  });

  it('says an invite’s state in words', () => {
    const now = 1000;
    expect(inviteStatusText({ status: 'active', expires_at: now + 3 * 86400, revoked_at: null }, now)).toBe('In 3 days');
    expect(inviteStatusText({ status: 'active', expires_at: null, revoked_at: null }, now)).toBe('Never');
    expect(inviteStatusText({ status: 'used_up', expires_at: null, revoked_at: null }, now)).toBe('Used up');
    expect(inviteStatusText({ status: 'revoked', expires_at: null, revoked_at: 5 }, now)).toMatch(/^Revoked/);
    expect(inviteStatusText({ status: 'expired', expires_at: 5, revoked_at: null }, now)).toBe('Expired');
  });
});
