# Product website

The Manthan website: Home (`/`), Server (`/server/`) and Agent and CLI (`/agent/`). It is a
static [Astro](https://astro.build/) site with no client framework; the only script is the code
tabs' (`src/scripts/tabs.ts`), and the FAQ and the phone menu use `<details>`.

## Commands

From this folder (Node.js 20.19 or later):

| Command | What it does |
|---|---|
| `npm ci --ignore-scripts` | install (no package needs an install script) |
| `npm run dev` | live preview |
| `npm run build` | copy the logo files from `assets/brand`, then build into `dist/` |
| `npm run preview` | serve `dist/` on 127.0.0.1 (`-- --port <port>` to choose the port) |
| `npm run ci` | source check, build, dist check, link check and licence check, as CI runs them |

From the repository root: `just site` (install and build) and `just site-check` (`npm run ci`).

## Settings

No domain is fixed, so every link is a path:

- `MANTHAN_SITE_BASE` (build time, default `/`): where the site is served.
- `PUBLIC_DOCS_BASE` (build time, default `/docs/`): the documentation's base URL. Docs links
  are built from it in `src/config.ts`, and the link check verifies each against the pages in
  `docs/site/src/content/docs`.

## Rules

- **Undecided copy lives in one file.** Licence, pricing and the "Runs on Manthan" footer switch
  are in `src/content/site.ts`, each "not decided yet" until decided.
- **Claims match the code.** Say "works today" only for what is on `main`; mark the rest as
  coming. Mock-ups show sample data and say so.
- **No customers, logos, testimonials, statistics or prices that are not real**, and no links to
  code hosting (`npm run lint` checks for the latter, for fixed domains, local paths and keys).
- **One container.** Every section uses `.wrap`, so edges line up from 390 px to 1440 px and
  wider; only code blocks scroll sideways.
- **Nothing from another origin.** Fonts (IBM Plex, OFL-1.1) are bundled from `@fontsource`; the
  logo is copied from `assets/brand`, not redrawn. Styles and scripts are files, not inline.
