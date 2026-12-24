// The Manthan product website (web/site/README.md): Home, Server, and Agent and CLI. Static
// output with no client framework; the only scripts are the code tabs' (src/scripts/tabs.ts).
//
// No domain is fixed: every link is relative to `base` (env MANTHAN_SITE_BASE, default "/"),
// and links into the documentation use PUBLIC_DOCS_BASE (src/config.ts, default "/docs/").
import { defineConfig, passthroughImageService } from 'astro/config';

const base = process.env.MANTHAN_SITE_BASE || '/';

export default defineConfig({
  base,
  trailingSlash: 'always',
  build: { format: 'directory', inlineStylesheets: 'never', assets: '_astro' },
  vite: { build: { assetsInlineLimit: 0 } },
  // No image processing: sharp is replaced by a stub (stubs/sharp, licence check).
  image: { service: passthroughImageService() },
  devToolbar: { enabled: false },
  telemetry: false,
});
