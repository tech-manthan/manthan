// Packs real .vsix files from the built extension (with a stand-in binary) and reads them back.
// Run after the build: `npm run test:pack`.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, describe, it } from 'node:test';

import { packOne, TARGETS } from '../scripts/pack.mjs';
import { contentTypes, unzip, vsixManifest, xml, zip } from '../scripts/vsix.mjs';

const work = mkdtempSync(join(tmpdir(), 'manthan-vsix-'));
after(() => rmSync(work, { recursive: true, force: true }));

const fakeBinary = join(work, 'manthan');
writeFileSync(fakeBinary, '#!/bin/sh\necho stand-in\n');

describe('pack', () => {
  it('packs a platform package with the binary inside, executable', () => {
    const file = packOne({ target: 'linux-x64', binary: fakeBinary, out: work });
    assert.match(file, /manthan-vscode-linux-x64-\d+\.\d+\.\d+\.vsix$/);
    const entries = unzip(readFileSync(file));
    const names = [...entries.keys()];
    for (const n of ['[Content_Types].xml', 'extension.vsixmanifest', 'extension/package.json', 'extension/README.md', 'extension/LICENSE.md', 'extension/dist/extension.cjs', 'extension/dist/webview.js', 'extension/media/chat.css', 'extension/media/icon.png', 'extension/media/mark.svg', 'extension/bin/manthan']) {
      assert.ok(names.includes(n), `missing ${n}; have ${names.join(', ')}`);
    }
    assert.ok(!names.some((n) => n.endsWith('.map') || n.includes('node_modules') || n.includes('/test/') || n.includes('/src/')), 'no sources, maps or modules');
    const bin = entries.get('extension/bin/manthan');
    assert.equal(bin.mode, 0o755);
    assert.equal(bin.data.toString(), '#!/bin/sh\necho stand-in\n');
    const manifest = entries.get('extension.vsixmanifest').data.toString();
    assert.match(manifest, /TargetPlatform="linux-x64"/);
    assert.match(manifest, /Id="manthan-vscode" Version="\d+\.\d+\.\d+" Publisher="manthan"/);
    assert.match(manifest, /Microsoft\.VisualStudio\.Code\.Engine" Value="\^1\.\d+\.\d+"/);
    const types = entries.get('[Content_Types].xml').data.toString();
    assert.match(types, /<Override PartName="\/extension\/bin\/manthan" ContentType="application\/octet-stream"\/>/);
    assert.match(types, /Extension="\.cjs"/);
    const pkg = JSON.parse(entries.get('extension/package.json').data.toString());
    assert.equal(pkg.devDependencies, undefined);
    assert.equal(pkg.scripts, undefined);
    assert.equal(pkg.main, './dist/extension.cjs');
    assert.ok(pkg.contributes.configuration.properties['manthan.binaryPath']);
  });

  it('names the Windows binary manthan.exe', () => {
    const file = packOne({ target: 'win32-x64', binary: fakeBinary, out: work });
    const names = [...unzip(readFileSync(file)).keys()];
    assert.ok(names.includes('extension/bin/manthan.exe'));
    assert.ok(!names.includes('extension/bin/manthan'));
  });

  it('packs a universal package without a binary', () => {
    const file = packOne({ out: work });
    const entries = unzip(readFileSync(file));
    assert.ok(![...entries.keys()].some((n) => n.startsWith('extension/bin/')));
    assert.doesNotMatch(entries.get('extension.vsixmanifest').data.toString(), /TargetPlatform/);
  });

  it('refuses an unknown target or a missing binary', () => {
    assert.throws(() => packOne({ target: 'plan9-x64', binary: fakeBinary, out: work }), /unknown target/);
    assert.throws(() => packOne({ target: 'darwin-arm64', binary: join(work, 'nope'), out: work }), /binary for darwin-arm64 is missing/);
  });

  it('knows every VS Code target', () => {
    assert.deepEqual(Object.keys(TARGETS).sort(), ['alpine-arm64', 'alpine-x64', 'darwin-arm64', 'darwin-x64', 'linux-arm64', 'linux-armhf', 'linux-x64', 'win32-arm64', 'win32-x64']);
  });

  it('the CLI packs every binary found in a folder', () => {
    const dir = join(work, 'bins');
    const out = join(work, 'cli-out');
    for (const t of ['darwin-arm64', 'win32-arm64']) {
      mkdirSync(join(dir, t), { recursive: true });
      writeFileSync(join(dir, t, TARGETS[t]), 'x');
    }
    const log = execFileSync(process.execPath, [join(import.meta.dirname, '..', 'scripts', 'pack.mjs'), '--binaries', dir, '--out', out, '--skip-build'], { encoding: 'utf8' });
    assert.match(log, /darwin-arm64/);
    assert.match(log, /win32-arm64/);
    assert.doesNotMatch(log, /linux-x64/);
  });

  it('a zip that other tools can read', { skip: !hasUnzip() && 'no unzip on PATH' }, () => {
    const file = packOne({ target: 'darwin-arm64', binary: fakeBinary, out: work });
    const list = execFileSync('unzip', ['-l', file], { encoding: 'utf8' });
    assert.match(list, /extension\/bin\/manthan/);
    execFileSync('unzip', ['-tq', file]);
  });
});

describe('zip and manifest helpers', () => {
  it('round-trips stored and deflated entries', () => {
    const big = Buffer.from('a'.repeat(10_000));
    const tiny = Buffer.from('x');
    const out = unzip(zip([{ name: 'big.txt', data: big }, { name: 'tiny', data: tiny, mode: 0o700 }, { name: 'ünï.md', data: Buffer.alloc(0) }]));
    assert.deepEqual(out.get('big.txt').data, big);
    assert.deepEqual(out.get('tiny').data, tiny);
    assert.equal(out.get('tiny').mode, 0o700);
    assert.equal(out.get('ünï.md').data.length, 0);
  });

  it('is reproducible', () => {
    const entries = [{ name: 'a', data: Buffer.from('1') }];
    assert.deepEqual(zip(entries), zip(entries));
  });

  it('escapes XML', () => {
    assert.equal(xml(`<a & "b" 'c'>`), '&lt;a &amp; &quot;b&quot; &apos;c&apos;&gt;');
    assert.match(vsixManifest({ name: 'n', version: '1', publisher: 'p', description: 'a < b', engines: { vscode: '^1' }, icon: 'i.png' }), /a &lt; b/);
    assert.match(contentTypes(['x/a.JSON']), /Extension="\.json" ContentType="application\/json"/);
  });
});

function hasUnzip() {
  try {
    execFileSync('unzip', ['-v'], { stdio: 'ignore' });
    return true;
  } catch {
    return false;
  }
}
