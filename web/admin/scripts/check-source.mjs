// Source lint for the web UI (threat model T-UI-01, T-UI-04; test `web_admin_forbids_html_directive`).
// Fails on anything that would break the SPA CSP in docs/specs/api.md or put tokens at risk:
//   dangerouslySetInnerHTML, innerHTML/outerHTML, insertAdjacentHTML, document.write
//                             raw HTML (XSS); reviewed static uses go in html-allowlist.txt
//   {@html …}                 the Svelte form, still refused anywhere under src/
//   eval / new Function       forbidden by script-src 'self' (no 'unsafe-eval')
//   style="…" (string attribute), <style>/<script> elements in JSX
//                             inline styles/scripts, blocked by the CSP (no 'unsafe-inline').
//                             React `style={{…}}` sets CSSOM properties, which the CSP allows;
//                             it is kept for computed geometry only (reviewed in code review).
//   javascript: URLs
//   localStorage, sessionStorage, indexedDB   tokens stay in memory only (ADR-0007)
//   http(s):// URLs           no CDNs or external origins (docs links allowed in comments only)
import { readdirSync, readFileSync, existsSync } from 'node:fs';
import { join, relative, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const src = join(root, 'src');
// The theme module shared by the console and the web chat is part of this app's bundle too.
const shared = join(root, '..', 'shared');
const sources = () => [src, shared].filter((d) => existsSync(d)).flatMap((d) => [...walk(d)]);
const allowFile = join(root, 'scripts', 'html-allowlist.txt');
const htmlAllow = new Set(
  existsSync(allowFile)
    ? readFileSync(allowFile, 'utf8').split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'))
    : [],
);

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (/\.(tsx|ts|jsx|js|css|html)$/.test(e.name)) yield p;
  }
}

/** Blanks out line, block and HTML comments, keeping line numbers. */
function stripComments(text) {
  return text
    .replace(/<!--[\s\S]*?-->/g, (m) => m.replace(/[^\n]/g, ' '))
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, ' '))
    .replace(/(^|[^:'"`\\])\/\/.*$/gm, (m, p) => p + ' '.repeat(m.length - p.length));
}

const RULES = [
  { re: /\{@html\b/, msg: '{@html} is forbidden (T-UI-01)', html: true },
  { re: /\bdangerouslySetInnerHTML\b/, msg: 'dangerouslySetInnerHTML is forbidden (T-UI-01)', html: true },
  { re: /\.(innerHTML|outerHTML)\s*=|\binsertAdjacentHTML\b|\bdocument\.write\b/, msg: 'raw HTML insertion is forbidden (T-UI-01)', html: true },
  { re: /\beval\s*\(/, msg: 'eval is forbidden by the CSP' },
  { re: /\bnew\s+Function\b/, msg: 'new Function is forbidden by the CSP' },
  { re: /\b(localStorage|sessionStorage|indexedDB)\b/, msg: 'browser storage is forbidden: tokens stay in memory' },
  { re: /javascript:/i, msg: 'javascript: URLs are forbidden' },
  { re: /https?:\/\//, msg: 'external URL: the SPA must work offline and load nothing from other origins' },
];
const JSX_RULES = [
  { re: /\sstyle\s*=\s*["']/, msg: 'inline style attribute is blocked by the CSP (use a class)' },
  { re: /<(style|script)\b/, msg: '<style>/<script> elements are inline, blocked by the CSP' },
];

const problems = [];
let files = 0;
for (const file of sources()) {
  if (/\.test\.tsx?$/.test(file) || file.startsWith(join(src, 'test'))) continue; // tests are not shipped
  files += 1;
  const rel = relative(root, file);
  const raw = readFileSync(file, 'utf8');
  const text = stripComments(raw);
  const rules = /\.(tsx|jsx)$/.test(file) ? [...RULES, ...JSX_RULES] : RULES;
  const lines = text.split('\n');
  for (const rule of rules) {
    if (rule.multi) {
      if (rule.re.test(text)) problems.push(`${rel}: ${rule.msg}`);
      continue;
    }
    lines.forEach((line, i) => {
      if (!rule.re.test(line)) return;
      if (rule.html && htmlAllow.has(`${rel}:${i + 1}`)) return;
      problems.push(`${rel}:${i + 1}: ${rule.msg}`);
    });
  }
}
// The {@html} check also runs on the raw text (comments included), as the threat model's grep does.
for (const file of sources()) {
  const rel = relative(root, file);
  readFileSync(file, 'utf8').split('\n').forEach((line, i) => {
    if (line.includes('{@html') && !htmlAllow.has(`${rel}:${i + 1}`) && !problems.some((p) => p.startsWith(`${rel}:${i + 1}:`)))
      problems.push(`${rel}:${i + 1}: {@html} is forbidden (T-UI-01)`);
  });
}

if (problems.length) {
  console.error(`source lint: ${problems.length} problem(s)`);
  for (const p of [...new Set(problems)]) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`source lint: ${files} files ok (raw HTML, eval, inline styles, storage, external URLs)`);
