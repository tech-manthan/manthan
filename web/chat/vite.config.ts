// Vite build for the web chat (React SPA, like the console in web/admin).
//
// The chat is served by the gateway under `ui.chat_base_path` (default `/chat`), which is
// configurable, so the build never names it: `base: './'` keeps every asset URL relative and the
// code finds the base at runtime (src/lib/base.ts). Output goes to `dist/`, which the gateway
// embeds.
//
// Dev server: `npm run dev` serves under CHAT_DEV_BASE (default `/chat/`) on 127.0.0.1 and,
// when CHAT_DEV_API is set (a local server's URL), proxies the API and the console to it.
import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import type { ProxyOptions } from 'vite';

/**
 * The theme module shared with the console (web/shared/theme), imported as `@manthan/theme`.
 * Its own imports (React, the icons) resolve to this app's node_modules (`dedupe`), so the app
 * builds, tests and type-checks on its own with nothing to install there.
 */
const shared = decodeURIComponent(new URL('../shared', import.meta.url).pathname);
export const sharedResolve = {
  alias: { '@manthan/theme': `${shared}/theme/index.ts` },
  dedupe: ['react', 'react-dom', 'lucide-react', '@testing-library/react', '@testing-library/user-event'],
};

/**
 * One proxy entry of the dev server. The browser sends `Origin` of the dev server (its own host
 * and port), but the server checks `Origin` against its `public_url` on cookie requests such as
 * `/auth/refresh` (CSRF) and answers 403 to any other origin. So the proxy rewrites `Origin` to
 * the server's own origin: the dev server then works with any `public_url`. Only for `npm run
 * dev`; the built app is served by the server itself and needs none of this.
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
  const api = process.env.CHAT_DEV_API;
  const devBase = process.env.CHAT_DEV_BASE ?? '/chat/';
  const console = process.env.CHAT_DEV_CONSOLE ?? '/ui';
  return {
    plugins: [react()],
    resolve: sharedResolve,
    base: command === 'serve' ? devBase : './',
    build: {
      outDir: 'dist',
      emptyOutDir: true,
      modulePreload: { polyfill: false },
      assetsInlineLimit: 0,
      cssCodeSplit: false,
      sourcemap: false,
      target: 'es2022',
    },
    server: {
      host: '127.0.0.1',
      fs: { allow: ['.', shared] },
      strictPort: true,
      proxy: api
        ? Object.fromEntries(
            ['/auth', '/v1', '/admin', '/public', console, '/healthz'].map((p) => [p, devProxy(api)]),
          )
        : undefined,
    },
    preview: { host: '127.0.0.1' },
    test: {
      environment: 'happy-dom',
      include: ['src/**/*.test.{ts,tsx}'],
      setupFiles: ['src/test/setup.ts'],
      restoreMocks: true,
      // The page tests render whole chats; on a busy machine one can pass 5 s without being wrong.
      testTimeout: 30_000,
    },
  };
});
