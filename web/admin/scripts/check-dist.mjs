// Checks the built bundle in dist/ (threat model T-UI-04, test `spa_bundle_references_no_external_origins`):
//  - index.html has no inline <script> or <style>, no style attributes, and every src/href is
//    relative (no scheme, no protocol-relative `//`);
//  - CSS has no url(…) or @import pointing at another origin;
//  - JS references no external origin: every http(s) URL in it must be one of the known
//    non-resource strings (XML namespaces, Svelte error-doc links in messages).
import { readdirSync, readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const dist = join(dirname(fileURLToPath(import.meta.url)), '..', 'dist');
const TEXT_ONLY_URLS = [/^http:\/\/www\.w3\.org\/(1999\/xhtml|1999\/xlink|2000\/svg|1998\/Math\/MathML)$/, /^https:\/\/svelte\.dev\/e\/[a-z_]+$/];
const problems = [];

function* walk(dir) {
  for (const e of readdirSync(dir, { withFileTypes: true })) {
    const p = join(dir, e.name);
    if (e.isDirectory()) yield* walk(p);
    else yield p;
  }
}

const html = readFileSync(join(dist, 'index.html'), 'utf8');
for (const m of html.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script>/g)) {
  if (!/\ssrc=/.test(m[1]) || m[2].trim()) problems.push('index.html: inline <script>');
}
if (/<style\b/.test(html)) problems.push('index.html: inline <style>');
if (/\sstyle\s*=/.test(html)) problems.push('index.html: style attribute');
for (const m of html.matchAll(/\s(src|href)\s*=\s*["']([^"']*)["']/g)) {
  if (/^([a-z][a-z0-9+.-]*:|\/\/)/i.test(m[2])) problems.push(`index.html: ${m[1]}="${m[2]}" is not relative`);
}

for (const file of walk(dist)) {
  const name = file.slice(dist.length + 1);
  if (file.endsWith('.css')) {
    const css = readFileSync(file, 'utf8');
    for (const m of css.matchAll(/(?:url\(\s*["']?|@import\s+["'])([^"')\s]+)/g)) {
      if (/^([a-z][a-z0-9+.-]*:|\/\/)/i.test(m[1]) && !m[1].startsWith('data:')) problems.push(`${name}: external ${m[1]}`);
    }
  } else if (file.endsWith('.js')) {
    const js = readFileSync(file, 'utf8');
    for (const m of js.matchAll(/https?:\/\/[^\s"'`)\\]+/g)) {
      if (!TEXT_ONLY_URLS.some((re) => re.test(m[0]))) problems.push(`${name}: external URL ${m[0]}`);
    }
    if (/\beval\(|new Function\(/.test(js)) problems.push(`${name}: eval/new Function`);
  }
}

if (problems.length) {
  console.error(`dist check: ${problems.length} problem(s)`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log('dist check: no inline scripts or styles, no external origins');
