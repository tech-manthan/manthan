# ADR-0019: Web UI: React + Vite SPA, TanStack Router/Query/Table, shadcn/ui on Radix, runtime theme

- **Status:** Accepted
- **Date:** 2026-12-24
- **Deciders:** project owner (UI redesign, "B · Instrument" direction approved on the design canvas)
- **Supersedes:** [ADR-0013](0013-admin-ui.md) (framework choice only; everything else in it stays)

## Context

The Phase 1 admin and account UI (`web/admin`, ADR-0013) is a Svelte 5 SPA. The owner approved a
full redesign of every screen ("B · Instrument": light ground, ink type, a dark instrument plate,
an orange lamp for live state, IBM Plex, light and dark) and decided that:

- the UI is rebuilt in **React**, because the later surfaces (VS Code extension webviews, the
  Manthan Editor) and most component libraries are React, and one component set should serve
  them all;
- it must be **white-label**: colours, light/dark default, fonts, logo and product name are set at
  runtime by whoever runs the server, without a rebuild;
- it stays a static SPA **embedded in the single server binary**, exactly as today.

## Decision

- **React 19 + Vite + TypeScript**, a static SPA in `web/admin/`, built to `web/admin/dist` and
  embedded by `crates/manthan-gateway/src/ui.rs` (rust-embed) under `ui.base_path`. No SSR, no
  TanStack Start, no Node at runtime. `just web` and the npm script names (`dev`, `build`,
  `check`, `lint`, `test`, `licenses`, `ci`, `gen:api`) are unchanged.
- **Routing:** TanStack Router, code-based route tree, `basepath` read at runtime from
  `<meta name="manthan-base">` (the build never names the base path). The URLs that emails and
  the device flow link to (`/login`, `/signup#invite=`, `/verify-email#token=`,
  `/reset-password#token=`, `/device?user_code=`, `/account`, `/admin/…`) keep working; old
  admin paths redirect to their new homes.
- **Data:** TanStack Query over the existing hand-written API client (cookie-mode session,
  in-memory access token, CSRF header, single-flight refresh across tabs, reauth on
  `reauthentication_required`). Types stay in `src/lib/api/types.ts`; `gen:api` still generates
  `generated.ts` from `/openapi.json` for comparison.
- **Tables:** TanStack Table (headless) for lists.
- **Components:** shadcn/ui-style components (source in `src/components/ui/`, variants with
  `class-variance-authority`) on Radix primitives, styled with plain CSS classes that read the
  theme's CSS variables. Tailwind is not used: its Vite plugin pulls `graceful-fs`
  (BlueOak-1.0.0, not on the ADR-0015 list), and plain CSS keeps the runtime theme simple. **Exception, for the
  CSP:** Radix `Dialog`, `Select`, `ScrollArea` and modal menus inject a `<style>` element
  (react-remove-scroll / style singletons), which `style-src 'self'` blocks. Dialogs and drawers
  are therefore built on the native `<dialog>` element (top layer, focus trap, `Escape`, inert
  background for free), selects are native `<select>`, and menus use Radix with `modal={false}`.
- **Theme:** every visual token is a CSS custom property. A typed `Theme` object (product name,
  logo URLs, accent, light and dark palettes, default mode `light | dark | system`, font choice,
  sign-in headline) is validated, then written onto `:root` with the CSSOM
  (`style.setProperty`, which the CSP allows). The built-in default is the approved Instrument
  look; a server-provided theme overrides it (see request 120 for the public endpoint and the
  `ui.theme.*` flags). The text colour on accent fills is derived so it always meets 4.5:1.
- **Fonts and logo:** IBM Plex Sans and Plex Mono bundled through `@fontsource/*` (OFL-1.1;
  allowed for font packages only, see Consequences). The mor pankh mark and favicons are copied
  from `assets/brand/` into `web/admin/public/brand/` by a script; they are not redrawn.
- **Security rules carried over unchanged:** the SPA CSP in `docs/specs/api.md`, no inline
  scripts or styles in `index.html`, no `dangerouslySetInnerHTML` (the React form of `{@html}`),
  no `eval`/`new Function`, no browser storage for tokens, no external origins in the bundle,
  relative-only `next` redirects, fragments with tokens cleared from the address bar. The source
  and bundle checks in `web/admin/scripts/` enforce them; the threat-model test names live on in
  the React tests.

## Consequences

- One component model for the server UI, the extension webviews and the editor.
- The bundle is larger than Svelte's (React + router + query ≈ 90 kB gzip more); acceptable for
  an admin UI served from the same machine.
- **Licence exception (request 121, approved by the user 2026-12-24):** `isbot` (Unlicense, a
  public-domain dedication) comes with TanStack Router (`@tanstack/router-core`) and is imported
  only by its SSR streaming module, so it is not in the client bundle. `check-licenses.mjs` allows
  the Unlicense for the package `isbot` only, and the bundle check still fails if its code ever
  reaches `dist/`.
- **Licence exception:** `@fontsource/*` packages are OFL-1.1, which is not on the ADR-0015 list.
  OFL-1.1 is a font licence that allows bundling and redistribution with software; it is accepted
  for packages under `@fontsource/` only, and `scripts/check-licenses.mjs` enforces that scope.
- The theme can be changed without a rebuild once the server exposes it (request 120); until
  then the built-in default is used.
- Svelte-specific docs elsewhere (Phase 1 docs, reports) stay as historical records.

## Alternatives considered

- **Keep Svelte 5:** smallest bundles, but a second component model next to the React webviews.
- **TanStack Start / Next.js:** SSR needs Node at runtime, which breaks the single-binary install.
- **Radix Dialog with a relaxed CSP (`style-src 'unsafe-inline'`):** rejected; the CSP is a
  threat-model control (T-UI-01).
- **Theme compiled in at build time:** simpler, but white-labelling would need a rebuild.
