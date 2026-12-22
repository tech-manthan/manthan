// Vite build for the admin SPA.
//
// The SPA is served by the gateway under `ui.base_path` (default `/ui`), which is configurable,
// so the build never names it: `base: './'` makes every asset URL relative, and the code finds
// the base at runtime (src/lib/base.ts). Output goes to `dist/`, which the gateway embeds.
//
// Dev server: `npm run dev` serves under MANTHAN_UI_BASE (default `/ui/`) on 127.0.0.1 and,
// when MANTHAN_DEV_API is set (e.g. the local server's public_url), proxies the API to it.
import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig(({ command }) => {
  const api = process.env.MANTHAN_DEV_API;
  const devBase = process.env.MANTHAN_UI_BASE ?? '/ui/';
  return {
    plugins: [svelte()],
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
              { target: api, changeOrigin: false },
            ]),
          )
        : undefined,
    },
    preview: { host: '127.0.0.1' },
    resolve: process.env.VITEST ? { conditions: ['browser'] } : undefined,
    test: {
      environment: 'happy-dom',
      include: ['src/**/*.test.ts'],
      restoreMocks: true,
    },
  };
});
