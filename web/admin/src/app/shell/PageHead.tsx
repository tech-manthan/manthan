import type { ReactNode } from 'react';
import { Link } from '@tanstack/react-router';
import { useDocsEnabled, useDocsHere } from '../../components/DocsLink';
import { useHeightVar } from '../../lib/sticky';

/**
 * Page title, one line under it with a "Learn more" link into the docs, and the page's main
 * actions. The docs page follows the current path (lib/docsLinks.ts) unless `docs` names one.
 */
export function PageHead({ title, sub, actions, docs }: { title: ReactNode; sub?: ReactNode; actions?: ReactNode; docs?: string }) {
  const here = useDocsHere();
  const on = useDocsEnabled();
  const to = docs ? (on ? docs : null) : here;
  const ref = useHeightVar<HTMLDivElement>('ph-h');
  return (
    <div className="ph" ref={ref}>
      <div>
        <h1>{title}</h1>
        {sub || to ? (
          <p>
            {sub}
            {sub && to ? ' ' : null}
            {to ? (
              <a className="learn" href={to}>
                Learn more
              </a>
            ) : null}
          </p>
        ) : null}
      </div>
      {actions ? <div className="acts">{actions}</div> : null}
    </div>
  );
}

export interface TabLink {
  to: string;
  label: ReactNode;
  exact?: boolean;
}

/** Tabs that are links to sub-pages (as on the canvas: Models, People, Keys). */
export function RouteTabs({ label, tabs }: { label: string; tabs: TabLink[] }) {
  return (
    <nav className="tabs" aria-label={label}>
      {tabs.map((t) => (
        <Link key={t.to} to={t.to} activeOptions={{ exact: t.exact ?? true }} activeProps={{ 'aria-current': 'page' }}>
          {t.label}
        </Link>
      ))}
    </nav>
  );
}

/** The side navigation of a section (Settings, Account). */
export function SideNav({ label, items }: { label: string; items: TabLink[] }) {
  return (
    <nav className="side" aria-label={label}>
      {items.map((t) => (
        <Link key={t.to} to={t.to} activeOptions={{ exact: t.exact ?? true }} activeProps={{ 'aria-current': 'page' }}>
          {t.label}
        </Link>
      ))}
    </nav>
  );
}
