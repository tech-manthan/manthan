// Copies the approved logo files from assets/brand (the single source, see its README) into
// public/brand, which Vite serves in dev and copies into dist/brand. They are not redrawn here.
// public/brand is generated, so it is git-ignored.
import { copyFileSync, mkdirSync, existsSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const src = join(root, '..', '..', 'assets', 'brand');
const out = join(root, 'public', 'brand');

/** The files the web UI uses, relative to assets/brand. */
export const FILES = [
  'mark.svg',
  'mark-on-dark.svg',
  'mark-small.svg',
  'mark-small-on-dark.svg',
  'favicon.svg',
  'favicon.ico',
  'png/apple-touch-icon-180.png',
  'png/app-icon-192.png',
  'png/app-icon-512.png',
];

mkdirSync(out, { recursive: true });
for (const f of FILES) {
  const from = join(src, f);
  if (!existsSync(from)) {
    console.error(`brand: missing ${f} in assets/brand`);
    process.exit(1);
  }
  copyFileSync(from, join(out, f.replace(/^png\//, '')));
}
console.log(`brand: copied ${FILES.length} files to public/brand`);
