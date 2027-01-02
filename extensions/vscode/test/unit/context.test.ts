import { describe, expect, it } from 'vitest';

import { buildInput, cleanTerminal, fenceFor, problemsBlock, selectionBlock, severityLimit, splitMentions, terminalBlock, type Problem } from '../../src/context.ts';
import type { Attachment } from '../../src/state.ts';

const files = new Set(['src/main.rs', 'README.md', 'docs']);
const isFile = async (p: string) => files.has(p);

describe('splitMentions', () => {
  it('finds @paths at the start and after spaces', () => {
    expect(splitMentions('@src/main.rs fix it')).toEqual([
      { type: 'mention', path: 'src/main.rs', raw: '@src/main.rs' },
      { type: 'text', text: ' fix it' },
    ]);
  });

  it('leaves e-mail addresses and a lone @ alone', () => {
    expect(splitMentions('mail me@example.org @ now')).toEqual([{ type: 'text', text: 'mail me@example.org @ now' }]);
  });

  it('ends a path before sentence punctuation', () => {
    expect(splitMentions('see @README.md, then (@docs).')).toEqual([
      { type: 'text', text: 'see ' },
      { type: 'mention', path: 'README.md', raw: '@README.md' },
      { type: 'text', text: ', then (' },
      { type: 'mention', path: 'docs', raw: '@docs' },
      { type: 'text', text: ').' },
    ]);
  });
});

describe('buildInput', () => {
  it('sends existing files as mentions and the rest as text', async () => {
    const input = await buildInput('Compare @src/main.rs with @nothere please', [], isFile);
    expect(input.content).toEqual([
      { type: 'text', text: 'Compare ' },
      { type: 'mention', path: 'src/main.rs' },
      { type: 'text', text: ' with @nothere please' },
    ]);
  });

  it('adds file attachments once and text attachments after the message', async () => {
    const atts: Attachment[] = [
      { id: '1', kind: 'file', label: '@README.md', value: 'README.md' },
      { id: '2', kind: 'file', label: '@src/main.rs', value: 'src/main.rs' },
      { id: '3', kind: 'selection', label: 'a:1', value: 'Selected in a' },
      { id: '4', kind: 'diagnostics', label: 'P', value: 'Problems' },
    ];
    const input = await buildInput('  look at @README.md  ', atts, isFile);
    expect(input.content).toEqual([
      { type: 'text', text: 'look at ' },
      { type: 'mention', path: 'README.md' },
      { type: 'mention', path: 'src/main.rs' },
      { type: 'text', text: '\n\nSelected in a\n\nProblems' },
    ]);
  });

  it('sends attachments alone, and nothing for empty input', async () => {
    const only = await buildInput('', [{ id: '1', kind: 'terminal', label: 't', value: 'output' }], isFile);
    expect(only.content).toEqual([{ type: 'text', text: 'output' }]);
    expect((await buildInput('   ', [], isFile)).content).toEqual([]);
  });
});

describe('blocks', () => {
  it('fences a selection with a fence the text does not contain', () => {
    expect(fenceFor('a ``` b')).toBe('````');
    const s = selectionBlock('src/a.ts', 3, 4, 'typescript', 'x\ny');
    expect(s.label).toBe('src/a.ts:3-4');
    expect(s.value).toBe('Selected in src/a.ts (lines 3-4):\n```typescript\nx\ny\n```');
    expect(selectionBlock('b', 7, 7, '', 'z\n').label).toBe('b:7');
  });

  it('lists problems most severe first, within the limit', () => {
    const p = (path: string, line: number, severity: Problem['severity'], message: string): Problem => ({ path, line, column: 2, severity, message, source: 'ts', code: '2304' });
    const block = problemsBlock([p('b.ts', 9, 1, 'unused'), p('a.ts', 3, 0, "cannot find\n  name 'x'"), p('a.ts', 1, 3, 'hint'), p('a.ts', 2, 0, 'second')], severityLimit('warning'), 2);
    expect(block?.label).toBe('Problems (2 errors, 1 warning)');
    expect(block?.value).toBe("Problems reported by the editor in 1 file:\n- a.ts:2:2 error [ts 2304]: second\n- a.ts:3:2 error [ts 2304]: cannot find name 'x'\n(1 more not shown)");
    expect(problemsBlock([p('a', 1, 3, 'h')], severityLimit('error'), 5)).toBeUndefined();
    expect(severityLimit('nonsense')).toBe(1);
    expect(severityLimit('hint')).toBe(3);
  });

  it('cleans terminal output and keeps the last lines', () => {
    expect(cleanTerminal('\u001b[32mok\u001b[0m\r\n50%\r100%\n\u001b]633;A\u0007done')).toBe('ok\n100%\ndone');
    const out = Array.from({ length: 30 }, (_, i) => `line ${i + 1}`).join('\n');
    const t = terminalBlock('npm test', `${out}\n`, 1, 10);
    expect(t.label).toBe('$ npm test');
    expect(t.value.split('\n')[0]).toBe('Terminal output of `npm test` (exit code 1):');
    expect(t.value).toContain('(20 earlier lines left out)\nline 21');
    expect(t.value.endsWith('line 30\n```')).toBe(true);
    expect(terminalBlock(undefined, 'x', undefined, 5).value).toBe('Terminal output:\n```\nx\n```');
    expect(terminalBlock('a'.repeat(50), 'x', 0, 5).label).toHaveLength(42);
  });
});
