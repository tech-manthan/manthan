import { describe, expect, it } from 'vitest';

import { choicesFor, denyWithNote, editedCommand, hunkDecision, placeholderFor, proposedChange, simpleDecision, titleFor } from '../../src/approvals.ts';
import { DiffError } from '../../src/diff.ts';
import type { ApprovalRequest } from '../../src/protocol.ts';
import { answerFromText, choicesForQuestion, elicitationFields, fieldValue } from '../../src/questions.ts';
import { id } from './fakeServer.ts';

function req(tool: string, detail: ApprovalRequest['prompt']['detail'], rules?: string[]): ApprovalRequest {
  return {
    approval_id: id('apr', 1),
    call_id: 'c1',
    thread_id: id('thr', 1),
    turn_id: id('turn', 1),
    prompt: { tool, kind: 'execute', target: { type: 'none' }, summary: 'Run `make`', reason: 'commands need approval', detail, suggested_rules: rules },
  };
}

const FILE = 'a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n';
const DIFF = '--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n-a\n+A\n b\n@@ -9,2 +9,2 @@\n i\n-j\n+J\n';

describe('choices', () => {
  it('offers rules, command editing and deny with a note for a command', () => {
    const r = req('bash', { type: 'command', command: 'make', cwd: '/w' }, ['Bash(make:*)']);
    expect(choicesFor(r).map((c) => c.id)).toEqual(['allow_once', 'edit_command', 'allow_session', 'allow_always', 'deny', 'deny_note']);
    expect(titleFor(r)).toBe('Manthan wants to: Run `make`');
    expect(placeholderFor(r)).toBe('$ make  (commands need approval)');
  });

  it('offers the diff and hunks for a file change', () => {
    const r = req('edit', { type: 'file_change', path: '/w/f.txt', diff: DIFF });
    expect(choicesFor(r, { hunks: 2 }).map((c) => c.id)).toEqual(['review_diff', 'allow_once', 'pick_hunks', 'deny', 'deny_note']);
    expect(choicesFor(r, { hunks: 1 }).map((c) => c.id)).not.toContain('pick_hunks');
    expect(choicesFor(req('notebook_edit', r.prompt.detail), { hunks: 3 }).map((c) => c.id)).not.toContain('pick_hunks');
  });

  it('maps simple choices to decisions', () => {
    const r = req('web_fetch', { type: 'fetch', url: 'u' }, ['WebFetch(domain:x)']);
    expect(simpleDecision(r, 'allow_once')).toEqual({ type: 'allow_once' });
    expect(simpleDecision(r, 'allow_session')).toEqual({ type: 'allow_session', rule: 'WebFetch(domain:x)' });
    expect(simpleDecision(r, 'allow_always')).toEqual({ type: 'allow_always', rule: 'WebFetch(domain:x)' });
    expect(simpleDecision(r, 'deny')).toEqual({ type: 'deny' });
    expect(simpleDecision(req('x', { type: 'input', input: 1 }), 'allow_session')).toBeUndefined();
    expect(simpleDecision(r, 'deny_note')).toBeUndefined();
    expect(placeholderFor(r)).toBe('u  (commands need approval)');
  });

  it('builds notes and edited commands', () => {
    expect(denyWithNote('  use pnpm ')).toEqual({ type: 'deny', note: 'use pnpm' });
    expect(denyWithNote('')).toEqual({ type: 'deny' });
    expect(denyWithNote(undefined)).toEqual({ type: 'deny' });
    expect(editedCommand({ command: 'a', timeout: 5 }, 'b')).toEqual({ type: 'edit_then_allow', input: { command: 'b', timeout: 5 } });
    expect(editedCommand(null, 'b')).toEqual({ type: 'edit_then_allow', input: { command: 'b' } });
  });
});

describe('hunks', () => {
  it('reads the proposed file', () => {
    const c = proposedChange(req('write', { type: 'file_change', path: '/w/f.txt', diff: DIFF }), FILE);
    expect(c?.after).toBe(FILE.replace('a\n', 'A\n').replace('j\n', 'J\n'));
    expect(proposedChange(req('bash', { type: 'command', command: 'x', cwd: '/' }), '')).toBeUndefined();
    expect(() => proposedChange(req('write', { type: 'file_change', path: '/w/f.txt', diff: DIFF }), 'other\n')).toThrow(DiffError);
  });

  it('turns a hunk choice into a decision the tool accepts', () => {
    const write = proposedChange(req('write', { type: 'file_change', path: '/w/f.txt', diff: DIFF }), FILE)!;
    expect(hunkDecision(write, new Set([0, 1]))).toEqual({ type: 'allow_once' });
    expect(hunkDecision(write, new Set())).toMatchObject({ type: 'deny' });
    expect(hunkDecision(write, new Set([1, 7]))).toEqual({ type: 'edit_then_allow', input: { path: '/w/f.txt', content: FILE.replace('j\n', 'J\n') } });
    const edit = { ...write, tool: 'edit' };
    expect(hunkDecision(edit, new Set([0]))).toEqual({ type: 'edit_then_allow', input: { path: '/w/f.txt', old_string: FILE, new_string: FILE.replace('a\n', 'A\n') } });
    expect(hunkDecision({ ...edit, before: '' }, new Set([0]))).toBeUndefined();
    expect(hunkDecision({ ...write, tool: 'notebook_edit' }, new Set([0]))).toBeUndefined();
  });
});

describe('questions', () => {
  it('offers the options, another answer and declining', () => {
    const q = { id: id('inp', 1), message: 'Which?', options: ['a', 'b'], source: { type: 'ask_user' as const, call_id: 'c' }, turn_id: id('turn', 1) };
    expect(choicesForQuestion(q).map((c) => c.answer)).toEqual(['option', 'option', 'text', 'decline']);
    expect(choicesForQuestion({ ...q, options: [] })).toEqual([]);
    expect(answerFromText('yes')).toEqual({ type: 'accept', content: 'yes' });
  });

  it('reads an elicitation schema and checks the values', () => {
    const fields = elicitationFields({
      type: 'object',
      properties: { name: { type: 'string', title: 'Name' }, age: { type: 'integer', description: 'in years' }, ok: { type: 'boolean' }, size: { type: 'string', enum: ['s', 'm'] }, ratio: { type: 'number' } },
      required: ['name'],
    })!;
    expect(fields.map((f) => [f.name, f.type, f.required])).toEqual([
      ['name', 'string', true],
      ['age', 'integer', false],
      ['ok', 'boolean', false],
      ['size', 'string', false],
      ['ratio', 'number', false],
    ]);
    expect(fields[1]?.title).toBe('age: in years (optional)');
    expect(fields[2]?.choices).toEqual(['true', 'false']);
    const [name, age, ok, size, ratio] = fields as [never, never, never, never, never];
    expect(fieldValue(name, '')).toEqual({ error: 'An answer is needed.' });
    expect(fieldValue(name, ' Ada ')).toEqual({ value: ' Ada ' });
    expect(fieldValue(age, '')).toEqual({});
    expect(fieldValue(age, '4.5').error).toBeDefined();
    expect(fieldValue(age, '42')).toEqual({ value: 42 });
    expect(fieldValue(ok, 'false')).toEqual({ value: false });
    expect(fieldValue(ok, 'maybe').error).toBeDefined();
    expect(fieldValue(size, 'xl').error).toBe('One of: s, m');
    expect(fieldValue(ratio, '0.5')).toEqual({ value: 0.5 });
    expect(fieldValue(ratio, 'abc').error).toBeDefined();
    expect(elicitationFields(undefined)).toBeUndefined();
    expect(elicitationFields({ properties: {} })).toBeUndefined();
  });
});
