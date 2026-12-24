// Pure helpers for People, Invites and Plans.
import type { Invite, Role } from '../../lib/api/types';
import { when } from '../../lib/format';
import { expiryText } from '../keys/keyText';

export function initials(name: string, email: string): string {
  const n = name.trim();
  if (n) {
    const parts = n.split(/\s+/).filter(Boolean);
    return ((parts[0]?.[0] ?? '') + (parts.length > 1 ? (parts.at(-1)?.[0] ?? '') : '')).toUpperCase();
  }
  return (email.trim()[0] ?? '?').toUpperCase();
}

const EMAIL = /^[^\s@,;<>]+@[^\s@,;<>]+\.[^\s@,;<>]+$/;

/** Addresses separated by commas, semicolons or new lines; duplicates dropped (case-insensitive). */
export function parseEmails(text: string): { emails: string[]; bad: string[] } {
  const seen = new Set<string>();
  const emails: string[] = [];
  const bad: string[] = [];
  for (const raw of text.split(/[\s,;]+/)) {
    const e = raw.trim();
    if (!e) continue;
    if (!EMAIL.test(e)) {
      bad.push(e);
      continue;
    }
    if (seen.has(e.toLowerCase())) continue;
    seen.add(e.toLowerCase());
    emails.push(e);
  }
  return { emails, bad };
}

export function userChanges(before: { role: Role; plan: string }, after: { role: Role; plan: string }): Partial<{ role: Role; plan: string }> {
  const out: Partial<{ role: Role; plan: string }> = {};
  if (after.role !== before.role) out.role = after.role;
  if (after.plan !== before.plan) out.plan = after.plan;
  return out;
}

export function inviteStatusText(i: Pick<Invite, 'status' | 'expires_at' | 'revoked_at'>, now: number): string {
  switch (i.status) {
    case 'revoked': return `Revoked ${when(i.revoked_at)}`;
    case 'used_up': return 'Used up';
    case 'expired': return 'Expired';
    default: return expiryText(i.expires_at, now);
  }
}

export const EXPIRY_OPTIONS = [
  { value: '2d', label: '2 days' },
  { value: '7d', label: '7 days' },
  { value: '30d', label: '30 days' },
];
