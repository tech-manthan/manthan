// After `astro build`: makes every page work under the docs CSP (script-src and style-src
// 'self', no 'unsafe-inline'; docs/specs/api.md § Security headers).
//
// Astro and Starlight inline a few small scripts (the colour-mode switch before first paint, the
// sidebar state) and write some `style="…"` attributes (icon sizes, the theme select width).
// This moves each inline script into a file under _astro/ (named by its content hash, so it is
// cached like the rest) and turns each style attribute into a class whose rule is in one
// generated stylesheet. Classic scripts stay classic and in place, so they still run before the
// rest of the page is parsed. check-dist.mjs then fails if anything inline is left.
import { createHash } from 'node:crypto';
import { existsSync, readdirSync, readFileSync, rmSync, writeFileSync, mkdirSync } from 'node:fs';
import { join, dirname, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const dist = join(dirname(fileURLToPath(import.meta.url)), '..', 'dist');
const BASE = '/docs/';
const assets = join(dist, '_astro');
mkdirSync(assets, { recursive: true });

const hash = (text) => createHash('sha256').update(text).digest('hex').slice(0, 12);

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else if (e.name.endsWith('.html')) yield p;
  }
}

const decode = (v) =>
  v.replace(/&quot;/g, '"').replace(/&#39;/g, "'").replace(/&#x27;/g, "'").replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&amp;/g, '&');

/** Start tags with their attributes, honouring quotes (so `>` in a value does not end a tag). */
function rewriteTags(html, fn) {
  let out = '';
  let i = 0;
  while (i < html.length) {
    const lt = html.indexOf('<', i);
    if (lt < 0) {
      out += html.slice(i);
      break;
    }
    out += html.slice(i, lt);
    // Skip comments, end tags, doctype and the bodies of script/style elements.
    if (html.startsWith('<!--', lt)) {
      const end = html.indexOf('-->', lt);
      const stop = end < 0 ? html.length : end + 3;
      out += html.slice(lt, stop);
      i = stop;
      continue;
    }
    if (!/[a-zA-Z]/.test(html[lt + 1] ?? '')) {
      out += '<';
      i = lt + 1;
      continue;
    }
    let j = lt + 1;
    let quote = null;
    while (j < html.length) {
      const c = html[j];
      if (quote) {
        if (c === quote) quote = null;
      } else if (c === '"' || c === "'") quote = c;
      else if (c === '>') break;
      j += 1;
    }
    const tag = html.slice(lt, j + 1);
    const name = /^<([a-zA-Z][\w:-]*)/.exec(tag)[1].toLowerCase();
    out += fn(tag, name);
    i = j + 1;
    if (name === 'script' || name === 'style') {
      const close = html.toLowerCase().indexOf(`</${name}`, i);
      const stop = close < 0 ? html.length : close;
      out += html.slice(i, stop);
      i = stop;
    }
  }
  return out;
}

// Pagefind also writes its ready-made UIs; the site uses its own search (src/scripts/search.ts),
// so they are not shipped.
const pagefindDir = join(dist, 'pagefind');
if (existsSync(pagefindDir)) {
  for (const f of readdirSync(pagefindDir)) {
    if (/^pagefind-(ui|component-ui|modular-ui|highlight)\./.test(f)) rmSync(join(pagefindDir, f));
  }
}

const styles = new Map(); // declaration → class
const scripts = new Map(); // content hash → file
let pages = 0;
let movedScripts = 0;
let movedStyles = 0;

for (const file of walk(dist)) {
  let html = readFileSync(file, 'utf8');
  // 1. Inline scripts → files.
  html = html.replace(/<script\b([^>]*)>([\s\S]*?)<\/script>/g, (whole, attrs, body) => {
    if (/\ssrc\s*=/.test(attrs) || body.trim() === '') return whole;
    const type = /\stype\s*=\s*["']?([^"'\s>]+)/.exec(attrs)?.[1];
    if (type && type !== 'module' && !/javascript/.test(type)) return whole; // data blocks
    const h = hash(body);
    const name = `inline.${h}.js`;
    if (!scripts.has(h)) {
      writeFileSync(join(assets, name), body.trim() + '\n');
      scripts.set(h, name);
    }
    movedScripts += 1;
    return `<script${attrs} src="${BASE}_astro/${name}"></script>`;
  });
  // 2. style="…" → class.
  html = rewriteTags(html, (tag) => {
    const m = /\sstyle\s*=\s*("([^"]*)"|'([^']*)')/.exec(tag);
    if (!m) return tag;
    const decl = decode(m[2] ?? m[3] ?? '').trim().replace(/;?\s*$/, ';');
    let tagOut = tag.slice(0, m.index) + tag.slice(m.index + m[0].length);
    if (decl === ';') return tagOut;
    let cls = styles.get(decl);
    if (!cls) {
      cls = `sx-${hash(decl).slice(0, 8)}`;
      styles.set(decl, cls);
    }
    movedStyles += 1;
    const c = /\sclass\s*=\s*("([^"]*)"|'([^']*)')/.exec(tagOut);
    if (c) {
      const value = `${c[2] ?? c[3] ?? ''} ${cls}`.trim();
      tagOut = `${tagOut.slice(0, c.index)} class="${value}"${tagOut.slice(c.index + c[0].length)}`;
    } else {
      tagOut = tagOut.replace(/^<([a-zA-Z][\w:-]*)/, `<$1 class="${cls}"`);
    }
    return tagOut;
  });
  writeFileSync(file, html);
  pages += 1;
}

// One stylesheet for every page. Unlayered, and repeated class selectors, so the rules win over
// Starlight's layered styles as the attribute did; script changes to `element.style` still win.
const css = [...styles].map(([decl, cls]) => `.${cls}.${cls}.${cls}{${decl}}`).join('\n') + '\n';
const cssName = `inline.${hash(css)}.css`;
writeFileSync(join(assets, cssName), css);
for (const file of walk(dist)) {
  const html = readFileSync(file, 'utf8');
  if (!html.includes(' sx-') && !html.includes('"sx-')) continue;
  writeFileSync(file, html.replace('</head>', `<link rel="stylesheet" href="${BASE}_astro/${cssName}"></head>`));
}
console.log(
  `externalize: ${pages} pages, ${movedScripts} inline scripts → ${scripts.size} files, ` +
    `${movedStyles} style attributes → ${styles.size} classes in ${relative(dist, join(assets, cssName))}`,
);
