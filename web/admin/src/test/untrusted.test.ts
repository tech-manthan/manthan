// Fields that come from other people or from the server (names, model names, error text,
// client ids) are rendered as text, never as markup (threat model: stored XSS in the UI).
import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { list, makeUser, renderApp, screen, type Call } from './harness';
import { audit, key, model, stats } from './fixtures';

afterEach(() => vi.unstubAllGlobals());

const EVIL = '<img src=x onerror="window.__pwned=1"><b>bold</b>';

function noMarkup(): void {
  expect(document.querySelector('img[src="x"]')).toBeNull();
  expect(document.querySelector('b')).toBeNull();
  expect((window as { __pwned?: number }).__pwned).toBeUndefined();
}

describe('untrusted fields', () => {
  it('ui_renders_untrusted_fields_as_text', async () => {
    const user = makeUser('admin', { display_name: EVIL });
    const handler = (c: Call): [number, unknown] | undefined => {
      if (c.path === '/admin/models') return list([model(EVIL, { state: 'error', last_error: EVIL })]);
      if (c.path === '/admin/stats') return [200, stats];
      if (c.path === '/admin/usage') return list([]);
      if (c.path === '/admin/audit') return list([audit({ action: EVIL, actor_user_id: EVIL })]);
      if (c.path === '/admin/invites') return list([]);
      if (c.path === '/v1/me/api-keys') return list([key({ name: EVIL })]);
      if (c.path === '/v1/models') return list([{ id: EVIL, object: 'model' }]);
      if (c.path === '/v1/me') return [200, user];
      if (c.path === '/v1/me/invites') return list([]);
      if (c.path === '/auth/device/lookup') return [200, { user_code: 'WDJB-MJHT', client_id: EVIL, status: 'pending', ip: EVIL, created_at: 1, expires_at: 2 }];
      return undefined;
    };

    const a = await renderApp('/admin', { user, handler });
    expect((await screen.findAllByText(EVIL)).length).toBeGreaterThan(0);
    noMarkup();
    a.unmount();

    const b = await renderApp('/keys', { user, handler });
    expect((await screen.findAllByText(EVIL)).length).toBeGreaterThan(0);
    noMarkup();
    b.unmount();

    const c = await renderApp('/account', { user, handler });
    expect((await screen.findAllByText(new RegExp(EVIL.slice(0, 10).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')))).length).toBeGreaterThan(0);
    noMarkup();
    c.unmount();

    await renderApp('/device', { user: makeUser('member'), handler });
    await userEvent.type(await screen.findByLabelText('Code'), 'WDJB-MJHT');
    await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
    expect((await screen.findAllByText(EVIL)).length).toBeGreaterThan(0);
    noMarkup();
  });
});
