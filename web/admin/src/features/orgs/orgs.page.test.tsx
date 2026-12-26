import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { within } from '@testing-library/react';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { OrgMember, OrgRole, Organization, ScimToken, Team, TeamMember } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const member = makeUser('member');
const admin = makeUser('admin');

const org = (role: OrgRole | null, over: Partial<Organization> = {}): Organization => ({
  id: 'org_1', object: 'organization', slug: 'acme', name: 'Acme Ltd', plan_id: null, require_mfa: false, budget_tokens_per_month: 0,
  budget_alert_percent: 80, role, members_count: 3, created_at: 1, updated_at: 1, ...over,
});
const person = (id: string, role: OrgRole, over: Partial<OrgMember> = {}): OrgMember => ({
  user_id: id, object: 'org_member', email: `${id}@x.test`, display_name: id, role, source: 'manual', joined_at: 1, ...over,
});
const team: Team = { id: 'team_1', object: 'team', org_id: 'org_1', slug: 'data', name: 'Data', description: 'The data team', members_count: 1, external_id: null, created_at: 1 };
const teamMember: TeamMember = { user_id: 'usr_ana', object: 'team_member', email: 'usr_ana@x.test', display_name: 'usr_ana', source: 'manual', added_at: 1 };
const token: ScimToken = { id: 'sct_1', object: 'scim_token', name: 'Entra', prefix: 'mks_abcdefgh', created_at: 1, last_used_at: null };

interface Opts {
  role?: OrgRole;
  flags?: Record<string, unknown>;
  extra?: (c: Call) => [number, unknown] | undefined;
}

/** A server with one organisation in which the caller (usr_self) has `role`. */
function server({ role = 'admin', flags = { 'orgs.enabled': true }, extra }: Opts = {}) {
  const members = [person('usr_self', role, { display_name: 'Me', email: 'me@x.test' }), person('usr_owner', 'owner'), person('usr_ana', 'member')];
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    if (c.path === '/v1/flags') return [200, { object: 'flags', etag: '1', flags }];
    if (c.path === '/v1/orgs' && c.method === 'GET') return list([org(role)]);
    if (c.path === '/admin/orgs' && c.method === 'GET') return list([org(null), org(null, { id: 'org_2', slug: 'other', name: 'Other Co' })]);
    if (c.path === '/v1/orgs/org_1' && c.method === 'GET') return [200, org(role)];
    if (c.path === '/v1/orgs/org_1/members' && c.method === 'GET') return list(members);
    if (c.path === '/v1/orgs/org_1/teams' && c.method === 'GET') return list([team]);
    if (c.path === '/v1/orgs/org_1/teams/team_1/members' && c.method === 'GET') return list([teamMember]);
    if (c.path === '/v1/orgs/org_1/scim-tokens' && c.method === 'GET') return list([token]);
    return undefined;
  };
}

const nav = () => screen.getByRole('navigation', { name: 'Main' });

describe('organisations list', () => {
  it('shows Organisations in the navigation only while orgs.enabled is on', async () => {
    await renderApp('/keys', { user: member, handler: server() });
    await waitFor(() => expect(within(nav()).queryByRole('link', { name: 'Organisations' })).toBeTruthy());
  });

  it('leaves Organisations out of the navigation while orgs.enabled is off', async () => {
    await renderApp('/keys', { user: member, handler: server({ flags: { 'orgs.enabled': false } }) });
    await screen.findByRole('heading', { name: 'Keys' });
    await new Promise((r) => setTimeout(r, 20));
    expect(within(nav()).queryByRole('link', { name: 'Organisations' })).toBeNull();
  });

  it('says organisations are off instead of calling the org routes', async () => {
    const { calls } = await renderApp('/orgs', { user: member, handler: server({ flags: { 'orgs.enabled': false } }) });
    expect(await screen.findByRole('heading', { name: 'Organisations are off' })).toBeTruthy();
    expect(calls.some((c) => c.path.startsWith('/v1/orgs'))).toBe(false);
  });

  it('lists your organisations; a member without orgs.self_create cannot make one', async () => {
    await renderApp('/orgs', { user: member, handler: server({ role: 'viewer' }) });
    const row = await screen.findByRole('link', { name: 'Acme Ltd' });
    expect(row.closest('tr')?.textContent).toContain('Viewer');
    expect(screen.queryByRole('button', { name: 'New organisation' })).toBeNull();
    expect(screen.queryByText('Every organisation on this server')).toBeNull();
    expectAccessible();
  });

  it('makes an organisation for yourself with orgs.self_create, with the short name suggested', async () => {
    const { calls } = await renderApp('/orgs', {
      user: member,
      handler: server({ flags: { 'orgs.enabled': true, 'orgs.self_create': true }, extra: (c) => (c.method === 'POST' ? [201, org('owner')] : undefined) }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'New organisation' }));
    expect(screen.queryByLabelText(/Owner’s email/)).toBeNull();
    await userEvent.type(screen.getByLabelText(/^Name/), 'Data Lab');
    expect((screen.getByLabelText(/^Short name/) as HTMLInputElement).value).toBe('data-lab');
    await userEvent.click(screen.getByRole('button', { name: 'Create organisation' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')).toMatchObject({ path: '/v1/orgs', body: { name: 'Data Lab', slug: 'data-lab' } }));
  });

  it('lets a server admin make one for someone else and see every organisation', async () => {
    const { calls } = await renderApp('/orgs', { user: admin, handler: server({ extra: (c) => (c.method === 'POST' ? [201, org(null)] : undefined) }) });
    expect(await screen.findByText('Every organisation on this server')).toBeTruthy();
    // Not a member of Other Co: listed without a link.
    expect(await screen.findByText('Other Co')).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Other Co' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'New organisation' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'Beta');
    await userEvent.type(screen.getByLabelText(/Owner’s email/), 'lead@beta.test');
    await userEvent.click(screen.getByRole('button', { name: 'Create organisation' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')).toMatchObject({ path: '/admin/orgs', body: { name: 'Beta', slug: 'beta', owner_email: 'lead@beta.test' } }));
  });

  it('refuses a bad short name and shows a taken one at the field', async () => {
    const { calls } = await renderApp('/orgs', {
      user: admin,
      handler: server({ extra: (c) => (c.method === 'POST' ? apiError(409, 'already_exists', 'Taken.', 'slug') : undefined) }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'New organisation' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'X');
    await userEvent.clear(screen.getByLabelText(/^Short name/));
    await userEvent.type(screen.getByLabelText(/^Short name/), 'Bad Slug');
    await userEvent.click(screen.getByRole('button', { name: 'Create organisation' }));
    expect(await screen.findByText(/2 to 40 lowercase/)).toBeTruthy();
    expect(calls.some((c) => c.method === 'POST')).toBe(false);
    await userEvent.clear(screen.getByLabelText(/^Short name/));
    await userEvent.type(screen.getByLabelText(/^Short name/), 'acme');
    await userEvent.click(screen.getByRole('button', { name: 'Create organisation' }));
    expect(await screen.findByText('That name or slug is already used.')).toBeTruthy();
  });
});

describe('members', () => {
  it('lets an admin add someone with a role up to admin', async () => {
    const { calls } = await renderApp('/orgs/org_1', { user: member, handler: server({ extra: (c) => (c.method === 'POST' ? [201, person('usr_new', 'viewer')] : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Add member' }));
    const roles = [...(screen.getByLabelText('Role') as HTMLSelectElement).options].map((o) => o.value);
    expect(roles).toEqual(['admin', 'member', 'viewer']);
    await userEvent.type(screen.getByLabelText('Email'), 'sam@x.test');
    await userEvent.selectOptions(screen.getByLabelText('Role'), 'viewer');
    await userEvent.click(screen.getByRole('button', { name: 'Add to organisation' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')).toMatchObject({ path: '/v1/orgs/org_1/members', body: { email: 'sam@x.test', role: 'viewer' } }));
    expectAccessible();
  });

  it('shows the server’s reason when the account does not exist', async () => {
    await renderApp('/orgs/org_1', { user: member, handler: server({ extra: (c) => (c.method === 'POST' ? apiError(404, 'not_found', 'No account has that email.', 'email') : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Add member' }));
    await userEvent.type(screen.getByLabelText('Email'), 'nobody@x.test');
    await userEvent.click(screen.getByRole('button', { name: 'Add to organisation' }));
    expect((await screen.findByRole('alert')).textContent).toContain('No account has that email.');
  });

  it('changes a role with PATCH; an admin cannot change or remove an owner', async () => {
    const { calls } = await renderApp('/orgs/org_1', { user: member, handler: server({ extra: (c) => (c.method === 'PATCH' ? [200, person('usr_ana', 'admin')] : undefined) }) });
    await userEvent.selectOptions(await screen.findByLabelText('Role of usr_ana'), 'admin');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toMatchObject({ path: '/v1/orgs/org_1/members/usr_ana', body: { role: 'admin' } }));
    expect(await screen.findByText('usr_ana is now admin.')).toBeTruthy();
    expect(screen.queryByLabelText('Role of usr_owner')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Remove usr_owner' })).toBeNull();
    expect(screen.queryByLabelText('Role of Me')).toBeNull();
  });

  it('removes a member after confirming, and explains the last-owner refusal', async () => {
    const { calls } = await renderApp('/orgs/org_1', {
      user: member,
      handler: server({ role: 'owner', extra: (c) => (c.method === 'DELETE' ? (c.path.endsWith('usr_owner') ? apiError(409, 'last_owner', 'Last owner.') : [204, null]) : undefined) }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Remove usr_ana' }));
    await userEvent.click(screen.getByRole('button', { name: 'Remove member' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1/members/usr_ana')).toBe(true));
    await userEvent.click(screen.getByRole('button', { name: 'Remove usr_owner' }));
    await userEvent.click(screen.getByRole('button', { name: 'Remove member' }));
    expect((await screen.findByRole('alert')).textContent).toContain('Make someone else owner first');
  });

  it('shows a viewer the members but no way to change them, and only their own Leave', async () => {
    await renderApp('/orgs/org_1', { user: member, handler: server({ role: 'viewer' }) });
    expect(await screen.findByText('usr_ana')).toBeTruthy();
    expect(screen.getByText(/You can see this organisation but not change it/)).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Add member' })).toBeNull();
    expect(screen.queryAllByRole('combobox')).toHaveLength(0);
    expect(screen.queryByRole('button', { name: /^Remove/ })).toBeNull();
    expect(screen.getByRole('button', { name: 'Leave Acme Ltd' })).toBeTruthy();
    const tabs = screen.getByRole('navigation', { name: 'Organisation Acme Ltd' });
    expect(within(tabs).queryByRole('link', { name: 'SCIM tokens' })).toBeNull();
    expect(within(tabs).queryByRole('link', { name: 'Settings' })).toBeNull();
    expectAccessible();
  });

  it('leaves the organisation and goes back to the list', async () => {
    const { calls, history } = await renderApp('/orgs/org_1', { user: member, handler: server({ role: 'member', extra: (c) => (c.method === 'DELETE' ? [204, null] : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Leave Acme Ltd' }));
    await userEvent.click(screen.getByRole('button', { name: 'Leave organisation' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1/members/usr_self')).toBe(true));
    await waitFor(() => expect(history.location.pathname).toBe('/ui/orgs'));
  });

  it('shows not found for an organisation you are not in', async () => {
    await renderApp('/orgs/org_9', { user: member, handler: server({ extra: (c) => (c.path === '/v1/orgs/org_9' ? apiError(404, 'not_found', 'Not found.') : undefined) }) });
    expect((await screen.findByRole('alert')).textContent).toContain('Not found.');
    expect(screen.getByRole('link', { name: 'Back to your organisations' })).toBeTruthy();
  });
});

describe('teams', () => {
  it('creates a team and adds a member of the organisation to it', async () => {
    const { calls } = await renderApp('/orgs/org_1/teams', {
      user: member,
      handler: server({
        extra: (c) =>
          c.method === 'POST' && c.path === '/v1/orgs/org_1/teams' ? [201, team] : c.method === 'POST' ? [204, null] : c.method === 'DELETE' ? [204, null] : undefined,
      }),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'New team' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'Research Ops');
    await userEvent.type(screen.getByLabelText(/^Description/), 'Lab work');
    await userEvent.click(screen.getByRole('button', { name: 'Create team' }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')).toMatchObject({ path: '/v1/orgs/org_1/teams', body: { name: 'Research Ops', slug: 'research-ops', description: 'Lab work' } }),
    );
    await userEvent.click(screen.getByRole('button', { name: 'Members of the team Data' }));
    expect(await screen.findByRole('button', { name: 'Take usr_ana off the team' })).toBeTruthy();
    // usr_ana is already in the team: only the others can be added.
    await waitFor(() => expect((screen.getByLabelText('Add a member of the organisation') as HTMLSelectElement).options.length).toBe(3));
    await userEvent.selectOptions(screen.getByLabelText('Add a member of the organisation'), 'usr_owner');
    await userEvent.click(screen.getByRole('button', { name: 'Add to team' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/orgs/org_1/teams/team_1/members' && c.method === 'POST')?.body).toEqual({ user_id: 'usr_owner' }));
    await userEvent.click(screen.getByRole('button', { name: 'Take usr_ana off the team' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1/teams/team_1/members/usr_ana')).toBe(true));
  });

  it('shows a member the teams and their people, without changes', async () => {
    await renderApp('/orgs/org_1/teams', { user: member, handler: server({ role: 'member' }) });
    expect(await screen.findByText('The data team')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'New team' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Delete the team Data' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Members of the team Data' }));
    expect(await screen.findByText('usr_ana@x.test')).toBeTruthy();
    expect(screen.queryByLabelText('Add a member of the organisation')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Take usr_ana off the team' })).toBeNull();
  });

  it('deletes a team after confirming', async () => {
    const { calls } = await renderApp('/orgs/org_1/teams', { user: member, handler: server({ extra: (c) => (c.method === 'DELETE' ? [204, null] : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Delete the team Data' }));
    await userEvent.click(screen.getByRole('button', { name: 'Delete team' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1/teams/team_1')).toBe(true));
  });
});

describe('SCIM tokens', () => {
  it('creates a token, shows it once, and keeps Done off until it is saved', async () => {
    const { calls } = await renderApp('/orgs/org_1/scim', {
      user: member,
      handler: server({ extra: (c) => (c.method === 'POST' ? [201, { token: 'mks_secretvalue123', scim_token: { ...token, id: 'sct_2', name: 'Okta' } }] : undefined) }),
    });
    expect(await screen.findByText('mks_abcdefgh…')).toBeTruthy();
    expect(screen.getByText(/\/scim\/v2$/)).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'New token' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'Okta');
    await userEvent.click(screen.getByRole('button', { name: 'Create token' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')).toMatchObject({ path: '/v1/orgs/org_1/scim-tokens', body: { name: 'Okta' } }));
    expect((await screen.findByTestId('new-scim-token')).textContent).toBe('mks_secretvalue123');
    const done = screen.getByRole('button', { name: 'Done' }) as HTMLButtonElement;
    expect(done.disabled).toBe(true);
    expect(screen.queryByRole('button', { name: 'Close' })).toBeNull();
    await userEvent.click(screen.getByRole('checkbox'));
    expect(done.disabled).toBe(false);
    await userEvent.click(done);
    expect(screen.queryByTestId('new-scim-token')).toBeNull();
  });

  it('revokes a token after confirming', async () => {
    const { calls } = await renderApp('/orgs/org_1/scim', { user: member, handler: server({ extra: (c) => (c.method === 'DELETE' ? [204, null] : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke the SCIM token Entra' }));
    await userEvent.click(screen.getByRole('button', { name: 'Revoke token' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1/scim-tokens/sct_1')).toBe(true));
  });

  it('says when SCIM is off on the server', async () => {
    await renderApp('/orgs/org_1/scim', {
      user: member,
      handler: server({ extra: (c) => (c.path.endsWith('/scim-tokens') ? apiError(403, 'feature_disabled', 'Off.', 'orgs.scim.enabled') : undefined) }),
    });
    expect(await screen.findByText(/SCIM is off on this server/)).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'New token' })).toBeNull();
  });

  it('does not ask for the tokens of a viewer who opens the address', async () => {
    const { calls } = await renderApp('/orgs/org_1/scim', { user: member, handler: server({ role: 'viewer' }) });
    expect(await screen.findByText(/Only owners and admins of the organisation see its SCIM tokens/)).toBeTruthy();
    expect(calls.some((c) => c.path.endsWith('/scim-tokens'))).toBe(false);
  });
});

describe('organisation settings', () => {
  it('sends only what changed', async () => {
    const { calls } = await renderApp('/orgs/org_1/settings', { user: member, handler: server({ extra: (c) => (c.method === 'PATCH' ? [200, org('admin', { budget_tokens_per_month: 5000 })] : undefined) }) });
    const budget = await screen.findByLabelText(/^Monthly token budget/);
    await userEvent.clear(budget);
    await userEvent.type(budget, '5000');
    await userEvent.click(screen.getByRole('checkbox'));
    await userEvent.click(screen.getByRole('button', { name: 'Save settings' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toMatchObject({ path: '/v1/orgs/org_1', body: { budget_tokens_per_month: 5000, require_mfa: true } }));
    expect(calls.find((c) => c.method === 'PATCH')?.body).not.toHaveProperty('name');
    expect(screen.queryByRole('button', { name: 'Delete organisation' })).toBeNull();
  });

  it('lets an owner delete it after typing its short name', async () => {
    const { calls, history } = await renderApp('/orgs/org_1/settings', { user: member, handler: server({ role: 'owner', extra: (c) => (c.method === 'DELETE' ? [204, null] : undefined) }) });
    await userEvent.click(await screen.findByRole('button', { name: 'Delete organisation' }));
    const dlg = screen.getByRole('form', { name: 'Delete organisation' });
    const confirm = within(dlg).getByRole('button', { name: 'Delete organisation' }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    await userEvent.type(screen.getByLabelText('Type acme to confirm'), 'acme');
    await userEvent.click(confirm);
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/orgs/org_1')).toBe(true));
    await waitFor(() => expect(history.location.pathname).toBe('/ui/orgs'));
  });
});
