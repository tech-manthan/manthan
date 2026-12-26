import { describe, expect, it } from 'vitest';
import { parseEvents } from './stream';

const frame = (o: object): string => `event: conversation\ndata: ${JSON.stringify(o)}\n\n`;

describe('parseEvents', () => {
  it('reads thinking, text and done events and keeps a partial frame', () => {
    const text =
      ': keep-alive\n\n' +
      frame({ type: 'reasoning', message_id: 'm', delta: 'Hmm, ' }) +
      frame({ type: 'reasoning', message_id: 'm', delta: 'let me think.' }) +
      frame({ type: 'delta', message_id: 'm', delta: 'Hello' }) +
      'event: conversation\ndata: {"type":"done"';
    const { events, rest } = parseEvents(text);
    expect(events.map((e) => e.type)).toEqual(['reasoning', 'reasoning', 'delta']);
    expect(events.filter((e) => e.type === 'reasoning').map((e) => e.delta).join('')).toBe('Hmm, let me think.');
    expect(rest).toBe('event: conversation\ndata: {"type":"done"');
  });
  it('skips other events and broken frames, with CRLF line ends', () => {
    const { events } = parseEvents('event: other\r\ndata: {}\r\n\r\nevent: conversation\r\ndata: {broken\r\n\r\n');
    expect(events).toEqual([]);
  });
});
