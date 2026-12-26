import { afterEach, describe, expect, it, vi } from 'vitest';
import userEvent from '@testing-library/user-event';
import { apiError, list, makeUser, plan, renderApp, screen, waitFor, type Call } from '../../test/harness';
import { expectAccessible } from '../../test/a11y';
import type { FlagRule, FlagView } from '../../lib/api/types';
import { CHAT_FEATURES, RULE_NOTE } from './webChatText';

afterEach(() => vi.unstubAllGlobals());

const me = makeUser('admin');
const flag = (key: string, over: Partial<FlagView> = {}): FlagView => ({
  key, type: 'bool', default: false, value: false, source: 'default', override: null, scopes: ['role', 'plan', 'user'], client_visible: true,
  restart_required: false, pending_restart: false, description: '', rules: [], ...over,
});
const rule = (id: string, key: string, plans: string[], value: unknown, over: Partial<FlagRule> = {}): FlagRule => ({
  id, flag: key, priority: 100, match: { plans }, value: value as FlagRule['value'], enabled: true, description: '', source: 'db', created_by: null,
  created_at: 1, updated_at: 1, ...over,
});

function server(flags: Record<string, Partial<FlagView>> = {}, extra?: (c: Call) => [number, unknown] | undefined) {
  return (c: Call): [number, unknown] | undefined => {
    const r = extra?.(c);
    if (r) return r;
    if (c.path === '/admin/plans') return list([{ ...plan, builtin: true }, { ...plan, id: 'pln_2', name: 'team', display_name: 'Team' }]);
    const m = /^\/admin\/flags\/([^/]+)$/.exec(c.path);
    if (m && c.method === 'GET') {
      const key = m[1]!;
      if (key === 'features.web_chat_ui') return [200, flag(key, { value: true, scopes: ['global'] })];
      if (!CHAT_FEATURES.some((f) => f.key === key)) return apiError(404, 'flag_not_found', 'No such flag.');
      const base = key === 'chat.voice.mode' ? flag(key, { type: 'enum', allowed: ['off', 'server', 'browser'], default: 'off', value: 'off' }) : flag(key);
      return [200, { ...base, ...flags[key] }];
    }
    return undefined;
  };
}

const switchOf = (name: string) => screen.findByRole('switch', { name });

describe('web chat features per plan', () => {
  it('lists every chat feature for everyone and each plan', async () => {
    await renderApp('/admin/settings/web-chat', { user: me, handler: server() });
    expect(await switchOf('Projects for Team')).toBeTruthy();
    expect(screen.getAllByTestId('chat-feature-row')).toHaveLength(CHAT_FEATURES.length);
    expect(screen.getByRole('combobox', { name: 'Voice input for Member' })).toBeTruthy();
    expect(screen.queryByText(/The web chat is off on this server/)).toBeNull();
    expectAccessible();
  });

  it('gives one plan a feature by making a rule that matches that plan', async () => {
    const { calls } = await renderApp('/admin/settings/web-chat', { user: me, handler: server({}, (c) => (c.method === 'POST' ? [201, rule('rul_new', 'chat.uploads.enabled', ['team'], true)] : undefined)) });
    await userEvent.click(await switchOf('Uploads for Team'));
    await waitFor(() =>
      expect(calls.find((c) => c.method === 'POST')).toMatchObject({
        path: '/admin/flags/chat.uploads.enabled/rules',
        body: { match: { plans: ['team'] }, value: true, enabled: true, description: RULE_NOTE },
      }),
    );
  });

  it('changes a plan’s voice mode through its rule, and removes the rule when it matches everyone', async () => {
    const own = rule('rul_v', 'chat.voice.mode', ['team'], 'server');
    const { calls } = await renderApp('/admin/settings/web-chat', {
      user: me,
      handler: server({ 'chat.voice.mode': { rules: [own] } }, (c) => (c.method === 'PATCH' ? [200, own] : c.method === 'DELETE' ? [204, null] : undefined)),
    });
    const team = (await screen.findByRole('combobox', { name: 'Voice input for Team' })) as HTMLSelectElement;
    expect(team.value).toBe('server');
    await userEvent.selectOptions(team, 'browser');
    await waitFor(() => expect(calls.find((c) => c.method === 'PATCH')).toMatchObject({ path: '/admin/flags/chat.voice.mode/rules/rul_v', body: { value: 'browser' } }));
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Voice input for Team' }), 'off');
    await waitFor(() => expect(calls.some((c) => c.method === 'DELETE' && c.path === '/admin/flags/chat.voice.mode/rules/rul_v')).toBe(true));
  });

  it('sets what everyone gets with the flag’s override', async () => {
    const { calls } = await renderApp('/admin/settings/web-chat', {
      user: me,
      handler: server({}, (c) => (c.method === 'PUT' ? [200, flag('chat.search.enabled', { value: true, source: 'override' })] : undefined)),
    });
    await userEvent.click(await switchOf('Search chats for everyone'));
    await waitFor(() => expect(calls.find((c) => c.method === 'PUT')).toMatchObject({ path: '/admin/flags/chat.search.enabled/override', body: { value: true } }));
  });

  it('leaves a plan decided by another rule to the Feature flags page, and marks partial rules', async () => {
    const { calls } = await renderApp('/admin/settings/web-chat', {
      user: me,
      handler: server({
        'chat.memory.enabled': { rules: [rule('rul_file_0', 'chat.memory.enabled', ['team', 'member'], true, { source: 'file' })] },
        'chat.export.enabled': { rules: [{ ...rule('rul_r', 'chat.export.enabled', ['team'], true), match: { plans: ['team'], roles: ['admin'] } }] },
      }),
    });
    expect(await screen.findByRole('link', { name: /Memory for Team is set by another rule/ })).toBeTruthy();
    expect(screen.queryByRole('switch', { name: 'Memory for Team' })).toBeNull();
    const exportTeam = await switchOf('Export a chat for Team');
    expect(exportTeam.closest('td')?.textContent).toContain('Some people differ by rule');
    expect(calls.some((c) => c.method !== 'GET')).toBe(false);
  });

  it('shows a refused write and warns while the web chat is off', async () => {
    await renderApp('/admin/settings/web-chat', {
      user: me,
      handler: server({}, (c) =>
        c.path === '/admin/flags/features.web_chat_ui' ? [200, flag('features.web_chat_ui', { value: false })] : c.method === 'POST' ? apiError(400, 'invalid_flag_value', 'That value is not allowed.') : undefined,
      ),
    });
    expect(await screen.findByText(/The web chat is off on this server/)).toBeTruthy();
    await userEvent.click(await switchOf('Projects for Team'));
    expect((await screen.findByRole('alert')).textContent).toContain('Projects: That value is not allowed.');
  });

  it('is listed in the Settings side navigation', async () => {
    await renderApp('/admin/settings', { user: me, handler: server() });
    const side = await screen.findByRole('navigation', { name: 'Settings sections' });
    expect(side.textContent).toContain('Web chat');
  });
});
