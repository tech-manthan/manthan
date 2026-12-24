import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import { audit } from '../../test/fixtures';
import type { FlagView } from '../../lib/api/types';

afterEach(() => vi.unstubAllGlobals());

const me = makeUser('admin');
const f = (key: string, over: Partial<FlagView> = {}): FlagView => ({
  key, type: 'bool', default: false, value: false, source: 'default', override: null, scopes: ['global'], client_visible: false,
  restart_required: false, pending_restart: false, description: '', ...over,
});
const vision = f('features.vision', { scopes: ['global', 'role', 'plan', 'user', 'percent'], description: 'Images in chat.', rules: [] });
const FLAGS: FlagView[] = [
  f('ops.maintenance.enabled'),
  f('ops.maintenance.message', { type: 'string', default: 'Down.', value: 'Down.' }),
  f('privacy.log_prompts'),
  f('privacy.usage_retention_days', { type: 'int', default: 90, value: 90 }),
  f('privacy.audit_retention_days', { type: 'int', default: 365, value: 365, source: 'file' }),
  f('auth.signup.mode', { type: 'enum', allowed: ['open', 'closed'], default: 'closed', value: 'closed' }),
  vision,
];

function server(extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    if (c.path === '/admin/flags') return list(FLAGS);
    const m = /^\/admin\/flags\/([^/]+)$/.exec(c.path);
    if (m && c.method === 'GET') {
      const hit = FLAGS.find((x) => x.key === m[1]);
      return hit ? [200, hit] : apiError(404, 'flag_not_found', 'No such flag.');
    }
    if (/\/history$/.test(c.path)) return list([]);
    if (c.path === '/admin/stats') return [200, { version: '0.1.0', uptime_s: 60 }];
    if (c.path === '/admin/users') return list([]);
    return undefined;
  };
}

describe('settings', () => {
  it('turns maintenance mode on with an override, and shows where each value comes from', async () => {
    const { calls } = await renderApp('/admin/settings', { user: me, handler: server((c) => (c.method === 'PUT' ? [200, { ...FLAGS[0], value: true, source: 'override' }] : undefined)) });
    await userEvent.click(await screen.findByRole('switch', { name: 'Maintenance mode' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')).toMatchObject({ path: '/admin/flags/ops.maintenance.enabled/override', body: { value: true } }));
    expect(screen.getAllByText('Config file').length).toBeGreaterThan(0);
    expectAccessible();
  });

  it('refuses a bad number before sending', async () => {
    const { calls } = await renderApp('/admin/settings', { user: me, handler: server() });
    const input = await screen.findByLabelText('Keep request records for, days');
    await userEvent.clear(input);
    await userEvent.type(input, 'ninety');
    await userEvent.click(input.closest('form')!.querySelector('button[type="submit"]')!);
    expect((await screen.findByRole('alert')).textContent).toContain('whole number');
    expect(calls.some((c) => c.method === 'PUT')).toBe(false);
  });

  it('says when this server does not have a setting', async () => {
    await renderApp('/admin/settings/sign-in', { user: me, handler: server() });
    expect((await screen.findAllByText('This server does not have this setting.')).length).toBeGreaterThan(0);
  });

  it('filters the flag list by text, type and changed', async () => {
    await renderApp('/admin/settings/flags', { user: me, handler: server() });
    expect(await screen.findByText(`Showing ${FLAGS.length} of ${FLAGS.length} flags`)).toBeTruthy();
    await userEvent.type(screen.getByLabelText('Search flags'), 'images');
    expect(screen.getByText('Showing 1 of 7 flags')).toBeTruthy();
    await userEvent.clear(screen.getByLabelText('Search flags'));
    await userEvent.click(screen.getByRole('checkbox', { name: 'Only changed' }));
    expect(screen.getByText('Showing 1 of 7 flags')).toBeTruthy();
    expect(screen.getByRole('link', { name: 'privacy.audit_retention_days' })).toBeTruthy();
    expectAccessible();
  });

  it('leaves priority out of a new rule when the field is cleared', async () => {
    const { calls } = await renderApp('/admin/settings/flags/features.vision', {
      user: me,
      handler: server((c) =>
        c.method === 'POST' && c.path === '/admin/flags/features.vision/rules'
          ? [201, { id: 'rul_1', flag: vision.key, priority: 100, match: { roles: ['admin'] }, value: true, enabled: true, description: '', source: 'db', created_by: null, created_at: 1, updated_at: 1 }]
          : undefined,
      ),
    });
    await userEvent.click(await screen.findByRole('checkbox', { name: 'Admins' }));
    await userEvent.clear(screen.getByLabelText(/^Priority/));
    await userEvent.click(screen.getByRole('button', { name: 'Add rule' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'POST')).toBeDefined());
    const post = calls.find((c) => c.method === 'POST')!;
    expect(post.body).toEqual({ match: { roles: ['admin'] }, value: true, enabled: true, description: '' });
    expect(JSON.stringify(post.body)).not.toContain('null');
  });

  it('applies and removes an override on the detail page', async () => {
    const withOverride = { ...vision, value: true, source: 'override' as const, override: { value: true, note: 'x', updated_by: null, updated_at: 1 } };
    let now: FlagView = vision;
    const { calls } = await renderApp('/admin/settings/flags/features.vision', {
      user: me,
      handler: server((c) => {
        if (c.path !== '/admin/flags/features.vision' && c.path !== '/admin/flags/features.vision/override') return undefined;
        if (c.method === 'PUT') now = withOverride;
        if (c.method === 'DELETE') now = vision;
        return [200, now];
      }),
    });
    await userEvent.selectOptions(await screen.findByLabelText('Value', { selector: '#ov-value' }), 'true');
    await userEvent.click(screen.getByRole('button', { name: 'Apply override' }));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')?.body).toEqual({ value: true, note: 'Changed in the web UI' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Remove the override' }));
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/admin/flags/features.vision/override')).toBe(true));
  });

  it('refuses a dot-only key without calling the server', async () => {
    // The router resolves a `..` segment before any page sees it; keys with empty segments reach
    // the page and are refused there.
    const a = await renderApp('/admin/settings/flags/%2E%2E', { user: me, handler: server() });
    await waitFor(() => expect(a.history.location.pathname).toBe('/ui/admin/settings'));
    expect(a.calls.some((c) => c.path.startsWith('/admin/flags/') && c.path.includes('..'))).toBe(false);
    a.unmount();
    const { calls } = await renderApp('/admin/settings/flags/auth..mode', { user: me, handler: server() });
    expect((await screen.findByRole('alert')).textContent).toContain('not a valid flag key');
    expect(calls.some((c) => c.path.startsWith('/admin/flags/auth'))).toBe(false);
  });

  it('"Load more" pages the audit log through the submitted filter, and shows details as text', async () => {
    let n = 0;
    const { calls } = await renderApp('/admin/settings/audit', {
      user: me,
      handler: server((c) => {
        if (c.path === '/admin/audit') {
          n += 1;
          return list([audit({ id: `aud_${n}`, details: { note: '<b>x</b>' } })], true, `aud_${n}`);
        }
        return undefined;
      }),
    });
    await screen.findAllByTestId('audit-row');
    await userEvent.selectOptions(screen.getByLabelText('What'), 'auth.');
    await userEvent.click(screen.getByRole('button', { name: 'Show' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/admin/audit').at(-1)?.query.get('action')).toBe('auth.'));
    await userEvent.selectOptions(screen.getByLabelText('What'), 'flag.');
    await userEvent.click(screen.getByRole('button', { name: 'Load more' }));
    await waitFor(() => expect(calls.filter((c) => c.path === '/admin/audit').at(-1)?.query.get('after')).toBeTruthy());
    expect(calls.filter((c) => c.path === '/admin/audit').at(-1)?.query.get('action')).toBe('auth.');
    await userEvent.click(screen.getAllByRole('button', { name: /^Details of/ })[0]!);
    expect((await screen.findByTestId('audit-json')).textContent).toContain('<b>x</b>');
    expect(document.querySelector('b')).toBeNull();
  });

  it('previews a theme in both modes and keeps saving for the server change', async () => {
    await renderApp('/admin/settings/appearance', { user: me, handler: server() });
    const name = await screen.findByLabelText(/^Product name/);
    await userEvent.clear(name);
    await userEvent.type(name, 'Team AI');
    const code = screen.getByLabelText('Accent colour code');
    await userEvent.clear(code);
    await userEvent.type(code, '#2255CC');
    expect(screen.getByTestId('preview-light').textContent).toContain('Team AI');
    expect(screen.getByTestId('preview-dark').style.getPropertyValue('--accent')).toBe('#2255CC');
    expect((screen.getByRole('button', { name: 'Save' }) as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(screen.getByRole('button', { name: 'Try it in this tab' }));
    await waitFor(() => expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#2255CC'));
    expect(document.title).toBe('Team AI');
    await userEvent.click(screen.getByRole('button', { name: 'Stop trying it' }));
    await waitFor(() => expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#FF5B1F'));
    expectAccessible();
  });

  const smtpStatus = {
    mailer: 'smtp', from: 'Manthan <no-reply@example.test>', reply_to: null, host: 'smtp.example.test', port: 587, tls: 'starttls',
    authenticated: true, html: true, sent: 3, failed: 1, last_success_at: 1797638400, last_failure_at: 1797638500, last_error: 'auth',
  };

  it('shows the mailer and sends a test email to yourself', async () => {
    const { calls } = await renderApp('/admin/settings/email', {
      user: me,
      handler: server((c) => {
        if (c.path === '/admin/email/status') return [200, smtpStatus];
        if (c.path === '/admin/email/test') return [200, { sent: true, to: 'me@x.test', error: null, hint: null }];
        return undefined;
      }),
    });
    expect(await screen.findByText('smtp.example.test:587')).toBeTruthy();
    expect(screen.getByText('3 sent, 1 failed')).toBeTruthy();
    expect(screen.getByText(/refused the username or password/)).toBeTruthy();
    expect(document.body.textContent).not.toContain('password":');
    await userEvent.click(screen.getByRole('button', { name: 'Send test email' }));
    expect((await screen.findByText(/accepted a test message/)).textContent).toContain('me@x.test');
    const sent = calls.find((c) => c.path === '/admin/email/test');
    expect(sent).toMatchObject({ method: 'POST', body: {} });
    expectAccessible();
  });

  it('explains a refused test email and checks the address first', async () => {
    const { calls } = await renderApp('/admin/settings/email', {
      user: me,
      handler: server((c) => {
        if (c.path === '/admin/email/status') return [200, smtpStatus];
        if (c.path === '/admin/email/test') {
          return [200, { sent: false, to: 'ops@example.test', error: 'rejected', hint: 'Check that the From address is verified.' }];
        }
        return undefined;
      }),
    });
    const input = await screen.findByLabelText('Send to');
    await userEvent.type(input, 'not an address');
    await userEvent.click(screen.getByRole('button', { name: 'Send test email' }));
    expect(await screen.findByText(/Enter an email address/)).toBeTruthy();
    expect(input.getAttribute('aria-invalid')).toBe('true');
    expect(calls.some((c) => c.path === '/admin/email/test')).toBe(false);
    await userEvent.clear(input);
    await userEvent.type(input, 'ops@example.test');
    await userEvent.click(screen.getByRole('button', { name: 'Send test email' }));
    const alert = await screen.findByText(/refused the message/);
    expect(alert.textContent).toContain('Check that the From address is verified.');
    expect(calls.find((c) => c.path === '/admin/email/test')).toMatchObject({ body: { to: 'ops@example.test' } });
  });

  it('says the log mailer sends nothing', async () => {
    await renderApp('/admin/settings/email', {
      user: me,
      handler: server((c) => {
        if (c.path === '/admin/email/status') return [200, { ...smtpStatus, mailer: 'log', host: null, port: null, tls: null, last_failure_at: null, last_error: null }];
        if (c.path === '/admin/email/test') return [200, { sent: true, to: 'me@x.test' }];
        return undefined;
      }),
    });
    expect(await screen.findByText(/nothing is sent/)).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Send test email' }));
    expect((await screen.findByText(/The log mailer sends nothing/)).textContent).toContain('me@x.test');
  });
});
