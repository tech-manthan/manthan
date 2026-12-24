// Checks the built site in dist/:
//  - no absolute local path (a home folder, the build machine's checkout) anywhere in the output;
//  - no tailnet host name or address;
//  - no GitHub link or mention (the user's rule);
//  - nothing loads from another origin: every script, stylesheet, icon and image is same-origin,
//    and CSS has no url(…) or @import pointing elsewhere;
//  - every page has one <h1>, a <main>, lang="en", and every <img> has an alt attribute.
import { readdirSync, readFileSync } from 'node:fs';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, '..', 'dist');
const checkout = resolve(here, '..', '..', '..');
const external = (u) => /^([a-z][a-z0-9+.-]*:|\/\/)/i.test(u) && !u.startsWith('data:');
const TEXT_RULES = [
  [/\/Users\/[A-Za-z0-9._-]+\//, 'an absolute macOS home path'],
  [/\/home\/[a-z_][a-z0-9_-]*\//, 'an absolute Linux home path'],
  [/[A-Za-z]:\\\\?Users\\\\?/, 'an absolute Windows home path'],
  [/\b[a-z0-9-]+\.[a-z0-9-]+\.ts\.net\b/i, 'a tailnet host name'],
  [/\b100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d{1,3}\.\d{1,3}\b/, 'a tailnet (CGNAT) address'],
  [/github/i, 'a GitHub link or mention'],
];
const problems = [];

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else yield p;
  }
}

let files = 0;
let pages = 0;
for (const file of walk(dist)) {
  const name = file.slice(dist.length + 1).replace(/\\/g, '/');
  if (!/\.(html|css|js|mjs|svg|json|txt|xml)$/.test(name)) continue;
  files += 1;
  const text = readFileSync(file, 'utf8');
  if (text.includes(checkout)) problems.push(`${name}: contains the local checkout path`);
  for (const [re, what] of TEXT_RULES) if (re.test(text)) problems.push(`${name}: ${what}`);
  if (name.endsWith('.html')) {
    pages += 1;
    for (const m of text.matchAll(/<(script|img|source|iframe|link)\b[^>]*?\s(src|href)\s*=\s*["']([^"']*)["'][^>]*>/g)) {
      if (m[1] === 'link' && /\srel=["'](canonical|alternate)["']/.test(m[0])) continue;
      if (external(m[3])) problems.push(`${name}: <${m[1]} ${m[2]}="${m[3]}"> loads from another origin`);
    }
    const h1 = (text.match(/<h1\b/g) ?? []).length;
    if (h1 !== 1) problems.push(`${name}: ${h1} <h1> elements (want 1)`);
    if (!/<main\b/.test(text)) problems.push(`${name}: no <main>`);
    if (!/<html[^>]*\slang="en"/.test(text)) problems.push(`${name}: no lang="en"`);
    for (const m of text.matchAll(/<img\b[^>]*>/g)) if (!/\salt=/.test(m[0])) problems.push(`${name}: <img> without alt`);
  } else if (name.endsWith('.css')) {
    for (const m of text.matchAll(/(?:url\(\s*["']?|@import\s+["'])([^"')\s]+)/g)) {
      if (external(m[1])) problems.push(`${name}: external ${m[1]}`);
    }
  }
}
if (pages === 0) problems.push('no pages in dist/ (run the build first)');
if (problems.length) {
  console.error(`dist check: ${problems.length} problem(s)`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`dist check: ${pages} pages, ${files} text files; no local paths, GitHub or other origins`);
