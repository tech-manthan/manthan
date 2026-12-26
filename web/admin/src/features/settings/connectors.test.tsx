import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, waitFor } from '../../test/harness';
import { splitList } from './Connectors';

afterEach(() => vi.unstubAllGlobals());

const row = (over: Record<string, unknown> = {}) => ({
  id: 'con_01900000000070008000000000c1',
  object: 'connector',
  name: 'docs',
  title: 'Company docs',
  url: 'https://mcp.example.test/mcp',
  enabled: true,
  auth: 'bearer',
  has_secret: true,
  oauth: null,
  allowed_plans: [],
  allowed_roles: [],
  read_only_tools: [],
  log_arguments: false,
  tools: [
    { name: 'search', description: 'Search', input_schema: {}, read_only_hint: true },
    { name: 'delete_page', description: 'Delete', input_schema: {}, destructive_hint: true },
  ],
  tools_checked_at: 10,
  created_at: 1,
  updated_at: 1,
  ...over,
});

describe('connectors', () => {
  it('adds a connector with its token, plans and roles', async () => {
    const { calls } = await renderApp('/admin/settings/connectors', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/connectors' && c.method === 'GET') return list([]);
        if (c.path === '/admin/connectors' && c.method === 'POST') return [201, row()];
        return undefined;
      },
    });
    expect(await screen.findByText('No connectors yet.')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Add connector' }));
    await userEvent.type(screen.getByLabelText('Name'), 'docs');
    await userEvent.type(screen.getByLabelText('Server URL'), 'https://mcp.example.test/mcp');
    await userEvent.selectOptions(screen.getByLabelText('Sign-in'), 'bearer');
    await userEvent.type(screen.getByLabelText('Token'), 't0ken');
    await userEvent.type(screen.getByLabelText('Plans'), 'pro, team');
    await userEvent.click(screen.getByRole('checkbox', { name: 'Members' }));
    const buttons = screen.getAllByRole('button', { name: 'Add connector' });
    await userEvent.click(buttons[buttons.length - 1] as HTMLElement);
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST' && c.path === '/admin/connectors')?.body).toMatchObject({
        name: 'docs',
        url: 'https://mcp.example.test/mcp',
        auth: 'bearer',
        secret: 't0ken',
        allowed_plans: ['pro', 'team'],
        allowed_roles: ['member'],
        enabled: true,
      }),
    );
  });

  it('tests a connector and reports its tools', async () => {
    const { calls } = await renderApp('/admin/settings/connectors', {
      user: makeUser('admin'),
      handler: (c) => {
        if (c.path === '/admin/connectors') return list([row()]);
        if (c.path.endsWith('/test')) return [200, { object: 'connector.test', ok: true, server_name: 'docs-server', connector: row() }];
        return undefined;
      },
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Test Company docs' }));
    expect(await screen.findByText('Company docs: connected to docs-server, 2 tools.')).toBeTruthy();
    expect(calls.some((c) => c.method === 'POST' && c.path === `/admin/connectors/${row().id}/test`)).toBe(true);
  });

  it('marks a tool read-only and turns a connector off', async () => {
    const { calls } = await renderApp('/admin/settings/connectors', {
      user: makeUser('admin'),
      handler: (c) => (c.path === '/admin/connectors' ? list([row()]) : c.method === 'PATCH' ? [200, row()] : undefined),
    });
    await userEvent.click(await screen.findByRole('switch', { name: 'Company docs on' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ enabled: false }));
    await userEvent.click(screen.getByRole('button', { name: 'Edit Company docs' }));
    expect(screen.getByText('(server says destructive)')).toBeTruthy();
    await userEvent.click(screen.getByRole('checkbox', { name: /search/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => {
      const patches = calls.filter((c) => c.method === 'PATCH');
      expect(patches[patches.length - 1]?.body).toMatchObject({ read_only_tools: ['search'], auth: 'bearer' });
      expect(patches[patches.length - 1]?.body).not.toHaveProperty('secret');
    });
  });

  it('splits plan lists', () => {
    expect(splitList(' pro, team  pro ,,')).toEqual(['pro', 'team']);
  });
});
