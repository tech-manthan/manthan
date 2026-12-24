# React web UI: design

Date: 2026-12-24 · Decision record: [ADR-0019](../../adr/0019-web-ui-react.md) · Visual source: the
approved "B · Instrument" design canvas (every screen, desktop to 390 px phone).

## Intent

Rebuild the Manthan Server web UI (`web/admin`) in React so it matches the approved Instrument
designs, can be white-labelled at runtime, and shares one component model with the later React
surfaces (VS Code webviews, the editor), while keeping everything that made the Svelte app safe:
the strict CSP, the in-memory session, the bundle checks, and the single embedded binary.

## Goals

- Every approved screen, with real API data in place of the design's sample data.
- Navigation as on the canvas: **Overview · Models · Usage · People · Keys · Settings**, an
  account menu behind the avatar, tabs inside sections (Models: On this server / Catalog;
  People: People / Invites and waitlist / Plans and quotas; Settings side nav: General, Sign-in
  methods, Email, Appearance, Feature flags, Audit log). Members see **Keys** only, plus their
  account.
- A theme that is entirely data: colours, light/dark default, fonts, logo, product name,
  sign-in headline.
- Accessible: real buttons and labels, visible focus, 4.5:1 text contrast in both modes,
  `prefers-reduced-motion` stops the lamp blink, status is never colour alone.
- Responsive down to 390 px as designed (nav wraps under the header, tables scroll sideways,
  the split sign-in layout stacks).

## Non-goals

- New server behaviour. Screens whose design shows things the API does not have (passkeys,
  two-factor, social sign-in, session list, everyone's keys, tokens per second, memory gauge)
  leave those parts out and file a request instead of faking them.
- SSR, Node at runtime, a separate web server.
- Editing the theme from the UI (Settings › Appearance is milestone 2 and needs the server side
  of request 120).

## Approaches considered

| Approach | For | Against | Verdict |
|---|---|---|---|
| Port the Svelte components one by one | Least risk | Keeps the old layout; designs are a different structure | No |
| React + TanStack Router (code routes) + Query + Table, shadcn/ui-style components on Radix, plain CSS over CSS variables | Matches the user's decision; headless table and router; tokens stay runtime | Radix dialogs inject `<style>` (CSP) | **Chosen**, with native `<dialog>` for dialogs and drawers |
| React + file-based routes (TanStack Router plugin) | Less boilerplate | Code generation step and a generated file in git for ~25 routes | No: code routes are enough |
| CSS-in-JS for the theme | Easy runtime colours | Injects `<style>` elements: blocked by `style-src 'self'` | No |

## Architecture

```
src/
  main.tsx                 boot: theme → session restore → router
  app/router.tsx           route tree, guards, redirects from the old admin paths
  app/shell/*              header, main nav, account menu, page head, tabs, states
  components/ui/*          shadcn-style primitives (Button, Input, Field, Checkbox, Switch,
                           Tabs, Dialog on <dialog>, Badge, Lamp, Table, Skeleton…)
  components/*             Mark (logo), CopyField, Captcha, Notice
  features/<area>/*        pages and their hooks: auth, account, keys, overview, …
  lib/api/{client,endpoints,types}.ts   unchanged from the Svelte app (framework-free)
  lib/session.ts           session store (useSyncExternalStore) over ApiClient.onSession
  lib/query.ts             QueryClient defaults (no retries on 4xx, refetch paused when hidden)
  lib/theme/*              Theme type, defaults, parse/validate, apply to :root, contrast math
  lib/{base,nav,format,validate,captcha,live,range,strings}.ts   kept, framework-free
```

### Routing

TanStack Router with `basepath` from `base()` (meta tag, else the bundle URL), so no base path is
compiled in. Guards run in `beforeLoad` against the session store: public routes (`/login`,
`/signup`, `/verify-email`, `/forgot-password`, `/reset-password`), signed-in routes (`/device`,
`/account`, `/keys`), admin routes (`/admin/*`). A signed-out visitor goes to
`/login?next=<relative path>`; `next` is checked by `safeNext` (T-UI-03). `/` sends admins to
`/admin` (Overview) and members to `/keys`. Old paths (`/admin/users`, `/admin/invites`,
`/admin/waitlist`, `/admin/plans`, `/admin/flags…`, `/admin/audit`, `/admin/catalog`) redirect to
the new ones. Tokens in fragments (`#invite=`, `#token=`) are read once and removed with
`history.replace`.

### Data layer

`ApiClient` stays as it is (tested): access token in memory, refresh cookie, CSRF header from the
readable cookie, single-flight refresh within a tab and across tabs (Web Lock), logout that
reports a failed server call. TanStack Query wraps the typed `endpoints()`; mutations invalidate
the queries they change. Re-authentication: a mutation that answers `reauthentication_required`
opens a password field in place and retries with `current_password` (key creation, R4-1).
Polling (Overview: models 5 s, stats 10 s, usage 30 s) uses `refetchInterval` and stops while the
tab is hidden.

### Theme system

`Theme` = `{ productName, logo: { light, dark, small? }, mode: 'light'|'dark'|'system', font:
'plex'|'system', signInHeadline, accent, light: Palette, dark: Palette }` with `Palette = { bg,
surface, fg, muted, line, field, plate, plateFg, plateMuted, plateLine, ok, err, hl }`.
`parseTheme(unknown)` keeps only valid values (hex colours, same-origin relative logo paths or
`data:image/…`, known enums, bounded strings) over the default, so a bad server value can never
inject CSS or load another origin. `applyTheme()` writes `--color-*`, `--font-*`, `--accent`,
`--accent-ink` (accent darkened until white text reaches 4.5:1, e.g. `#FF5B1F` → `#C2410C`-like)
onto `:root` with `style.setProperty`, sets `data-theme` (`light`/`dark`, following
`prefers-color-scheme` for `system`), the document title and the favicon link. `index.css` holds
the same defaults so the first paint is right before any script runs. The server theme comes
from `GET /auth/config` → `theme` once the server adds it (request 120); without it the default
is used.

### Components and CSP

Component classes (`.btn`, `.field`, `.plate`, …) read the CSS variables; Tailwind is not used (its plugin pulls a BlueOak-1.0.0 package, and plain CSS keeps the runtime theme simple). No
`style=""` in markup; React `style` props set CSSOM properties only and are limited to computed
geometry (meter widths), which the CSP allows. Native `<dialog>` for dialogs and drawers
(`showModal()`), native `<select>`, Radix for Tabs, Checkbox, Switch, Label, Slot, DropdownMenu
(`modal={false}`).

## Testing

- **Vitest + Testing Library + happy-dom.** Behaviour, not markup: roles, labels, visible text.
- Kept as-is: the client, endpoints, base, nav, validate, captcha, catalog, flag-value and live
  helper tests.
- Ported to the new screens: shell (nav per role, `aria-current`, skip link, account menu with
  `Escape`), sign-in (captcha after `captcha_failed`, safe `next`), sign-up steps, verify email
  (refetches the user), reset password (fragment cleared, mismatch), device page
  (`device_page_does_not_prefill_code_for_admin`, `device_page_shows_phishing_warning`), account
  (invites need a verified email), keys (create, shown once, reauth, revoke), overview (live
  lanes, empty state, polling failure), and `ui_renders_untrusted_fields_as_text` over the
  milestone 1 screens that render server strings.
- New logic first (TDD): theme parsing and contrast, accent-ink derivation, overview headline and
  setup checklist, key scope labels and expiry text.
- `npm run ci` = lint (source rules) → check (`tsc --noEmit`) → test → build + dist check →
  licences.

## Migration

1. Milestone 1 replaces the Svelte app in place (same folder, same `dist`, same script names):
   tooling, checks, theme, shell with every nav item (unbuilt pages show "Coming in this
   release"), auth screens, Overview, Account, Keys.
2. Milestone 2: Models + Catalog, Usage, People (+ invite dialog, person drawer), Invites and
   waitlist, Plans, Settings (general, sign-in methods, email, appearance, flags, audit), the
   remaining states. Their Svelte versions are gone after milestone 1; the API calls they need
   are already in `endpoints.ts` and their pure helpers and tests are kept.
3. The gateway, CSP and `just web` do not change.
