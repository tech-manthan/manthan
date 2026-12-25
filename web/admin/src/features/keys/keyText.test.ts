import { describe, expect, it } from 'vitest';
import type { ApiKey } from '../../lib/api/types';
import { EXPIRY_CHOICES, SNIPPETS, ago, defaultSnippet, expiryText, keyState, quickstart, scopeLabel } from './keyText';

const NOW = 1_800_000_000;
const DAY = 86_400;
function key(over: Partial<ApiKey> = {}): ApiKey {
  return {
    id: 'key_1', object: 'api_key', name: 'laptop', prefix: 'mk_live_ab12', scopes: ['inference'], priority: 'interactive',
    created_at: NOW - 10 * DAY, expires_at: null, last_used_at: null, revoked_at: null, ...over,
  };
}

describe('key display helpers', () => {
  it('names the scopes in plain words', () => {
    expect(scopeLabel('inference')).toBe('Models');
    expect(scopeLabel('me:read')).toBe('Your account');
    expect(scopeLabel('flags:read')).toBe('Settings (read)');
    expect(scopeLabel('other')).toBe('other');
  });

  it('works out the state of a key', () => {
    expect(keyState(key(), NOW)).toBe('active');
    expect(keyState(key({ expires_at: NOW - 1 }), NOW)).toBe('expired');
    expect(keyState(key({ revoked_at: NOW - 5, expires_at: NOW - 1 }), NOW)).toBe('revoked');
  });

  it.each([
    [null, 'Never'],
    [NOW + 83 * DAY + 100, 'In 83 days'],
    [NOW + DAY + 5, 'In 1 day'],
    [NOW + 600, 'Today'],
    [NOW - 3 * DAY - 10, 'Expired 3 days ago'],
    [NOW - 100, 'Expired today'],
  ])('expiry %j reads %s', (at, text) => {
    expect(expiryText(at, NOW)).toBe(text);
  });

  it.each([
    [null, 'Never'],
    [NOW - 20, 'Just now'],
    [NOW - 12 * 60, '12 minutes ago'],
    [NOW - 60, '1 minute ago'],
    [NOW - 2 * 3600, '2 hours ago'],
    [NOW - 41 * DAY, '41 days ago'],
  ])('last used %j reads %s', (at, text) => {
    expect(ago(at, NOW)).toBe(text);
  });

  it('offers 30, 90, 365 days, the server default and never', () => {
    expect(EXPIRY_CHOICES.map((c) => c.days)).toEqual([30, 90, 365, null, 0]);
  });

  it('builds a curl quickstart from this origin, without hard-coded hosts or models', () => {
    const s = quickstart('curl', 'https://box.example', 'mk_live_SECRET', 'm1');
    expect(s).toContain('https://box.example/v1/chat/completions');
    expect(s).toContain('Bearer mk_live_SECRET');
    expect(s).toContain('"model": "m1"');
    expect(quickstart('python', 'https://box.example', 'k', null)).toContain('model="your-model"');
    expect(quickstart('cli', 'https://box.example', 'k', null)).toContain('manthan login https://box.example');
  });

  it('gives Command Prompt a body with escaped double quotes and no single quotes', () => {
    const s = quickstart('cmd', 'https://box.example', 'mk_live_SECRET', 'm1');
    expect(s).not.toContain("'");
    expect(s).not.toContain('\n');
    expect(s).toContain('-d "{\\"model\\": \\"m1\\"');
    expect(s).toContain('Bearer mk_live_SECRET');
  });

  it('gives PowerShell an Invoke-RestMethod request built from objects', () => {
    const s = quickstart('powershell', 'https://box.example', 'k', 'm1');
    expect(s).toContain('Invoke-RestMethod "https://box.example/v1/chat/completions" -Method Post');
    expect(s).toContain('model = "m1"');
    expect(s).toContain('ConvertTo-Json -Depth 5');
  });

  it('opens PowerShell first on Windows and the shell snippet elsewhere', () => {
    expect(defaultSnippet('Mozilla/5.0 (Windows NT 10.0; Win64; x64)')).toBe('powershell');
    expect(defaultSnippet('Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)')).toBe('curl');
    expect(SNIPPETS.map((x) => x.kind)).toEqual(['curl', 'cmd', 'powershell', 'python', 'cli']);
  });
});
