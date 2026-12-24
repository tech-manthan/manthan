// "Docs" and "Learn more" links into /docs. Hidden when the flag `features.docs` is off.
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { useRouterState } from '@tanstack/react-router';
import { ep } from '../lib/api/endpoints';
import { base } from '../lib/base';
import { ApiError } from '../lib/api/client';
import { qk } from '../lib/query';
import { DOCS, docsEnabled, docsForPath } from '../lib/docsLinks';
import { useSession } from '../lib/session';
import { errorText } from '../lib/format';

/** True unless the server says `features.docs` is off. Asks only when someone is signed in. */
export function useDocsEnabled(): boolean {
  const { user } = useSession();
  const q = useQuery({
    queryKey: qk.clientFlags,
    queryFn: () => ep.clientFlags(),
    enabled: !!user,
    staleTime: 5 * 60_000,
    retry: false,
  });
  return docsEnabled(q.data?.flags);
}

/** A "Learn more" link (same tab). */
export function LearnMore({ to, children = 'Learn more' }: { to: string | null | undefined; children?: ReactNode }) {
  const on = useDocsEnabled();
  if (!on || !to) return null;
  return (
    <a className="learn" href={to}>
      {children}
    </a>
  );
}

/** The docs page for the current console page, or null (none, or docs are off). */
export function useDocsHere(): string | null {
  const on = useDocsEnabled();
  const path = useRouterState({ select: (s) => s.location.pathname });
  const b = base();
  const rel = b && (path === b || path.startsWith(`${b}/`)) ? path.slice(b.length) || '/' : path;
  return on ? docsForPath(rel) : null;
}

/** The "Docs" link in the app header. */
export function DocsHeaderLink() {
  const on = useDocsEnabled();
  if (!on) return null;
  return (
    <a className="docs-link" href={DOCS.home}>
      Docs
    </a>
  );
}

/** An error message, with a link to the troubleshooting page when the error has a code. */
export function ErrorText({ error }: { error: unknown }) {
  return (
    <>
      {errorText(error)}
      {error instanceof ApiError && error.code ? (
        <>
          {' '}
          <LearnMore to={DOCS.errors}>What this means</LearnMore>
        </>
      ) : null}
    </>
  );
}
