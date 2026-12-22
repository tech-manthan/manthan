import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from './base';
import { captchaInfo, forgetCaptchaLoads, loadCaptcha, signupNeedsCaptcha, type TurnstileApi } from './captcha';
import { session } from './session.svelte';
import type { AuthConfig } from './api/types';
import { apiError, byText, fakeApi, makeUser, render, setValue, settle, submit } from '../test/harness';
import Login from '../pages/Login.svelte';
import Signup from '../pages/Signup.svelte';

const SCRIPT = 'https://captcha.example/turnstile/v0/api.js?render=explicit';

function cfg(provider: string, site_key: string | null = 'site-key-1', script_url: string | null = SCRIPT): AuthConfig {
  return {
    signup_mode: 'open', invites_enabled: true, waitlist_enabled: false, password_login: true,
    email_verification_required: false, password_min_length: 8, password_max_length: 128,
    captcha: { provider, site_key, script_url }, device_flow: true,
  };
}

/** A fake Turnstile: render() immediately reports a token. */
function fakeTurnstile(): { api: TurnstileApi; renders: string[] } {
  const renders: string[] = [];
  const api: TurnstileApi = {
    render: (_el, opts) => {
      renders.push(opts.sitekey);
      opts.callback(`tok-${renders.length}`);
      return `w${renders.length}`;
    },
    reset: () => {},
    remove: () => {},
  };
  return { api, renders };
}

let view: ReturnType<typeof render> | null = null;
beforeEach(() => {
  setBaseForTests('/ui');
  forgetCaptchaLoads();
  document.head.querySelectorAll('script').forEach((s) => s.remove());
});
afterEach(() => {
  view?.destroy();
  view = null;
  session.user = null;
  delete window.turnstile;
  vi.unstubAllGlobals();
});

describe('captchaInfo', () => {
  it('needs both the site key and an absolute https script URL', () => {
    expect(captchaInfo(cfg('turnstile'), 'https:')).toEqual({ siteKey: 'site-key-1', scriptUrl: SCRIPT });
    expect(captchaInfo(cfg('off'), 'https:')).not.toBeNull(); // a login may still ask for one
    expect(captchaInfo(cfg('off', null, null), 'https:')).toBeNull();
    expect(captchaInfo(cfg('turnstile', 'k', null), 'https:')).toBeNull();
    for (const bad of ['/local.js', 'javascript:alert(1)', 'http://captcha.example/a.js', 'https://u:p@captcha.example/a.js', 'not a url']) {
      expect(captchaInfo(cfg('turnstile', 'k', bad), 'https:'), bad).toBeNull();
    }
    expect(captchaInfo(cfg('turnstile', 'k', 'http://127.0.0.1:9/a.js'), 'http:')).not.toBeNull();
    expect(signupNeedsCaptcha(cfg('off'))).toBe(false);
    expect(signupNeedsCaptcha(cfg('turnstile'))).toBe(true);
  });
});

describe('loadCaptcha', () => {
  // happy-dom does not fetch scripts: capture the element instead of inserting it.
  function captureScripts(): HTMLScriptElement[] {
    const seen: HTMLScriptElement[] = [];
    vi.spyOn(document.head, 'appendChild').mockImplementation(<T extends Node>(n: T): T => {
      seen.push(n as unknown as HTMLScriptElement);
      return n;
    });
    return seen;
  }

  it('loads the script from exactly the URL the server reports, once', async () => {
    const scripts = captureScripts();
    const p = loadCaptcha(SCRIPT);
    const again = loadCaptcha(SCRIPT);
    expect(scripts).toHaveLength(1);
    expect(scripts[0]?.getAttribute('src')).toBe(SCRIPT);
    window.turnstile = fakeTurnstile().api;
    scripts[0]?.dispatchEvent(new Event('load'));
    await expect(p).resolves.toBe(window.turnstile);
    expect(again).toBe(p);
  });

  it('rejects when the script fails to load', async () => {
    const scripts = captureScripts();
    const p = loadCaptcha(SCRIPT);
    scripts[0]?.dispatchEvent(new Event('error'));
    await expect(p).rejects.toThrow('could not be loaded');
  });
});

describe('pages with a captcha', () => {
  it('sign-up without a captcha loads no script and sends no token', async () => {
    const calls = fakeApi((c) => {
      if (c.path === '/auth/config') return [200, cfg('off', null, null)];
      if (c.path === '/auth/signup') return [202, { status: 'waitlisted' }];
      return undefined;
    });
    view = render(Signup);
    await settle();
    expect(document.querySelectorAll('script')).toHaveLength(0);
    expect(view.target.querySelector('[data-testid="captcha-box"]')).toBeNull();
    setValue(view.target.querySelector('#su-email'), 'a@x.test');
    setValue(view.target.querySelector('#su-password'), 'long-enough-pw');
    submit(view.target.querySelector('#su-email')?.closest('form'));
    await settle();
    expect(calls.find((c) => c.path === '/auth/signup')?.body).not.toHaveProperty('captcha_token');
  });

  it('sign-up with a captcha waits for the token and sends it', async () => {
    const t = fakeTurnstile();
    window.turnstile = t.api;
    const calls = fakeApi((c) => {
      if (c.path === '/auth/config') return [200, cfg('turnstile')];
      if (c.path === '/auth/signup') return [202, { status: 'waitlisted' }];
      return undefined;
    });
    view = render(Signup);
    await settle();
    expect(t.renders).toEqual(['site-key-1']);
    setValue(view.target.querySelector('#su-email'), 'a@x.test');
    setValue(view.target.querySelector('#su-password'), 'long-enough-pw');
    submit(view.target.querySelector('#su-email')?.closest('form'));
    await settle();
    expect(calls.find((c) => c.path === '/auth/signup')?.body).toMatchObject({ captcha_token: 'tok-1' });
  });

  it('login shows the captcha after captcha_failed and sends a fresh token on the next try', async () => {
    const t = fakeTurnstile();
    window.turnstile = t.api;
    let logins = 0;
    const calls = fakeApi((c) => {
      if (c.path === '/auth/config') return [200, cfg('off')];
      if (c.path === '/auth/login') {
        logins += 1;
        if (logins === 1) return apiError(400, 'captcha_failed', 'CAPTCHA required.');
        return [200, { token_type: 'Bearer', access_token: 'a', expires_in: 900, csrf_token: 'c', user: makeUser('member') }];
      }
      return undefined;
    });
    view = render(Login);
    await settle();
    expect(view.target.querySelector('[data-testid="captcha-box"]')).toBeNull();
    setValue(view.target.querySelector('#login-email'), 'a@x.test');
    setValue(view.target.querySelector('#login-password'), 'pw');
    submit(view.target.querySelector('#login-email')?.closest('form'));
    await settle();
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('CAPTCHA check was missing or not accepted');
    expect(view.target.querySelector('[data-testid="captcha-box"]')).not.toBeNull();
    expect(calls.filter((c) => c.path === '/auth/login')[0]?.body).not.toHaveProperty('captcha_token');
    setValue(view.target.querySelector('#login-password'), 'pw');
    byText(view.target, 'button', 'Sign in').click();
    submit(view.target.querySelector('#login-email')?.closest('form'));
    await settle();
    expect(calls.filter((c) => c.path === '/auth/login').at(-1)?.body).toMatchObject({ captcha_token: 'tok-1' });
  });

  it('login says so when the server wants a captcha but reports none', async () => {
    fakeApi((c) => {
      if (c.path === '/auth/config') return [200, cfg('off', null, null)];
      if (c.path === '/auth/login') return apiError(400, 'captcha_failed', 'CAPTCHA required.');
      return undefined;
    });
    view = render(Login);
    await settle();
    setValue(view.target.querySelector('#login-email'), 'a@x.test');
    setValue(view.target.querySelector('#login-password'), 'pw');
    submit(view.target.querySelector('#login-email')?.closest('form'));
    await settle();
    expect(view.target.querySelector('[role="alert"]')?.textContent).toContain('none is configured');
    expect(document.querySelectorAll('script')).toHaveLength(0);
  });
});
