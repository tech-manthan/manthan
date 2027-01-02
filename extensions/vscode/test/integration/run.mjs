// Runs the integration suite inside VS Code with @vscode/test-electron. It downloads a VS Code
// build into .vscode-test/ the first time, so it is meant for CI (Linux under xvfb-run), not
// for machines where downloads need approval. Build first: `npm run test:integration`.
import { chmodSync, copyFileSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { runTests } from '@vscode/test-electron';

const root = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const work = mkdtempSync(join(tmpdir(), 'manthan-vscode-it-'));

// The stand-in binary, executable, named like the real one.
const bin = join(work, 'bin');
mkdirSync(bin);
const binary = join(bin, process.platform === 'win32' ? 'manthan.cmd' : 'manthan');
if (process.platform === 'win32') {
  writeFileSync(binary, `@node "${join(root, 'test', 'integration', 'fake-manthan.mjs')}" %*\r\n`);
} else {
  copyFileSync(join(root, 'test', 'integration', 'fake-manthan.mjs'), binary);
  chmodSync(binary, 0o755);
}

// A workspace with one file to select and edit.
const workspace = join(work, 'workspace');
mkdirSync(workspace);
writeFileSync(join(workspace, 'notes.txt'), 'first\nsecond\n');

// User settings: the binary path is a machine setting, so it cannot come from the workspace.
const userData = join(work, 'user-data');
mkdirSync(join(userData, 'User'), { recursive: true });
writeFileSync(
  join(userData, 'User', 'settings.json'),
  JSON.stringify({ 'manthan.binaryPath': binary, 'security.workspace.trust.enabled': false, 'workbench.startupEditor': 'none' }, null, 2),
);

try {
  await runTests({
    version: process.env.VSCODE_TEST_VERSION ?? 'stable',
    extensionDevelopmentPath: root,
    extensionTestsPath: join(root, 'out', 'integration', 'suite.cjs'),
    launchArgs: [workspace, '--disable-extensions', '--skip-welcome', '--skip-release-notes', `--user-data-dir=${userData}`],
  });
} catch (e) {
  console.error(`integration tests failed: ${e instanceof Error ? e.message : String(e)}`);
  process.exit(1);
}
