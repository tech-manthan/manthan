import { afterEach, describe, expect, it, vi } from 'vitest';
import { render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../../app/App';
import type { PublicInfo } from '../../lib/api/types';
import { makeQueryClient } from '../../lib/query';
import { expectAccessible } from '../../test/a11y';
import { apiError, cfg, fakeApi, makeUser, renderApp, resetApp, screen, tokens, waitFor, type Handler } from '../../test/harness';
import { highlight, sample, sampleModel } from './samples';

afterEach(() => {
  vi.unstubAllGlobals();
});

const BASE_URL = 'https://models.example.test/v1';

function info(over: Partial<PublicInfo> = {}): PublicInfo {
  return {
    object: 'public_info',
    description: 'Private models for the research group.',
    signup_mode: 'invite_only',
    waitlist_enabled: true,
    base_url: BASE_URL,
    docs_enabled: true,
    show_powered_by: true,
    models: [
      { id: 'alpha-chat', capabilities: ['chat', 'tools'], state: 'ready' },
      { id: 'beta-embed', capabilities: ['embeddings'], state: 'ready' },
      { id: 'gamma-chat', capabilities: ['chat'], state: 'unloaded' },
    ],
    ...over,
  };
}

const front = (i: PublicInfo, extra?: Handler): Handler => (c) => {
  const own = extra?.(c);
  if (own) return own;
  if (c.path === '/public/info') return [200, i];
  if (c.path === '/readyz') return [200, { status: 'ready' }];
  return undefined;
};

describe('front page', () => {
  it('shows the description, models, base URL and status from the server', async () => {
    await renderApp('/welcome', { handler: front(info()) });
    expect(await screen.findByRole('heading', { level: 1, name: 'Manthan' })).toBeTruthy();
    expect(await screen.findByText('Private models for the research group.')).toBeTruthy();
    expect(screen.getByText('alpha-chat')).toBeTruthy();
    expect(screen.getByText('Starts on first request')).toBeTruthy();
    expect(screen.getAllByText(BASE_URL).length).toBeGreaterThan(0);
    expect(await screen.findByText('2 of 3 models ready')).toBeTruthy();
    expect(await screen.findByText('API online')).toBeTruthy();
    expect(screen.getByText('Runs on Manthan')).toBeTruthy();
    expect(screen.getAllByRole('link', { name: 'Docs' }).length).toBeGreaterThan(0);
    // The samples use the server's own base URL and a model it lists.
    expect(screen.getByLabelText('Python example').textContent).toContain(`base_url="${BASE_URL}"`);
    expect(screen.getByLabelText('Python example').textContent).toContain('model="alpha-chat"');
    expectAccessible();
  });

  it('invite only with the waitlist: joins the waitlist from the card', async () => {
    const { calls } = await renderApp('/welcome', { handler: front(info(), (c) => (c.path === '/auth/waitlist' ? [202, { status: 'waitlisted' }] : undefined)) });
    expect(await screen.findByRole('heading', { name: 'Get access' })).toBeTruthy();
    await userEvent.type(screen.getByLabelText('Email'), 'new@x.test');
    await userEvent.click(screen.getByRole('button', { name: 'Join the waitlist' }));
    expect(await screen.findByText(/You are on the waitlist/)).toBeTruthy();
    expect(calls.find((c) => c.path === '/auth/waitlist')?.body).toEqual({ email: 'new@x.test' });
  });

  it('invite only without the waitlist: no form', async () => {
    await renderApp('/welcome', { handler: front(info({ waitlist_enabled: false })) });
    expect(await screen.findByRole('heading', { name: 'Get access' })).toBeTruthy();
    expect(screen.queryByLabelText('Email')).toBeNull();
    for (const l of screen.getAllByRole('link', { name: 'Sign in' })) expect(l.getAttribute('href')).toBe('/ui/login');
  });

  it('approval: request access', async () => {
    await renderApp('/welcome', { handler: front(info({ signup_mode: 'approval' })) });
    expect(await screen.findByRole('heading', { name: 'Request access' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Request access' })).toBeTruthy();
  });

  it('open: links to sign-up', async () => {
    await renderApp('/welcome', { handler: front(info({ signup_mode: 'open', waitlist_enabled: false })) });
    const link = await screen.findByRole('link', { name: 'Create an account' });
    expect(link.getAttribute('href')).toBe('/ui/signup');
  });

  it('with a captcha the card links to the sign-up page instead of posting', async () => {
    await renderApp('/welcome', {
      handler: front(info()),
      config: cfg({ signup_mode: 'invite_only', waitlist_enabled: true, captcha: { provider: 'turnstile', site_key: 'k', script_url: 'https://captcha.example/x.js' } }),
    });
    const link = await screen.findByRole('link', { name: 'Join the waitlist' });
    expect(link.getAttribute('href')).toBe('/ui/signup');
    expect(screen.queryByLabelText('Email')).toBeNull();
  });

  it('hides what the flags turn off: models, docs and the footer line', async () => {
    await renderApp('/welcome', { handler: front(info({ models: undefined, docs_enabled: false, show_powered_by: false, description: '' })) });
    expect(await screen.findByRole('heading', { name: 'Connect' })).toBeTruthy();
    expect(screen.queryByRole('heading', { name: /Models available now/ })).toBeNull();
    expect(screen.queryByRole('link', { name: 'Docs' })).toBeNull();
    expect(screen.queryByText('Runs on Manthan')).toBeNull();
    expect(screen.queryByText('Private models for the research group.')).toBeNull();
    expect(screen.getByLabelText('Python example').textContent).toContain('model="your-model"');
  });

  it('says so when the server has the page turned off', async () => {
    await renderApp('/welcome', { handler: (c) => (c.path === '/public/info' ? apiError(404, 'not_found', 'Not found.') : undefined) });
    expect(await screen.findByText('This page is turned off.')).toBeTruthy();
  });
});

describe('the front door at /', () => {
  function mountAt(path: string, handler: Handler) {
    resetApp();
    window.history.replaceState(null, '', path);
    const calls = fakeApi(handler);
    render(<App queryClient={makeQueryClient()} />);
    return calls;
  }

  it('shows the front page to a visitor who is not signed in, at /', async () => {
    mountAt('/', (c) => {
      if (c.path === '/auth/refresh') return apiError(401, 'invalid_refresh_token', 'No session.');
      if (c.path === '/auth/config') return [200, cfg()];
      if (c.path === '/healthz') return [200, { status: 'ok' }];
      return front(info())(c);
    });
    expect(await screen.findByRole('heading', { level: 1, name: 'Manthan' })).toBeTruthy();
    expect(window.location.pathname).toBe('/');
  });

  it('sends a signed-in user on to the console', async () => {
    const me = makeUser('member');
    const calls = mountAt('/', (c) => {
      if (c.path === '/auth/refresh') return tokens(me);
      if (c.path === '/auth/config') return [200, cfg()];
      if (c.path === '/v1/me/api-keys') return [200, { object: 'list', data: [], has_more: false, last_id: null }];
      return [200, {}];
    });
    await waitFor(() => expect(window.location.pathname).toBe('/ui/keys'));
    expect(calls.some((c) => c.path === '/public/info')).toBe(false);
  });
});

describe('samples', () => {
  it('quote server values so they cannot break the code', () => {
    const py = sample('python', BASE_URL, 'we"ird');
    expect(py).toContain('model="we\\"ird"');
    const sh = sample('curl', "https://x.test/a'b/v1", "it's");
    expect(sh).toContain("curl 'https://x.test/a'\\''b/v1/chat/completions'");
    expect(sh).toContain(`"model":"it'\\''s"`);
  });

  it('colour keywords and strings without building HTML', () => {
    const t = highlight('from openai import OpenAI\nx = "<b>"');
    expect(t.filter((x) => x.kind === 'kw').map((x) => x.text)).toEqual(['from', 'import']);
    expect(t.find((x) => x.kind === 'str')?.text).toBe('"<b>"');
    expect(t.map((x) => x.text).join('')).toBe('from openai import OpenAI\nx = "<b>"');
  });

  it('pick a ready chat model for the samples', () => {
    expect(sampleModel(info().models)).toBe('alpha-chat');
    expect(sampleModel([{ id: 'e', capabilities: ['embeddings'], state: 'ready' }])).toBe('your-model');
    expect(sampleModel(undefined)).toBe('your-model');
  });
});
