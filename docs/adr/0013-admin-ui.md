# ADR-0013: Admin web UI: Svelte 5 + Vite SPA embedded in the binary

- **Status:** Superseded by [ADR-0019](0019-web-ui-react.md) (2026-12-24: the UI is rebuilt in React; the embedding, CSP and security rules below still apply)
- **Date:** 2026-12-19
- **Deciders:** project owner (ARCHITECTURE-PLAN §1.2, §3; PHASE-0 table)

## Context

Admins manage users, invites, the waitlist, models, plans, flags, usage and the audit log
(ARCHITECTURE-PLAN §1.2, §12). The server ships as one binary (ADR-0001) installed as a launchd
service on the Mac, so the UI should not need a separate web server or Node at runtime. §3 left
the framework open between SolidJS and Svelte.

## Decision

- **Svelte 5 + Vite**, TypeScript, as a static single-page app in **`web/admin/`**.
- `just web` builds it (`npm ci && npm run build`) to static files; `manthan-server` embeds the
  build output with **`rust-embed`** and serves it from a config-defined base path, with SPA
  fallback to `index.html` and long-cache headers for hashed assets.
- The SPA talks only to the documented JSON API (`docs/specs/api.md`, `/admin/*` and `/auth/*`),
  using types generated from the OpenAPI snapshot (ADR-0011). No server-side rendering.
- Release builds require the UI build; debug builds may use a placeholder page or proxy to the
  Vite dev server (`npm run dev`) for hot reload.
- **Security:** strict Content-Security-Policy (no inline scripts, `default-src 'self'`), no
  third-party CDNs or fonts, output escaping by default (no `{@html}` with user data), clickjacking
  protection (`frame-ancestors 'none'`). Auth via the cookie/refresh flow in ADR-0007 with CSRF
  protection. The UI is itself behind a flag so it can be turned off on exposed instances.
- npm dependencies follow the same licence policy as Rust crates (ADR-0015) and are kept small.

## Consequences

- One artifact to deploy; the UI version always matches the API version.
- Building the server for release needs Node; CI must build `web/admin` before the release binary.
- Svelte 5 (runes) compiles to small bundles, which keeps the binary small.
- `cargo deny` does not see npm packages: a separate licence/advisory check for `web/admin` is
  needed (requested from 0.B / Phase 1, see report).
- The URL layout (where the SPA is mounted vs the `/admin/*` JSON API) must be fixed in
  `docs/specs/api.md` so SPA routes and API routes never collide.

## Alternatives considered

- **SolidJS:** comparable performance; Svelte chosen for simpler components and smaller output.
- **React (+ Vite/Next):** largest ecosystem but heavier bundles; Next.js needs a Node server.
- **Server-rendered HTML (askama/maud + htmx):** no Node build, but rich tables, flag editors and
  live usage charts are easier in an SPA.
- **Rust WASM frameworks (Leptos, Dioxus):** one language, but larger WASM bundles, slower
  iteration and a smaller component ecosystem.
- **Serving files from disk instead of embedding:** easier to update the UI alone, but breaks the
  single-binary install.
