// Test helpers: a scripted fetch, a mount helper and DOM shortcuts for component tests.
import { flushSync, mount, unmount, type Component } from 'svelte';
import { vi } from 'vitest';
import type { User } from '../lib/api/types';

// happy-dom does not match `option:checked`, which Svelte's `bind:value` on <select> reads.
// Answer it from `selectedOptions` so select bindings behave as in a browser.
{
  const proto = HTMLSelectElement.prototype;
  const qs = proto.querySelector;
  const qsa = proto.querySelectorAll;
  proto.querySelector = function (this: HTMLSelectElement, sel: string) {
    if (sel === ':checked') return this.selectedOptions[0] ?? null;
    return qs.call(this, sel);
  } as typeof proto.querySelector;
  proto.querySelectorAll = function (this: HTMLSelectElement, sel: string) {
    if (sel === ':checked') return [...this.selectedOptions] as unknown as NodeListOf<Element>;
    return qsa.call(this, sel);
  } as typeof proto.querySelectorAll;
}

export interface Call {
  method: string;
  path: string;
  query: URLSearchParams;
  body: unknown;
}

export type Handler = (call: Call) => [number, unknown] | undefined;

/** Stubs global fetch. Each call goes to `handler`; unhandled calls answer 404. */
export function fakeApi(handler: Handler): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    'fetch',
    vi.fn(async (url: string, init: RequestInit = {}) => {
      const u = new URL(url, 'https://manthan.test');
      const call: Call = {
        method: init.method ?? 'GET',
        path: u.pathname,
        query: u.searchParams,
        body: typeof init.body === 'string' ? JSON.parse(init.body) : undefined,
      };
      calls.push(call);
      const out = handler(call) ?? [404, { error: { message: 'Not found.', type: 'not_found_error', code: 'not_found', param: null } }];
      return new Response(out[0] === 204 ? null : JSON.stringify(out[1]), {
        status: out[0],
        headers: { 'content-type': 'application/json' },
      });
    }),
  );
  return calls;
}

export function apiError(status: number, code: string, message: string, param: string | null = null): [number, unknown] {
  return [status, { error: { message, type: 'error', code, param } }];
}

export async function settle(): Promise<void> {
  for (let i = 0; i < 6; i++) {
    await new Promise((r) => setTimeout(r, 0));
    flushSync();
  }
}

export function render(c: Component<any>, props: Record<string, unknown> = {}): { target: HTMLElement; destroy: () => void } {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const app = mount(c, { target, props });
  return {
    target,
    destroy: () => {
      unmount(app);
      target.remove();
    },
  };
}

export function byText<T extends Element = HTMLElement>(root: Element, selector: string, text: string): T {
  const el = [...root.querySelectorAll(selector)].find((e) => e.textContent?.trim() === text);
  if (!el) throw new Error(`no ${selector} with text "${text}"`);
  return el as T;
}

export function setValue(el: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement | null, value: string): void {
  if (!el) throw new Error('no element');
  el.value = value;
  if (el instanceof HTMLSelectElement) for (const o of el.options) o.selected = o.value === value;
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

export function check(el: HTMLInputElement | null, on: boolean): void {
  if (!el) throw new Error('no element');
  el.checked = on;
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

export function submit(form: HTMLFormElement | null | undefined): void {
  if (!form) throw new Error('no form');
  form.dispatchEvent(new SubmitEvent('submit', { bubbles: true, cancelable: true }));
}

export const plan = {
  id: 'pln_1', name: 'member', display_name: 'Member', rpm: 30, tokens_per_day: 1000, concurrent_streams: 2,
  max_context: 4096, max_output_tokens: 1024, allowed_models: ['*'], priority_max: 'interactive' as const,
};

export function makeUser(role: 'admin' | 'member', over: Partial<User> = {}): User {
  return {
    id: 'usr_self', object: 'user', email: 'me@x.test', display_name: 'Me', role, status: 'active',
    email_verified: true, plan, usage_today: { prompt_tokens: 0, completion_tokens: 0, total_tokens: 0 },
    created_at: 1, last_login_at: null, prompt_logging: false, ...over,
  };
}

export function list<T>(data: T[], has_more = false, last_id: string | null = null): [number, unknown] {
  return [200, { object: 'list', data, has_more, last_id }];
}
