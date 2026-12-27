// The chat pages in the whole app: the new-chat page (models, thinking level, suggestions, the
// first message), and a chat (streamed thinking and tool calls, errors, regenerate, edit, versions,
// Continue, the More menu, sharing, artifacts), with the composer set up from flags and settings.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { apiError, chat, list, message, renderChat, sse, type Call, type ChatServer } from '../test/harness';
import { CONTINUE_PROMPT } from './ChatView';
import type { StoredMessage } from '../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const box = () => screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
const MODELS = [
  { id: 'main-chat', manthan: { capabilities: ['chat'], max_context: 8192 } },
  { id: 'deep-thinker', manthan: { capabilities: ['chat', 'reasoning'], max_context: 32768 } },
];

describe('the new chat page', () => {
  function newChatServer(extra: Partial<ChatServer> = {}, stream = sse()) {
    return {
      stream,
      server: {
        models: MODELS,
        ...extra,
        handler: (c: Call) => {
          const own = extra.handler?.(c);
          if (own) return own;
          if (c.path === '/v1/conversations' && c.method === 'POST') return [201, chat('c_new', { model: (c.body as { model?: string }).model ?? 'main-chat' })] as [number, unknown];
          if (c.path === '/v1/conversations/c_new' && c.method === 'GET') return [200, { conversation: chat('c_new'), messages: [] }] as [number, unknown];
          if (c.path === '/v1/conversations/c_new/messages') return stream.response;
          return undefined;
        },
      } satisfies ChatServer,
    };
  }

  it('greets the person by first name and lists the models they can use', async () => {
    await renderChat('/', { models: MODELS });
    expect(await screen.findByRole('heading', { name: /, Ann\. What can we help with\?/ })).toBeTruthy();
    expect(await screen.findByRole('button', { name: 'deep-thinker' })).toBeTruthy();
    await waitFor(() => expect(screen.getByRole('button', { name: 'main-chat' }).getAttribute('aria-pressed')).toBe('true'));
  });

  it('starts on the default model from the settings', async () => {
    await renderChat('/', { models: MODELS, settings: { default_model: 'deep-thinker' } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Model: deep-thinker' })).toBeTruthy());
  });

  it('creates the chat on the picked model, opens it and sends the first message', async () => {
    const { server, stream } = newChatServer();
    const { calls, router } = await renderChat('/', server);
    await userEvent.click(await screen.findByRole('button', { name: /^Model:/ }));
    const picker = screen.getByRole('listbox', { name: 'Model' });
    expect(within(picker).getByText('Chat · 32k')).toBeTruthy();
    await userEvent.click(within(picker).getByRole('option', { name: /deep-thinker/ }));
    expect(screen.queryByRole('listbox', { name: 'Model' })).toBeNull();
    await userEvent.type(box(), 'Hello{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations' && c.method === 'POST')?.body).toEqual({ model: 'deep-thinker' }));
    await waitFor(() => expect(router.state.location.pathname).toBe('/c/c_new'));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_new/messages')?.body).toMatchObject({ content: 'Hello', file_ids: [], tools: [] }));
    await act(async () => stream.end());
  });

  it('closes the model list with Escape', async () => {
    await renderChat('/', { models: MODELS });
    await userEvent.click(await screen.findByRole('button', { name: /^Model:/ }));
    expect(screen.getByRole('listbox', { name: 'Model' })).toBeTruthy();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('listbox', { name: 'Model' })).toBeNull();
  });

  it('says when the plan allows no chat model', async () => {
    await renderChat('/', { models: [{ id: 'whisper', manthan: { capabilities: ['transcription'] } }] });
    await userEvent.click(await screen.findByRole('button', { name: /^Model:/ }));
    expect(await screen.findByText('Your plan allows no chat models yet.')).toBeTruthy();
  });

  it('shows the thinking level only for a model that thinks, while thinking is shown', async () => {
    await renderChat('/', { models: MODELS, flags: { 'features.reasoning_content': true } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Model: main-chat' })).toBeTruthy());
    expect(screen.queryByRole('group', { name: 'Thinking' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'deep-thinker' }));
    const levels = await screen.findByRole('group', { name: 'Thinking' });
    expect(within(levels).getByRole('button', { name: 'Normal' }).getAttribute('aria-pressed')).toBe('true');
  });

  it('hides the thinking level while thinking is not shown', async () => {
    await renderChat('/', { models: MODELS, settings: { default_model: 'deep-thinker' } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Model: deep-thinker' })).toBeTruthy());
    expect(screen.queryByRole('group', { name: 'Thinking' })).toBeNull();
  });

  it('sends the thinking level as the reasoning effort of the first message', async () => {
    const { server, stream } = newChatServer({ flags: { 'features.reasoning_content': true }, settings: { default_model: 'deep-thinker' } });
    const { calls } = await renderChat('/', server);
    await userEvent.click(await screen.findByRole('button', { name: 'Deep' }));
    await userEvent.type(box(), 'Think hard{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_new/messages')?.body).toMatchObject({ content: 'Think hard', reasoning_effort: 'high' }));
    await act(async () => stream.end());
  });

  it('sends no reasoning effort when thinking is Off', async () => {
    const { server, stream } = newChatServer({ flags: { 'features.reasoning_content': true }, settings: { default_model: 'deep-thinker' } });
    const { calls } = await renderChat('/', server);
    await userEvent.click(await screen.findByRole('button', { name: 'Off' }));
    await userEvent.type(box(), 'Quick{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_new/messages')).toBeTruthy());
    expect(calls.find((c) => c.path === '/v1/conversations/c_new/messages')?.body).not.toHaveProperty('reasoning_effort');
    await act(async () => stream.end());
  });

  it('puts a suggestion into the composer', async () => {
    await renderChat('/');
    await userEvent.click(await screen.findByRole('button', { name: /Write code/ }));
    expect(box().value).toContain('TypeScript function that retries');
  });

  it('starts a chat in a project when opened from one', async () => {
    const { server, stream } = newChatServer();
    const { calls, router } = await renderChat('/', server);
    await act(async () => {
      await router.navigate({ to: '/', search: { project: 'prj_1' } as never });
    });
    await userEvent.type(await screen.findByRole('textbox', { name: 'Message' }), 'Hi{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations' && c.method === 'POST')?.body).toMatchObject({ project_id: 'prj_1' }));
    await act(async () => stream.end());
  });

  it('says when the chat could not be started, and keeps the page', async () => {
    const { calls } = await renderChat('/', { handler: (c) => (c.path === '/v1/conversations' && c.method === 'POST' ? apiError(429, 'rate_limited', 'Too many chats today.') : undefined) });
    await userEvent.type(await screen.findByRole('textbox', { name: 'Message' }), 'Hi{Enter}');
    expect((await screen.findByRole('alert')).textContent).toBe('Too many chats today.');
    expect(calls.filter((c) => c.method === 'POST')).toHaveLength(1);
  });

  it('/clear empties the composer', async () => {
    await renderChat('/', { flags: { 'chat.slash_commands.enabled': true } });
    await userEvent.type(await screen.findByRole('textbox', { name: 'Message' }), '/clear{Enter}');
    expect(box().value).toBe('');
  });
});

describe('the composer, as flags and settings set it up', () => {
  it('has attachments, voice and slash commands only while their flags are on', async () => {
    await renderChat('/', { flags: { 'chat.uploads.enabled': true, 'chat.voice.mode': 'browser', 'chat.slash_commands.enabled': true } });
    expect(await screen.findByRole('button', { name: 'Attach files' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Voice input' })).toBeTruthy();
    await userEvent.type(box(), '/tr');
    expect(screen.getByRole('listbox', { name: 'Commands' })).toBeTruthy();
  });

  it('has none of them while the flags are off', async () => {
    await renderChat('/', { flags: { 'chat.voice.mode': 'nonsense' } });
    await screen.findByRole('textbox', { name: 'Message' });
    expect(screen.queryByRole('button', { name: 'Attach files' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Voice input' })).toBeNull();
    await userEvent.type(box(), '/tr');
    expect(screen.queryByRole('listbox', { name: 'Commands' })).toBeNull();
  });

  it('lists web search, run code and connectors as the settings allow them', async () => {
    await renderChat('/', {
      settings: { available_tools: ['web_search', 'run_code', 'mcp:docs'], connectors: [{ name: 'docs', title: 'Company docs', tools: 2 }] },
    });
    expect(await screen.findByRole('button', { name: 'Web search' })).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    const menu = screen.getByRole('dialog', { name: 'Tools' });
    expect(within(menu).getByRole('switch', { name: 'Run code' })).toBeTruthy();
    expect(within(menu).getByRole('switch', { name: 'Company docs' })).toBeTruthy();
    expect(within(menu).queryByRole('switch', { name: 'Read web pages' })).toBeNull();
  });

  it('uses the server’s transcription model for voice in server mode', async () => {
    Object.defineProperty(navigator, 'mediaDevices', { configurable: true, value: { getUserMedia: vi.fn(async () => Promise.reject(new Error('denied'))) } });
    await renderChat('/', { flags: { 'chat.voice.mode': 'server' }, models: [...MODELS, { id: 'whisper-small', manthan: { capabilities: ['transcription'] } }] });
    await waitFor(() => expect(screen.getByRole('button', { name: 'deep-thinker' })).toBeTruthy());
    await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
    // It has a speech model, so it asks for the microphone (which this test refuses).
    expect((await screen.findByRole('alert')).textContent).toBe('The microphone is not available.');
    expect(navigator.mediaDevices.getUserMedia).toHaveBeenCalledWith({ audio: true });
    // The speech model is not a chat model.
    expect(screen.queryByRole('button', { name: 'whisper-small' })).toBeNull();
  });

  it('says there is no speech model when the server has none', async () => {
    await renderChat('/', { flags: { 'chat.voice.mode': 'server' } });
    await userEvent.click(await screen.findByRole('button', { name: 'Voice input' }));
    expect((await screen.findByRole('alert')).textContent).toBe('No speech model is available on this server.');
  });
});

// ---------------------------------------------------------------------------------------------

const c1 = chat('c_1', { title: 'Trip plan', current_leaf_id: 'm2' });
const q = message('m1', 'user', 'Where to go?', null);
const a = message('m2', 'assistant', 'Try Porto.', 'm1');

interface Opened {
  messages?: StoredMessage[];
  conv?: typeof c1;
  flags?: Record<string, unknown>;
  models?: ChatServer['models'];
  handler?: (c: Call) => [number, unknown] | Response | undefined;
}

async function openChat(o: Opened = {}) {
  const stream = sse();
  const conv = o.conv ?? c1;
  const view = await renderChat('/c/c_1', {
    chats: [conv],
    flags: o.flags,
    models: o.models,
    handler: (c) => {
      const own = o.handler?.(c);
      if (own) return own;
      if (c.path === '/v1/conversations/c_1' && c.method === 'GET') return [200, { conversation: conv, messages: o.messages ?? [q, a] }];
      if (c.path === '/v1/conversations/c_1' && c.method === 'PATCH') return [200, { ...conv, ...(c.body as object) }];
      if (c.path.startsWith('/v1/conversations/c_1/messages')) return stream.response;
      if (c.path === '/v1/conversations/c_1/artifacts') return list([]);
      return undefined;
    },
  });
  if ((o.messages ?? [q, a]).length && conv.current_leaf_id) await screen.findByText('Where to go?');
  else await screen.findByRole('textbox', { name: 'Message' });
  return { ...view, stream };
}

const streaming = message('m4', 'assistant', '', 'm3', { status: 'streaming', content: [] });

async function sendAndStart(stream: ReturnType<typeof sse>, text = 'More?') {
  await userEvent.type(box(), `${text}{Enter}`);
  await act(async () => {
    stream.send({ type: 'message', message_id: 'm3', message: message('m3', 'user', text, 'm2') });
    stream.send({ type: 'message', message_id: 'm4', message: streaming });
  });
}

describe('a chat', () => {
  it('shows the thread on the current branch and the chat’s title and model', async () => {
    await openChat();
    expect(screen.getByText('Try Porto.')).toBeTruthy();
    expect(screen.getByText('Trip plan', { selector: '.title' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Model: main-chat' })).toBeTruthy();
    expect(screen.getByTitle('Context used by this chat')).toBeTruthy();
  });

  it('changes the chat’s model', async () => {
    const { calls } = await openChat({ models: MODELS });
    await userEvent.click(screen.getByRole('button', { name: 'Model: main-chat' }));
    await userEvent.click(screen.getByRole('option', { name: /deep-thinker/ }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ model: 'deep-thinker' }));
    expect(await screen.findByRole('button', { name: 'Model: deep-thinker' })).toBeTruthy();
  });

  it('streams the thinking, then folds it when the answer starts', async () => {
    const { stream } = await openChat({ flags: { 'features.reasoning_content': true } });
    await sendAndStart(stream);
    await act(async () => stream.send({ type: 'reasoning', message_id: 'm4', delta: 'They asked for more.' }));
    expect(await screen.findByText('Thinking…')).toBeTruthy();
    await act(async () => stream.send({ type: 'delta', message_id: 'm4', delta: 'Braga too.' }));
    expect(await screen.findByText('Braga too.')).toBeTruthy();
    expect(screen.queryByText('Thinking…')).toBeNull();
    expect(screen.getByRole('button', { name: /^Thought for/ })).toBeTruthy();
    await act(async () => stream.end());
  });

  it('shows a tool call as it runs and when it is done', async () => {
    const { stream } = await openChat();
    await sendAndStart(stream);
    await act(async () => stream.send({ type: 'tool', message_id: 'm4', tool: { type: 'tool', id: 't1', name: 'run_code', arguments: { language: 'python' }, status: 'running' } }));
    expect(await screen.findByText('python')).toBeTruthy();
    expect(screen.queryByLabelText('Output')).toBeNull();
    await act(async () =>
      stream.send({ type: 'tool', message_id: 'm4', tool: { type: 'tool', id: 't1', name: 'run_code', arguments: { language: 'python' }, status: 'done', summary: 'ran python', exit_code: 0, stdout: '7\n' } }),
    );
    expect((await screen.findByLabelText('Output')).textContent).toBe('7\n');
    expect(screen.getAllByText('Run code')).toHaveLength(1);
    await act(async () => stream.end());
  });

  it('sends Allow once for a connector call that waits, and shows it running', async () => {
    const { stream, calls } = await openChat({ handler: (c) => (c.path.endsWith('/approval') ? [200, { object: 'tool_call.approval', accepted: true }] : undefined) });
    await sendAndStart(stream);
    await act(async () =>
      stream.send({ type: 'tool', message_id: 'm4', tool: { type: 'tool', id: 'call_7', name: 'crm__add', tool: 'add', connector: 'crm', connector_title: 'CRM', arguments: { name: 'Ann' }, status: 'waiting' } }),
    );
    await userEvent.click(await screen.findByRole('button', { name: 'Allow once' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/tool-calls/call_7/approval')?.body).toEqual({ decision: 'allow' }));
    expect(screen.queryByRole('group', { name: 'Allow this tool call?' })).toBeNull();
    expect(screen.getByText('CRM · add')).toBeTruthy();
    await act(async () => stream.end());
  });

  it('shows Deny as not allowed, and says when the answer did not reach the server', async () => {
    const { stream } = await openChat({ handler: (c) => (c.path.endsWith('/approval') ? apiError(500, 'internal_error', 'Boom.') : undefined) });
    await sendAndStart(stream);
    await act(async () =>
      stream.send({ type: 'tool', message_id: 'm4', tool: { type: 'tool', id: 'call_7', name: 'crm__add', tool: 'add', connector: 'crm', connector_title: 'CRM', status: 'waiting' } }),
    );
    await userEvent.click(await screen.findByRole('button', { name: 'Deny' }));
    expect(screen.getByText('Not allowed')).toBeTruthy();
    expect((await screen.findByRole('alert')).textContent).toBe('Your answer did not reach the server. Try again.');
    await act(async () => stream.end());
  });

  it('shows an error event of the stream', async () => {
    const { stream } = await openChat();
    await sendAndStart(stream);
    await act(async () => {
      stream.send({ type: 'error', message_id: 'm4', error: 'tokens_per_day_exceeded' });
      stream.end();
    });
    expect((await screen.findByRole('alert')).textContent).toBe("You have used today's tokens of your plan.");
    expect(screen.getByRole('button', { name: 'Send' })).toBeTruthy();
  });

  it('says when the server refuses the message', async () => {
    await openChat({ handler: (c) => (c.path === '/v1/conversations/c_1/messages' ? apiError(429, 'tokens_per_day_exceeded', 'Daily tokens used up.') : undefined) });
    await userEvent.type(box(), 'More?{Enter}');
    expect((await screen.findByRole('alert')).textContent).toBe('Daily tokens used up.');
  });

  it('says when the connection is lost mid-answer', async () => {
    await openChat({ handler: (c) => (c.path === '/v1/conversations/c_1/messages' ? new Response(new ReadableStream({ start: (ctl) => ctl.error(new TypeError('network')) }), { status: 200 }) : undefined) });
    await userEvent.type(box(), 'More?{Enter}');
    expect((await screen.findByRole('alert')).textContent).toContain('The connection was lost');
  });

  it('clears an old error when the next message goes out', async () => {
    let refuse = true;
    const { stream } = await openChat({ handler: (c) => (c.path === '/v1/conversations/c_1/messages' && refuse ? apiError(503, 'model_unavailable', 'Try later.') : undefined) });
    await userEvent.type(box(), 'One{Enter}');
    expect(await screen.findByRole('alert')).toBeTruthy();
    refuse = false;
    await userEvent.type(box(), 'Two{Enter}');
    await waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
    await act(async () => stream.end());
  });

  it('regenerates the last answer while branches are on, and only the last', async () => {
    const more = [q, a, message('m3', 'user', 'And then?', 'm2'), message('m4', 'assistant', 'Braga.', 'm3')];
    const { calls, stream } = await openChat({ flags: { 'chat.branches.enabled': true }, messages: more, conv: { ...c1, current_leaf_id: 'm4' } });
    const regen = screen.getAllByRole('button', { name: 'Regenerate' });
    expect(regen).toHaveLength(1);
    await userEvent.click(regen[0] as HTMLElement);
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/messages/m4/regenerate')?.body).toEqual({}));
    // No regenerating or editing while the answer runs.
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Regenerate' })).toBeNull());
    expect(screen.queryByRole('button', { name: 'Edit message' })).toBeNull();
    await act(async () => stream.end());
  });

  it('has no Regenerate or Edit while branches are off', async () => {
    await openChat();
    expect(screen.queryByRole('button', { name: 'Regenerate' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Edit message' })).toBeNull();
  });

  it('sends an edited message as a new branch from the same parent', async () => {
    const { calls, stream } = await openChat({ flags: { 'chat.branches.enabled': true } });
    await userEvent.click(screen.getByRole('button', { name: 'Edit message' }));
    const edit = screen.getByRole('textbox', { name: 'Edit your message' });
    await userEvent.clear(edit);
    await userEvent.type(edit, 'Where to eat?');
    await userEvent.click(within(edit.closest('.umsg') as HTMLElement).getByRole('button', { name: 'Send' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/messages')?.body).toEqual({ content: 'Where to eat?', file_ids: [], tools: [], parent_id: null }));
    await act(async () => stream.end());
  });

  it('switches between versions of an answer and saves the branch', async () => {
    const other = message('m2b', 'assistant', 'Try Lisbon.', 'm1', { created_at: 2 });
    const { calls } = await openChat({ flags: { 'chat.branches.enabled': true }, messages: [q, a, other] });
    expect(screen.getByText(/1 \/ 2/)).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Next version' }));
    expect(await screen.findByText('Try Lisbon.')).toBeTruthy();
    expect(screen.queryByText('Try Porto.')).toBeNull();
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ current_leaf_id: 'm2b' }));
  });

  it('continues an answer cut at the length limit', async () => {
    const { calls, stream } = await openChat({ messages: [q, { ...a, status: 'truncated' }] });
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/messages')?.body).toMatchObject({ content: CONTINUE_PROMPT }));
    await act(async () => stream.end());
  });

  it('sends the thinking level with each message of a chat on a thinking model', async () => {
    const conv = { ...c1, model: 'deep-thinker' };
    const { calls, stream } = await openChat({ conv, models: MODELS, flags: { 'features.reasoning_content': true } });
    await userEvent.click(await screen.findByRole('button', { name: 'Deep' }));
    await userEvent.type(box(), 'Why?{Enter}');
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/messages')?.body).toMatchObject({ reasoning_effort: 'high' }));
    await act(async () => stream.end());
  });

  it('shows the thinking level for a model seen thinking in this chat', async () => {
    const thought = { ...a, content: [{ type: 'reasoning', text: 'hmm' }, ...a.content] } as StoredMessage;
    await openChat({ messages: [q, thought], flags: { 'features.reasoning_content': true } });
    expect(await screen.findByRole('group', { name: 'Thinking' })).toBeTruthy();
  });

  describe('the More menu', () => {
    it('archives the chat and goes to a new chat', async () => {
      const { calls, router } = await openChat();
      await userEvent.click(screen.getByRole('button', { name: 'More' }));
      await userEvent.click(screen.getByRole('menuitem', { name: 'Archive' }));
      await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ archived: true }));
      await waitFor(() => expect(router.state.location.pathname).toBe('/'));
    });

    it('deletes only after confirming', async () => {
      const confirm = vi.fn(() => false);
      vi.stubGlobal('confirm', confirm);
      const { calls, router } = await openChat({ handler: (c) => (c.method === 'DELETE' ? [204, null] : undefined) });
      await userEvent.click(screen.getByRole('button', { name: 'More' }));
      await userEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
      expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
      confirm.mockReturnValue(true);
      await userEvent.click(screen.getByRole('button', { name: 'More' }));
      await userEvent.click(screen.getByRole('menuitem', { name: 'Delete' }));
      await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/conversations/c_1')).toBe(true));
      await waitFor(() => expect(router.state.location.pathname).toBe('/'));
    });

    it('offers export only while export is on', async () => {
      await openChat();
      await userEvent.click(screen.getByRole('button', { name: 'More' }));
      expect(screen.queryByRole('menuitem', { name: 'Export as Markdown' })).toBeNull();
    });

    it('exports as Markdown with the chat’s title as the file name', async () => {
      const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
      vi.stubGlobal('URL', Object.assign(URL, { createObjectURL: () => 'blob:x', revokeObjectURL: () => {} }));
      const { calls } = await openChat({ flags: { 'chat.export.enabled': true }, handler: (c) => (c.path === '/v1/conversations/c_1/export' ? new Response('# Trip plan', { status: 200 }) : undefined) });
      await userEvent.click(screen.getByRole('button', { name: 'More' }));
      await userEvent.click(screen.getByRole('menuitem', { name: 'Export as Markdown' }));
      await waitFor(() => expect(calls.find((c) => c.path === '/v1/conversations/c_1/export')?.query.get('format')).toBe('markdown'));
      await waitFor(() => expect(click).toHaveBeenCalled());
    });
  });

  it('opens an artifact in the panel and closes it', async () => {
    const withCode = message('m2', 'assistant', 'Code:\n\n```python\nprint(1)\n```\n', 'm1');
    await openChat({
      messages: [q, withCode],
      flags: { 'chat.artifacts.enabled': true },
      handler: (c) =>
        c.path === '/v1/conversations/c_1/artifacts'
          ? list([{ id: 'art_1', object: 'artifact', conversation_id: 'c_1', message_id: 'm2', key: 'python-1', version: 1, kind: 'code', title: 'sum.py', language: 'python', content: 'print(1)', created_at: 1 }])
          : undefined,
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Open' }));
    const panel = screen.getByRole('complementary', { name: 'Artifact' });
    expect(within(panel).getByText('sum.py')).toBeTruthy();
    await userEvent.click(within(panel).getByRole('button', { name: 'Close the panel' }));
    expect(screen.queryByRole('complementary', { name: 'Artifact' })).toBeNull();
  });

  it('offers Report on a finished answer while reports are on', async () => {
    await openChat({ flags: { 'abuse.reports.enabled': true } });
    await userEvent.click(screen.getByRole('button', { name: 'Report' }));
    expect(await screen.findByRole('dialog')).toBeTruthy();
  });
});

describe('share links', () => {
  const shareFlags = { 'chat.share.public.enabled': true };
  const shareHandler = (shares: unknown[] = []) => (c: Call): [number, unknown] | undefined => {
    if (c.path === '/v1/conversations/c_1/shares' && c.method === 'GET') return list(shares);
    if (c.path === '/v1/conversations/c_1/shares' && c.method === 'POST')
      return [201, { token: 'tok_1', path: '/chat/shared#tok_1', share: { id: 'shr_1', object: 'share', conversation_id: 'c_1', visibility: 'public', org_id: null, upto_message_id: 'm2', show_name: true, created_at: 1, revoked_at: null } }];
    if (c.path.startsWith('/v1/shares/') && c.method === 'DELETE') return [204, null];
    return undefined;
  };

  it('has no Share button while sharing is off', async () => {
    await openChat();
    expect(screen.queryByRole('button', { name: /Share/ })).toBeNull();
  });

  it('makes a public link with the name shown, and shows it once', async () => {
    const { calls } = await openChat({ flags: shareFlags, handler: shareHandler() });
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    const dialog = screen.getByRole('dialog', { name: 'Share this chat' });
    expect(within(dialog).getByRole('radio', { name: /Anyone with the link/ }).getAttribute('aria-checked')).toBe('true');
    expect(within(dialog).queryByRole('radio', { name: /organisation/ })).toBeNull();
    await userEvent.click(within(dialog).getByRole('switch', { name: 'Show your name' }));
    await userEvent.click(within(dialog).getByRole('button', { name: 'Create link' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST' && c.path.endsWith('/shares'))?.body).toEqual({ visibility: 'public', show_name: true }));
    const link = (await within(dialog).findByRole('textbox', { name: 'Share link' })) as HTMLInputElement;
    expect(link.value).toBe(`${window.location.origin}/chat/shared#tok_1`);
    expect(within(dialog).getByText(/shown only now/)).toBeTruthy();
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('offers the organisation for an organisation chat, and deletes an old link', async () => {
    const old = { id: 'shr_0', object: 'share', conversation_id: 'c_1', visibility: 'org', org_id: 'org_1', upto_message_id: 'm2', show_name: false, created_at: 1, revoked_at: null };
    const { calls } = await openChat({ conv: { ...c1, org_id: 'org_1' }, flags: { 'chat.share.org.enabled': true }, handler: shareHandler([old]) });
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    const dialog = screen.getByRole('dialog', { name: 'Share this chat' });
    expect(within(dialog).getByRole('radio', { name: /People signed in to your organisation/ }).getAttribute('aria-checked')).toBe('true');
    await userEvent.click(await within(dialog).findByRole('button', { name: 'Delete link' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/shares/shr_0')).toBe(true));
  });

  it('says when the link could not be made', async () => {
    await openChat({ flags: shareFlags, handler: (c) => (c.method === 'POST' && c.path.endsWith('/shares') ? apiError(403, 'forbidden', 'Sharing is off for you.') : shareHandler()(c)) });
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    await userEvent.click(screen.getByRole('button', { name: 'Create link' }));
    expect(await screen.findByText('Sharing is off for you.')).toBeTruthy();
  });

  it('cannot share an empty chat', async () => {
    await openChat({ flags: shareFlags, messages: [], conv: { ...c1, current_leaf_id: null } });
    await screen.findByRole('button', { name: 'Share' });
    expect((screen.getByRole('button', { name: 'Share' }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('the layout of a chat', () => {
  it('on a phone, has a New chat button in the top bar; the title and Share label are for wide screens', async () => {
    const { router } = await openChat({ flags: { 'chat.share.public.enabled': true } });
    const top = document.querySelector('.ctop') as HTMLElement;
    const phoneNew = within(top).getByRole('button', { name: 'New chat' });
    expect(phoneNew.classList.contains('phone-only')).toBe(true);
    expect(within(top).getByText('Trip plan').classList.contains('wide-only')).toBe(true);
    expect(within(top).getByText('Share').classList.contains('wide-only')).toBe(true);
    expect(within(top).getByRole('button', { name: 'Open the menu' }).classList.contains('phone-only')).toBe(true);
    await userEvent.click(phoneNew);
    await waitFor(() => expect(router.state.location.pathname).toBe('/'));
  });

  it('closes the phone menu when the page changes', async () => {
    const { router } = await openChat();
    await userEvent.click(screen.getByRole('button', { name: 'Open the menu' }));
    expect(document.querySelector('.app')?.classList.contains('menu')).toBe(true);
    await act(async () => {
      await router.navigate({ to: '/settings' });
    });
    await waitFor(() => expect(document.querySelector('.app')?.classList.contains('menu')).toBe(false));
  });
});
