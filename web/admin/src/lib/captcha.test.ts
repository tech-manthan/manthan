import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setBaseForTests } from './base';
import { captchaInfo, forgetCaptchaLoads, loadCaptcha, signupNeedsCaptcha } from './captcha';
import type { AuthConfig } from './api/types';
import { SCRIPT, cfg as baseCfg, fakeTurnstile } from '../test/harness';

function cfg(provider: string, site_key: string | null = 'site-key-1', script_url: string | null = SCRIPT): AuthConfig {
  return baseCfg({ captcha: { provider, site_key, script_url } });
}

beforeEach(() => {
  setBaseForTests('/ui');
  forgetCaptchaLoads();
  document.head.querySelectorAll('script').forEach((s) => s.remove());
});
afterEach(() => {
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
