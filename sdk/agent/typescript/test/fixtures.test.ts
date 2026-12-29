// The generated types against the protocol's JSON fixtures: every sample has a `type` the
// generated lists know, and the schema names every method the types map.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

import {
  APPROVAL_DECISION_TYPES,
  EVENT_TYPES,
  ITEM_TYPES,
  OP_TYPES,
  PERMISSION_TARGET_TYPES,
  PROTOCOL_VERSION,
  USER_CONTENT_TYPES,
} from '../src/index.ts';
import type { EventEnvelope, Thread, Turn } from '../src/index.ts';

const root = join(import.meta.dirname, '..', '..', '..', '..');
const fixtures = join(root, 'crates', 'manthan-agent-protocol', 'tests', 'fixtures');
const read = (name: string): unknown => JSON.parse(readFileSync(join(fixtures, name), 'utf8'));

function types(list: unknown): string[] {
  return (list as { type: string }[]).map((v) => v.type);
}

test('every fixture variant is one the generated lists know', () => {
  for (const [file, known] of [
    ['ops.json', OP_TYPES],
    ['approval-decisions.json', APPROVAL_DECISION_TYPES],
    ['targets.json', PERMISSION_TARGET_TYPES],
    ['user-content.json', USER_CONTENT_TYPES],
  ] as const) {
    for (const t of types(read(file))) assert.ok((known as readonly string[]).includes(t), `${file}: ${t}`);
  }
  const lines = readFileSync(join(fixtures, 'events.jsonl'), 'utf8').split('\n').filter((l) => l.trim());
  const events = lines.map((l) => JSON.parse(l) as EventEnvelope);
  const seen = new Set(events.map((e) => e.event.type));
  for (const t of seen) assert.ok((EVENT_TYPES as readonly string[]).includes(t), t);
  // The fixtures cover nearly every event type this version knows.
  assert.ok(seen.size >= EVENT_TYPES.length - 2, `${seen.size} of ${EVENT_TYPES.length}`);
  const turn = read('turn.json') as Turn;
  for (const item of turn.items) assert.ok((ITEM_TYPES as readonly string[]).includes(item.type), item.type);
  const thread = read('thread.json') as Thread;
  assert.match(thread.id, /^thr_[0-9a-hjkmnp-tv-z]{26}$/);
});

test('the committed schema matches the generated constants', () => {
  const schema = JSON.parse(readFileSync(join(root, 'sdk', 'agent', 'schema', 'app-server.v1.json'), 'utf8')) as Record<string, unknown>;
  assert.equal(schema['x-manthan-protocol-version'], PROTOCOL_VERSION);
  const methods = (schema['x-manthan-methods'] as { name: string }[]).map((m) => m.name);
  for (const m of ['initialize', 'thread/start', 'turn/start', 'approval/request', 'thread/event', '$/cancelRequest']) {
    assert.ok(methods.includes(m), m);
  }
});
