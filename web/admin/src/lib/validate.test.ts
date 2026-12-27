import { describe, expect, it } from 'vitest';
import { CAPABILITIES, modelFormError, validModelName, validModelPath, validPlanName, type ModelForm } from './validate';

const ok: ModelForm = {
  name: 'qwen3-4b', backend: 'llama_server', capabilities: ['chat'], path: 'qwen/qwen3-4b-q4_k_m.gguf',
  mmproj_path: '', sha256: '', ctx_size: 8192, max_output_tokens: 2048, idle_unload: '10m',
};

describe('model form', () => {
  it('accepts a valid model', () => expect(modelFormError(ok)).toBeNull());

  it('refuses what the API refuses', () => {
    expect(modelFormError({ ...ok, backend: 'openai_compat' })?.[0]).toBe('backend');
    expect(modelFormError({ ...ok, name: 'Main Chat' })?.[0]).toBe('name');
    expect(modelFormError({ ...ok, capabilities: [] })?.[0]).toBe('capabilities');
    expect(modelFormError({ ...ok, capabilities: ['chat', 'audio'] })?.[0]).toBe('capabilities');
    expect(modelFormError({ ...ok, path: '' })?.[0]).toBe('path');
    expect(modelFormError({ ...ok, backend: 'mock', path: '' })).toBeNull();
    expect(modelFormError({ ...ok, sha256: 'abc' })?.[0]).toBe('sha256');
    expect(modelFormError({ ...ok, max_output_tokens: 9000 })?.[0]).toBe('max_output_tokens');
    expect(modelFormError({ ...ok, ctx_size: 0 })?.[0]).toBe('ctx_size');
    expect(modelFormError({ ...ok, idle_unload: 'soon' })?.[0]).toBe('idle_unload');
  });

  it('paths stay inside the models directory', () => {
    for (const p of ['/etc/passwd', '../x.gguf', 'a/../../x', './x.gguf', 'a\\b', 'a%2e%2e', 'a\u0000b', '']) expect(validModelPath(p), p).toBe(false);
    for (const p of ['x.gguf', 'dir/x.gguf', 'a/./b.gguf']) expect(validModelPath(p), p).toBe(true);
  });

  it('names', () => {
    expect(validModelName('manthan-fast')).toBe(true);
    expect(validModelName('a'.repeat(65))).toBe(false);
    expect(validPlanName('pro_2')).toBe(true);
    expect(validPlanName('Pro')).toBe(false);
  });
});

describe('capabilities', () => {
  it('offers every capability the server accepts, rerank and transcription too', () => {
    expect([...CAPABILITIES].sort()).toEqual(
      ['chat', 'completions', 'embeddings', 'json_schema', 'reasoning', 'rerank', 'tools', 'transcription', 'vision'],
    );
  });
});
