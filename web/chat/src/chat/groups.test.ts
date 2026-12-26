import { describe, expect, it } from 'vitest';
import { group } from './groups';
import type { Conversation } from '../lib/api/types';

const chat = (id: string, updated_at: number, pinned = false): Conversation => ({
  id, object: 'conversation', title: id, model: 'm', project_id: null, org_id: null, pinned, archived: false,
  current_leaf_id: null, created_at: updated_at, updated_at,
});

describe('sidebar groups', () => {
  it('puts pinned first, then by day', () => {
    const now = new Date(2026, 11, 26, 15).getTime() / 1000;
    const g = group([chat('a', now - 60), chat('b', now - 86_400 * 1.2), chat('c', now - 86_400 * 3), chat('p', now - 86_400 * 90, true)], now);
    expect(g.map((x) => x.label)).toEqual(['Pinned', 'Today', 'Yesterday', 'Previous 7 days']);
    expect(g[0]?.items[0]?.id).toBe('p');
  });
});
