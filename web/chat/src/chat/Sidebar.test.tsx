// The sidebar inside the whole chat: the quota meter, the prompt-logging notice, search, and the
// actions of each chat (pin, rename, archive, delete).
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { chat, list, makeUser, renderChat } from '../test/harness';

afterEach(() => vi.unstubAllGlobals());

const sidebar = () => screen.getByRole('navigation', { name: 'Chats' });

describe('the person at the bottom', () => {
  it('shows the plan and today’s tokens against it while the quota meter is on', async () => {
    await renderChat('/', { flags: { 'chat.quota_meter.enabled': true } });
    const meter = await screen.findByRole('meter', { name: "Today's tokens" });
    expect(meter.getAttribute('aria-valuenow')).toBe('25');
    expect(within(sidebar()).getByText('25% of your plan')).toBeTruthy();
    expect(within(sidebar()).getByText('Member plan')).toBeTruthy();
  });

  it('caps the meter at 100 when the plan is used up', async () => {
    await renderChat('/', { flags: { 'chat.quota_meter.enabled': true }, user: makeUser({ usage_today: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 50_000 } }) });
    expect((await screen.findByRole('meter')).getAttribute('aria-valuenow')).toBe('100');
  });

  it('has no meter while the flag is off', async () => {
    await renderChat('/', { flags: {} });
    await within(sidebar()).findByText('Member plan');
    expect(screen.queryByRole('meter')).toBeNull();
  });

  it('has no meter when the plan has no daily cap', async () => {
    const user = makeUser();
    await renderChat('/', { flags: { 'chat.quota_meter.enabled': true }, user: { ...user, plan: { ...user.plan, tokens_per_day: 0 } } });
    await within(sidebar()).findByText('Member plan');
    expect(screen.queryByRole('meter')).toBeNull();
  });

  it('says when prompts are logged', async () => {
    await renderChat('/', { user: makeUser({ prompt_logging: true }) });
    expect((await screen.findByRole('note')).textContent).toBe('Prompts are logged on this server.');
  });

  it('says nothing about logging when it is off', async () => {
    await renderChat('/');
    await within(sidebar()).findByText('Member plan');
    expect(screen.queryByRole('note')).toBeNull();
  });
});

describe('the chat list', () => {
  const chats = [chat('c_1', { title: 'Trip plan' }), chat('c_2', { title: 'Old notes', pinned: true })];

  it('pins and unpins a chat', async () => {
    const { calls } = await renderChat('/', { chats, handler: (c) => (c.method === 'PATCH' ? [200, chats[0]] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Pin' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toMatchObject({ path: '/v1/conversations/c_1', body: { pinned: true } }));
    await userEvent.click(screen.getByRole('button', { name: 'Actions for Old notes' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Unpin' }));
    await waitFor(() => expect(calls.filter((c) => c.method === 'PATCH')[1]).toMatchObject({ path: '/v1/conversations/c_2', body: { pinned: false } }));
  });

  it('renames a chat in place; Escape leaves it unchanged', async () => {
    const { calls } = await renderChat('/', { chats, handler: (c) => (c.method === 'PATCH' ? [200, chats[0]] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Rename' }));
    const field = screen.getByRole('textbox', { name: 'Chat title' });
    await userEvent.clear(field);
    await userEvent.type(field, 'Lisbon trip{Enter}');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ title: 'Lisbon trip' }));
    await userEvent.click(screen.getByRole('button', { name: 'Actions for Old notes' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Rename' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Chat title' }), 'x{Escape}');
    expect(screen.queryByRole('textbox', { name: 'Chat title' })).toBeNull();
    expect(calls.filter((c) => c.method === 'PATCH')).toHaveLength(1);
  });

  it('archives a chat', async () => {
    const { calls } = await renderChat('/', { chats, handler: (c) => (c.method === 'PATCH' ? [200, chats[0]] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Archive' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ archived: true }));
  });

  it('deletes a chat only after confirming, and leaves it when the person cancels', async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal('confirm', confirm);
    const { calls } = await renderChat('/c/c_1', {
      chats,
      handler: (c) =>
        c.method === 'DELETE' ? [204, null] : c.path === '/v1/conversations/c_1' ? [200, { conversation: chats[0], messages: [] }] : c.path.endsWith('/artifacts') ? list([]) : undefined,
    });
    await userEvent.click(await within(sidebar()).findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    expect(confirm).toHaveBeenCalled();
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    confirm.mockReturnValue(true);
    await userEvent.click(within(sidebar()).getByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/conversations/c_1')).toBe(true));
  });

  it('searches chats by text while search is on', async () => {
    const { calls } = await renderChat('/', { chats, flags: { 'chat.search.enabled': true } });
    await userEvent.type(await screen.findByRole('searchbox', { name: 'Search chats' }), 'lisbon');
    await waitFor(() => expect(calls.some((c) => c.path === '/v1/conversations' && c.query.get('q') === 'lisbon')).toBe(true));
  });

  it('has no search box while search is off', async () => {
    await renderChat('/', { chats });
    await screen.findByText('Trip plan');
    expect(screen.queryByRole('searchbox')).toBeNull();
  });

  it('switches to an organisation and sends its header from then on', async () => {
    const { calls } = await renderChat('/', {
      chats,
      flags: { 'orgs.enabled': true },
      handler: (c) => (c.path === '/v1/orgs' ? list([{ id: 'org_1', object: 'organization', name: 'Acme Ltd', slug: 'acme' }]) : undefined),
    });
    await userEvent.click(await screen.findByRole('button', { name: /Manthan|Switch organisation/ }));
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'Acme Ltd' }));
    await waitFor(() => expect(calls.some((c) => c.path === '/v1/conversations' && c.headers['x-manthan-org'] === 'org_1')).toBe(true));
    await act(async () => {});
  });
});

describe('new chat, groups and errors', () => {
  it('New chat goes to the new-chat page from a chat', async () => {
    const c1 = chat('c_1', { title: 'Trip plan' });
    const { router } = await renderChat('/c/c_1', { chats: [c1], handler: (c) => (c.path === '/v1/conversations/c_1' ? [200, { conversation: c1, messages: [] }] : undefined) });
    await userEvent.click(within(sidebar()).getByRole('link', { name: 'New chat' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/'));
    expect(await screen.findByText(/What can we help with/)).toBeTruthy();
  });

  it('groups pinned chats first, then by day, and marks the open chat', async () => {
    const now = Math.floor(Date.now() / 1000);
    const chats = [chat('c_1', { title: 'Today chat' }), chat('c_2', { title: 'Pinned chat', pinned: true }), chat('c_3', { title: 'Ancient chat', updated_at: now - 400 * 86_400 })];
    await renderChat('/c/c_1', { chats, handler: (c) => (c.path === '/v1/conversations/c_1' ? [200, { conversation: chats[0], messages: [] }] : undefined) });
    await within(sidebar()).findByText('Today chat');
    const labels = [...sidebar().querySelectorAll('.csb-list .grp')].map((g) => g.textContent);
    expect(labels).toEqual(['Pinned', 'Today', 'Older']);
    expect(within(sidebar()).getByText('Today chat').closest('.hi2')?.classList.contains('cur')).toBe(true);
    expect(within(sidebar()).getByText('Pinned chat').closest('.hi2')?.classList.contains('cur')).toBe(false);
  });

  it('names a chat without a title "New chat"', async () => {
    await renderChat('/', { chats: [chat('c_1', { title: '' })] });
    expect(await within(sidebar()).findByRole('button', { name: 'Actions for this chat' })).toBeTruthy();
    expect(within(sidebar()).getAllByText('New chat').length).toBe(2);
  });

  it('says when the chats could not be loaded', async () => {
    await renderChat('/', { handler: (c) => (c.path === '/v1/conversations' && c.method === 'GET' ? [400, { error: { message: 'Bad.', type: 'error', code: 'bad', param: null } }] : undefined) });
    expect(await within(sidebar()).findByText('The chats could not be loaded.')).toBeTruthy();
  });

  it('goes to a new chat after deleting the chat that is open', async () => {
    vi.stubGlobal('confirm', vi.fn(() => true));
    const c1 = chat('c_1', { title: 'Trip plan' });
    const { router } = await renderChat('/c/c_1', {
      chats: [c1],
      handler: (c) => (c.method === 'DELETE' ? [204, null] : c.path === '/v1/conversations/c_1' ? [200, { conversation: c1, messages: [] }] : undefined),
    });
    await userEvent.click(await within(sidebar()).findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/'));
  });

  it('keeps the title when a rename is left blank', async () => {
    const chats = [chat('c_1', { title: 'Trip plan' })];
    const { calls } = await renderChat('/', { chats });
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Trip plan' }));
    await userEvent.click(screen.getByRole('menuitem', { name: 'Rename' }));
    const field = screen.getByRole('textbox', { name: 'Chat title' });
    await userEvent.clear(field);
    await userEvent.type(field, '   {Enter}');
    expect(calls.some((c) => c.method === 'PATCH')).toBe(false);
    expect(within(sidebar()).getByText('Trip plan')).toBeTruthy();
  });

  it('closes a chat’s menu with Escape', async () => {
    await renderChat('/', { chats: [chat('c_1', { title: 'Trip plan' })] });
    await userEvent.click(await screen.findByRole('button', { name: 'Actions for Trip plan' }));
    expect(screen.getByRole('menu')).toBeTruthy();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
  });
});

describe('search', () => {
  const chats = [chat('c_1', { title: 'Trip plan' })];

  it('focuses the search box with Cmd+K or Ctrl+K', async () => {
    await renderChat('/', { chats, flags: { 'chat.search.enabled': true } });
    const field = await screen.findByRole('searchbox', { name: 'Search chats' });
    await userEvent.keyboard('{Meta>}k{/Meta}');
    expect(document.activeElement).toBe(field);
    (document.activeElement as HTMLElement).blur();
    await userEvent.keyboard('{Control>}K{/Control}');
    expect(document.activeElement).toBe(field);
  });

  it('shows the matches under Results, and says when nothing matches', async () => {
    await renderChat('/', {
      chats,
      flags: { 'chat.search.enabled': true, 'chat.projects.enabled': true },
      handler: (c) => {
        if (c.path !== '/v1/conversations' || c.method !== 'GET' || !c.query.get('q')) return undefined;
        return list(c.query.get('q') === 'trip' ? [chat('c_9', { title: 'Trip in a project', project_id: 'prj_1' })] : []);
      },
    });
    await within(sidebar()).findByText('Projects');
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search chats' }), 'trip');
    // Search results include chats in projects, and the projects list steps aside.
    expect(await within(sidebar()).findByText('Trip in a project')).toBeTruthy();
    expect(within(sidebar()).getByText('Results')).toBeTruthy();
    expect(within(sidebar()).queryByText('Projects')).toBeNull();
    await userEvent.clear(screen.getByRole('searchbox', { name: 'Search chats' }));
    await userEvent.type(screen.getByRole('searchbox', { name: 'Search chats' }), 'zzz');
    expect(await within(sidebar()).findByText('No chats match.')).toBeTruthy();
  });
});

describe('projects', () => {
  const project = { id: 'prj_1', object: 'project', name: 'Holidays', instructions: '', file_ids: [], org_id: null, created_at: 1, updated_at: 1 };

  it('has no projects while projects are off', async () => {
    await renderChat('/');
    await within(sidebar()).findByText('Member plan');
    expect(within(sidebar()).queryByText('Projects')).toBeNull();
  });

  it('lists projects, says when there are none, and hides chats in a project from the list', async () => {
    await renderChat('/', {
      flags: { 'chat.projects.enabled': true },
      chats: [chat('c_1', { title: 'Loose chat' }), chat('c_2', { title: 'Project chat', project_id: 'prj_1' })],
      handler: (c) => (c.path === '/v1/projects' ? list([project]) : undefined),
    });
    expect(await within(sidebar()).findByRole('link', { name: 'Holidays' })).toBeTruthy();
    expect(within(sidebar()).getByText('Loose chat')).toBeTruthy();
    expect(within(sidebar()).queryByText('Project chat')).toBeNull();
  });

  it('says No projects yet', async () => {
    await renderChat('/', { flags: { 'chat.projects.enabled': true } });
    expect(await within(sidebar()).findByText('No projects yet')).toBeTruthy();
  });

  it('makes a new project and opens it', async () => {
    const { calls, router } = await renderChat('/', {
      flags: { 'chat.projects.enabled': true },
      handler: (c) => {
        if (c.path === '/v1/projects' && c.method === 'POST') return [201, { ...project, id: 'prj_2', name: 'New project' }];
        if (c.path === '/v1/projects/prj_2') return [200, { ...project, id: 'prj_2', name: 'New project' }];
        return undefined;
      },
    });
    await userEvent.click(await within(sidebar()).findByRole('button', { name: 'New project' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/projects' && c.method === 'POST')?.body).toEqual({ name: 'New project' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/p/prj_2'));
  });
});
