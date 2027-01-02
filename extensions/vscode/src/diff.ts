// Unified diffs as the agent sends them in file-change approvals: parse them, apply them to the
// file on disk, and apply only some hunks (accept or reject per hunk).

/** One line of a hunk. */
export interface HunkLine {
  /** ` ` context, `-` removed, `+` added. */
  kind: ' ' | '-' | '+';
  /** The text without its line ending (a `\r` of a CRLF file stays). */
  text: string;
  /** False when the line has no line ending (`\ No newline at end of file`). */
  eol: boolean;
}

/** One `@@ -a,b +c,d @@` section. */
export interface Hunk {
  oldStart: number;
  oldLines: number;
  newStart: number;
  newLines: number;
  /** The text after the second `@@` (often a function name). */
  heading: string;
  lines: HunkLine[];
}

/** A parsed diff of one file. */
export interface FileDiff {
  /** Path from the `---` header, without `a/` (undefined when the diff has none). */
  oldPath?: string;
  /** Path from the `+++` header, without `b/`. */
  newPath?: string;
  hunks: Hunk[];
}

/** The diff cannot be read, or does not fit the file it is applied to. */
export class DiffError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'DiffError';
  }
}

const HUNK_HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;

function stripPrefix(path: string, prefix: string): string {
  const p = path.split('\t')[0] ?? path;
  return p.startsWith(prefix) ? p.slice(prefix.length) : p;
}

/** Parses a unified diff of one file. Throws {@link DiffError} when it is malformed. */
export function parseUnifiedDiff(text: string): FileDiff {
  const out: FileDiff = { hunks: [] };
  const rows = text.split('\n');
  // A diff ending with a newline leaves one empty string after the split.
  if (rows.length > 0 && rows[rows.length - 1] === '') rows.pop();
  let hunk: Hunk | undefined;
  let oldLeft = 0;
  let newLeft = 0;
  for (const [index, row] of rows.entries()) {
    const at = `line ${index + 1}`;
    if (hunk && (oldLeft > 0 || newLeft > 0)) {
      const kind = row[0];
      if (kind === ' ' || kind === '-' || kind === '+' || row === '') {
        // An empty row inside a hunk is an empty context line whose leading space was lost.
        const k = (row === '' ? ' ' : kind) as HunkLine['kind'];
        hunk.lines.push({ kind: k, text: row.slice(1), eol: true });
        if (k !== '+') oldLeft -= 1;
        if (k !== '-') newLeft -= 1;
        if (oldLeft < 0 || newLeft < 0) throw new DiffError(`${at}: more lines than the hunk header says`);
        continue;
      }
      if (row.startsWith('\\')) {
        markNoNewline(hunk, at);
        continue;
      }
      throw new DiffError(`${at}: the hunk ended early`);
    }
    if (row.startsWith('\\')) {
      if (!hunk) throw new DiffError(`${at}: a no-newline marker outside a hunk`);
      markNoNewline(hunk, at);
      continue;
    }
    if (row.startsWith('--- ')) {
      out.oldPath = stripPrefix(row.slice(4), 'a/');
      continue;
    }
    if (row.startsWith('+++ ')) {
      out.newPath = stripPrefix(row.slice(4), 'b/');
      continue;
    }
    const m = HUNK_HEADER.exec(row);
    if (m) {
      hunk = {
        oldStart: Number(m[1]),
        oldLines: m[2] === undefined ? 1 : Number(m[2]),
        newStart: Number(m[3]),
        newLines: m[4] === undefined ? 1 : Number(m[4]),
        heading: m[5] ?? '',
        lines: [],
      };
      oldLeft = hunk.oldLines;
      newLeft = hunk.newLines;
      out.hunks.push(hunk);
      continue;
    }
    if (hunk === undefined && (row.startsWith('diff ') || row.startsWith('index ') || row.startsWith('new file') || row.startsWith('deleted file'))) {
      continue;
    }
    throw new DiffError(`${at}: not part of a unified diff`);
  }
  if (oldLeft > 0 || newLeft > 0) throw new DiffError('the last hunk is shorter than its header says');
  return out;
}

function markNoNewline(hunk: Hunk, at: string): void {
  const last = hunk.lines[hunk.lines.length - 1];
  if (!last) throw new DiffError(`${at}: a no-newline marker before any line`);
  last.eol = false;
}

interface FileLine {
  text: string;
  eol: boolean;
}

function splitLines(text: string): FileLine[] {
  if (text === '') return [];
  const parts = text.split('\n');
  const lines: FileLine[] = parts.map((t) => ({ text: t, eol: true }));
  const last = lines[lines.length - 1];
  if (last && last.text === '') lines.pop();
  else if (last) last.eol = false;
  return lines;
}

function joinLines(lines: FileLine[]): string {
  return lines.map((l) => l.text + (l.eol ? '\n' : '')).join('');
}

/**
 * Applies the hunks of `diff` to `original`. With `selected`, only the hunks whose index is in
 * it are applied; the others keep the original text. Throws {@link DiffError} when a hunk does
 * not match the original (the file changed since the agent made the diff).
 */
export function applyDiff(original: string, diff: FileDiff, selected?: ReadonlySet<number>): string {
  const src = splitLines(original);
  const out: FileLine[] = [];
  let cursor = 0; // index into src of the next line not yet copied
  diff.hunks.forEach((hunk, index) => {
    // For a hunk that removes nothing, oldStart is the line after which it inserts.
    const start = hunk.oldLines === 0 ? hunk.oldStart : hunk.oldStart - 1;
    if (start < cursor) throw new DiffError(`hunk ${index + 1} overlaps the one before it`);
    if (start > src.length) throw new DiffError(`hunk ${index + 1} starts past the end of the file`);
    while (cursor < start) out.push(src[cursor++] as FileLine);
    const apply = selected === undefined || selected.has(index);
    for (const line of hunk.lines) {
      if (line.kind === '+') {
        if (apply) out.push({ text: line.text, eol: line.eol });
        continue;
      }
      const have = src[cursor];
      if (!have || have.text !== line.text) {
        throw new DiffError(`hunk ${index + 1} does not match the file at line ${cursor + 1}`);
      }
      cursor += 1;
      if (line.kind === ' ' || !apply) out.push({ text: have.text, eol: have.eol });
    }
  });
  while (cursor < src.length) out.push(src[cursor++] as FileLine);
  return joinLines(out);
}

/** Added and removed line counts, for "+3 −1" labels. */
export function countChanges(hunk: Hunk): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const l of hunk.lines) {
    if (l.kind === '+') added += 1;
    else if (l.kind === '-') removed += 1;
  }
  return { added, removed };
}

/** A one-line label for a hunk, for the hunk picker. */
export function describeHunk(hunk: Hunk): string {
  const { added, removed } = countChanges(hunk);
  const first = hunk.lines.find((l) => l.kind !== ' ');
  const sample = first ? `${first.kind} ${first.text.trim()}`.slice(0, 80) : '';
  const where = hunk.newLines === 0 ? `line ${hunk.oldStart}` : `lines ${hunk.newStart}-${hunk.newStart + hunk.newLines - 1}`;
  return `${where}: +${added} -${removed}${sample ? `  ${sample}` : ''}`;
}
