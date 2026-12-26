import { describe, expect, it } from 'vitest';
import { effortOf, reasoningOf, sawThinking, thinks, thoughtLabel, thoughtSeconds } from './thinking';
import type { Model, StoredMessage } from './api/types';

const model = (id: string, capabilities: string[] = ['chat']): Model => ({ id, object: 'model', created: 0, owned_by: 'manthan', manthan: { capabilities } }) as Model;
const answer = (id: string, m: string, content: StoredMessage['content']): StoredMessage =>
  ({ id, object: 'conversation.message', parent_id: null, role: 'assistant', content, model: m, status: 'complete', error: null, usage: null, created_at: 0 }) as StoredMessage;

describe('thinking', () => {
  it('measures from the first to the last piece', () => {
    expect(thoughtSeconds(null, null)).toBe(0);
    expect(thoughtSeconds(1000, 1200)).toBe(1);
    expect(thoughtSeconds(1000, 13_400)).toBe(12);
    expect(thoughtLabel(1)).toBe('Thought for 1 second');
    expect(thoughtLabel(12)).toBe('Thought for 12 seconds');
  });
  it('maps levels to reasoning_effort, Off sends none', () => {
    expect(effortOf('off')).toBeUndefined();
    expect(effortOf('normal')).toBe('medium');
    expect(effortOf('deep')).toBe('high');
  });
  it('shows the level picker for models that think', () => {
    expect(thinks(model('a', ['chat', 'reasoning']))).toBe(true);
    expect(thinks(model('b'))).toBe(false);
    const msgs = [answer('m1', 'b', [{ type: 'reasoning', text: 'hmm', seconds: 2 }, { type: 'text', text: 'hi' }])];
    expect(thinks(model('b'), msgs)).toBe(true);
    expect(reasoningOf(msgs[0]!)?.seconds).toBe(2);
    sawThinking('c');
    expect(thinks(model('c'))).toBe(true);
  });
});
