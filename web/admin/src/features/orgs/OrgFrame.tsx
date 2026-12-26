// The frame of one organisation's pages: its name, your role, and tabs for members, teams,
// SCIM tokens and settings. The tabs a role cannot use are not shown.
import type { ReactNode } from 'react';
import { Link, useParams } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { Organization } from '../../lib/api/types';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { PageHead, RouteTabs, type TabLink } from '../../app/shell/PageHead';
import { PageLoading } from '../../app/shell/states';
import { Notice } from '../../components/ui/notice';
import { DOCS } from '../../lib/docsLinks';
import { canManage, orgErrorText, roleLabel } from './orgText';

/** The client-visible flags `orgs.enabled` and `orgs.self_create` (undefined while loading). */
export function useOrgFlags(): { enabled: boolean | undefined; selfCreate: boolean } {
  const { user } = useSession();
  const q = useQuery({ queryKey: qk.clientFlags, queryFn: () => ep.clientFlags(), enabled: !!user, staleTime: 5 * 60_000, retry: false });
  const flags = q.data?.flags;
  if (q.isError) return { enabled: true, selfCreate: false };
  return { enabled: flags ? flags['orgs.enabled'] === true : undefined, selfCreate: flags?.['orgs.self_create'] === true };
}

/** The organisation in the address (`/orgs/$orgId…`). */
export function useOrgId(): string {
  const p = useParams({ strict: false }) as { orgId?: string };
  return p.orgId ?? '';
}

export function useOrg(id: string, on = true) {
  return useQuery({ queryKey: qk.org(id), queryFn: () => ep.org(id), enabled: on && id !== '', retry: false });
}

/** Shown in place of the organisation pages while `orgs.enabled` is off. */
export function OrgsOff() {
  const { user } = useSession();
  return (
    <section className="state" aria-labelledby="orgs-off-h">
      <h1 id="orgs-off-h">Organisations are off</h1>
      <p>
        {user?.role === 'admin'
          ? 'Turn on the flag orgs.enabled in Settings → Feature flags to group people into organisations and teams.'
          : 'This server does not use organisations. Ask your admin if you need one.'}
      </p>
      {user?.role === 'admin' ? (
        <Link to="/admin/settings/flags/$key" params={{ key: 'orgs.enabled' }} className="btn primary">
          Open the flag
        </Link>
      ) : null}
    </section>
  );
}

export function orgTabs(org: Organization): TabLink[] {
  const at = `/orgs/${encodeURIComponent(org.id)}`;
  const tabs: TabLink[] = [
    { to: at, label: 'Members' },
    { to: `${at}/teams`, label: 'Teams' },
  ];
  if (canManage(org.role)) tabs.push({ to: `${at}/scim`, label: 'SCIM tokens' }, { to: `${at}/settings`, label: 'Settings' });
  return tabs;
}

/** Loads the organisation and frames `children(org)`; 404 and errors are shown here. */
export function OrgFrame({ actions, children }: { actions?: (org: Organization) => ReactNode; children: (org: Organization) => ReactNode }) {
  const id = useOrgId();
  const { enabled } = useOrgFlags();
  const q = useOrg(id, enabled === true);
  if (enabled === false) return <OrgsOff />;
  if (q.isPending) return <PageLoading label="Loading the organisation" />;
  if (q.isError || !q.data) {
    return (
      <>
        <PageHead title="Organisation" docs={DOCS.orgs} />
        <Notice kind="error">{orgErrorText(q.error)}</Notice>
        <p>
          <Link to="/orgs" className="link">
            Back to your organisations
          </Link>
        </p>
      </>
    );
  }
  const org = q.data;
  return (
    <>
      <PageHead
        title={org.name}
        docs={DOCS.orgs}
        sub={
          <>
            <span className="mono">{org.slug}</span> · Your role: {roleLabel(org.role)}
            {canManage(org.role) ? null : '. You can see this organisation but not change it.'}
          </>
        }
        actions={actions?.(org)}
      />
      <RouteTabs label={`Organisation ${org.name}`} tabs={orgTabs(org)} />
      {children(org)}
    </>
  );
}
