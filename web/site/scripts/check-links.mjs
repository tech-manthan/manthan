// Fails on a broken link in the built site:
//  - every link inside the site (under its base, MANTHAN_SITE_BASE, default "/") must point at a
//    page or file in dist/, and a #fragment at an id on that page;
//  - every link into the documentation (under PUBLIC_DOCS_BASE, default "/docs/") must name a
//    page that exists in docs/site/src/content/docs, with a trailing slash;
//  - links to other origins are not allowed at all (no domain is fixed yet), except mailto:.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, '..', 'dist');
const docsContent = resolve(here, '..', '..', '..', 'docs', 'site', 'src', 'content', 'docs');
const slash = (b) => b.replace(/\/+$/, '') + '/';
const BASE = slash(process.env.MANTHAN_SITE_BASE || '/');
const DOCS = slash(process.env.PUBLIC_DOCS_BASE || '/docs/');

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (e.name.endsWith('.html')) yield p;
  }
}

const decode = (v) => v.replace(/&amp;/g, '&').replace(/&quot;/g, '"').replace(/&#39;/g, "'");
const urlOf = (rel) => BASE + (rel === 'index.html' ? '' : rel.endsWith('/index.html') ? rel.slice(0, -10) : rel);
const pages = new Map(); // URL path → Set of ids
for (const file of walk(dist)) {
  const rel = file.slice(dist.length + 1).replace(/\\/g, '/');
  const html = readFileSync(file, 'utf8');
  pages.set(urlOf(rel), new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((m) => decode(m[1]))));
}

/** True when the docs have a page at this path (relative to the docs base). */
function docsPageExists(path) {
  const p = path.replace(/\/$/, '');
  if (p === '') return existsSync(join(docsContent, 'index.mdx')) || existsSync(join(docsContent, 'index.md'));
  return ['.md', '.mdx', '/index.md', '/index.mdx'].some((ext) => existsSync(join(docsContent, p + ext)));
}

const problems = [];
let links = 0;
let docsLinks = 0;
function check(from, href) {
  if (href.startsWith('mailto:')) return;
  if (/^(?:[a-z][a-z0-9+.-]*:|\/\/)/i.test(href)) {
    if (!href.startsWith(DOCS)) problems.push(`${from}: ${href} links to another origin`);
    else docsLinks += 1;
    return;
  }
  const target = new URL(href, `http://site.invalid${from}`);
  const path = decodeURI(target.pathname);
  const frag = decodeURIComponent(target.hash.slice(1));
  if (path.startsWith(DOCS)) {
    docsLinks += 1;
    if (!path.endsWith('/')) problems.push(`${from}: ${href} (docs links end with a slash)`);
    else if (!docsPageExists(path.slice(DOCS.length))) problems.push(`${from}: ${href} (no such docs page)`);
    return;
  }
  if (!path.startsWith(BASE)) {
    problems.push(`${from}: ${href} leaves the site`);
    return;
  }
  if (/\.[a-z0-9]+$/i.test(path)) {
    if (!existsSync(join(dist, path.slice(BASE.length)))) problems.push(`${from}: ${href} (no such file)`);
    return;
  }
  if (!path.endsWith('/')) problems.push(`${from}: ${href} (no trailing slash)`);
  const ids = pages.get(path.endsWith('/') ? path : path + '/');
  if (!ids) problems.push(`${from}: ${href} (no such page)`);
  else if (frag && !ids.has(frag)) problems.push(`${from}: ${href} (no #${frag} on that page)`);
}

for (const file of walk(dist)) {
  const rel = file.slice(dist.length + 1).replace(/\\/g, '/');
  const from = urlOf(rel);
  const html = readFileSync(file, 'utf8');
  for (const m of html.matchAll(/<(?:a|link)\b[^>]*?\shref="([^"]*)"/g)) {
    links += 1;
    check(from, decode(m[1]));
  }
  for (const m of html.matchAll(/<(?:img|script)\b[^>]*?\ssrc="([^"]*)"/g)) {
    links += 1;
    check(from, decode(m[1]));
  }
  for (const m of html.matchAll(/\saria-controls="([^"]+)"/g)) {
    if (!pages.get(from).has(m[1])) problems.push(`${from}: aria-controls="${m[1]}" names no element`);
  }
}

if (problems.length) {
  console.error(`link check: ${problems.length} broken link(s)`);
  for (const p of [...new Set(problems)]) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`link check: ${links} links on ${pages.size} pages (${docsLinks} into the docs), all resolve`);
