// A project page: its chats, renaming it, its instructions, shared files, who can see it, and
// deleting it.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { apiError, chat, list, renderChat, type Call, type ChatServer } from '../test/harness';

afterEach(() => vi.unstubAllGlobals());

const project = { id: 'prj_1', object: 'project', name: 'Holidays', instructions: '', file_ids: [] as string[], org_id: null as string | null, created_at: 1, updated_at: 1 };

function open(over: Partial<typeof project> = {}, s: Partial<ChatServer> & { handler?: (c: Call) => [number, unknown] | undefined } = {}) {
  const p = { ...project, ...over };
  return renderChat('/p/prj_1', {
    flags: { 'chat.projects.enabled': true, ...s.flags },
    handler: (c) => {
      const own = s.handler?.(c);
      if (own) return own;
      if (c.path === '/v1/projects/prj_1' && c.method === 'GET') return [200, p];
      if (c.path === '/v1/projects/prj_1' && c.method === 'PATCH') return [200, { ...p, ...(c.body as object) }];
      if (c.path === '/v1/projects' && c.method === 'GET') return list([p]);
      if (c.path === '/v1/conversations' && c.query.get('project_id') === 'prj_1') return list([chat('c_5', { title: 'Flights', project_id: 'prj_1' })]);
      return undefined;
    },
  });
}

describe('a project', () => {
  it('lists its chats and starts a new chat in it', async () => {
    const { router } = await open();
    const chats = await screen.findByRole('region', { name: 'Chats in this project' });
    expect(await within(chats).findByRole('link', { name: /Flights/ })).toBeTruthy();
    await userEvent.click(screen.getByRole('link', { name: 'New chat in project' }));
    await waitFor(() => expect(router.state.location.search).toEqual({ project: 'prj_1' }));
  });

  it('renames the project with Enter', async () => {
    const { calls } = await open();
    const name = (await screen.findByRole('textbox', { name: 'Project name' })) as HTMLInputElement;
    await waitFor(() => expect(name.value).toBe('Holidays'));
    await userEvent.clear(name);
    await userEvent.type(name, 'Summer{Enter}');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ name: 'Summer' }));
  });

  it('edits and saves the instructions; Cancel sends nothing', async () => {
    const { calls } = await open();
    expect(await screen.findByText('Every chat in this project gets these instructions. None yet.')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Edit' }));
    await userEvent.type(screen.getByRole('textbox', { name: 'Project instructions' }), 'Budget trips.');
    await userEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(calls.some((c) => c.method === 'PATCH')).toBe(false);
    await userEvent.click(screen.getByRole('button', { name: 'Edit' }));
    const box = screen.getByRole('textbox', { name: 'Project instructions' });
    await userEvent.clear(box);
    await userEvent.type(box, 'Budget trips.');
    await userEvent.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')?.body).toEqual({ instructions: 'Budget trips.' }));
  });

  it('adds a shared file through the Files API while uploads are on, and removes one', async () => {
    const { calls } = await open(
      { file_ids: ['file_1'] },
      {
        flags: { 'chat.uploads.enabled': true },
        handler: (c) => {
          if (c.path === '/v1/files/file_1') return [200, { id: 'file_1', object: 'file', bytes: 9, filename: 'budget.csv', purpose: 'user_data', created_at: 1 }];
          if (c.path === '/v1/files' && c.method === 'POST') return [200, { id: 'file_2', object: 'file', bytes: 3, filename: 'map.txt', purpose: 'user_data', created_at: 1 }];
          if (c.path === '/v1/projects/prj_1/files' && c.method === 'POST') return [200, project];
          if (c.path === '/v1/projects/prj_1/files/file_1' && c.method === 'DELETE') return [200, project];
          return undefined;
        },
      },
    );
    expect(await screen.findByText('budget.csv')).toBeTruthy();
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['abc'], 'map.txt'));
    await waitFor(() => expect(calls.find((c) => c.path === '/v1/projects/prj_1/files' && c.method === 'POST')?.body).toEqual({ file_id: 'file_2' }));
    await userEvent.click(screen.getByRole('button', { name: 'Remove budget.csv' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/projects/prj_1/files/file_1')).toBe(true));
  });

  it('says when a file could not be added, and when a shared file is gone', async () => {
    await open(
      { file_ids: ['file_gone'] },
      {
        flags: { 'chat.uploads.enabled': true },
        handler: (c) => {
          if (c.path === '/v1/files/file_gone') return apiError(404, 'not_found', 'Not found.');
          if (c.path === '/v1/files' && c.method === 'POST') return apiError(413, 'file_too_large', 'That file is too large.');
          return undefined;
        },
      },
    );
    expect(await screen.findByText('File no longer available')).toBeTruthy();
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['abc'], 'big.bin'));
    expect(await screen.findByText('That file is too large.')).toBeTruthy();
  });

  it('has no Add files while uploads are off', async () => {
    await open();
    await screen.findByText('No files yet.');
    expect(screen.queryByRole('button', { name: 'Add files' })).toBeNull();
  });

  it('says who can see it', async () => {
    await open({ org_id: 'org_1' });
    expect(await screen.findByText(/owners and admins of your organisation/)).toBeTruthy();
  });

  it('deletes the project only after confirming, and goes to a new chat', async () => {
    const confirm = vi.fn(() => false);
    vi.stubGlobal('confirm', confirm);
    const { calls, router } = await open({}, { handler: (c) => (c.method === 'DELETE' ? [204, null] : undefined) });
    await userEvent.click(await screen.findByRole('button', { name: 'Delete project' }));
    expect(calls.some((c) => c.method === 'DELETE')).toBe(false);
    confirm.mockReturnValue(true);
    await userEvent.click(screen.getByRole('button', { name: 'Delete project' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/projects/prj_1')).toBe(true));
    await waitFor(() => expect(router.state.location.pathname).toBe('/'));
  });

  it('says when the project cannot be opened', async () => {
    await renderChat('/p/prj_x', { handler: (c) => (c.path === '/v1/projects/prj_x' ? apiError(404, 'not_found', 'Not found.') : undefined) });
    expect(await screen.findByText('This project does not exist, or you can no longer open it.')).toBeTruthy();
  });
});
