import { describe, expect, it } from 'vitest';

import { applyDiff, countChanges, describeHunk, DiffError, parseUnifiedDiff } from '../../src/diff.ts';

// Diffs in the form the agent's tools write them (the `similar` crate, 3 lines of context).
const FILE = ['one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', 'nine', 'ten', 'eleven', 'twelve'].join('\n') + '\n';
const TWO_HUNKS = `--- a/src/list.txt
+++ b/src/list.txt
@@ -1,4 +1,4 @@
-one
+ONE
 two
 three
 four
@@ -9,4 +9,5 @@
 nine
 ten
-eleven
+ELEVEN
+eleven and a half
 twelve
`;

describe('parseUnifiedDiff', () => {
  it('reads headers and hunks', () => {
    const d = parseUnifiedDiff(TWO_HUNKS);
    expect(d.oldPath).toBe('src/list.txt');
    expect(d.newPath).toBe('src/list.txt');
    expect(d.hunks).toHaveLength(2);
    expect(d.hunks[0]).toMatchObject({ oldStart: 1, oldLines: 4, newStart: 1, newLines: 4 });
    expect(d.hunks[1]?.lines.map((l) => l.kind).join('')).toBe('  -++ ');
  });

  it('defaults a missing count to 1 and keeps the heading', () => {
    const d = parseUnifiedDiff('@@ -3 +3 @@ fn main\n-a\n+b\n');
    expect(d.hunks[0]).toMatchObject({ oldStart: 3, oldLines: 1, newStart: 3, newLines: 1, heading: 'fn main' });
  });

  it('marks lines without a newline', () => {
    const d = parseUnifiedDiff('@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n');
    expect(d.hunks[0]?.lines).toEqual([
      { kind: '-', text: 'a', eol: false },
      { kind: '+', text: 'b', eol: false },
    ]);
  });

  it('reads an empty diff as no hunks', () => {
    expect(parseUnifiedDiff('').hunks).toEqual([]);
  });

  it('skips git header lines', () => {
    const d = parseUnifiedDiff('diff --git a/x b/x\nindex 123..456 100644\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n');
    expect(d.hunks).toHaveLength(1);
  });

  it('treats an empty row inside a hunk as an empty context line', () => {
    const d = parseUnifiedDiff('@@ -1,3 +1,3 @@\n a\n\n-c\n+C\n');
    expect(d.hunks[0]?.lines[1]).toEqual({ kind: ' ', text: '', eol: true });
  });

  it('refuses malformed diffs', () => {
    expect(() => parseUnifiedDiff('hello\n')).toThrow(DiffError);
    expect(() => parseUnifiedDiff('@@ -1,2 +1,2 @@\n a\n')).toThrow(/shorter/);
    expect(() => parseUnifiedDiff('@@ -1 +1 @@\n a\n b\n')).toThrow(DiffError);
    expect(() => parseUnifiedDiff('\\ No newline at end of file\n')).toThrow(/outside a hunk/);
  });
});

describe('applyDiff', () => {
  it('applies every hunk', () => {
    const out = applyDiff(FILE, parseUnifiedDiff(TWO_HUNKS));
    expect(out).toBe(FILE.replace('one', 'ONE').replace('eleven\n', 'ELEVEN\neleven and a half\n'));
  });

  it('applies only the chosen hunks', () => {
    const d = parseUnifiedDiff(TWO_HUNKS);
    expect(applyDiff(FILE, d, new Set([0]))).toBe(FILE.replace('one', 'ONE'));
    expect(applyDiff(FILE, d, new Set([1]))).toBe(FILE.replace('eleven\n', 'ELEVEN\neleven and a half\n'));
    expect(applyDiff(FILE, d, new Set())).toBe(FILE);
  });

  it('creates a new file from an empty one', () => {
    const d = parseUnifiedDiff('--- a/new.txt\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n');
    expect(applyDiff('', d)).toBe('hello\nworld\n');
  });

  it('empties a file', () => {
    const d = parseUnifiedDiff('@@ -1,2 +0,0 @@\n-a\n-b\n');
    expect(applyDiff('a\nb\n', d)).toBe('');
  });

  it('inserts after a line when the hunk removes nothing', () => {
    const d = parseUnifiedDiff('@@ -2,0 +3 @@\n+inserted\n');
    expect(applyDiff('a\nb\nc\n', d)).toBe('a\nb\ninserted\nc\n');
  });

  it('keeps a missing final newline, and adds or removes one as the diff says', () => {
    const add = parseUnifiedDiff('@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+a\n');
    expect(applyDiff('a', add)).toBe('a\n');
    const remove = parseUnifiedDiff('@@ -1 +1 @@\n-a\n+a\n\\ No newline at end of file\n');
    expect(applyDiff('a\n', remove)).toBe('a');
    const keep = parseUnifiedDiff('@@ -1,2 +1,2 @@\n-x\n+y\n z\n\\ No newline at end of file\n');
    expect(applyDiff('x\nz', keep)).toBe('y\nz');
  });

  it('works on CRLF files (the \\r stays part of each line)', () => {
    const crlf = 'a\r\nb\r\nc\r\n';
    const d = parseUnifiedDiff('@@ -1,3 +1,3 @@\n a\r\n-b\r\n+B\r\n c\r\n');
    expect(applyDiff(crlf, d)).toBe('a\r\nB\r\nc\r\n');
  });

  it('refuses a diff that does not fit the file', () => {
    const d = parseUnifiedDiff(TWO_HUNKS);
    expect(() => applyDiff(FILE.replace('two', 'TWO'), d)).toThrow(/does not match the file at line 2/);
    expect(() => applyDiff('one\n', d)).toThrow(DiffError);
  });

  it('refuses overlapping hunks', () => {
    const d = parseUnifiedDiff('@@ -1,2 +1,2 @@\n-a\n+A\n b\n@@ -1 +1 @@\n-a\n+A\n');
    expect(() => applyDiff('a\nb\n', d)).toThrow(/overlaps/);
  });
});

describe('hunk labels', () => {
  it('counts and describes', () => {
    const [first, second] = parseUnifiedDiff(TWO_HUNKS).hunks;
    expect(countChanges(second!)).toEqual({ added: 2, removed: 1 });
    expect(describeHunk(first!)).toBe('lines 1-4: +1 -1  - one');
    expect(describeHunk(parseUnifiedDiff('@@ -3,2 +2,0 @@\n-a\n-b\n').hunks[0]!)).toBe('line 3: +0 -2  - a');
  });
});
