// Sidebar groups: pinned first, then by the day a chat last changed.
import type { Conversation } from '../lib/api/types';

export interface Group {
  label: string;
  items: Conversation[];
}

const DAY = 86_400;

export function group(chats: Conversation[], now: number = Date.now() / 1000): Group[] {
  const start = new Date(now * 1000);
  start.setHours(0, 0, 0, 0);
  const today = start.getTime() / 1000;
  const buckets: Group[] = [
    { label: 'Pinned', items: [] },
    { label: 'Today', items: [] },
    { label: 'Yesterday', items: [] },
    { label: 'Previous 7 days', items: [] },
    { label: 'Previous 30 days', items: [] },
    { label: 'Older', items: [] },
  ];
  for (const c of chats) {
    const at = c.updated_at;
    const i = c.pinned ? 0 : at >= today ? 1 : at >= today - DAY ? 2 : at >= today - 7 * DAY ? 3 : at >= today - 30 * DAY ? 4 : 5;
    buckets[i]?.items.push(c);
  }
  return buckets.filter((b) => b.items.length > 0);
}
