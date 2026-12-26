// The route tree (TanStack Router, code-based). The base path (`ui.base_path`) is read at
// runtime, so the build never names it. URLs that emails and the device flow link to keep
// working; old admin paths redirect to their new homes.
import { useEffect, useRef } from 'react';
import {
  createRootRoute, createRoute, createRouter, lazyRouteComponent, Outlet, redirect, useRouter, type RouterHistory,
} from '@tanstack/react-router';
import { base } from '../lib/base';
import { useSession } from '../lib/session';
import { homeFor, requireUser } from './guards';
import { AppShell } from './shell/AppShell';
import { AdminsOnly, NotFound } from './shell/states';
import { SignIn } from '../features/auth/SignIn';

// Pages load on first visit (route-level code splitting). Sign-in stays in the main bundle: it is
// the first page most visits need.
const page = {
  signUp: lazyRouteComponent(() => import('../features/auth/SignUp'), 'SignUp'),
  verify: lazyRouteComponent(() => import('../features/auth/VerifyEmail'), 'VerifyEmail'),
  forgot: lazyRouteComponent(() => import('../features/auth/Password'), 'ForgotPassword'),
  reset: lazyRouteComponent(() => import('../features/auth/Password'), 'ResetPassword'),
  emailLogin: lazyRouteComponent(() => import('../features/auth/EmailLogin'), 'EmailLogin'),
  device: lazyRouteComponent(() => import('../features/auth/Device'), 'Device'),
  overview: lazyRouteComponent(() => import('../features/overview/Overview'), 'Overview'),
  account: lazyRouteComponent(() => import('../features/account/Account'), 'Account'),
  keys: lazyRouteComponent(() => import('../features/keys/Keys'), 'Keys'),
  front: lazyRouteComponent(() => import('../features/front/FrontPage'), 'FrontPage'),
  orgs: lazyRouteComponent(() => import('../features/orgs/Orgs'), 'Orgs'),
  orgMembers: lazyRouteComponent(() => import('../features/orgs/Members'), 'OrgMembers'),
  orgTeams: lazyRouteComponent(() => import('../features/orgs/Teams'), 'OrgTeams'),
  orgScim: lazyRouteComponent(() => import('../features/orgs/Scim'), 'OrgScim'),
  orgSettings: lazyRouteComponent(() => import('../features/orgs/OrgSettings'), 'OrgSettings'),
};

const str = (v: unknown): string | undefined => (typeof v === 'string' && v ? v : typeof v === 'number' ? String(v) : undefined);

/** Moves focus to the main region after client-side navigation (screen readers, keyboard). */
function Root() {
  const router = useRouter();
  const first = useRef(true);
  useEffect(
    () =>
      router.subscribe('onResolved', () => {
        if (first.current) {
          first.current = false;
          return;
        }
        document.getElementById('main')?.focus({ preventScroll: false });
      }),
    [router],
  );
  return (
    <>
      <a className="skip" href="#main">
        Skip to content
      </a>
      <Outlet />
    </>
  );
}

/** Not found: inside the shell when signed in, alone otherwise. */
function RootNotFound() {
  const { user } = useSession();
  if (!user) {
    return (
      <main id="main" className="wrap" tabIndex={-1}>
        <NotFound />
      </main>
    );
  }
  return (
    <div className="app">
      <main id="main" className="wrap" tabIndex={-1}>
        <NotFound />
      </main>
    </div>
  );
}

const rootRoute = createRootRoute({ component: Root, notFoundComponent: RootNotFound });

const indexRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: '/',
  beforeLoad: () => {
    throw redirect({ to: homeFor(), replace: true });
  },
});

// Public pages, each with its own layout.
const loginRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: 'login',
  validateSearch: (s: Record<string, unknown>): { next?: string } => ({ next: str(s.next) }),
  component: SignIn,
});
// The public front page as a preview (it is normally shown at `/`, outside the base path).
const welcomeRoute = createRoute({ getParentRoute: () => rootRoute, path: 'welcome', component: page.front });
const signupRoute = createRoute({ getParentRoute: () => rootRoute, path: 'signup', component: page.signUp });
const verifyRoute = createRoute({ getParentRoute: () => rootRoute, path: 'verify-email', component: page.verify });
const forgotRoute = createRoute({ getParentRoute: () => rootRoute, path: 'forgot-password', component: page.forgot });
const resetRoute = createRoute({ getParentRoute: () => rootRoute, path: 'reset-password', component: page.reset });
const emailLoginRoute = createRoute({ getParentRoute: () => rootRoute, path: 'login/email', component: page.emailLogin });

// Signed in, focused (no shell): the CLI device sign-in.
const deviceRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: 'device',
  beforeLoad: requireUser,
  validateSearch: (s: Record<string, unknown>): { user_code?: string } => ({ user_code: str(s.user_code) }),
  component: page.device,
});

// Signed in, inside the shell.
const shellRoute = createRoute({ getParentRoute: () => rootRoute, id: 'shell', beforeLoad: requireUser, component: AppShell });
const accountRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: 'account',
  validateSearch: (s: Record<string, unknown>): { welcome?: string } => ({ welcome: str(s.welcome) }),
  component: page.account,
});
const keysRoute = createRoute({ getParentRoute: () => shellRoute, path: 'keys', component: page.keys });
// Organisations: for anyone signed in; what each page offers follows the caller's role in the org.
const orgsRoute = createRoute({ getParentRoute: () => shellRoute, path: 'orgs', component: page.orgs });
const orgRoute = createRoute({ getParentRoute: () => shellRoute, path: 'orgs/$orgId', component: page.orgMembers });
const orgTeamsRoute = createRoute({ getParentRoute: () => shellRoute, path: 'orgs/$orgId/teams', component: page.orgTeams });
const orgScimRoute = createRoute({ getParentRoute: () => shellRoute, path: 'orgs/$orgId/scim', component: page.orgScim });
const orgSettingsRoute = createRoute({ getParentRoute: () => shellRoute, path: 'orgs/$orgId/settings', component: page.orgSettings });

function AdminLayout() {
  const { user } = useSession();
  return user?.role === 'admin' ? <Outlet /> : <AdminsOnly />;
}
const adminRoute = createRoute({ getParentRoute: () => shellRoute, path: 'admin', component: AdminLayout });

// Admin pages: members and the sign-in pages never download them.
const lazy = {
  models: lazyRouteComponent(() => import('../features/ai-models/Models'), 'Models'),
  catalog: lazyRouteComponent(() => import('../features/ai-models/Catalog'), 'Catalog'),
  workers: lazyRouteComponent(() => import('../features/ai-models/Workers'), 'Workers'),
  usage: lazyRouteComponent(() => import('../features/usage/Usage'), 'Usage'),
  people: lazyRouteComponent(() => import('../features/people/People'), 'People'),
  invites: lazyRouteComponent(() => import('../features/people/Invites'), 'Invites'),
  plans: lazyRouteComponent(() => import('../features/people/Plans'), 'Plans'),
  reports: lazyRouteComponent(() => import('../features/people/Reports'), 'Reports'),
  general: lazyRouteComponent(() => import('../features/settings/General'), 'General'),
  signIn: lazyRouteComponent(() => import('../features/settings/SignInMethods'), 'SignInMethods'),
  email: lazyRouteComponent(() => import('../features/settings/Email'), 'Email'),
  appearance: lazyRouteComponent(() => import('../features/settings/Appearance'), 'Appearance'),
  flags: lazyRouteComponent(() => import('../features/settings/Flags'), 'Flags'),
  flag: lazyRouteComponent(() => import('../features/settings/FlagDetail'), 'FlagDetail'),
  audit: lazyRouteComponent(() => import('../features/settings/Audit'), 'Audit'),
  webChat: lazyRouteComponent(() => import('../features/settings/WebChat'), 'WebChat'),
  connectors: lazyRouteComponent(() => import('../features/settings/Connectors'), 'Connectors'),
};

const admin = <P extends string>(path: P, component: Parameters<typeof createRoute>[0]['component']) =>
  createRoute({ getParentRoute: () => adminRoute, path, component });
const moved = <P extends string>(path: P, to: string) =>
  createRoute({
    getParentRoute: () => adminRoute,
    path,
    beforeLoad: () => {
      throw redirect({ to, replace: true });
    },
  });

const flagRoute = createRoute({ getParentRoute: () => adminRoute, path: 'settings/flags/$key', component: lazy.flag });
const oldFlagRoute = createRoute({
  getParentRoute: () => adminRoute,
  path: 'flags/$key',
  beforeLoad: ({ params }) => {
    throw redirect({ to: '/admin/settings/flags/$key', params: { key: params.key }, replace: true });
  },
});

const adminChildren = [
  // The admin index is the Overview.
  admin('/', page.overview),
  admin('models', lazy.models),
  admin('models/catalog', lazy.catalog),
  admin('models/workers', lazy.workers),
  admin('usage', lazy.usage),
  admin('people', lazy.people),
  admin('people/invites', lazy.invites),
  admin('people/plans', lazy.plans),
  admin('people/reports', lazy.reports),
  admin('settings', lazy.general),
  admin('settings/sign-in', lazy.signIn),
  admin('settings/email', lazy.email),
  admin('settings/appearance', lazy.appearance),
  admin('settings/flags', lazy.flags),
  flagRoute,
  admin('settings/audit', lazy.audit),
  admin('settings/web-chat', lazy.webChat),
  admin('settings/connectors', lazy.connectors),
  // Paths of the admin UI (docs/specs/api.md § Browser pages).
  moved('users', '/admin/people'),
  moved('invites', '/admin/people/invites'),
  moved('waitlist', '/admin/people/invites'),
  moved('plans', '/admin/people/plans'),
  moved('catalog', '/admin/models/catalog'),
  moved('flags', '/admin/settings/flags'),
  oldFlagRoute,
  moved('audit', '/admin/settings/audit'),
];

const routeTree = rootRoute.addChildren([
  indexRoute,
  loginRoute,
  welcomeRoute,
  signupRoute,
  verifyRoute,
  forgotRoute,
  resetRoute,
  emailLoginRoute,
  deviceRoute,
  shellRoute.addChildren([accountRoute, keysRoute, orgsRoute, orgRoute, orgTeamsRoute, orgScimRoute, orgSettingsRoute, adminRoute.addChildren(adminChildren)]),
]);

export function createAppRouter(history?: RouterHistory) {
  const router = createRouter({
    routeTree,
    basepath: base() || '/',
    history,
    defaultPreload: false,
    scrollRestoration: false,
  });
  return router;
}

export type AppRouter = ReturnType<typeof createAppRouter>;

declare module '@tanstack/react-router' {
  interface Register {
    router: AppRouter;
  }
}
