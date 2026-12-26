// Vite build for the web UI (React SPA, ADR-0019).
//
// The SPA is served by the gateway under `ui.base_path` (default `/ui`), which is configurable,
// so the build never names it: `base: './'` makes every asset URL relative, and the code finds
// the base at runtime (src/lib/base.ts). Output goes to `dist/`, which the gateway embeds.
//
// Dev server: `npm run dev` serves under MANTHAN_UI_BASE (default `/ui/`) on 127.0.0.1 and,
// when MANTHAN_DEV_API is set (e.g. the local server's public_url), proxies the API to it.
import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import type { ProxyOptions } from 'vite';

/**
 * One proxy entry of the dev server. The browser sends `Origin` of the dev server (its own host
 * and port), but the server checks `Origin` against its `public_url` on cookie requests such as
 * `/auth/refresh` (CSRF) and answers 403 to any other origin, which signs you out. So the proxy
 * rewrites `Origin` to the server's own origin: the dev server then works with any `public_url`.
 * Only for `npm run dev`; the built console is served by the server itself and needs none of this.
 */
export function devProxy(api: string): ProxyOptions {
  const origin = new URL(api).origin;
  return {
    target: api,
    changeOrigin: false,
    configure: (proxy) => {
      proxy.on('proxyReq', (req) => {
        if (req.getHeader('origin')) req.setHeader('origin', origin);
      });
    },
  };
}

export default defineConfig(({ command }) => {
  const api = process.env.MANTHAN_DEV_API;
  const devBase = process.env.MANTHAN_UI_BASE ?? '/ui/';
  return {
    plugins: [react()],
    base: command === 'serve' ? devBase : './',
    build: {
      outDir: 'dist',
      emptyOutDir: true,
      // No inline <script> for the modulepreload polyfill: the CSP forbids inline scripts.
      modulePreload: { polyfill: false },
      // Never inline assets as data: URLs into JS/CSS; keep every asset a same-origin file.
      assetsInlineLimit: 0,
      cssCodeSplit: false,
      sourcemap: false,
      target: 'es2022',
    },
    server: {
      host: '127.0.0.1',
      strictPort: false,
      proxy: api
        ? Object.fromEntries(
            ['/auth', '/v1', '/admin', '/healthz', '/readyz', '/openapi.json'].map((p) => [
              p,
              devProxy(api),
            ]),
          )
        : undefined,
    },
    preview: { host: '127.0.0.1' },
    test: {
      environment: 'happy-dom',
      include: ['src/**/*.test.{ts,tsx}'],
      setupFiles: ['src/test/setup.ts'],
      restoreMocks: true,
    },
  };
});
