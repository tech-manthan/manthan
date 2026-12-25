import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor } from '../../test/harness';
import { CHOICES, fieldsFor } from './IdentityProviders';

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
});
