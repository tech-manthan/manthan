// Pure helpers for the Overview (Instrument) page: the headline, numbers, the setup checklist
// and audit actions in plain words.
import type { AdminModel } from '../../lib/api/types';

const WORDS = ['No', 'One', 'Two', 'Three', 'Four', 'Five', 'Six', 'Seven', 'Eight', 'Nine', 'Ten'];

export function headline(models: AdminModel[]): string {
  if (models.length === 0) return 'No models yet. Add one to get started.';
  const ready = models.filter((m) => m.runtime.state === 'ready').length;
  if (ready === 0) {
    if (models.some((m) => m.runtime.state === 'loading')) return 'A model is loading.';
    if (models.some((m) => m.runtime.state === 'error')) return 'No model is answering right now.';
    return 'No model is loaded yet. Models load on the first request.';
  }
  const n = WORDS[ready] ?? String(ready);
  return ready === 1 ? `${n} model is loaded and answering.` : `${n} models are loaded and answering.`;
}

/** 1,284 · 15.3k · 2.41M · 3B */
export function compact(n: number): string {
  if (n < 10_000) return n.toLocaleString('en-US');
  const units: [number, string][] = [[1e9, 'B'], [1e6, 'M'], [1e3, 'k']];
  for (const [v, u] of units) {
    if (n >= v) {
      const x = n / v;
      const s = x >= 100 ? x.toFixed(0) : x >= 10 ? x.toFixed(1) : x.toFixed(2);
      return `${s.replace(/\.?0+$/, '')}${u}`;
    }
  }
  return String(n);
}

export function failedShare(rows: { requests: number; errors: number }[]): string {
  const req = rows.reduce((a, r) => a + r.requests, 0);
  const err = rows.reduce((a, r) => a + r.errors, 0);
  if (req === 0) return '0%';
  const p = (100 * err) / req;
  return `${p >= 10 ? p.toFixed(0) : p.toFixed(1).replace(/\.0$/, '')}%`;
}

const plural = (n: number, w: string): string => `${n} ${w}${n === 1 ? '' : 's'}`;

export function runningFor(seconds: number): string {
  const d = Math.floor(seconds / 86400);
  const h = Math.floor((seconds % 86400) / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  if (d) return `running for ${plural(d, 'day')}, ${plural(h, 'hour')}`;
  if (h) return `running for ${plural(h, 'hour')}, ${plural(m, 'minute')}`;
  if (m) return `running for ${plural(m, 'minute')}`;
  return 'running for less than a minute';
}

export function modelKind(caps: string[]): string {
  if (caps.includes('chat')) return 'Chat';
  if (caps.includes('embeddings')) return 'Embeddings';
  if (caps.includes('completions')) return 'Completions';
  return caps[0] ?? 'Model';
}

/** The server is reachable from outside: https on a host that is not loopback or `.local`. */
export function isPublicOrigin(protocol: string, hostname: string): boolean {
  if (protocol !== 'https:') return false;
  const h = hostname.toLowerCase();
  return !(h === 'localhost' || h.endsWith('.localhost') || h.endsWith('.local') || /^127\./.test(h) || h === '[::1]' || h === '::1');
}

export interface SetupInput {
  modelLoaded: boolean;
  online: boolean;
  invited: boolean;
  /** Whether email delivery is set up; null = the server does not say (request 122). */
  email: boolean | null;
  themed: boolean;
}

export interface SetupStep {
  id: 'model' | 'online' | 'invite' | 'email' | 'theme';
  text: string;
  done: boolean;
  action: string;
  to: string;
}

export function setupSteps(i: SetupInput): SetupStep[] {
  return [
    { id: 'model', text: 'Load your first model', done: i.modelLoaded, action: 'Add a model', to: '/admin/models' },
    { id: 'online', text: 'Put the server online', done: i.online, action: 'How', to: '/admin/settings' },
    { id: 'invite', text: 'Invite someone', done: i.invited, action: 'Invite', to: '/admin/people/invites' },
    { id: 'email', text: 'Turn on email, so people get their links', done: i.email === true, action: 'Set up', to: '/admin/settings/email' },
    { id: 'theme', text: 'Add your logo and colours', done: i.themed, action: 'Open theme', to: '/admin/settings/appearance' },
  ];
}

const AUDIT: Record<string, string> = {
  'auth.login.success': 'Signed in',
  'auth.login.failure': 'Failed to sign in',
  'auth.logout': 'Signed out',
  'auth.refresh.reuse_detected': 'A stolen session token was used; all sessions were signed out',
  'user.signup': 'Signed up',
  'user.signup_existing': 'Tried to sign up with an address that has an account',
  'user.create': 'Created an account',
  'user.admin_created': 'A new admin was made',
  'user.update': 'Changed an account',
  'user.delete': 'Deleted an account',
  'user.anonymise': 'Erased an account',
  'user.email_verified': 'Verified their email address',
  'user.password_reset': 'Reset their password',
  'user.password_changed': 'Changed their password',
  'user.sessions_revoked': 'Signed out every session',
  'api_key.create': 'Created an API key',
  'api_key.revoke': 'Revoked an API key',
  'invite.create': 'Created an invite',
  'invite.revoke': 'Revoked an invite',
  'invite.redeem': 'Joined with an invite',
  'waitlist.join': 'Joined the waitlist',
  'waitlist.approve': 'Approved someone on the waitlist',
  'waitlist.deny': 'Turned down someone on the waitlist',
  'device.approve': 'Allowed a device to sign in',
  'device.deny': 'Refused a device sign-in',
  'device.token_issued': 'A device signed in',
  'model.create': 'Added a model',
  'model.update': 'Changed a model',
  'model.delete': 'Removed a model',
  'model.load': 'Loaded a model',
  'model.unload': 'Unloaded a model',
  'model.alias.set': 'Set a model alias',
  'model.alias.delete': 'Removed a model alias',
  'plan.create': 'Created a plan',
  'plan.update': 'Changed a plan',
  'plan.delete': 'Deleted a plan',
  'flag.override.set': 'Changed a setting',
  'flag.override.clear': 'Reset a setting',
  'flag.rule.create': 'Added a setting rule',
  'flag.rule.update': 'Changed a setting rule',
  'flag.rule.delete': 'Removed a setting rule',
  'catalog.download.start': 'Started a model download',
  'catalog.download.cancel': 'Cancelled a model download',
  'catalog.ollama.import': 'Imported a model from Ollama',
};

export function auditLabel(action: string, outcome: string): string {
  const base = AUDIT[action] ?? action;
  return outcome === 'failure' && !action.endsWith('.failure') && AUDIT[action] ? `${base} (failed)` : base;
}
