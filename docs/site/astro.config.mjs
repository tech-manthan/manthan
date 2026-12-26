// The Manthan documentation site (docs/site/README.md). Built into dist/, which manthan-server
// embeds and serves at /docs (crates/manthan-gateway/src/docs.rs).
//
// The output must work under the docs CSP (docs/specs/api.md § Security headers): no inline
// scripts or styles (scripts/externalize.mjs moves what Astro and Starlight inline into files,
// scripts/check-dist.mjs fails on anything left), and nothing from another origin.
import { defineConfig, passthroughImageService } from 'astro/config';
import starlight from '@astrojs/starlight';

export default defineConfig({
  base: '/docs',
  trailingSlash: 'always',
  build: { format: 'directory', inlineStylesheets: 'never', assets: '_astro' },
  vite: { build: { assetsInlineLimit: 0 } },
  // No image processing: sharp is replaced by a stub (stubs/sharp, licence check).
  image: { service: passthroughImageService() },
  devToolbar: { enabled: false },
  telemetry: false,
  integrations: [
    starlight({
      title: 'Manthan',
      description: 'Run open-weight language models on your own hardware and share them with your team.',
      favicon: '/brand/favicon.svg',
      lastUpdated: false,
      pagefind: true,
      credits: false,
      customCss: [
        '@fontsource/ibm-plex-sans/latin-400.css',
        '@fontsource/ibm-plex-sans/latin-500.css',
        '@fontsource/ibm-plex-sans/latin-600.css',
        '@fontsource/ibm-plex-mono/latin-400.css',
        '@fontsource/ibm-plex-mono/latin-500.css',
        './src/styles/theme.css',
      ],
      components: {
        ThemeProvider: './src/components/ThemeProvider.astro',
        Header: './src/components/Header.astro',
        SiteTitle: './src/components/SiteTitle.astro',
        Search: './src/components/Search.astro',
        PageTitle: './src/components/PageTitle.astro',
        Footer: './src/components/Footer.astro',
        TableOfContents: './src/components/TableOfContents.astro',
        MobileMenuFooter: './src/components/MobileMenuFooter.astro',
      },
      sidebar: [
        { label: 'Start here', items: [{ label: 'Overview', link: '/' }] },
        { label: 'Getting started', collapsed: true, items: [{ autogenerate: { directory: 'getting-started' } }] },
        { label: 'Connect', collapsed: true, items: [{ autogenerate: { directory: 'connect' } }] },
        { label: 'Chat', collapsed: true, items: [{ autogenerate: { directory: 'chat' } }] },
        { label: 'Client libraries', collapsed: true, items: [{ autogenerate: { directory: 'clients' } }] },
        { label: 'Administration', collapsed: true, items: [{ autogenerate: { directory: 'admin' } }] },
        { label: 'Deploy with containers', collapsed: true, items: [{ autogenerate: { directory: 'deploy' } }] },
        {
          label: 'The manthan CLI',
          collapsed: true,
          badge: { text: 'Being built', variant: 'note' },
          items: [{ autogenerate: { directory: 'cli' } }],
        },
        { label: 'Help', items: ['troubleshooting', 'licence'] },
        { label: 'Reference', collapsed: true, items: [{ autogenerate: { directory: 'reference' } }] },
      ],
      head: [
        { tag: 'meta', attrs: { name: 'referrer', content: 'no-referrer' } },
        { tag: 'link', attrs: { rel: 'apple-touch-icon', href: '/docs/brand/apple-touch-icon-180.png' } },
      ],
    }),
  ],
});
