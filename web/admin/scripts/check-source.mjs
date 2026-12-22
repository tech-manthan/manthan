// Source lint for the admin SPA (threat model T-UI-01, T-UI-04; test `web_admin_forbids_html_directive`).
// Fails on anything that would break the SPA CSP in docs/specs/api.md or put tokens at risk:
//   {@html …}                 raw HTML (XSS); reviewed static uses go in html-allowlist.txt
//   eval / new Function       forbidden by script-src 'self' (no 'unsafe-eval')
//   style="…" / style:prop    inline styles, blocked by style-src 'self' (no 'unsafe-inline')
//   <script> / <style> in <svelte:head>, javascript: URLs
//   localStorage, sessionStorage, indexedDB   tokens stay in memory only (ADR-0007)
//   http(s):// URLs           no CDNs or external origins (docs links allowed in comments only)
import { readdirSync, readFileSync, existsSync } from 'node:fs';
import { join, relative, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const src = join(root, 'src');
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
    else if (/\.(svelte|ts|js|css|html)$/.test(e.name)) yield p;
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
  { re: /\beval\s*\(/, msg: 'eval is forbidden by the CSP' },
  { re: /\bnew\s+Function\b/, msg: 'new Function is forbidden by the CSP' },
  { re: /\b(localStorage|sessionStorage|indexedDB)\b/, msg: 'browser storage is forbidden: tokens stay in memory' },
  { re: /javascript:/i, msg: 'javascript: URLs are forbidden' },
  { re: /https?:\/\//, msg: 'external URL: the SPA must work offline and load nothing from other origins' },
];
const SVELTE_RULES = [
  { re: /\sstyle\s*=/, msg: 'inline style attribute is blocked by the CSP (use a class)' },
  { re: /\sstyle:[a-z-]+/, msg: 'style: directive sets inline styles, blocked by the CSP' },
  { re: /<svelte:head>[\s\S]*?<(script|style)\b/, msg: '<script>/<style> in <svelte:head> is inline', multi: true },
];

const problems = [];
let files = 0;
for (const file of walk(src)) {
  if (/\.test\.ts$/.test(file) || file.startsWith(join(src, 'test'))) continue; // tests are not shipped
  files += 1;
  const rel = relative(root, file);
  const raw = readFileSync(file, 'utf8');
  const text = stripComments(raw);
  const rules = file.endsWith('.svelte') ? [...RULES, ...SVELTE_RULES] : RULES;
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
for (const file of walk(src)) {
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
console.log(`source lint: ${files} files ok ({@html}, eval, inline styles, storage, external URLs)`);
