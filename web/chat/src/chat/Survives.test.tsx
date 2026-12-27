// An answer belongs to the chat, not to the page that shows it: leaving the chat for settings (or
// another chat) and coming back keeps the answer, both while it is still being written and once it
// has finished in the meantime.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { chat, message, renderChat, sse, type Call } from '../test/harness';

afterEach(() => vi.unstubAllGlobals());

const c1 = chat('c_1', { title: 'Trip plan' });
const user = message('m1', 'user', 'Where to go?', null);
const writing = message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] });
const sidebar = () => screen.getByRole('navigation', { name: 'Chats' });

/** A chat whose server stores only what the stream has finished; `stored` changes as it goes. */
async function openChat() {
  const stream = sse();
  const state = { stored: [] as typeof user[], leaf: null as string | null };
  const view = await renderChat('/c/c_1', {
    chats: [c1],
    handler: (c: Call) => {
      if (c.path === '/v1/conversations/c_1' && c.method === 'GET') return [200, { conversation: { ...c1, current_leaf_id: state.leaf }, messages: state.stored }];
      if (c.path === '/v1/conversations/c_1/messages') return stream.response;
      return undefined;
    },
  });
  await userEvent.type(await screen.findByRole('textbox', { name: 'Message' }), 'Where to go?{Enter}');
  await waitFor(() => expect(view.calls.some((c) => c.path === '/v1/conversations/c_1/messages')).toBe(true));
  await act(async () => {
    stream.send({ type: 'message', message_id: 'm1', message: user });
    stream.send({ type: 'message', message_id: 'm2', message: writing });
    stream.send({ type: 'delta', message_id: 'm2', delta: 'Try Porto' });
  });
  // The server has the answer as "still writing", without the text so far.
  state.stored = [user, writing];
  state.leaf = 'm2';
  expect(await screen.findByText('Try Porto')).toBeTruthy();
  return { ...view, stream, state };
}

async function toSettingsAndBack() {
  await userEvent.click(within(sidebar()).getByRole('link', { name: 'Settings' }));
  expect(await screen.findByRole('heading', { name: 'Settings' })).toBeTruthy();
  expect(screen.queryByText('Try Porto')).toBeNull();
}

async function backToChat() {
  await userEvent.click(within(sidebar()).getByRole('link', { name: 'Trip plan' }));
  await screen.findByRole('textbox', { name: 'Message' });
}

describe('an answer and the settings page', () => {
  it('keeps an answer that is still being written, and goes on streaming into it', async () => {
    const { stream, state } = await openChat();
    await toSettingsAndBack();
    await backToChat();
    expect(await screen.findByText('Try Porto')).toBeTruthy();
    // Still the live answer: Stop is offered and the next pieces arrive.
    expect(screen.getByRole('button', { name: 'Stop the answer' })).toBeTruthy();
    expect(screen.queryByText('Still writing this answer…')).toBeNull();
    await act(async () => {
      stream.send({ type: 'delta', message_id: 'm2', delta: ' and Lisbon' });
    });
    expect(await screen.findByText('Try Porto and Lisbon')).toBeTruthy();
    const done = { ...writing, status: 'complete' as const, content: [{ type: 'text' as const, text: 'Try Porto and Lisbon' }] };
    state.stored = [user, done];
    await act(async () => {
      stream.send({ type: 'done', message_id: 'm2', message: done });
      stream.end();
    });
    expect(await screen.findByRole('button', { name: 'Send' })).toBeTruthy();
    expect(screen.getByText('Try Porto and Lisbon')).toBeTruthy();
  });

  it('shows an answer that finished while settings were open', async () => {
    const { stream, state } = await openChat();
    await toSettingsAndBack();
    const done = { ...writing, status: 'complete' as const, content: [{ type: 'text' as const, text: 'Try Porto, then Braga' }] };
    await act(async () => {
      stream.send({ type: 'done', message_id: 'm2', message: done });
      stream.end();
    });
    state.stored = [user, done];
    await backToChat();
    expect(await screen.findByText('Try Porto, then Braga')).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Send' })).toBeTruthy();
  });

  it('keeps the answer while the person looks at another chat', async () => {
    const { stream } = await openChat();
    await userEvent.click(within(sidebar()).getByRole('link', { name: 'New chat' }));
    await screen.findByText(/What can we help with/);
    expect(screen.queryByText('Try Porto')).toBeNull();
    // The new chat page is not busy with the other chat's answer.
    expect(screen.getByRole('button', { name: 'Send' })).toBeTruthy();
    await backToChat();
    expect(await screen.findByText('Try Porto')).toBeTruthy();
    await act(async () => {
      stream.send({ type: 'done', message_id: 'm2', message: { ...writing, status: 'complete', content: [{ type: 'text', text: 'Try Porto' }] } });
      stream.end();
    });
  });
});
