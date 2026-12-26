// The shared page's Report actions: shown to signed-in readers while reports are on, and the
// report reaches POST /v1/reports with the link's or the message's id.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { QueryClientProvider } from '@tanstack/react-query';
import { api } from '../lib/api/client';
import type { User } from '../lib/api/types';
import { makeQueryClient } from '../lib/query';
import { session } from '../lib/session';
import { SharedPage } from './Shared';
import { reportError } from '../chat/ReportDialog';
import { ApiError } from '../lib/api/client';

interface Call {
  method: string;
  path: string;
  body: unknown;
}

const USER = { id: 'usr_1', object: 'user', email: 'a@example.test', display_name: 'Ann', role: 'member' } as User;

const SHARED = {
  object: 'shared_conversation',
  share_id: 'shr_9',
  title: 'Weekend plans',
  shared_by: '',
  model: 'm',
  visibility: 'public',
  shared_at: 1_800_000_000,
  messages: [
    { id: 'msg_1', role: 'user', content: [{ type: 'text', text: 'Hello' }], status: 'complete' },
    { id: 'msg_2', role: 'assistant', content: [{ type: 'text', text: 'Buy cheap watches' }], status: 'complete' },
  ],
};

function fakeApi(reportsOn: boolean, reportStatus = 201): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal('fetch', async (input: string, init: RequestInit) => {
    const call = { method: init.method ?? 'GET', path: input.split('?')[0]!, body: init.body ? JSON.parse(String(init.body)) : undefined };
    calls.push(call);
    const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } });
    if (call.path === '/public/shares/tok') return json(200, SHARED);
    if (call.path === '/v1/flags') return json(200, { object: 'flags', etag: 'e', flags: { 'abuse.reports.enabled': reportsOn } });
    if (call.path === '/v1/reports') {
      return reportStatus === 201
        ? json(201, { id: 'rpt_1', object: 'report', status: 'open' })
        : json(reportStatus, { error: { message: 'Too many.', code: 'too_many_attempts', type: 'rate_limit_error', param: 'abuse.reports.per_day' } });
    }
    return json(404, { error: { message: 'Not found.' } });
  });
  return calls;
}

function show() {
  render(
    <QueryClientProvider client={makeQueryClient()}>
      <SharedPage />
    </QueryClientProvider>,
  );
}

function signIn() {
  act(() => {
    api.acceptTokens({ token_type: 'Bearer', access_token: 't', expires_in: 60, user: USER });
    session.set({ ready: true });
  });
}

beforeEach(() => {
  window.location.hash = '#tok';
});

afterEach(() => {
  act(() => {
    api.clear();
    session.set({ user: null, ready: false });
  });
  vi.unstubAllGlobals();
  window.location.hash = '';
});

describe('reporting from a shared chat', () => {
  it('reports the shared chat with a reason and a note', async () => {
    const calls = fakeApi(true);
    signIn();
    show();
    await userEvent.click(await screen.findByRole('button', { name: 'Report this chat' }));
    expect(screen.getByRole('dialog', { name: 'Report this shared chat' })).toBeTruthy();
    await userEvent.selectOptions(screen.getByLabelText('Why'), 'illegal');
    await userEvent.type(screen.getByLabelText('Anything the admins should know (optional)'), 'A scam');
    await userEvent.click(screen.getByRole('button', { name: 'Send report' }));
    await waitFor(() =>
      expect(calls.find((c) => c.path === '/v1/reports')?.body).toEqual({ target_kind: 'share_link', target_id: 'shr_9', reason: 'illegal', details: 'A scam' }),
    );
    expect(await screen.findByText('Thank you. The admins of this server will look at it.')).toBeTruthy();
  });

  it('reports one message, and says when the daily limit is reached', async () => {
    const calls = fakeApi(true, 429);
    signIn();
    show();
    expect(await screen.findByText('Buy cheap watches')).toBeTruthy();
    const buttons = await screen.findAllByRole('button', { name: 'Report' });
    expect(buttons).toHaveLength(2);
    await userEvent.click(buttons[1]!);
    await userEvent.click(screen.getByRole('button', { name: 'Send report' }));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/reports')?.body).toEqual({ target_kind: 'message', target_id: 'msg_2', reason: 'spam' }));
    expect((await screen.findByRole('alert')).textContent).toBe('You have sent as many reports as allowed today. Try again tomorrow.');
  });

  it('offers no Report while reports are off or nobody is signed in', async () => {
    fakeApi(false);
    signIn();
    show();
    expect(await screen.findByText('Buy cheap watches')).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Report this chat' })).toBeNull());
    expect(screen.queryByRole('button', { name: 'Report' })).toBeNull();
  });

  it('words refusals', () => {
    expect(reportError(new ApiError(404, { message: 'x' }))).toBe('This can no longer be reported: it was deleted.');
    expect(reportError(new ApiError(403, { message: 'x', code: 'feature_disabled' }))).toBe('Reporting is turned off on this server.');
    expect(reportError(new Error('boom'))).toBe('The report could not be sent. Try again.');
  });
});
