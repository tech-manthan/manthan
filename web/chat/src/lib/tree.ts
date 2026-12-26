// The message tree of a chat: the branch shown is the path from the root to the current leaf;
// an edit or a regenerated answer is a sibling (same parent).
import type { StoredMessage } from './api/types';

/** Oldest first, from the root to `leaf`. */
export function pathTo(messages: StoredMessage[], leaf: string | null): StoredMessage[] {
  const byId = new Map(messages.map((m) => [m.id, m]));
  const out: StoredMessage[] = [];
  let next = leaf ? byId.get(leaf) : undefined;
  while (next && out.length <= messages.length) {
    out.push(next);
    next = next.parent_id ? byId.get(next.parent_id) : undefined;
  }
  return out.reverse();
}

/** Messages with the same parent and role, oldest first. */
export function siblings(messages: StoredMessage[], m: StoredMessage): StoredMessage[] {
  return messages.filter((x) => x.parent_id === m.parent_id && x.role === m.role).sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
}

/** The newest leaf under `id` (following the newest child each time). */
export function newestLeaf(messages: StoredMessage[], id: string): string {
  let cur = id;
  for (let i = 0; i <= messages.length; i += 1) {
    const kids = messages.filter((m) => m.parent_id === cur);
    if (kids.length === 0) return cur;
    cur = kids.reduce((a, b) => (a.id > b.id ? a : b)).id;
  }
  return cur;
}

/** The text of a message's text parts. */
export function textOf(m: { content: { type: string; text?: string }[] }): string {
  return m.content
    .filter((p) => p.type === 'text')
    .map((p) => p.text ?? '')
    .join('\n');
}
