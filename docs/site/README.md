# Documentation site

The user documentation for Manthan: how to install, run, connect to and administer Manthan
Server, and how to use the `manthan` CLI. It is written for people who use Manthan, not for
people who work on it (that is `docs/specs/`, `docs/adr/` and `docs/phases/`).

The pages are plain Markdown with [Starlight](https://starlight.astro.build/) frontmatter. The
Starlight project that builds them, and the server route that serves the result at `/docs`, come
later; until then the files read fine on their own.

## Layout

```
docs/site/
  README.md              this file
  content/
    index.md             what Manthan is, who it is for, where to start
    getting-started/     install, first run, configuration, first model, first admin, first API key, going public
    connect/             OpenAI SDKs, curl, editor tools, the manthan CLI
    admin/               people, invites and sign-up, models, plans, usage, email, sign-in, backups, upgrades, flags
    cli/                 the manthan coding agent
    troubleshooting.md   common failures and fixes
    reference/README.md  where the generated API and settings references will live
```

## Rules

- **Every feature ships with its page.** A change that adds or changes something a user can see
  (a command, a flag, a config key, an endpoint, a page in the web UI) updates or adds the page
  here in the same change. A feature without a page is not done.
- **Check against the code.** Every command, option, config key, flag, environment variable,
  endpoint and default written here must match `main`: the clap definitions in
  `crates/manthan-server/src/cli.rs`, `docs/specs/config.md`, `docs/specs/flags.md`,
  `docs/specs/api.md` and the routes. Do not describe planned behaviour as if it worked: mark it
  with a short "Coming in a later release" note.
- **No fixed hosts, ports or model names.** Use placeholders such as
  `https://your-server.example` and say where the real value comes from (`exposure.public_url`,
  `server.bind`). Example model names are labelled as examples.
- **No local paths, secrets or real email addresses.** Use `example.test` addresses.
- **Task first.** Each page starts with what the reader will achieve, then short numbered steps.
  Headings in sentence case.
- **Frontmatter:** `title`, `description`, and optionally `sidebar.order` (lower comes first).
- **Links between pages** use directory-style relative URLs (`../first-run/`), the form
  Starlight serves, not `.md` file names. Links into the source repository (for example
  `docs/ops/`) are written as code paths, because the site does not serve them.
- **Do not hand-write references.** The API reference and the settings and flags reference are
  generated from the OpenAPI document and the flag catalogue (`content/reference/README.md`).
- **Operator detail stays in `docs/ops/`.** Pages here may summarise it and point to it; they do
  not replace it.
