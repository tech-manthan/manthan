// Where the site's links go. Nothing here names a domain: the site and the docs are reached by
// paths, so the same build works on any host.
//
// PUBLIC_DOCS_BASE: the documentation site's base URL, with a trailing slash. Default "/docs/",
// where manthan-server serves the docs. Set it (for example in web/site/.env, git-ignored) to
// a full URL once the docs have their own address.

/** Normalises a base so it ends with exactly one slash. */
function withSlash(base: string): string {
  return base.replace(/\/+$/, '') + '/';
}

/** The docs base URL, e.g. "/docs/". */
export const DOCS_BASE = withSlash(import.meta.env.PUBLIC_DOCS_BASE || '/docs/');

/** A page of the docs, by its path under the docs base (directory style, e.g. "connect/"). */
export const docs = (path = ''): string => DOCS_BASE + path;

/** A page of this site, by its path under the site base (e.g. "server/"). */
export const page = (path = ''): string => withSlash(import.meta.env.BASE_URL) + path;

/** The docs pages the site links to, in one place so the link check can verify them. */
export const DOCS = {
  home: docs(),
  install: docs('getting-started/install-macos/'),
  installLinux: docs('getting-started/install-linux/'),
  installWindows: docs('getting-started/install-windows/'),
  connect: docs('connect/'),
  python: docs('connect/python/'),
  reference: docs('reference/'),
  api: docs('reference/api/'),
  flags: docs('reference/flags/'),
  cli: docs('cli/'),
  troubleshooting: docs('troubleshooting/'),
} as const;
