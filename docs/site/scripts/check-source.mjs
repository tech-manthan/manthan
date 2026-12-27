// Fails when the docs sources contain something that must not be published: an absolute path on
// someone's machine, a tailnet host name or address, or a private key. Placeholders such as
// your-server.example are the way to write examples.
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const SCAN = ['src', 'scripts', 'astro.config.mjs', 'ec.config.mjs', 'package.json', 'README.md'];
const RULES = [
  [/\/Users\/[A-Za-z0-9._-]+\//, 'an absolute macOS home path'],
  [/\/home\/[a-z_][a-z0-9_-]*\//, 'an absolute Linux home path'],
  [/[A-Za-z]:\\Users\\[^\\<\s]+\\/, 'an absolute Windows home path'],
  [/\b[a-z0-9-]+\.[a-z0-9-]+\.ts\.net\b/i, 'a tailnet host name'],
  // The whole range `100.64.0.0/10` is fine (it names the tailnet, not a machine on it).
  [/\b100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\.\d{1,3}\.\d{1,3}\b(?<!\b100\.64\.0\.0(?=\/10))/, 'a tailnet (CGNAT) address'],
  [/-----BEGIN [A-Z ]*PRIVATE KEY-----/, 'a private key'],
  [/\bmk_live_[A-Za-z0-9]{8,}/, 'a real-looking API key'],
];
const SELF = 'scripts/check-source.mjs';

const problems = [];
function scan(p) {
  const st = statSync(p);
  if (st.isDirectory()) {
    for (const e of readdirSync(p)) scan(join(p, e));
    return;
  }
  const rel = p.slice(root.length + 1).replace(/\\/g, '/');
  if (rel === SELF || !/\.(md|mdx|astro|ts|mjs|js|css|json)$/.test(rel)) return;
  readFileSync(p, 'utf8')
    .split('\n')
    .forEach((line, i) => {
      for (const [re, what] of RULES) if (re.test(line)) problems.push(`${rel}:${i + 1}: ${what}`);
    });
}
for (const s of SCAN) {
  try {
    scan(join(root, s));
  } catch (e) {
    if (e.code !== 'ENOENT') throw e;
  }
}
if (problems.length) {
  console.error(`source check: ${problems.length} problem(s)`);
  for (const p of problems) console.error(`  ${p}`);
  process.exit(1);
}
console.log('source check: no local paths, tailnet hosts or keys');
