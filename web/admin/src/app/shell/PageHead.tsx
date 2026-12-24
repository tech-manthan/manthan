import type { ReactNode } from 'react';
import { Link } from '@tanstack/react-router';

/** Page title, one line under it, and the page's main actions. */
export function PageHead({ title, sub, actions }: { title: ReactNode; sub?: ReactNode; actions?: ReactNode }) {
  return (
    <div className="ph">
      <div>
        <h1>{title}</h1>
        {sub ? <p>{sub}</p> : null}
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
