# Manthan web UI (`web/admin`)

The browser UI of Manthan Server: sign-in and sign-up, the CLI device sign-in, your account and
API keys, and the admin console. A React single-page app built to `dist/` and embedded in the
server binary (`crates/manthan-gateway/src/ui.rs`, rust-embed). It is served under
`ui.base_path` (default `/ui`); there is no Node at runtime and no server-side rendering.

Decision: [ADR-0019](../../docs/adr/0019-web-ui-react.md) (supersedes ADR-0013, the Svelte app).
Design: [`docs/superpowers/specs/2026-12-24-react-web-ui-design.md`](../../docs/superpowers/specs/2026-12-24-react-web-ui-design.md).
Plan and milestones: [`docs/superpowers/plans/2026-12-24-react-web-ui.md`](../../docs/superpowers/plans/2026-12-24-react-web-ui.md).

## Stack

- React 19, TypeScript (strict), Vite.
- TanStack Router (code routes, typed search params), TanStack Query (server state, polling
  that pauses in hidden tabs), TanStack Table (key list).
- Radix primitives (Tabs, Checkbox, Switch, Label, Slot, DropdownMenu with `modal={false}`) in
  `src/components/ui`, in the shadcn/ui style. Dialogs use the native `<dialog>` element and
  selects the native `<select>`: Radix Dialog and Select inject `<style>` elements, which the
  CSP (`style-src 'self'`) blocks.
- Plain CSS over CSS variables (`src/index.css`); no Tailwind. Variants with
  `class-variance-authority`.
- IBM Plex Sans and Mono from `@fontsource` (OFL-1.1, allowed for font packages only).
- Icons from `lucide-react`.

## Layout

```
src/
  main.tsx            entry: mounts <App/>
  app/                App (providers, session restore), router, guards, shell (header, nav,
                      account menu, page head, states, section frames), fragment params
  features/
    auth/             sign in, sign up (+ waitlist, check email, first key), verify email,
                      forgot/reset password, device sign-in
    overview/         admin Overview ("Instrument") and its pure helpers
    account/          profile, password, your invites
    keys/             key list, create / reveal / revoke dialogs, quickstart snippets
    ai-models/        Models: on this server, add model, aliases, catalog, install dialog
                      (not `models/`: the repository ignores every `models/` folder)
    usage/            Usage: periods, totals, day chart, by model / by person, events, CSV
    people/           People, person drawer, add account, invite dialog, invites and
                      waitlist, plans
    settings/         General, Sign-in methods, Email, Appearance, Feature flags (list and
                      detail), Audit log; FlagSetting renders one flag as a plain control
  components/         Mark/Brand, Captcha, ui/ primitives
  lib/                API client (cookie mode, CSRF, single-flight refresh, reauth), endpoints,
                      types, session store, query client, theme, formatting and validation
  test/               harness (fake fetch, fixtures, renderApp) and cross-screen tests
scripts/              check-source, check-dist, check-licenses, copy-brand, gen-api
public/brand/         copied from assets/brand at build time (git-ignored)
```

## Theme (white-label)

Everything visual comes from CSS variables set by `src/lib/theme/apply.ts` from a typed theme
object: product name, light and dark palettes, accent (white text on it is darkened until it
reaches 4.5:1), light/dark/system mode, font set (Plex or system), logo (light and dark), and the
sign-in headline. `DEFAULT_THEME` (`src/lib/theme/theme.ts`) is the Manthan "Instrument" look.
A server theme is read from `GET /auth/config` → `theme` when present (`parseTheme` accepts only
hex colours and same-origin or `data:` image logos); until the server sends one (request 120) the
default is used.

## Scripts

| Script | What it does |
|---|---|
| `npm run dev` | Vite dev server. `MANTHAN_DEV_API` proxies API calls to a running server; `MANTHAN_UI_BASE` sets the base path. |
| `npm run build` | Copies the logo files, builds to `dist/`, then `check-dist` (no inline scripts/styles, no external origins, no `isbot` code). |
| `npm run check` | `tsc --noEmit`. |
| `npm run lint` | `check-source`: no raw-HTML APIs, `eval`, inline `style="…"`, `<style>`/`<script>` elements, web storage or external URLs in shipped source. |
| `npm run test` | Vitest with Testing Library on happy-dom. |
| `npm run licenses` | Every installed package must have an allowed licence (`isbot`, Unlicense, is allowed by name only, request 121). |
| `npm run ci` | lint, check, test, build, licenses: what CI runs. |
| `npm run gen:api` | Regenerates API types from the spec. |

From the repository root, `just web` builds the UI.

## Rules

- No `dangerouslySetInnerHTML`, no inline `<style>`/`<script>`, no string `style` attributes:
  the CSP allows only same-origin scripts and styles. Dynamic sizes go through React style
  props (CSSOM), which the CSP allows.
- Untrusted fields (names, model names, error text, client ids) are rendered as text
  (`ui_renders_untrusted_fields_as_text`).
- Secrets from the URL (invite code, email and reset tokens) are read from the fragment and
  removed from the address bar at once.
- No hard-coded domains, ports or model names; URLs shown to the user come from
  `window.location.origin`.
- Accessible: real buttons and labels, visible focus, a skip link, 4.5:1 contrast, reduced
  motion respected. `src/test/a11y.ts` (`expectAccessible`) checks names of controls, image
  alt text, duplicate ids and table captions in the page tests.

## Status

Milestone 1: shell and navigation, theme, sign in, sign up, forgot/reset password, verify email,
device sign-in, Overview, Account, Keys. Milestone 2: the admin sections Models (on this server,
catalog, aliases), Usage, People (people, invites and waitlist, plans) and Settings (general,
sign-in methods, email, appearance, feature flags, audit log). Old admin paths redirect to the
new ones. Every page except sign-in loads on first visit (route-level code splitting).

Not yet possible: saving the theme (request 120; Appearance previews in the tab and copies the
settings), and the data listed in request 128 (tokens a second, invite emails, test email,
per-person exceptions and more).
