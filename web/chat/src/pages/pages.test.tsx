// Whole pages of the chat: settings, the read-only share page, the phone layout, and a chat that
// streams an answer and is stopped.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { apiError, chat, list, makeUser, message, renderChat, sse } from '../test/harness';

afterEach(() => {
  vi.unstubAllGlobals();
  window.location.hash = '';
});

describe('settings', () => {
  const settings = { custom_instructions: 'Be brief.', retention_seconds: 30 * 86_400, memory_enabled: false };

  it('saves custom instructions and shows how long chats are kept', async () => {
    const { calls } = await renderChat('/settings', {
      flags: { 'chat.custom_instructions.enabled': true },
      settings,
      handler: (c) => (c.method === 'PATCH' && c.path === '/v1/me/chat-settings' ? [200, { object: 'chat_settings', ...settings, custom_instructions: 'Answer in French.', available_tools: [], default_model: null, theme: 'system' }] : undefined),
    });
    const box = (await screen.findByRole('textbox', { name: 'Custom instructions' })) as HTMLTextAreaElement;
    await waitFor(() => expect(box.value).toBe('Be brief.'));
    const save = screen.getByRole('button', { name: 'Save' }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    await userEvent.clear(box);
    await userEvent.type(box, 'Answer in French.');
    expect(screen.getByText('17 / 1500')).toBeTruthy();
    await userEvent.click(save);
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ custom_instructions: 'Answer in French.' }));
    expect(await screen.findByText('Saved')).toBeTruthy();
    expect(screen.getByText('30 days')).toBeTruthy();
  });

  it('says which features the admin has not turned on', async () => {
    await renderChat('/settings', { flags: {} });
    expect(await screen.findByText('Your admin has not turned on custom instructions.')).toBeTruthy();
    expect(screen.getByText('Your admin has not turned on memory.')).toBeTruthy();
  });

  it('turns memory on, adds and forgets an item', async () => {
    const { calls } = await renderChat('/settings', {
      flags: { 'chat.memory.enabled': true },
      handler: (c) => {
        if (c.path === '/v1/me/memory' && c.method === 'GET') return list([{ id: 'mem_1', object: 'memory', content: 'Prefers metric units', source: 'user', created_at: 1 }]);
        if (c.path === '/v1/me/memory' && c.method === 'POST') return [201, { id: 'mem_2', object: 'memory', content: 'Lives in Pune', source: 'user', created_at: 2 }];
        if (c.method === 'DELETE') return [204, null];
        if (c.method === 'PATCH') return [200, { object: 'chat_settings', memory_enabled: true, custom_instructions: '', default_model: null, available_tools: [], retention_seconds: 0, theme: 'system' }];
        return undefined;
      },
    });
    await userEvent.click(await screen.findByRole('switch', { name: 'Use memory' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ memory_enabled: true }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Something to remember' }), 'Lives in Pune');
    await userEvent.click(screen.getByRole('button', { name: 'Add' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')?.body).toEqual({ content: 'Lives in Pune' }));
    const row = (await screen.findByText('Prefers metric units')).closest('.lrow') as HTMLElement;
    await userEvent.click(within(row).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/me/memory/mem_1')).toBe(true));
  });

  it('deletes all personal chats only after confirming', async () => {
    const confirm = vi.fn(() => true);
    vi.stubGlobal('confirm', confirm);
    const { calls } = await renderChat('/settings', { handler: (c) => (c.method === 'DELETE' && c.path === '/v1/conversations' ? [200, { deleted: 4 }] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Delete all' }));
    expect(confirm).toHaveBeenCalled();
    expect(await screen.findByText('4 chats deleted.')).toBeTruthy();
    expect(calls.filter((c) => c.method === 'DELETE')).toHaveLength(1);
  });

  it('shows prompt logging as the admin set it, and picks the default model', async () => {
    const { calls } = await renderChat('/settings', {
      user: makeUser({ prompt_logging: true }),
      handler: (c) => (c.method === 'PATCH' ? [200, { object: 'chat_settings', memory_enabled: false, custom_instructions: '', default_model: 'main-chat', available_tools: [], retention_seconds: 0, theme: 'system' }] : undefined),
    });
    const panel = await screen.findByRole('region', { name: 'Data controls' });
    expect(within(panel).getByText('On')).toBeTruthy();
    expect(within(panel).getByText('Until you delete them')).toBeTruthy();
    await waitFor(() => expect(screen.getByRole('option', { name: 'main-chat' })).toBeTruthy());
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Default model' }), 'main-chat');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ default_model: 'main-chat' }));
  });
});

describe('the share page', () => {
  const shared = {
    object: 'shared_conversation', title: 'Trip plan', shared_by: 'Ann Lee', model: 'main-chat', visibility: 'public', shared_at: 1_700_000_000,
    messages: [message('m1', 'user', 'Where to go in Lisbon?', null), message('m2', 'assistant', 'Start in **Alfama**.', 'm1')],
  };

  it('shows a public share read only, without signing in, and offers to sign in', async () => {
    window.location.hash = '#tok_abc';
    const { calls } = await renderChat('/shared', { signedIn: false, handler: (c) => (c.path === '/public/shares/tok_abc' ? [200, shared] : undefined) });
    expect(await screen.findByRole('heading', { name: 'Trip plan' })).toBeTruthy();
    expect(screen.getByText('Where to go in Lisbon?')).toBeTruthy();
    expect(screen.getByText('Alfama').tagName).toBe('STRONG');
    expect(screen.getByText(/Shared by Ann Lee/).textContent).toContain('Anyone with the link');
    expect(screen.getByRole('link', { name: 'Sign in to start your own' }).getAttribute('href')).toBe('/ui/login?next=%2Fchat%2F');
    expect(screen.queryByRole('textbox')).toBeNull();
    expect(calls.find((c) => c.path === '/public/shares/tok_abc')?.headers.authorization).toBeUndefined();
  });

  it('says a link is incomplete without a token, and asks nothing', async () => {
    const { calls } = await renderChat('/shared', { signedIn: false });
    expect(await screen.findByText('This link is not complete.')).toBeTruthy();
    expect(calls.some((c) => c.path.startsWith('/public/shares'))).toBe(false);
  });

  it('explains a link that does not work, differently when signed in', async () => {
    window.location.hash = '#tok_gone';
    await renderChat('/shared', { signedIn: false, handler: (c) => (c.path.startsWith('/public/shares') ? apiError(404, 'not_found', 'Not found.') : undefined) });
    expect((await screen.findByRole('alert')).textContent).toContain('sign in first');
  });

  it('tells a signed-in person the link may be for another organisation', async () => {
    window.location.hash = '#tok_gone';
    await renderChat('/shared', { handler: (c) => (c.path.startsWith('/public/shares') ? apiError(404, 'not_found', 'Not found.') : undefined) });
    expect((await screen.findByRole('alert')).textContent).toContain('an organisation you are not in');
    expect(screen.getByRole('link', { name: 'Start your own chat' })).toBeTruthy();
  });
});

describe('the phone layout', () => {
  const css = readFileSync(join(process.cwd(), 'src', 'index.css'), 'utf8');
  const narrow = css.slice(css.indexOf('@media (max-width: 820px)'));

  it('hides the sidebar off screen on narrow screens until the menu opens', () => {
    expect(narrow).toMatch(/\.csb \{[^}]*position: fixed;[^}]*transform: translateX\(-100%\);/);
    expect(narrow).toMatch(/\.app\.menu \.csb \{[^}]*transform: none;/);
    expect(narrow).toMatch(/\.app\.menu \.scrim \{[^}]*display: block;/);
    expect(css).toMatch(/@media \(min-width: 821px\) \{\s*\.phone-only \{\s*display: none;/);
  });

  it('opens the sidebar from the menu button and closes it with the scrim, the close button or a link', async () => {
    await renderChat('/', { chats: [chat('c_1', { title: 'Trip plan' })], handler: (c) => (c.path === '/v1/conversations/c_1' ? [200, { conversation: chat('c_1'), messages: [] }] : undefined) });
    const app = document.querySelector('.app') as HTMLElement;
    expect(app.classList.contains('menu')).toBe(false);
    await userEvent.click(await screen.findByRole('button', { name: 'Open the menu' }));
    expect(app.classList.contains('menu')).toBe(true);
    await userEvent.click(document.querySelector('.scrim') as HTMLElement);
    expect(app.classList.contains('menu')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Open the menu' }));
    await userEvent.click(screen.getByRole('button', { name: 'Close the menu' }));
    expect(app.classList.contains('menu')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Open the menu' }));
    await userEvent.click(await screen.findByRole('link', { name: 'Trip plan' }));
    await waitFor(() => expect(app.classList.contains('menu')).toBe(false));
  });
});

describe('a chat', () => {
  it('streams an answer, shows Stop while it runs, and Stop asks the server to end it', async () => {
    const stream = sse();
    const c1 = chat('c_1', { title: 'Trip plan' });
    const { calls } = await renderChat('/c/c_1', {
      chats: [c1],
      handler: (c) => {
        if (c.path === '/v1/conversations/c_1' && c.method === 'GET') return [200, { conversation: c1, messages: [] }];
        if (c.path === '/v1/conversations/c_1/messages') return stream.response;
        if (c.path === '/v1/conversations/c_1/stop') return [200, { stopped: true }];
        return undefined;
      },
    });
    await userEvent.type(await screen.findByRole('textbox', { name: 'Message' }), 'Where to go?{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/messages')?.body).toEqual({ content: 'Where to go?', file_ids: [], tools: [] }));
    const user = message('m1', 'user', 'Where to go?', null);
    const answer = message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] });
    await act(async () => {
      stream.send({ type: 'message', message_id: 'm1', message: user });
      stream.send({ type: 'message', message_id: 'm2', message: answer });
      stream.send({ type: 'delta', message_id: 'm2', delta: 'Try Porto' });
    });
    expect(await screen.findByText('Try Porto')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Stop the answer' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'POST' && c.path === '/v1/conversations/c_1/stop')).toBe(true));
    await act(async () => {
      stream.send({ type: 'done', message_id: 'm2', message: { ...answer, status: 'stopped', content: [{ type: 'text', text: 'Try Porto' }] } });
      stream.end();
    });
    expect(await screen.findByRole('button', { name: 'Send' })).toBeTruthy();
  });

  it('keeps checking an answer that was still writing when the chat opened, and shows it when done', async () => {
    const c1 = chat('c_1', { title: 'Trip plan' });
    const user = message('m1', 'user', 'Where to go?', null);
    const writing = message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] });
    const done = message('m2', 'assistant', 'Try Porto', 'm1');
    let loads = 0;
    await renderChat('/c/c_1', {
      chats: [c1],
      handler: (c) => {
        if (c.path === '/v1/conversations/c_1' && c.method === 'GET') {
          loads += 1;
          return [200, { conversation: { ...c1, current_leaf_id: 'm2' }, messages: [user, loads === 1 ? writing : done] }];
        }
        return undefined;
      },
    });
    expect(await screen.findByText('Still writing this answer…')).toBeTruthy();
    expect(await screen.findByText('Try Porto', {}, { timeout: 4000 })).toBeTruthy();
    expect(screen.queryByText('Still writing this answer…')).toBeNull();
    expect(loads).toBe(2);
  });

  it('says when a chat cannot be opened', async () => {
    await renderChat('/c/c_9', { handler: (c) => (c.path === '/v1/conversations/c_9' ? apiError(404, 'not_found', 'Not found.') : undefined) });
    expect((await screen.findByRole('alert')).textContent).toBe('This chat does not exist, or you can no longer open it.');
  });
});
