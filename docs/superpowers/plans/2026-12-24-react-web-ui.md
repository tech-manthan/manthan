# React web UI: implementation plan

Design: [2026-12-24-react-web-ui-design.md](../specs/2026-12-24-react-web-ui-design.md) ·
ADR: [0019](../../adr/0019-web-ui-react.md) · Branch `ws/ui-react`, folder `web/admin`.

Every task ends green on `npm run ci` and is one small Conventional Commit. Logic is written test
first. Nothing outside `web/admin`, `docs/` and the request rows changes.

## Milestone 1: foundation, auth, Overview, Account, Keys

| # | Task | Done when |
|---|---|---|
| 1.1 | Replace the Svelte toolchain: React 19, Vite + `@vitejs/plugin-react`, plain CSS over theme variables, TanStack Router/Query/Table, Radix primitives, `@fontsource/ibm-plex-*`, Testing Library. Same script names; `check` = `tsc --noEmit` | `npm ci && npm run build` works |
| 1.2 | Port the checks: `check-source` (forbid `dangerouslySetInnerHTML`, string `style` attributes, `eval`, storage, `javascript:`, external URLs in `.ts/.tsx/.css`), `check-dist` (React's error-doc URLs are text only), `check-licenses` (OFL-1.1 for `@fontsource/*` only; `isbot` allowed by name (Unlicense, request 121) and never in `dist`) | `npm run lint`, `licenses` pass; each rule has a failing fixture checked by hand |
| 1.3 | Keep the framework-free libs and their tests (`api/*`, `base`, `nav`, `format`, `validate`, `captcha`, `catalog`, `flagvalue`, `live`, `range`, `strings`); session store for React | old lib tests pass unchanged |
| 1.4 | Theme (TDD): `Theme` type, default Instrument theme, `parseTheme`, contrast and `accentInk`, `applyTheme` (CSS variables, `data-theme`, title, favicon), system-mode listener, server theme from `/auth/config` `theme` when present | theme tests |
| 1.5 | Brand assets: `scripts/copy-brand.mjs` copies `assets/brand` files to `public/brand/` (run before dev/build); `Mark` component switches light/dark files | logo and favicon in `dist/brand/` |
| 1.6 | UI primitives (shadcn-style): Button, Input, Label/Field, Checkbox, Switch, Tabs, Dialog (native `<dialog>`), Badge, Lamp, Notice, Skeleton, Table helpers, CopyField | used by screens below |
| 1.7 | Router and shell: route tree with runtime basepath, guards, old-path redirects, header nav (Overview, Models, Usage, People, Keys, Settings; members: Keys), account menu, skip link, focus to main on navigation, 404, "Coming in this release" pages for every milestone 2 route | shell tests |
| 1.8 | Sign in (+ captcha after `captcha_failed`, safe `next`), Forgot password (form, sent), Reset password (form, done), split layout with the server panel | auth tests |
| 1.9 | Sign up: form (invite / open / approval / waitlist / closed), check your email, confirm (`/verify-email`), done (name and create a first key) | sign-up tests |
| 1.10 | CLI device sign-in: code, allow, done; no pre-fill for admins; phishing warning always | device tests (threat-model names) |
| 1.11 | Overview (Instrument): headline, model plate (lamp, tokens today, busy trace, slots), today's numbers, Finish setting up checklist, today's log, loading / empty / model-unreachable states | overview tests |
| 1.12 | Account: profile, verification, password change, own invites | account tests |
| 1.13 | Keys: list (TanStack Table), create dialog, reauth, shown-once reveal with quickstart, revoke, connection details | keys tests |
| 1.14 | README, request rows, `npm run ci`, report | ci green |

**Status 2026-12-24:** milestone 1 done on `ws/ui-react` (tasks 1.1–1.14); `npm run ci` green
(143 tests). Open questions and server needs are requests 120–127.

## Milestone 2: admin pages

| # | Task |
|---|---|
| 2.1 | [x] Models: On this server (state, load/unload, enable, aliases, add model form) and model-unreachable state |
| 2.2 | [x] Catalog: curated list, search, files with fit check, downloads with progress, Ollama import |
| 2.3 | [x] Usage: period switch, totals, by model / by person tables, events list |
| 2.4 | [x] People: table, invite dialog, person drawer (role, plan, status, verify, revoke sessions, reset, delete), empty state |
| 2.5 | [x] Invites and waitlist: invites table, create, revoke; waitlist approve/deny |
| 2.6 | [x] Plans and quotas: list, create, edit, delete |
| 2.7 | [x] Settings: General, Sign-in methods, Email (read the related flags), Appearance (theme editor, live preview; needs request 120), Feature flags (list, detail with override/rules/history/explain), Audit log (filters, event detail) |
| 2.8 | [x] Phone layouts checked at 390 px for every page; axe-style checks in tests for labels and roles |

**Status 2026-12-24:** milestone 2 done on `ws/ui-react-m2` (tasks 2.1–2.8), with route-level
code splitting (main bundle 542.77 kB to 461 kB). Data the designs show that the API lacks is
request 128; saving the theme is still request 120.
