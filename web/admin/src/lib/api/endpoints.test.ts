import { describe, expect, it, vi } from 'vitest';
import { ApiClient } from './client';
import { enc, endpoints, flagPath, validFlagKey } from './endpoints';

describe('path segments', () => {
  it('validFlagKey accepts catalogue keys and model flags', () => {
    for (const k of ['auth.signup.mode', 'features.vision', 'models.main-chat.enabled', 'models.qwen3_4b.max_context']) {
      expect(validFlagKey(k), k).toBe(true);
    }
  });

  it('refuses dot-only and empty segments and other characters', () => {
    for (const k of ['.', '..', '', 'a..b', '.a', 'a.', 'a/b', 'A.b', 'a.%2e', 'a b', '../admin/users', 'a.b/..']) {
      expect(validFlagKey(k), k).toBe(false);
      expect(() => flagPath(k), k).toThrow();
    }
  });

  it('enc refuses dot-only ids', () => {
    expect(() => enc('..')).toThrow();
    expect(() => enc('.')).toThrow();
    expect(() => enc('')).toThrow();
    expect(enc('usr_01/x')).toBe('usr_01%2Fx');
  });

  it('no request is sent for a bad key', async () => {
    const fetchFn = vi.fn();
    const ep = endpoints(new ApiClient(fetchFn, () => '', undefined));
    await expect(async () => ep.flag('..')).rejects.toThrow();
    await expect(async () => ep.revokeKey('..')).rejects.toThrow();
    expect(fetchFn).not.toHaveBeenCalled();
  });
});
