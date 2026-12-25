// Display helpers for API keys: scope names, state, relative times and quickstart snippets.
import type { ApiKey, ApiKeyScope } from '../../lib/api/types';

export const SCOPES: { scope: ApiKeyScope; title: string; detail: string }[] = [
  { scope: 'inference', title: 'Use models', detail: 'Chat, completions and embeddings, and the list of models' },
  { scope: 'me:read', title: 'Read your account', detail: 'Your plan and today’s usage' },
  { scope: 'flags:read', title: 'Read settings', detail: 'The settings apps may see, such as which features are on' },
];

export function scopeLabel(s: string): string {
  switch (s) {
    case 'inference': return 'Models';
    case 'me:read': return 'Your account';
    case 'flags:read': return 'Settings (read)';
    default: return s;
  }
}

export type KeyState = 'active' | 'expired' | 'revoked';

export function keyState(k: ApiKey, now: number): KeyState {
  if (k.revoked_at) return 'revoked';
  if (k.expires_at !== null && k.expires_at <= now) return 'expired';
  return 'active';
}

const DAY = 86_400;
const plural = (n: number, w: string): string => `${n} ${w}${n === 1 ? '' : 's'}`;

export function expiryText(at: number | null, now: number): string {
  if (at === null) return 'Never';
  const d = Math.floor(Math.abs(at - now) / DAY);
  if (at > now) return d === 0 ? 'Today' : `In ${plural(d, 'day')}`;
  return d === 0 ? 'Expired today' : `Expired ${plural(d, 'day')} ago`;
}

export function ago(at: number | null, now: number): string {
  if (at === null) return 'Never';
  const s = Math.max(0, now - at);
  if (s < 60) return 'Just now';
  if (s < 3600) return `${plural(Math.floor(s / 60), 'minute')} ago`;
  if (s < DAY) return `${plural(Math.floor(s / 3600), 'hour')} ago`;
  return `${plural(Math.floor(s / DAY), 'day')} ago`;
}

/** `days: null` = the server's default (`auth.api_keys.default_expiry`), `0` = never. */
export const EXPIRY_CHOICES: { days: number | null; label: string }[] = [
  { days: 30, label: 'In 30 days' },
  { days: 90, label: 'In 90 days' },
  { days: 365, label: 'In a year' },
  { days: null, label: 'The server’s default' },
  { days: 0, label: 'Never (if the server allows it)' },
];

export type Snippet = 'curl' | 'cmd' | 'powershell' | 'python' | 'cli';

/** Quickstart tabs in display order, with the label each tab shows. */
export const SNIPPETS: readonly { kind: Snippet; label: string }[] = [
  { kind: 'curl', label: 'macOS / Linux' },
  { kind: 'cmd', label: 'Windows CMD' },
  { kind: 'powershell', label: 'PowerShell' },
  { kind: 'python', label: 'Python' },
  { kind: 'cli', label: 'manthan CLI' },
];

/** The tab to open first: Windows gets PowerShell, everyone else the shell one. */
export function defaultSnippet(userAgent: string): Snippet {
  return /Windows/i.test(userAgent) ? 'powershell' : 'curl';
}

/** A first request with the new key, against this page's own origin. */
export function quickstart(kind: Snippet, origin: string, key: string, model: string | null): string {
  const m = model ?? 'your-model';
  if (kind === 'python')
    return `from openai import OpenAI

client = OpenAI(base_url="${origin}/v1", api_key="${key}")
reply = client.chat.completions.create(
    model="${m}",
    messages=[{"role": "user", "content": "Hi"}],
)
print(reply.choices[0].message.content)`;
  if (kind === 'cli')
    return `# The coding agent signs in with a device code instead of a key:
manthan login ${origin}`;
  if (kind === 'cmd')
    // Command Prompt has no single quotes, so the body is double-quoted with \" inside.
    return `curl "${origin}/v1/chat/completions" -H "Authorization: Bearer ${key}" -H "Content-Type: application/json" -d "{\\"model\\": \\"${m}\\", \\"messages\\": [{\\"role\\": \\"user\\", \\"content\\": \\"Hi\\"}]}"`;
  if (kind === 'powershell')
    return `$headers = @{ Authorization = "Bearer ${key}" }
$body = @{ model = "${m}"; messages = @(@{ role = "user"; content = "Hi" }) } | ConvertTo-Json -Depth 5
$reply = Invoke-RestMethod "${origin}/v1/chat/completions" -Method Post -Headers $headers -ContentType "application/json" -Body $body
$reply.choices[0].message.content`;
  return `curl ${origin}/v1/chat/completions \\
  -H "Authorization: Bearer ${key}" \\
  -H "Content-Type: application/json" \\
  -d '{"model": "${m}", "messages": [{"role": "user", "content": "Hi"}]}'`;
}
