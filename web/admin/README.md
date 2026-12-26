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
    orgs/             Organisations (for anyone signed in while orgs.enabled is on): list and
                      create, members, teams, SCIM tokens, settings; controls follow the
                      caller's role in the organisation
    settings/         General, Sign-in methods, Email, Appearance, Web chat (features per
                      plan, written as flag rules), Feature flags (list and detail), Audit
                      log; FlagSetting renders one flag as a plain control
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

## Phone layout

Designed at 390 px. If anything on a page is wider than the screen, mobile Chrome zooms the whole
page out and the content takes only the left part of the screen. Rules that keep pages narrow:

- Wide tables go in `.table-scroll`, which scrolls sideways inside the page. It is
  `position: relative`, so absolutely positioned children (`.sr-only` labels in a header cell)
  are clipped by it instead of widening the page.
- Every `overflow-x: auto` box is also positioned (`relative`), for the same reason.
- `.sr-only` is pinned to the top left of its containing block and clipped to nothing.
- Dialogs are at most `100vw - 32px` wide; `code` and dialog text break long keys and URLs.

`src/test/layout.test.ts` checks these CSS rules. Before merging a layout change, also check by
hand: in Chrome DevTools device mode at 390 × 844 (and 412 × 915), sign in as an admin of a test
server, open every page (sign-in, sign-up, front page, Overview, Account, Keys and its create
and new-key dialogs, Models, Catalog, Usage, People and its dialogs, Invites and waitlist,
Plans, every Settings tab, a flag, Audit) with some rows in each table, and run in the console:

```js
[document.documentElement.scrollWidth, innerWidth,
 [...document.querySelectorAll('body *')].filter((e) => e.getBoundingClientRect().right > innerWidth + 0.5)]
```

The first two numbers must equal the device width. The list names elements past the right edge;
those inside a scroll box that fits are fine, any other is the cause.

## Status

Milestone 1: shell and navigation, theme, sign in, sign up, forgot/reset password, verify email,
device sign-in, Overview, Account, Keys. Milestone 2: the admin sections Models (on this server,
catalog, aliases), Usage, People (people, invites and waitlist, plans) and Settings (general,
sign-in methods, email, appearance, feature flags, audit log). Old admin paths redirect to the
new ones. Every page except sign-in loads on first visit (route-level code splitting).

Not yet possible: saving the theme (request 120; Appearance previews in the tab and copies the
settings), and the data listed in request 128 (tokens a second, invite emails, test email,
per-person exceptions and more).
