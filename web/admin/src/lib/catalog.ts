// Pure helpers for the model catalog page (api.md § Model catalog). No requests here.
import { ApiError } from './api/client';
import type { Download, DownloadStatus, Gated } from './api/types';

/** The flags that gate the catalog routes (flags.md). */
export const FLAG_CATALOG = 'models.catalog.enabled';
export const FLAG_OLLAMA = 'models.ollama.import_enabled';

const ACTIVE: ReadonlySet<DownloadStatus> = new Set(['queued', 'running', 'verifying', 'registering']);

/** A job that is still moving (worth polling). */
export function isActive(d: Pick<Download, 'status'>): boolean {
  return ACTIVE.has(d.status);
}

/** The flag key when `e` is a 403 `feature_disabled`, otherwise null. */
export function disabledFlag(e: unknown): string | null {
  if (e instanceof ApiError && e.code === 'feature_disabled') return e.param ?? FLAG_CATALOG;
  return null;
}

/** Whole percent done, 0–100. */
export function percent(d: Pick<Download, 'bytes_done' | 'bytes_total'>): number {
  if (d.bytes_total <= 0) return 0;
  return Math.min(100, Math.floor((d.bytes_done / d.bytes_total) * 100));
}

/** Bytes in binary units with one decimal (`1.5 GiB`). */
export function bytes(n: number): string {
  if (!Number.isFinite(n) || n < 0) return '—';
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  let v = n;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i += 1;
  }
  return i === 0 ? `${v} B` : `${v.toFixed(1)} ${units[i]}`;
}

/** Megabytes from the memory estimate, as GiB when large. */
export function megabytes(mb: number): string {
  return mb >= 1024 ? `${(mb / 1024).toFixed(1)} GiB` : `${mb} MiB`;
}

export function statusLabel(s: DownloadStatus): string {
  return {
    queued: 'Queued', running: 'Downloading', verifying: 'Verifying', registering: 'Registering',
    done: 'Installed', failed: 'Failed', cancelled: 'Cancelled',
  }[s];
}

/** The badge class for a status (app.css § badges). */
export function statusClass(s: DownloadStatus): string {
  if (s === 'done') return 'ok';
  if (s === 'failed') return 'bad';
  if (s === 'cancelled') return '';
  return 'live';
}

export function gatedLabel(g: Gated): string | null {
  if (g === 'manual') return 'Gated: needs approval on Hugging Face and a token';
  if (g === 'auto') return 'Gated: needs a token';
  return null;
}

/**
 * A model name suggested from a file name: lowercase, the `.gguf` and any shard suffix
 * dropped, other characters turned into `-`, at most 64 characters (validModelName).
 */
export function suggestName(file: string): string {
  const base = file.split('/').pop() ?? file;
  const stem = base.replace(/\.gguf$/i, '').replace(/-\d{5}-of-\d{5}$/, '');
  const out = stem.toLowerCase().replace(/[^a-z0-9._-]+/g, '-').replace(/^[-._]+|[-._]+$/g, '').slice(0, 64);
  return out.replace(/[-._]+$/, '') || 'model';
}

/** The `ollama_name` of an Ollama import: the namespace only when it is not `library`. */
export function ollamaName(m: { namespace: string; ollama_name: string }): string {
  return m.namespace && m.namespace !== 'library' ? `${m.namespace}/${m.ollama_name}` : m.ollama_name;
}

/** The licence as it should be named next to the checkbox. */
export function licenceText(license: string | null | undefined): string {
  const l = (license ?? '').trim();
  return l ? l : 'not stated by the publisher';
}
