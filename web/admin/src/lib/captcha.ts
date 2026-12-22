// CAPTCHA widget loading (Cloudflare Turnstile, explicit rendering).
//
// The script is loaded only when the server reports one in `GET /auth/config`
// (`captcha.script_url`), from exactly that URL; the gateway then allows its origin in the
// SPA CSP (`script-src`, `frame-src`). Nothing is loaded while no captcha is configured, so the
// page keeps working under the strict CSP. The token goes into `captcha_token`.
import type { AuthConfig } from './api/types';

export interface CaptchaInfo {
  siteKey: string;
  scriptUrl: string;
}

/** Widget API of Turnstile with `render=explicit`. */
export interface TurnstileApi {
  render(
    el: HTMLElement,
    opts: {
      sitekey: string;
      callback: (token: string) => void;
      'expired-callback'?: () => void;
      'error-callback'?: () => void;
    },
  ): string | undefined;
  reset(id?: string): void;
  remove(id?: string): void;
}

declare global {
  interface Window {
    turnstile?: TurnstileApi;
  }
}

/**
 * The widget to load, if any. The script URL must be an absolute https URL (plain http only
 * when the page itself is on loopback http), so a bad value can never load a script from a
 * relative or `javascript:` URL.
 */
export function captchaInfo(cfg: AuthConfig | null | undefined, pageProtocol: string = location.protocol): CaptchaInfo | null {
  const key = cfg?.captcha.site_key;
  const url = cfg?.captcha.script_url;
  if (!key || !url) return null;
  let parsed: URL;
  try {
    parsed = new URL(url);
  } catch {
    return null;
  }
  const okScheme = parsed.protocol === 'https:' || (parsed.protocol === 'http:' && pageProtocol === 'http:');
  if (!okScheme || parsed.username || parsed.password) return null;
  return { siteKey: key, scriptUrl: parsed.href };
}

/** Whether sign-up and the waitlist need a token (flag `auth.signup.captcha`). */
export function signupNeedsCaptcha(cfg: AuthConfig | null | undefined): boolean {
  return !!cfg && cfg.captcha.provider !== 'off';
}

const loads = new Map<string, Promise<TurnstileApi>>();

/** Loads the widget script once per URL and resolves with its API. */
export function loadCaptcha(scriptUrl: string, doc: Document = document, timeoutMs = 15_000): Promise<TurnstileApi> {
  const cached = loads.get(scriptUrl);
  if (cached) return cached;
  const p = new Promise<TurnstileApi>((resolve, reject) => {
    if (window.turnstile) {
      resolve(window.turnstile);
      return;
    }
    const s = doc.createElement('script');
    s.src = scriptUrl;
    s.async = true;
    s.referrerPolicy = 'no-referrer';
    const timer = setTimeout(() => reject(new Error('The CAPTCHA did not load in time.')), timeoutMs);
    s.addEventListener('load', () => {
      clearTimeout(timer);
      if (window.turnstile) resolve(window.turnstile);
      else reject(new Error('The CAPTCHA script loaded but did not start.'));
    });
    s.addEventListener('error', () => {
      clearTimeout(timer);
      reject(new Error('The CAPTCHA could not be loaded.'));
    });
    doc.head.appendChild(s);
  });
  p.catch(() => loads.delete(scriptUrl));
  loads.set(scriptUrl, p);
  return p;
}

/** For tests. */
export function forgetCaptchaLoads(): void {
  loads.clear();
}
