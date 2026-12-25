import { describe, expect, it } from 'vitest';
import { EventEmitter } from 'node:events';
import { devProxy } from '../../vite.config';

describe('dev proxy', () => {
  it("sends the server's own origin, so the server's CSRF check passes", () => {
    const options = devProxy('http://127.0.0.1:18090/');
    expect(options.target).toBe('http://127.0.0.1:18090/');
    const proxy = new EventEmitter();
    options.configure?.(proxy as never, options);
    const headers: Record<string, string> = { origin: 'http://127.0.0.1:5173' };
    const req = { getHeader: (k: string) => headers[k], setHeader: (k: string, v: string) => (headers[k] = v) };
    proxy.emit('proxyReq', req);
    expect(headers.origin).toBe('http://127.0.0.1:18090');
    const none: Record<string, string> = {};
    proxy.emit('proxyReq', { getHeader: (k: string) => none[k], setHeader: (k: string, v: string) => (none[k] = v) });
    expect(none.origin).toBeUndefined();
  });
});
