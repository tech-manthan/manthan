// Licence report for every npm package of the docs site in package-lock.json (all of them are
// build tools: the site is static files). The same rules as web/admin/scripts/check-licenses.mjs:
// fails unless each package's licence is on the permissive allow-list from CLAUDE.md.
//  - OFL-1.1 is allowed for font packages under `@fontsource/` only (bundled web fonts).
//  - BY_NAME allows one more licence for one named package, each listed in
//    docs/phases/requests.md. Approved 2026-12-24 (Astro's own dependencies, build time only, nothing of
//    them is shipped): BlueOak-1.0.0 (a permissive licence) for lru-cache, sax and
//    common-ancestor-path; CC0-1.0 (a public-domain dedication) for mdn-data (CSS data used by
//    svgo). `isbot` (approved 2026-12-24) is allowed by name too, should a dependency bring it in.
//  - sharp is replaced by an empty local stub (stubs/sharp, package.json `overrides`): its
//    libvips binaries are LGPL-3.0, and the site uses no image processing.
//  - The stub itself is our own code: local packages (lock entries outside node_modules, or
//    links) are not checked.
// Reads the `license` field npm records in the lock file, and falls back to the installed
// package.json when the lock has none. No dependencies, so it cannot be skewed by one.
import { readFileSync, existsSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const ALLOWED = new Set([
  'MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', '0BSD', 'ISC', 'Zlib',
  'MPL-2.0', 'CDLA-Permissive-2.0',
]);

/** Licences allowed only for packages whose name starts with the given scope. */
const SCOPED = [{ prefix: '@fontsource/', licences: new Set(['OFL-1.1']) }];

/** Approved for one package only: name → [licence, request row]. */
export const BY_NAME = new Map([
  ['isbot', ['Unlicense', 'approved 2026-12-24']],
  ['lru-cache', ['BlueOak-1.0.0', 'approved 2026-12-24, build time only']],
  ['sax', ['BlueOak-1.0.0', 'approved 2026-12-24, build time only']],
  ['common-ancestor-path', ['BlueOak-1.0.0', 'approved 2026-12-24, build time only']],
  ['mdn-data', ['CC0-1.0', 'approved 2026-12-24, build time only']],
]);

/** True when an SPDX expression is satisfied by allowed licences. */
export function allowed(expr) {
  if (!expr) return false;
  const e = expr.replace(/^\(|\)$/g, '').trim();
  if (e.includes(' OR ')) return e.split(' OR ').some((p) => allowed(p.trim()));
  if (e.includes(' AND ')) return e.split(' AND ').every((p) => allowed(p.trim()));
  return ALLOWED.has(e);
}

const lock = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8'));
const counts = new Map();
const bad = [];
for (const [path, meta] of Object.entries(lock.packages ?? {})) {
  if (path === '' || meta.link || !path.includes('node_modules/')) continue;
  let lic = meta.license;
  if (!lic) {
    const pj = join(root, path, 'package.json');
    if (existsSync(pj)) {
      const p = JSON.parse(readFileSync(pj, 'utf8'));
      lic = typeof p.license === 'string' ? p.license : p.license?.type;
    }
  }
  const name = path.replace(/^.*node_modules\//, '');
  const key = lic ?? 'UNKNOWN';
  counts.set(key, (counts.get(key) ?? 0) + 1);
  if (allowed(lic)) continue;
  const scoped = SCOPED.find((s) => name.startsWith(s.prefix));
  if (scoped && lic && scoped.licences.has(lic)) continue;
  const byName = BY_NAME.get(name);
  if (byName && byName[0] === lic) {
    console.log(`  allowed for this package only: ${name}@${meta.version} (${lic}, ${byName[1]})`);
    continue;
  }
  bad.push(`${name}@${meta.version}: ${key}`);
}
const total = [...counts.values()].reduce((a, b) => a + b, 0);
console.log(`licence report: ${total} packages`);
for (const [lic, n] of [...counts].sort((a, b) => b[1] - a[1])) console.log(`  ${lic}: ${n}`);
if (bad.length) {
  console.error(`not on the allow-list (${bad.length}):`);
  for (const b of bad) console.error(`  ${b}`);
  process.exit(1);
}
console.log('all licences allowed');
