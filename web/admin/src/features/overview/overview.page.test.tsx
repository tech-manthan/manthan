import { afterEach, describe, expect, it, vi } from 'vitest';
import { list, makeUser, renderApp, screen, type Call } from '../../test/harness';
import { audit, model, stats } from '../../test/fixtures';

afterEach(() => vi.unstubAllGlobals());

function handler(models = [model('chat-small')]) {
  return (c: Call): [number, unknown] | undefined => {
    if (c.path === '/admin/models') return list(models);
    if (c.path === '/admin/stats') return [200, stats];
    if (c.path === '/admin/usage') return list([{ bucket: 'chat-small', requests: 1000, prompt_tokens: 9000, completion_tokens: 3000, errors: 2, cancelled: 0, rejected: 0 }]);
    if (c.path === '/admin/audit') return list([audit()]);
    if (c.path === '/admin/invites') return list([]);
    return undefined;
  };
}

describe('overview', () => {
  it('shows the headline, the live plate and today’s numbers', async () => {
    await renderApp('/admin', { user: makeUser('admin'), handler: handler() });
    expect(await screen.findByRole('heading', { name: 'One model is loaded and answering.' })).toBeTruthy();
    expect(screen.getAllByTestId('lane')).toHaveLength(1);
    expect(await screen.findByText('1,284')).toBeTruthy();
    expect(await screen.findByText('12k')).toBeTruthy();
    expect(await screen.findByText('0.2%')).toBeTruthy();
  });

  it('lists the setup steps with what is done', async () => {
    await renderApp('/admin', { user: makeUser('admin'), handler: handler() });
    expect((await screen.findByTestId('step-model')).className).toContain('done');
    expect(screen.getByTestId('step-invite').className).toContain('done');
    expect(screen.getByTestId('step-email').className).not.toContain('done');
  });

  it('writes today’s log in plain words', async () => {
    await renderApp('/admin', { user: makeUser('admin'), handler: handler() });
    expect(await screen.findByText('Created an API key')).toBeTruthy();
    expect(screen.getByText('You')).toBeTruthy();
  });

  it('warns when a model is down', async () => {
    await renderApp('/admin', { user: makeUser('admin'), handler: handler([model('chat-small', { state: 'error', last_error: 'backend exited' })]) });
    expect((await screen.findByRole('alert')).textContent).toContain('can’t reach');
  });

  it('says when there are no models', async () => {
    await renderApp('/admin', { user: makeUser('admin'), handler: handler([]) });
    expect(await screen.findByTestId('no-models')).toBeTruthy();
  });
});
