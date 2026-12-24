// Whole-page states: not found, admins only, loading, and "coming in this release" for the
// pages that milestone 2 builds.
import { Link, useRouterState } from '@tanstack/react-router';
import { Lamp } from '../../components/ui/lamp';
import { Skeleton } from '../../components/ui/skeleton';
import { Mark } from '../../components/Mark';
import { useSession } from '../../lib/session';
import { base } from '../../lib/base';
import { PageHead, RouteTabs, SideNav, type TabLink } from './PageHead';

export function NotFound() {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const { user } = useSession();
  return (
    <section className="nf" aria-labelledby="nf-h">
      <div className="plate nf-plate" aria-hidden="true">
        <div className="row-gap">
          <Lamp state="bad" />
          <span>No signal</span>
        </div>
        <div className="mono nf-code">404</div>
        <div className="mono nf-path">
          {window.location.host}
          {base()}
          {path}
        </div>
      </div>
      <div className="state">
        <h1 id="nf-h">There’s no page at this address</h1>
        <p>The link may be old, or the page may have moved. If you followed a link inside this site, tell your admin.</p>
        <div className="row-gap">
          {user?.role === 'admin' ? (
            <Link to="/admin" className="btn primary">
              Go to the overview
            </Link>
          ) : null}
          {user ? (
            <Link to="/keys" className={user.role === 'admin' ? 'btn ghost' : 'btn primary'}>
              Your keys
            </Link>
          ) : (
            <Link to="/login" className="btn primary">
              Sign in
            </Link>
          )}
        </div>
      </div>
    </section>
  );
}

export function AdminsOnly() {
  return (
    <section className="state" aria-labelledby="ao-h">
      <h1 id="ao-h">Admins only</h1>
      <p>Your account cannot open the server’s admin pages.</p>
      <Link to="/keys" className="btn primary">
        Go to your keys
      </Link>
    </section>
  );
}

/** Full-screen placeholder while the session is restored. */
export function Boot({ text = 'Loading…' }: { text?: string }) {
  return (
    <main id="main" className="boot" tabIndex={-1} data-boot="">
      <p role="status">
        <Mark />
        <span>{text}</span>
      </p>
    </main>
  );
}

/** Skeleton of a page while its data loads. */
export function PageLoading({ label }: { label: string }) {
  return (
    <div role="status" className="main-col">
      <span className="sr-only">{label}</span>
      <Skeleton className="w-40 h-28" />
      <Skeleton className="w-60" />
      <div className="plate lanes" aria-hidden="true">
        {[0, 1, 2].map((i) => (
          <div key={i} className="lane">
            <Skeleton className="w-40" />
            <Skeleton className="w-25 h-48" />
            <Skeleton className="w-80" />
          </div>
        ))}
      </div>
      <p className="lbl row-gap">
        <Lamp state="live" small />
        Asking the server for the latest numbers
      </p>
    </div>
  );
}

export interface SoonSection {
  title: string;
  sub: string;
  tabs?: { label: string; items: TabLink[] };
  side?: { label: string; items: TabLink[] };
  /** What the page will do, in a sentence or two. */
  what: string;
}

/** A page that is designed and coming in this release (milestone 2), with its navigation. */
export function ComingSoon({ section, heading }: { section: SoonSection; heading: string }) {
  const body = (
    <section className="state" aria-labelledby="soon-h" data-testid="coming-soon">
      <span className="chip">
        <Lamp state="off" small />
        Coming in this release
      </span>
      <h2 id="soon-h">{heading}</h2>
      <p>{section.what}</p>
      <p>Until then, the same settings are available through the admin API and the config file.</p>
    </section>
  );
  return (
    <>
      <PageHead title={section.title} sub={section.sub} />
      {section.tabs ? <RouteTabs label={section.tabs.label} tabs={section.tabs.items} /> : null}
      {section.side ? (
        <div className="cols">
          <SideNav label={section.side.label} items={section.side.items} />
          <div className="main-col">{body}</div>
        </div>
      ) : (
        body
      )}
    </>
  );
}
