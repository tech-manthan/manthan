// Builds per-platform .vsix files with the `manthan` binary inside (no download on first run).
//
//   node scripts/pack.mjs --target darwin-arm64 --binary <path to manthan>
//   node scripts/pack.mjs --binaries <dir>        every target found as <dir>/<target>/manthan[.exe]
//   node scripts/pack.mjs --universal             one package without a binary (uses manthan on PATH)
//   options: --out <dir> (default: dist-vsix), --skip-build
//
// Publishes nothing. Run `npm run build` first or leave out --skip-build.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

import { contentTypes, vsixManifest, zip } from './vsix.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const repo = join(root, '..', '..');

/** VS Code target platforms and the binary name on each. */
export const TARGETS = {
  'darwin-arm64': 'manthan',
  'darwin-x64': 'manthan',
  'linux-x64': 'manthan',
  'linux-arm64': 'manthan',
  'linux-armhf': 'manthan',
  'alpine-x64': 'manthan',
  'alpine-arm64': 'manthan',
  'win32-x64': 'manthan.exe',
  'win32-arm64': 'manthan.exe',
};

/** The files of the extension that go into every package (paths inside the extension folder). */
export function extensionFiles() {
  const files = ['package.json', 'README.md', 'dist/extension.cjs', 'dist/webview.js'];
  for (const f of readdirSync(join(root, 'media'))) files.push(`media/${f}`);
  for (const f of files) if (!existsSync(join(root, f))) throw new Error(`missing ${f}: run npm run build`);
  return files;
}

/** package.json as shipped: without the development fields. */
export function shippedPackageJson() {
  const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
  delete pkg.devDependencies;
  delete pkg.scripts;
  delete pkg.private;
  return pkg;
}

/**
 * The entries of one .vsix. `binary` is the path of the `manthan` binary for `target`
 * (both undefined for the universal package).
 */
export function vsixEntries({ target, binary }) {
  const pkg = shippedPackageJson();
  const entries = [];
  for (const f of extensionFiles()) {
    const data = f === 'package.json' ? Buffer.from(`${JSON.stringify(pkg, null, 2)}\n`) : readFileSync(join(root, f));
    entries.push({ name: `extension/${f}`, data });
  }
  entries.push({ name: 'extension/LICENSE.md', data: readFileSync(join(repo, 'LICENSE.md')) });
  if (target) {
    const name = TARGETS[target];
    if (!name) throw new Error(`unknown target ${target}; one of ${Object.keys(TARGETS).join(', ')}`);
    if (!binary || !existsSync(binary) || !statSync(binary).isFile()) throw new Error(`the binary for ${target} is missing: ${binary ?? '(none given)'}`);
    entries.push({ name: `extension/bin/${name}`, data: readFileSync(binary), mode: 0o755 });
  }
  const names = entries.map((e) => e.name);
  const manifest = { name: 'extension.vsixmanifest', data: Buffer.from(vsixManifest(pkg, target)) };
  const types = { name: '[Content_Types].xml', data: Buffer.from(contentTypes([...names, manifest.name])) };
  return { pkg, entries: [types, manifest, ...entries] };
}

/** Writes one .vsix and returns its path. */
export function packOne({ target, binary, out }) {
  const { pkg, entries } = vsixEntries({ target, binary });
  mkdirSync(out, { recursive: true });
  const file = join(out, `${pkg.name}-${target ?? 'universal'}-${pkg.version}.vsix`);
  writeFileSync(file, zip(entries));
  return file;
}

function main() {
  const { values } = parseArgs({
    options: {
      target: { type: 'string' },
      binary: { type: 'string' },
      binaries: { type: 'string' },
      universal: { type: 'boolean', default: false },
      out: { type: 'string', default: join(root, 'dist-vsix') },
      'skip-build': { type: 'boolean', default: false },
    },
  });
  if (!values['skip-build']) execFileSync(process.execPath, [join(root, 'scripts', 'build.mjs')], { stdio: 'inherit' });
  const jobs = [];
  if (values.universal) jobs.push({});
  if (values.target) jobs.push({ target: values.target, binary: values.binary });
  if (values.binaries) {
    for (const [target, name] of Object.entries(TARGETS)) {
      const binary = join(values.binaries, target, name);
      if (existsSync(binary)) jobs.push({ target, binary });
    }
    if (jobs.length === 0) throw new Error(`no binaries found as ${values.binaries}/<target>/manthan[.exe]`);
  }
  if (jobs.length === 0) {
    console.error('nothing to pack: give --target with --binary, --binaries <dir>, or --universal');
    process.exit(2);
  }
  for (const job of jobs) {
    const file = packOne({ ...job, out: values.out });
    const size = (statSync(file).size / 1024 / 1024).toFixed(1);
    console.log(`packed ${file} (${size} MiB)`);
  }
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) main();
