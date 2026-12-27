// Client-side checks that mirror what the gateway refuses, so forms can say what is wrong
// before sending. The server stays the authority: it checks again.

/** Model and alias names (admin_models.rs `valid_name`): 1–64 of a-z 0-9 - _ . */
export function validModelName(name: string): boolean {
  return /^[a-z0-9._-]{1,64}$/.test(name);
}

/** Plan names: lowercase letters, digits, - and _. */
export function validPlanName(name: string): boolean {
  return /^[a-z0-9_-]{1,64}$/.test(name);
}

/**
 * Model file paths (manthan-backends `check_model_path`): relative to the models directory,
 * made of plain names only: no leading `/`, no `.`/`..` segment at the start or `..`
 * anywhere, no backslash, `%` or control characters.
 */
export function validModelPath(path: string): boolean {
  if (!path || path.startsWith('/') || /[\\%\u0000-\u001f\u007f]/.test(path)) return false;
  const parts = path.split('/');
  if (parts[0] === '.' || parts.some((p) => p === '..')) return false;
  return parts.some((p) => p !== '' && p !== '.');
}

/** SHA-256 in hex. */
export function validSha256(s: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(s);
}

/** Flag-syntax durations: `15m`, `1h30m`, `7d`. */
export function validDuration(s: string): boolean {
  return /^(\d+(ms|s|m|h|d))+$/.test(s);
}

/** The capabilities the API accepts. */
export const CAPABILITIES = ['chat', 'completions', 'embeddings', 'tools', 'json_schema', 'vision', 'reasoning', 'rerank', 'transcription'] as const;

export interface ModelForm {
  name: string;
  backend: string;
  capabilities: string[];
  path: string;
  mmproj_path: string;
  sha256: string;
  ctx_size: number | null;
  max_output_tokens: number | null;
  idle_unload: string;
}

/** The first problem with a new-model form as `[field, message]`, or null. */
export function modelFormError(f: ModelForm): [string, string] | null {
  if (!validModelName(f.name)) return ['name', 'Names are 1–64 lowercase letters, digits, "-", "_" or ".".'];
  if (f.backend !== 'llama_server' && f.backend !== 'mock')
    return ['backend', 'Only llama_server and mock models can be added here; remote (openai_compat) models are configured in manthan.toml.'];
  if (f.capabilities.length === 0) return ['capabilities', 'Choose at least one capability.'];
  if (f.capabilities.some((c) => !(CAPABILITIES as readonly string[]).includes(c))) return ['capabilities', 'Unknown capability.'];
  if (f.backend === 'llama_server' && !f.path) return ['path', 'A llama_server model needs a file path.'];
  if (f.path && !validModelPath(f.path)) return ['path', 'Paths must be relative to the models directory and may not leave it.'];
  if (f.mmproj_path && !validModelPath(f.mmproj_path)) return ['mmproj_path', 'Paths must be relative to the models directory and may not leave it.'];
  if (f.sha256 && !validSha256(f.sha256)) return ['sha256', 'SHA-256 is 64 hex characters.'];
  if (!f.ctx_size || f.ctx_size <= 0) return ['ctx_size', 'Context size must be above 0.'];
  if (!f.max_output_tokens || f.max_output_tokens <= 0 || f.max_output_tokens > f.ctx_size)
    return ['max_output_tokens', 'Max output tokens must be above 0 and at most the context size.'];
  if (f.idle_unload && !validDuration(f.idle_unload)) return ['idle_unload', 'Use a duration such as 10m or 1h.'];
  return null;
}
