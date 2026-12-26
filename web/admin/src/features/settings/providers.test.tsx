import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor } from '../../test/harness';
import { CHOICES, LINK_BY_EMAIL, fieldsFor, trustsEmail } from './IdentityProviders';

afterEach(() => vi.unstubAllGlobals());

const row = (over: Record<string, unknown> = {}) => ({
  id: '01900000-0000-7000-8000-0000000000b1',
  object: 'identity_provider',
  slug: 'corp',
  kind: 'oidc',
  preset: 'keycloak',
  display_name: 'Corp',
  enabled: true,
  source: 'config',
  settings: { issuer: 'x', client_id: 'manthan' },
  has_secret: true,
  jit_provisioning: false,
  created_at: 1,
  updated_at: 1,
  ...over,
});

describe('identity providers', () => {
  it('adds a GitHub provider with its secret and shows the redirect URL', async () => {
    const { calls } = await renderApp('/admin/settings/sign-in', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/identity-providers' && c.method === 'GET') return list([row()]);
        if (c.path === '/admin/identity-providers' && c.method === 'POST') return [201, row({ slug: 'github', source: 'admin' })];
        return undefined;
      },
    });
    expect(await screen.findByText('Config file')).toBeTruthy();
    await userEvent.selectOptions(screen.getByLabelText('Provider to add'), 'github');
    await userEvent.click(screen.getByRole('button', { name: 'Add provider' }));
    expect(await screen.findByText(`${window.location.origin}/auth/callback/github`)).toBeTruthy();
    await userEvent.type(screen.getByLabelText('Client ID'), 'abc');
    await userEvent.type(screen.getByLabelText('Client secret'), 's3cret');
    const buttons = screen.getAllByRole('button', { name: 'Add provider' });
    await userEvent.click(buttons[buttons.length - 1] as HTMLElement);
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST' && c.path === '/admin/identity-providers')?.body).toMatchObject({
        slug: 'github',
        kind: 'oauth',
        preset: 'github',
        settings: { client_id: 'abc' },
        secret: 's3cret',
      }),
    );
  });

  it('turns a config provider off with a PATCH of enabled only', async () => {
    const { calls } = await renderApp('/admin/settings/sign-in', {
      user: makeUser('admin'),
      handler: (c) => (c.path === '/admin/identity-providers' ? list([row()]) : c.method === 'PATCH' ? [200, row({ enabled: false })] : undefined),
    });
    await userEvent.click(await screen.findByRole('switch', { name: 'Corp on' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ enabled: false }));
  });

  it('asks each preset for what it needs', () => {
    const by = (id: string) => fieldsFor(CHOICES.find((c) => c.id === id)!).map((f) => f.key);
    expect(by('apple')).toEqual(['client_id', 'team_id', 'key_id']);
    expect(by('entra')).toContain('tenant');
    expect(by('oidc')[0]).toBe('issuer');
    expect(by('ldap')).toContain('search_base');
  });

  it('counts trust_email as on by default for directories only', () => {
    expect(trustsEmail('ldap', {})).toBe(true);
    expect(trustsEmail('ldap', { trust_email: false })).toBe(false);
    expect(trustsEmail('oidc', {})).toBe(false);
    expect(trustsEmail('oidc', { trust_email: true })).toBe(true);
    expect(trustsEmail('oauth', { trust_email: true })).toBe(false);
  });

  const linking = (on: boolean) => ({
    key: LINK_BY_EMAIL, type: 'bool', default: false, value: on, source: 'override', override: null, scopes: ['global'],
    client_visible: false, restart_required: false, pending_restart: false, description: '',
  });

  it('warns when a provider trusts email while linking by verified email is on', async () => {
    const trusting = row({ display_name: 'Corp SSO', settings: { issuer: 'x', client_id: 'manthan', trust_email: true } });
    await renderApp('/admin/settings/sign-in', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/identity-providers') return list([trusting, row({ id: '01900000-0000-7000-8000-0000000000b2', slug: 'safe', display_name: 'Safe' })]);
        if (c.path === `/admin/flags/${LINK_BY_EMAIL}`) return [200, linking(true)];
        return undefined;
      },
    });
    const warning = await screen.findByText(/Account takeover risk: Corp SSO has trust_email on/);
    expect(warning.textContent).not.toContain('Safe');
    // The editor says it too.
    await userEvent.click(screen.getByRole('button', { name: 'View Corp SSO' }));
    expect(await screen.findByText(/this provider’s addresses count as verified without the provider checking them/)).toBeTruthy();
  });

  it('warns in the editor as soon as trust_email is typed, and not while linking is off', async () => {
    await renderApp('/admin/settings/sign-in', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/identity-providers') return list([]);
        if (c.path === `/admin/flags/${LINK_BY_EMAIL}`) return [200, linking(true)];
        return undefined;
      },
    });
    await userEvent.selectOptions(await screen.findByLabelText('Provider to add'), 'keycloak');
    await userEvent.click(screen.getByRole('button', { name: 'Add provider' }));
    const box = await screen.findByLabelText('Extra settings (JSON)');
    expect(screen.queryByText(/count as verified without the provider checking/)).toBeNull();
    await userEvent.type(box, '{{"trust_email": true}');
    expect(await screen.findByText(/count as verified without the provider checking/)).toBeTruthy();
  });

  it('shows no warning while linking by verified email is off', async () => {
    await renderApp('/admin/settings/sign-in', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/identity-providers') return list([row({ kind: 'ldap', preset: null, settings: {} })]);
        if (c.path === `/admin/flags/${LINK_BY_EMAIL}`) return [200, linking(false)];
        return undefined;
      },
    });
    expect(await screen.findByText('Config file')).toBeTruthy();
    expect(screen.queryByText(/Account takeover risk/)).toBeNull();
  });
});
