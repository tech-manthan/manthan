// Links from the console into the documentation the server serves at /docs (same origin, same
// tab; docs/specs/api.md § Documentation site). The docs site's link check
// (docs/site/scripts/check-links.mjs) reads the quoted paths in this file and fails when one
// stops resolving, so keep every path a plain string literal here.

/** Docs page for each console page or state (the DocsInApp mapping on the design canvas). */
export const DOCS = {
  home: '/docs/',
  overview: '/docs/',
  models: '/docs/admin/models/',
  workers: '/docs/admin/workers/',
  gpuWorker: '/docs/admin/gpu-worker/',
  usage: '/docs/admin/usage-and-audit/',
  people: '/docs/admin/people/',
  invites: '/docs/admin/invites-and-signup/',
  plans: '/docs/admin/plans-and-quotas/',
  reports: '/docs/admin/abuse-reports/',
  moderation: '/docs/admin/moderation/',
  keys: '/docs/connect/',
  newKey: '/docs/getting-started/first-api-key/#send-a-first-request',
  signIn: '/docs/admin/sign-in/',
  providers: '/docs/admin/identity-providers/',
  email: '/docs/admin/email/',
  appearance: '/docs/admin/appearance/',
  flags: '/docs/admin/feature-flags/',
  orgs: '/docs/admin/organisations/',
  webChat: '/docs/admin/web-chat/',
  connectors: '/docs/admin/mcp-connectors/',
  runCode: '/docs/admin/run-code/',
  flagReference: '/docs/reference/flags/',
  device: '/docs/cli/sign-in/',
  errors: '/docs/troubleshooting/#clients-get-errors',
} as const;

/** The reference entry of one flag (anchors are the flag keys). */
export function flagDoc(key: string): string {
  return `${DOCS.flagReference}#${encodeURIComponent(key)}`;
}

/** The docs page for a console path (without the UI base path), or null. Longest match wins. */
const BY_PATH: [string, string][] = [
  ['/admin/models/catalog', DOCS.models],
  ['/admin/models/workers', DOCS.workers],
  ['/admin/models', DOCS.models],
  ['/admin/usage', DOCS.usage],
  ['/admin/people/invites', DOCS.invites],
  ['/admin/people/plans', DOCS.plans],
  ['/admin/people/reports', DOCS.reports],
  ['/admin/people', DOCS.people],
  ['/admin/settings/sign-in', DOCS.signIn],
  ['/admin/settings/email', DOCS.email],
  ['/admin/settings/appearance', DOCS.appearance],
  ['/admin/settings/flags', DOCS.flags],
  ['/admin/settings/web-chat', DOCS.webChat],
  ['/admin/settings/connectors', DOCS.connectors],
  ['/admin/settings/audit', DOCS.usage],
  ['/keys', DOCS.keys],
  ['/orgs', DOCS.orgs],
  ['/device', DOCS.device],
];

export function docsForPath(path: string): string | null {
  const p = path.replace(/\/+$/, '') || '/';
  if (p === '/admin') return DOCS.overview;
  for (const [prefix, doc] of BY_PATH) if (p === prefix || p.startsWith(`${prefix}/`)) return doc;
  return null;
}

/**
 * Whether the console shows its Docs and Learn more links: the client-visible flag
 * `features.docs` from `GET /v1/flags`. Shown unless the flag is known to be off, so a failed
 * flags request does not hide help.
 */
export function docsEnabled(flags: Record<string, unknown> | undefined): boolean {
  return flags?.['features.docs'] !== false;
}
