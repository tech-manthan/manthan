// The route tree (TanStack Router, code-based). The base path (`ui.base_path`) is read at
// runtime, so the build never names it. URLs that emails and the device flow link to keep
// working; old admin paths redirect to their new homes.
import { useEffect, useRef } from 'react';
import {
  createRootRoute, createRoute, createRouter, Outlet, redirect, useRouter, type RouterHistory,
} from '@tanstack/react-router';
import { base } from '../lib/base';
import { useSession } from '../lib/session';
import { homeFor, requireUser } from './guards';
import { AppShell } from './shell/AppShell';
import { AdminsOnly, ComingSoon, NotFound } from './shell/states';
import { SOON } from './sections';
import { SignIn } from '../features/auth/SignIn';
import { SignUp } from '../features/auth/SignUp';
import { VerifyEmail } from '../features/auth/VerifyEmail';
import { ForgotPassword, ResetPassword } from '../features/auth/Password';
import { Device } from '../features/auth/Device';
import { Overview } from '../features/overview/Overview';
import { Account } from '../features/account/Account';
import { Keys } from '../features/keys/Keys';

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
const signupRoute = createRoute({ getParentRoute: () => rootRoute, path: 'signup', component: SignUp });
const verifyRoute = createRoute({ getParentRoute: () => rootRoute, path: 'verify-email', component: VerifyEmail });
const forgotRoute = createRoute({ getParentRoute: () => rootRoute, path: 'forgot-password', component: ForgotPassword });
const resetRoute = createRoute({ getParentRoute: () => rootRoute, path: 'reset-password', component: ResetPassword });

// Signed in, focused (no shell): the CLI device sign-in.
const deviceRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: 'device',
  beforeLoad: requireUser,
  validateSearch: (s: Record<string, unknown>): { user_code?: string } => ({ user_code: str(s.user_code) }),
  component: Device,
});

// Signed in, inside the shell.
const shellRoute = createRoute({ getParentRoute: () => rootRoute, id: 'shell', beforeLoad: requireUser, component: AppShell });
const accountRoute = createRoute({
  getParentRoute: () => shellRoute,
  path: 'account',
  validateSearch: (s: Record<string, unknown>): { welcome?: string } => ({ welcome: str(s.welcome) }),
  component: Account,
});
const keysRoute = createRoute({ getParentRoute: () => shellRoute, path: 'keys', component: Keys });

function AdminLayout() {
  const { user } = useSession();
  return user?.role === 'admin' ? <Outlet /> : <AdminsOnly />;
}
const adminRoute = createRoute({ getParentRoute: () => shellRoute, path: 'admin', component: AdminLayout });

const soon = (key: keyof typeof SOON) => {
  const s = SOON[key]!;
  return () => <ComingSoon section={s.section} heading={s.heading} />;
};
const admin = <P extends string>(path: P, component: () => React.ReactNode) => createRoute({ getParentRoute: () => adminRoute, path, component });
const moved = <P extends string>(path: P, to: string) =>
  createRoute({
    getParentRoute: () => adminRoute,
    path,
    beforeLoad: () => {
      throw redirect({ to, replace: true });
    },
  });

const flagRoute = createRoute({ getParentRoute: () => adminRoute, path: 'settings/flags/$key', component: soon('flags') });
const oldFlagRoute = createRoute({
  getParentRoute: () => adminRoute,
  path: 'flags/$key',
  beforeLoad: ({ params }) => {
    throw redirect({ to: '/admin/settings/flags/$key', params: { key: params.key }, replace: true });
  },
});

const adminChildren = [
  // The admin index is the Overview.
  admin('/', Overview),
  admin('models', soon('models')),
  admin('models/catalog', soon('catalog')),
  admin('usage', soon('usage')),
  admin('people', soon('people')),
  admin('people/invites', soon('invites')),
  admin('people/plans', soon('plans')),
  admin('settings', soon('general')),
  admin('settings/sign-in', soon('signIn')),
  admin('settings/email', soon('email')),
  admin('settings/appearance', soon('appearance')),
  admin('settings/flags', soon('flags')),
  flagRoute,
  admin('settings/audit', soon('audit')),
  // Paths of the Phase 1 UI (docs/specs/api.md § Browser pages).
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
  signupRoute,
  verifyRoute,
  forgotRoute,
  resetRoute,
  deviceRoute,
  shellRoute.addChildren([accountRoute, keysRoute, adminRoute.addChildren(adminChildren)]),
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
