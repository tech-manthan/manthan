import { describe, expect, it } from 'vitest';
import { ApiError } from './api/client';
import { repoPath, validRepo } from './api/endpoints';
import { bytes, disabledFlag, isActive, licenceText, ollamaName, percent, suggestName } from './catalog';

describe('catalog helpers', () => {
  it('suggests valid model names from file names', () => {
    expect(suggestName('Qwen3-0.6B-Q8_0.gguf')).toBe('qwen3-0.6b-q8_0');
    expect(suggestName('sub/Big Model-00001-of-00003.gguf')).toBe('big-model');
    expect(suggestName('---.gguf')).toBe('model');
    expect(suggestName(`${'a'.repeat(80)}.gguf`)).toHaveLength(64);
  });

  it('reads the flag from a feature_disabled error only', () => {
    expect(disabledFlag(new ApiError(403, { code: 'feature_disabled', param: 'models.ollama.import_enabled' }))).toBe('models.ollama.import_enabled');
    expect(disabledFlag(new ApiError(403, { code: 'forbidden' }))).toBeNull();
    expect(disabledFlag(new Error('x'))).toBeNull();
  });

  it('progress, bytes and active states', () => {
    expect(percent({ bytes_done: 50, bytes_total: 200 })).toBe(25);
    expect(percent({ bytes_done: 5, bytes_total: 0 })).toBe(0);
    expect(bytes(1536)).toBe('1.5 KiB');
    expect(bytes(12)).toBe('12 B');
    expect(isActive({ status: 'verifying' })).toBe(true);
    expect(isActive({ status: 'cancelled' })).toBe(false);
  });

  it('names the licence and the Ollama model', () => {
    expect(licenceText(null)).toBe('not stated by the publisher');
    expect(licenceText(' mit ')).toBe('mit');
    expect(ollamaName({ namespace: 'library', ollama_name: 'qwen3' })).toBe('qwen3');
    expect(ollamaName({ namespace: 'me', ollama_name: 'x' })).toBe('me/x');
  });

  it('refuses repo ids that would change the path', () => {
    for (const r of ['a', 'a/b/c', '../x', 'a/..', 'a/.b', '/a', 'a/b c']) {
      expect(validRepo(r), r).toBe(false);
      expect(() => repoPath(r), r).toThrow();
    }
    expect(repoPath('ggml-org/Qwen3-0.6B-GGUF')).toBe('/admin/catalog/repos/ggml-org/Qwen3-0.6B-GGUF/files');
  });
});
