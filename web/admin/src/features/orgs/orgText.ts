// Pure helpers for the organisation pages: role names and the role table of
// docs/specs/server-v1.md § Organisations, so buttons a role may not use are not shown.
// The server checks every change again (403 `org_role_required`).
import { ApiError } from '../../lib/api/client';
import type { MembershipSource, OrgRole } from '../../lib/api/types';
import { errorText } from '../../lib/format';

export const ROLES: OrgRole[] = ['owner', 'admin', 'member', 'viewer'];

const RANK: Record<OrgRole, number> = { viewer: 0, member: 1, admin: 2, owner: 3 };

export const ROLE_TEXT: Record<OrgRole, { label: string; hint: string }> = {
  owner: { label: 'Owner', hint: 'Everything, including owners and deleting the organisation' },
  admin: { label: 'Admin', hint: 'Members, teams, settings, SCIM tokens and usage' },
  member: { label: 'Member', hint: 'Uses the organisation’s models and makes keys for it' },
  viewer: { label: 'Viewer', hint: 'Sees the organisation, its members and teams' },
};

export const SOURCE_TEXT: Record<MembershipSource, string> = {
  manual: 'Added by hand',
  invite: 'Invite',
  sso: 'Company sign-in',
  scim: 'SCIM',
};

export function roleLabel(r: OrgRole | null | undefined): string {
  return r ? ROLE_TEXT[r].label : '—';
}

export function atLeast(role: OrgRole | null | undefined, needed: OrgRole): boolean {
  return !!role && RANK[role] >= RANK[needed];
}

/** Rename, budget, second step; members up to admin; teams; SCIM tokens. */
export function canManage(role: OrgRole | null | undefined): boolean {
  return atLeast(role, 'admin');
}

/**
 * May `actor` give `target` to someone who now has `current` (null for someone new)? Admins may
 * not touch owners or make them; nobody gives a role above their own (`may_assign`).
 */
export function mayAssign(actor: OrgRole | null | undefined, current: OrgRole | null, target: OrgRole): boolean {
  if (!actor) return false;
  if (target === 'owner' || current === 'owner') return actor === 'owner';
  return canManage(actor) && RANK[actor] >= RANK[target];
}

/** The roles `actor` may choose for someone who now has `current`. */
export function assignable(actor: OrgRole | null | undefined, current: OrgRole | null): OrgRole[] {
  return ROLES.filter((r) => mayAssign(actor, current, r));
}

/** Organisation and team slugs: 2–40 of a-z, 0-9 and `-`. */
export function validSlug(s: string): boolean {
  return /^[a-z0-9-]{2,40}$/.test(s);
}

/** A slug suggested from a name: `Acme Ltd` → `acme-ltd`. */
export function slugFrom(name: string): string {
  return name
    .toLowerCase()
    .normalize('NFKD')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40);
}

/** Error text for the organisation routes, with the codes people meet most said plainly. */
export function orgErrorText(e: unknown): string {
  if (e instanceof ApiError) {
    switch (e.code) {
      case 'last_owner':
        return 'An organisation needs at least one owner. Make someone else owner first.';
      case 'org_role_required':
        return 'Your role in this organisation does not allow that.';
      case 'feature_disabled':
        return e.param === 'orgs.scim.enabled'
          ? 'SCIM is off on this server. A server admin turns on the flag orgs.scim.enabled.'
          : 'Organisations are off on this server. A server admin turns on the flag orgs.enabled.';
      case 'already_exists':
        return 'That name or slug is already used.';
      default:
        break;
    }
  }
  return errorText(e);
}
