// Layouts of the signed-out pages: the split page (instrument plate beside the form, stacking
// on phones) and the centred card (password pages).
import type { ReactNode } from 'react';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { Brand } from '../../components/Mark';
import { Lamp } from '../../components/ui/lamp';
import { ep } from '../../lib/api/endpoints';
import { useTheme } from '../../lib/theme/provider';
import { SignOutNotice } from '../../app/shell/SignOutNotice';
import { ThemeMenu } from '../../components/ThemeMenu';

/** Whether the server answers `/healthz`, polled while a sign-in page is open. */
export function useOnline(): boolean | null {
  const q = useQuery({ queryKey: ['healthz'], queryFn: () => ep.health(), refetchInterval: 30_000, retry: false });
  if (q.isPending) return null;
  return q.isSuccess;
}

export function OnlineLine({ extra }: { extra?: ReactNode }) {
  const online = useOnline();
  return (
    <div className="foot">
      <Lamp state={online === false ? 'bad' : online ? 'live' : 'off'} />
      <span>{online === false ? 'Not answering' : online ? 'Online' : 'Checking…'}</span>
      {extra ?? <span className="mono">{window.location.host}</span>}
    </div>
  );
}

export function SplitLayout({ panel, label, top, children, footer = true }: { panel: ReactNode; label: string; top?: ReactNode; children: ReactNode; footer?: boolean }) {
  return (
    <div className="split">
      <section className="split-panel" aria-label={label}>
        <div className="row-gap">
          <Link to="/" className="brand">
            <Brand />
          </Link>
          <span className="mono host hide-sm">{window.location.host}</span>
        </div>
        {panel}
      </section>
      <main id="main" className="split-side" tabIndex={-1}>
        <SignOutNotice />
        <div className="split-top">
          {top}
          <ThemeMenu />
        </div>
        <div className="split-center">{children}</div>
        {footer ? <SiteFooter /> : null}
      </main>
    </div>
  );
}

export function SiteFooter() {
  return (
    <footer className="footer-line">
      <span>This server is run by your administrator.</span>
    </footer>
  );
}

export function CenteredLayout({ children }: { children: ReactNode }) {
  const online = useOnline();
  const { theme } = useTheme();
  return (
    <div className="centered">
      <div className="centered-top">
        <Link to="/login" className="brand" aria-label={`${theme.productName}: sign in`}>
          <Brand />
        </Link>
        <span className="plate host-pill mono">
          <Lamp state={online === false ? 'bad' : 'live'} small />
          <span className="sr-only">{online === false ? 'Server not answering:' : 'Server online:'}</span>
          {window.location.host}
        </span>
        <ThemeMenu />
      </div>
      <main id="main" className="centered-mid" tabIndex={-1}>
        {children}
      </main>
      <SiteFooter />
    </div>
  );
}
