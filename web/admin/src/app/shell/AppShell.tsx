// The signed-in shell: header with the logo, the main navigation, the host name and the
// account menu, then the page. Members see Keys only; admins see the whole console.
import { Link, Outlet, useNavigate } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import { qk } from '../../lib/query';
import * as Menu from '@radix-ui/react-dropdown-menu';
import { KeyRound, LogOut, MonitorSmartphone, User as UserIcon } from 'lucide-react';
import { Brand } from '../../components/Mark';
import { useSession, signOut } from '../../lib/session';
import { SignOutNotice } from './SignOutNotice';
import { DocsHeaderLink } from '../../components/DocsLink';
import { ThemeMenu } from '@manthan/theme';
import { useHeightVar, useScrolledFlag } from '../../lib/sticky';

interface NavItem {
  to: string;
  label: string;
  exact?: boolean;
}

export const ADMIN_NAV: NavItem[] = [
  { to: '/admin', label: 'Overview', exact: true },
  { to: '/admin/models', label: 'Models' },
  { to: '/admin/usage', label: 'Usage' },
  { to: '/admin/people', label: 'People' },
  { to: '/keys', label: 'Keys' },
  { to: '/admin/settings', label: 'Settings' },
];

export const MEMBER_NAV: NavItem[] = [{ to: '/keys', label: 'Keys' }];

/** Shown after Keys while the client-visible flag `orgs.enabled` is on. */
export const ORGS_NAV: NavItem = { to: '/orgs', label: 'Organisations' };

/** The main navigation for a role, with Organisations when they are on. */
export function navFor(isAdmin: boolean, orgs: boolean): NavItem[] {
  const items = isAdmin ? ADMIN_NAV : MEMBER_NAV;
  if (!orgs) return items;
  const at = items.findIndex((i) => i.to === '/keys') + 1;
  return [...items.slice(0, at), ORGS_NAV, ...items.slice(at)];
}

export function initialOf(name: string | undefined, email: string | undefined): string {
  return ((name || email || '?').trim().charAt(0) || '?').toUpperCase();
}

export function AppShell() {
  const { user } = useSession();
  const navigate = useNavigate();
  const isAdmin = user?.role === 'admin';
  const flagsQ = useQuery({ queryKey: qk.clientFlags, queryFn: () => ep.clientFlags(), enabled: !!user, staleTime: 5 * 60_000, retry: false });
  const items = navFor(isAdmin, flagsQ.data?.flags['orgs.enabled'] === true);
  const who = user?.display_name || user?.email || '';
  const headerRef = useHeightVar<HTMLElement>('hd-h');
  useScrolledFlag();

  async function logout(): Promise<void> {
    await signOut();
    await navigate({ to: '/login', replace: true });
  }

  return (
    <div className="app">
      <header className="hd" ref={headerRef}>
        <Link to="/" className="brand">
          <Brand />
        </Link>
        <nav aria-label="Main" className="nav">
          {items.map((i) => (
            <Link key={i.to} to={i.to} activeOptions={{ exact: !!i.exact }} activeProps={{ 'aria-current': 'page' }}>
              {i.label}
            </Link>
          ))}
        </nav>
        <div className="me">
          <DocsHeaderLink />
          <span className="mono host">{window.location.host}</span>
          <ThemeMenu />
          <Menu.Root modal={false}>
            <Menu.Trigger className="avatar" aria-label={`Account menu: ${who}`}>
              <span aria-hidden="true">{initialOf(user?.display_name, user?.email)}</span>
            </Menu.Trigger>
            <Menu.Portal>
              <Menu.Content className="menu" align="end" sideOffset={8}>
                <div className="menu-who">
                  <span>{who}</span>
                  <span className="lbl">{isAdmin ? 'Admin' : 'Member'}</span>
                </div>
                <Menu.Item asChild>
                  <Link to="/account" className="menu-item">
                    <UserIcon className="ico" aria-hidden="true" />
                    Your account
                  </Link>
                </Menu.Item>
                <Menu.Item asChild>
                  <Link to="/keys" className="menu-item">
                    <KeyRound className="ico" aria-hidden="true" />
                    API keys
                  </Link>
                </Menu.Item>
                <Menu.Item asChild>
                  <Link to="/device" className="menu-item">
                    <MonitorSmartphone className="ico" aria-hidden="true" />
                    Sign in a device
                  </Link>
                </Menu.Item>
                <Menu.Item className="menu-item" onSelect={() => void logout()}>
                  <LogOut className="ico" aria-hidden="true" />
                  Sign out
                </Menu.Item>
              </Menu.Content>
            </Menu.Portal>
          </Menu.Root>
        </div>
      </header>
      <SignOutNotice />
      <main id="main" className="wrap" tabIndex={-1}>
        <Outlet />
      </main>
    </div>
  );
}
