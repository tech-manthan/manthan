// Licence report for every npm package in package-lock.json (dev and runtime).
// Fails unless each package's licence is on the permissive allow-list from CLAUDE.md.
// Scoped additions (ADR-0019):
//  - OFL-1.1 is allowed for font packages under `@fontsource/` only (bundled web fonts).
//  - PENDING lists packages whose licence awaits the user's decision (docs/phases/requests.md).
//    They are reported on every run, must not be in the shipped bundle (check-dist.mjs fails if
//    their code shows up in dist/), and must be removed from here once decided.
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

/** Awaiting the user's decision: name → [licence, request row, why it is not shipped]. */
export const PENDING = new Map([
  ['isbot', ['Unlicense', 'request 121', 'imported only by the SSR module of @tanstack/router-core']],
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
  if (path === '') continue;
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
  const pending = PENDING.get(name);
  if (pending && pending[0] === lic) {
    console.warn(`  pending approval: ${name}@${meta.version} (${lic}, ${pending[1]}): ${pending[2]}`);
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
