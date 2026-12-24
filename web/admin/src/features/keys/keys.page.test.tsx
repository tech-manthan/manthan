import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { key } from '../../test/fixtures';

afterEach(() => vi.unstubAllGlobals());

const created = { ...key({ id: 'key_2', name: 'CI' }), key: 'mk_live_abSECRET' };

function handler(keys = [key()], onCreate: (c: Call) => [number, unknown] = () => [201, created]) {
  return (c: Call): [number, unknown] | undefined => {
    if (c.path === '/v1/me/api-keys' && c.method === 'GET') return list(keys);
    if (c.path === '/v1/me/api-keys' && c.method === 'POST') return onCreate(c);
    if (c.path.startsWith('/v1/me/api-keys/') && c.method === 'DELETE') return [204, null];
    if (c.path === '/v1/models') return list([{ id: 'chat-small', object: 'model' }]);
    return undefined;
  };
}

describe('keys page', () => {
  it('lists keys with plain-language scopes and connection details', async () => {
    await renderApp('/keys', { user: makeUser('member'), handler: handler() });
    expect(await screen.findByText('Laptop')).toBeTruthy();
    expect(screen.getByText('Models')).toBeTruthy();
    expect(screen.getByText(`${window.location.origin}/v1`)).toBeTruthy();
    expect(await screen.findByText('chat-small')).toBeTruthy();
  });

  it('creates a key and shows it once, done only after saying it is saved', async () => {
    const { calls } = await renderApp('/keys', { user: makeUser('member'), handler: handler() });
    await userEvent.click(await screen.findByRole('button', { name: 'Create a key' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'CI');
    await userEvent.click(screen.getByRole('button', { name: 'Create key' }));
    expect((await screen.findByTestId('new-key')).textContent).toBe('mk_live_abSECRET');
    const done = screen.getByRole('button', { name: 'Done' });
    expect((done as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(screen.getByRole('checkbox', { name: /saved this key/ }));
    expect((done as HTMLButtonElement).disabled).toBe(false);
    expect(calls.find((c) => c.method === 'POST')?.body).toMatchObject({ name: 'CI', expires_in_days: 90 });
  });

  it('asks for the password again when the server wants re-authentication', async () => {
    let n = 0;
    const { calls } = await renderApp('/keys', {
      user: makeUser('member'),
      handler: handler([key()], () => (++n === 1 ? apiError(403, 'reauthentication_required', 'Sign in again.') : [201, created])),
    });
    await userEvent.click(await screen.findByRole('button', { name: 'Create a key' }));
    await userEvent.type(screen.getByLabelText(/^Name/), 'CI');
    await userEvent.click(screen.getByRole('button', { name: 'Create key' }));
    await userEvent.type(await screen.findByLabelText('Your password'), 'pw');
    await userEvent.click(screen.getByRole('button', { name: 'Create key' }));
    await screen.findByTestId('new-key');
    expect(calls.filter((c) => c.method === 'POST').at(-1)?.body).toMatchObject({ current_password: 'pw' });
  });

  it('revokes after confirming', async () => {
    const { calls } = await renderApp('/keys', { user: makeUser('member'), handler: handler() });
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke key Laptop' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke key' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/v1/me/api-keys/key_1')).toBe(true));
  });

  it('shows an empty state', async () => {
    await renderApp('/keys', { user: makeUser('member'), handler: handler([]) });
    expect(await screen.findByRole('heading', { name: 'No keys yet' })).toBeTruthy();
  });
});
