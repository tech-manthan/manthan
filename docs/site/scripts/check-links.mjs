// Fails on a broken internal link in the built site: every same-origin href (and the docs
// links the web console uses, web/admin/src/lib/docsLinks.ts) must point at a page that exists
// in dist/, and a #fragment at an id on that page.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, '..', 'dist');
const BASE = '/docs/';
const consoleLinks = resolve(here, '../../../web/admin/src/lib/docsLinks.ts');

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (e.name.endsWith('.html')) yield p;
  }
}

const decode = (v) => v.replace(/&amp;/g, '&').replace(/&quot;/g, '"').replace(/&#39;/g, "'");
const pages = new Map(); // URL path → Set of ids
for (const file of walk(dist)) {
  const rel = file.slice(dist.length + 1).replace(/\\/g, '/');
  const url = BASE + (rel === 'index.html' ? '' : rel.endsWith('/index.html') ? rel.slice(0, -10) : rel);
  const html = readFileSync(file, 'utf8');
  pages.set(url, new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((m) => decode(m[1]))));
}

const problems = [];
function check(from, href) {
  if (/^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(href)) return; // another origin, mailto:, tel:
  const target = new URL(href, `http://docs.invalid${from}`);
  let path = decodeURI(target.pathname);
  const frag = decodeURIComponent(target.hash.slice(1));
  if (!path.startsWith(BASE)) {
    // Links out of the docs: only the console root is expected.
    if (path !== '/') problems.push(`${from}: ${href} leaves /docs/`);
    return;
  }
  if (/\.[a-z0-9]+$/i.test(path)) {
    if (!existsSync(join(dist, path.slice(BASE.length)))) problems.push(`${from}: ${href} (no such file)`);
    return;
  }
  if (!path.endsWith('/')) {
    problems.push(`${from}: ${href} (no trailing slash; the server would redirect)`);
    path += '/';
  }
  const ids = pages.get(path);
  if (!ids) problems.push(`${from}: ${href} (no such page)`);
  else if (frag && frag !== '_top' && !ids.has(frag)) problems.push(`${from}: ${href} (no #${frag} on that page)`);
}

let links = 0;
for (const file of walk(dist)) {
  const rel = file.slice(dist.length + 1).replace(/\\/g, '/');
  const from = BASE + rel.replace(/index\.html$/, '');
  if (rel === '404.html') continue; // served at any path
  const html = readFileSync(file, 'utf8');
  for (const m of html.matchAll(/<a\b[^>]*?\shref="([^"]*)"/g)) {
    links += 1;
    check(from, decode(m[1]));
  }
}

let fromConsole = 0;
if (existsSync(consoleLinks)) {
  const src = readFileSync(consoleLinks, 'utf8');
  for (const m of src.matchAll(/'(\/docs\/[^']*)'/g)) {
    fromConsole += 1;
    // `<key>` placeholders are filled in by the console; check the page part only.
    check('web/admin/src/lib/docsLinks.ts', m[1].replace(/#\$\{[^}]*\}$/, '').replace(/#$/, ''));
  }
}

if (problems.length) {
  console.error(`link check: ${problems.length} broken link(s)`);
  for (const p of [...new Set(problems)]) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`link check: ${links} links on ${pages.size} pages and ${fromConsole} console links, all resolve`);
