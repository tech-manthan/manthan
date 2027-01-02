// Fails unless every npm package in package-lock.json (all are development tools: the extension
// bundles its code and has no runtime dependencies) has a licence on the project allow-list.
import { readFileSync, existsSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const ALLOWED = new Set(['MIT', 'Apache-2.0', 'BSD-2-Clause', 'BSD-3-Clause', '0BSD', 'ISC', 'Zlib', 'MPL-2.0']);

function allowed(expr) {
  if (!expr) return false;
  const e = expr.replace(/^\(|\)$/g, '').trim();
  if (e.includes(' OR ')) return e.split(' OR ').some((p) => allowed(p.trim()));
  if (e.includes(' AND ')) return e.split(' AND ').every((p) => allowed(p.trim()));
  return ALLOWED.has(e);
}

const lock = JSON.parse(readFileSync(join(root, 'package-lock.json'), 'utf8'));
const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
const bad = [];
let count = 0;
if (Object.keys(pkg.dependencies ?? {}).length > 0) bad.push('package.json: the extension must have no runtime dependencies (esbuild bundles what it uses)');
for (const [path, meta] of Object.entries(lock.packages ?? {})) {
  if (path === '') continue;
  count += 1;
  let licence = meta.license;
  const manifest = join(root, path, 'package.json');
  if (!licence && existsSync(manifest)) licence = JSON.parse(readFileSync(manifest, 'utf8')).license;
  if (!allowed(licence)) bad.push(`${path}: ${licence ?? 'no licence'}`);
}
if (bad.length) {
  console.error(`licence check failed:\n  ${bad.join('\n  ')}`);
  process.exit(1);
}
console.log(`licences ok (${count} packages, no runtime dependencies)`);
