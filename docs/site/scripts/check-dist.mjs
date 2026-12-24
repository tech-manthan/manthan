// Checks the built site in dist/ against the docs CSP (docs/specs/api.md § Security headers) and
// the rule that the docs load nothing from another origin:
//  - no inline <script> (every script has a src), no <style> element, no style="…" attribute,
//    no on…= event-handler attribute, no javascript: URL;
//  - every resource URL (script src, link href for stylesheets/icons/preloads, img src) is
//    same-origin; links to other sites (<a href>) are fine, they are navigation;
//  - CSS has no url(…) or @import pointing at another origin;
//  - JS references no external origin, except strings that are never fetched;
//  - no eval or new Function in shipped JS (script-src has no 'unsafe-eval');
//  - the search index exists.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const dist = join(dirname(fileURLToPath(import.meta.url)), '..', 'dist');
// URLs that appear in shipped JS only as text: XML namespaces (SVG built through the DOM), and
// the dummy base Pagefind parses relative result URLs against (`new URL(u, "https://example.com")`).
const TEXT_ONLY_URLS = [
  /^http:\/\/www\.w3\.org\/(2000\/svg|1999\/xhtml|1999\/xlink)$/,
  /^https:\/\/example\.com\$\{/,
];
const external = (u) => /^([a-z][a-z0-9+.-]*:|\/\/)/i.test(u) && !u.startsWith('data:');
const problems = [];

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else yield p;
  }
}

let pages = 0;
for (const file of walk(dist)) {
  const name = file.slice(dist.length + 1);
  if (file.endsWith('.html')) {
    pages += 1;
    const html = readFileSync(file, 'utf8');
    for (const m of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
      const type = /\stype\s*=\s*["']?([^"'\s>]+)/.exec(m[1])?.[1];
      const data = type && type !== 'module' && !/javascript/.test(type);
      if (!data && (!/\ssrc=/.test(m[1]) || m[2].trim())) problems.push(`${name}: inline <script>`);
    }
    if (/<style\b/i.test(html)) problems.push(`${name}: inline <style>`);
    const tags = html.replace(/<script\b[\s\S]*?<\/script>/g, '');
    if (/<[a-zA-Z][^>]*\sstyle\s*=/.test(tags)) problems.push(`${name}: style attribute`);
    if (/<[a-zA-Z][^>]*\son[a-z]+\s*=/.test(tags)) problems.push(`${name}: event-handler attribute`);
    if (/javascript:/i.test(tags)) problems.push(`${name}: javascript: URL`);
    for (const m of html.matchAll(/<(script|img|source|iframe|link)\b[^>]*?\s(src|href)\s*=\s*["']([^"']*)["'][^>]*>/g)) {
      if (m[1] === 'link' && /\srel=["'](canonical|alternate|sitemap)["']/.test(m[0])) continue;
      if (external(m[3])) problems.push(`${name}: <${m[1]} ${m[2]}="${m[3]}"> loads from another origin`);
    }
  } else if (file.endsWith('.css')) {
    const css = readFileSync(file, 'utf8');
    for (const m of css.matchAll(/(?:url\(\s*["']?|@import\s+["'])([^"')\s]+)/g)) {
      if (external(m[1])) problems.push(`${name}: external ${m[1]}`);
    }
  } else if (file.endsWith('.js') || file.endsWith('.mjs')) {
    const js = readFileSync(file, 'utf8');
    for (const m of js.matchAll(/https?:\/\/[^\s"'`)\\]+/g)) {
      if (!TEXT_ONLY_URLS.some((re) => re.test(m[0]))) problems.push(`${name}: external URL ${m[0]}`);
    }
    if (/\beval\(|new Function\(/.test(js)) problems.push(`${name}: eval/new Function`);
  }
}
if (!existsSync(join(dist, 'pagefind', 'pagefind.js'))) problems.push('pagefind/pagefind.js: the search index was not built');
if (!existsSync(join(dist, '404.html'))) problems.push('404.html is missing');

if (problems.length) {
  console.error(`dist check: ${problems.length} problem(s)`);
  for (const p of [...new Set(problems)]) console.error(`  ${p}`);
  process.exit(1);
}
console.log(`dist check: ${pages} pages, no inline scripts or styles, nothing from another origin`);
