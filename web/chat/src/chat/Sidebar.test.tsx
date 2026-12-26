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
