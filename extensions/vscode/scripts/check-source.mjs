// Source lint for the extension. Fails on:
//   innerHTML/outerHTML, insertAdjacentHTML, document.write   model output must never be parsed as HTML
//   eval, new Function                                        blocked by the webview CSP anyway
//   inline <style>/<script> bodies, style="..."               the CSP allows the bundled files only
//   http(s):// URLs outside comments                          the extension loads nothing from the web
//   host:port addresses                                       addresses come from the agent's config
//   absolute home or temp paths                               nothing of one machine in the sources
//   plan labels (phase or workstream numbers, request rows)   they belong in docs/phases only
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const DIRS = ['src', 'test', 'scripts', 'media'];

function* walk(dir) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) yield* walk(p);
    else if (/\.(ts|mjs|js|css|json|md)$/.test(name)) yield p;
  }
}

/** Blanks out comments, keeping line numbers. */
function stripComments(text) {
  return text
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, ' '))
    .replace(/(^|[^:'"`\\])\/\/.*$/gm, (m, p) => p + ' '.repeat(m.length - p.length));
}

const CODE_RULES = [
  { re: /\.(innerHTML|outerHTML)\s*=|\binsertAdjacentHTML\b|\bdocument\.write\b/, msg: 'raw HTML insertion' },
  { re: /\beval\s*\(|\bnew\s+Function\b/, msg: 'eval / new Function' },
  { re: /<style[\s>]|\sstyle\s*=\s*["']/, msg: 'inline style (the webview CSP allows the stylesheet file only)' },
  { re: /https?:\/\//, msg: 'URL outside a comment (the extension loads nothing from the web)' },
];
// Checked on the raw text, comments included.
const TEXT_RULES = [
  { re: /\/Users\/[A-Za-z]|\/home\/[a-z][a-z0-9_-]*\/|\/private\/tmp|[A-Za-z]:\\Users\\/, msg: 'absolute local path' },
  { re: /\b(?:localhost|127\.0\.0\.1|0\.0\.0\.0):\d+/, msg: 'hard-coded address and port' },
  { re: /\b[Pp]hase \d|\bworkstream\b|\b[1-9]\.[A-Z]\b(?!\w)|\brequest (?:row )?#?\d{2,}/, msg: 'plan label (keep those in docs/phases)' },
];

const SELF = join(root, 'scripts', 'check-source.mjs');
const problems = [];
let files = 0;
for (const d of DIRS) {
  for (const file of walk(join(root, d))) {
    if (file === SELF) continue;
    files += 1;
    const rel = relative(root, file);
    const raw = readFileSync(file, 'utf8');
    const rawLines = raw.split('\n');
    rawLines.forEach((line, i) => {
      for (const r of TEXT_RULES) if (r.re.test(line)) problems.push(`${rel}:${i + 1}: ${r.msg}`);
    });
    // Tests may build HTML and URLs for fixtures; the shipped code may not.
    if (!rel.startsWith('src') || !/\.ts$/.test(rel)) continue;
    stripComments(raw)
      .split('\n')
      .forEach((line, i) => {
        for (const r of CODE_RULES) if (r.re.test(line)) problems.push(`${rel}:${i + 1}: ${r.msg}`);
      });
  }
}

if (problems.length) {
  console.error(`source lint: ${problems.length} problem(s)`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`source lint: ${files} files ok`);
