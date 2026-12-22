// Component tests for pages that render server data or guard a sensitive step.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { setBaseForTests } from '../lib/base';
import { loc } from '../lib/router.svelte';
import { session } from '../lib/session.svelte';
import { DEVICE_WARNING } from '../lib/strings';
import type { User } from '../lib/api/types';
import Users from './admin/Users.svelte';
import Waitlist from './admin/Waitlist.svelte';
import Audit from './admin/Audit.svelte';
import Device from './Device.svelte';

const XSS = '<img src=x onerror=alert(1)>';
const JS_LINK = 'javascript:alert(1)';

const plan = {
  id: 'pln_1', name: 'member', display_name: 'Member', rpm: 30, tokens_per_day: 1000, concurrent_streams: 2,
  max_context: 4096, max_output_tokens: 1024, allowed_models: ['*'], priority_max: 'interactive',
};
function makeUser(role: 'admin' | 'member'): User {
  return {
    id: 'usr_self', object: 'user', email: 'me@x.test', display_name: 'Me', role, status: 'active',
    email_verified: true, plan: plan as User['plan'], usage_today: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
    created_at: 1, last_login_at: null, prompt_logging: false,
  };
}

const FIXTURES: Record<string, unknown> = {
  '/admin/users': {
    object: 'list', has_more: false, last_id: null,
    data: [{ ...makeUser('member'), id: 'usr_evil', email: `${XSS}@x.test`, display_name: XSS, signup_source: JS_LINK,
      invited_by: null, deleted_at: null, updated_at: 1, active_api_keys: 0 }],
  },
  '/admin/plans': { object: 'list', data: [plan] },
  '/admin/waitlist': {
    object: 'list', has_more: false,
    data: [{ id: 'wl_1', object: 'waitlist_entry', email: 'w@x.test', display_name: XSS, message: `${XSS} ${JS_LINK}`,
      status: 'pending', created_at: 1, decided_at: null, decided_by: null, decision_note: null, invite_id: null }],
  },
  '/admin/audit': {
    object: 'list', has_more: false,
    data: [{ id: 'aud_1', occurred_at: 1, actor_kind: 'anonymous', actor_user_id: null, actor_api_key_id: null,
      action: 'auth.login.failure', target_kind: 'user', target_id: JS_LINK, outcome: 'failure', ip: '198.51.100.7',
      user_agent: XSS, request_id: 'req_1', details: { email: XSS, link: JS_LINK } }],
  },
};

function stubFetch(): void {
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    const path = url.split('?')[0] ?? url;
    const body = FIXTURES[path];
    return new Response(JSON.stringify(body ?? { error: { message: 'nf', type: 'not_found_error', code: 'not_found', param: null } }), {
      status: body ? 200 : 404,
      headers: { 'content-type': 'application/json' },
    });
  }));
}

async function settle(): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flushSync();
  }
}

let target: HTMLElement;
let app: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  setBaseForTests('/ui');
  target = document.createElement('div');
  document.body.appendChild(target);
});
afterEach(() => {
  if (app) unmount(app);
  app = null;
  target.remove();
  session.user = null;
  vi.unstubAllGlobals();
});

describe('untrusted fields', () => {
  // Threat model T-UI-01.
  it('ui_renders_untrusted_fields_as_text', async () => {
    stubFetch();
    session.user = makeUser('admin');
    for (const Page of [Users, Waitlist, Audit]) {
      app = mount(Page, { target });
      await settle();
      expect(target.textContent).toContain(XSS);
      expect(target.querySelector('img')).toBeNull();
      for (const a of target.querySelectorAll('a')) expect(a.getAttribute('href') ?? '').not.toMatch(/^javascript:/i);
      expect(target.querySelector('[onerror]')).toBeNull();
      unmount(app);
      app = null;
    }
  });
});

describe('device page', () => {
  function open(query: string): void {
    window.history.replaceState(null, '', `/ui/device${query}`);
    loc.sync();
  }

  // Threat model T-DEV (R4-2).
  it('device_page_does_not_prefill_code_for_admin', async () => {
    open('?user_code=WDJB-MJHT');
    session.user = makeUser('admin');
    app = mount(Device, { target });
    await settle();
    const input = target.querySelector<HTMLInputElement>('#device-code');
    expect(input?.value).toBe('');
    expect(target.querySelector('[data-testid="admin-no-prefill"]')).not.toBeNull();
  });

  it('pre-fills the code for a member', async () => {
    open('?user_code=WDJB-MJHT');
    session.user = makeUser('member');
    app = mount(Device, { target });
    await settle();
    expect(target.querySelector<HTMLInputElement>('#device-code')?.value).toBe('WDJB-MJHT');
  });

  // Threat model T-DEV (GAP-07).
  it('device_page_shows_phishing_warning', async () => {
    open('');
    for (const role of ['member', 'admin'] as const) {
      session.user = makeUser(role);
      app = mount(Device, { target });
      await settle();
      expect(target.querySelector('[data-testid="device-warning"]')?.textContent).toContain(DEVICE_WARNING);
      unmount(app);
      app = null;
    }
  });
});
