// Which `manthan` binary to start: the setting, else the one bundled in the extension for this
// platform, else `manthan` on PATH.

import { join } from 'node:path';

/** VS Code's target platform names, as used for per-platform packages. */
export type Target =
  | 'darwin-arm64'
  | 'darwin-x64'
  | 'linux-x64'
  | 'linux-arm64'
  | 'linux-armhf'
  | 'alpine-x64'
  | 'alpine-arm64'
  | 'win32-x64'
  | 'win32-arm64';

/** Every target the packaging script knows. */
export const TARGETS: readonly Target[] = [
  'darwin-arm64',
  'darwin-x64',
  'linux-x64',
  'linux-arm64',
  'linux-armhf',
  'alpine-x64',
  'alpine-arm64',
  'win32-x64',
  'win32-arm64',
];

/** The target of a Node.js platform and architecture; undefined when none fits. */
export function targetOf(platform: string, arch: string, musl = false): Target | undefined {
  const a = arch === 'arm' ? 'armhf' : arch;
  const os = platform === 'linux' && musl ? 'alpine' : platform;
  const t = `${os}-${a}`;
  return (TARGETS as readonly string[]).includes(t) ? (t as Target) : undefined;
}

/** The binary's file name on a platform. */
export function binaryName(platform: string): string {
  return platform === 'win32' ? 'manthan.exe' : 'manthan';
}

/** Where the packaging script puts the binary inside the extension. */
export function bundledPath(extensionRoot: string, platform: string): string {
  return join(extensionRoot, 'bin', binaryName(platform));
}

/** Where the binary came from, for the log and for error messages. */
export type BinarySource = 'setting' | 'bundled' | 'path';

/** The binary to start. */
export interface ResolvedBinary {
  command: string;
  source: BinarySource;
}

/**
 * Picks the binary: a non-empty setting wins (it must exist), then the bundled one, then
 * `manthan` on PATH (the OS finds it when the process starts).
 */
export async function resolveBinary(options: {
  setting: string;
  extensionRoot: string;
  platform: string;
  isExecutable: (path: string) => Promise<boolean>;
}): Promise<ResolvedBinary> {
  const setting = options.setting.trim();
  if (setting !== '') {
    if (!(await options.isExecutable(setting))) {
      throw new Error(`The manthan.binaryPath setting names ${setting}, which is not an executable file.`);
    }
    return { command: setting, source: 'setting' };
  }
  const bundled = bundledPath(options.extensionRoot, options.platform);
  if (await options.isExecutable(bundled)) return { command: bundled, source: 'bundled' };
  return { command: binaryName(options.platform), source: 'path' };
}
