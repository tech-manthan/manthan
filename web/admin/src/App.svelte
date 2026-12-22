<!-- Shell: skip link, header and navigation, route guard, and the page for the current route. -->
<script lang="ts">
  import { tick } from 'svelte';
  import { api } from './lib/api/client';
  import { href, loc, navigate } from './lib/router.svelte';
  import { session, signOut } from './lib/session.svelte';
  import Login from './pages/Login.svelte';
  import Signup from './pages/Signup.svelte';
  import VerifyEmail from './pages/VerifyEmail.svelte';
  import ResetPassword from './pages/ResetPassword.svelte';
  import Device from './pages/Device.svelte';
  import Account from './pages/Account.svelte';
  import NotFound from './pages/NotFound.svelte';
  import Dashboard from './pages/admin/Dashboard.svelte';
  import Users from './pages/admin/Users.svelte';
  import Invites from './pages/admin/Invites.svelte';
  import Waitlist from './pages/admin/Waitlist.svelte';
  import Models from './pages/admin/Models.svelte';
  import Flags from './pages/admin/Flags.svelte';
  import FlagDetail from './pages/admin/FlagDetail.svelte';
  import Audit from './pages/admin/Audit.svelte';
  import Plans from './pages/admin/Plans.svelte';
  import Usage from './pages/admin/Usage.svelte';

  const PUBLIC = new Set(['/login', '/signup', '/verify-email', '/reset-password']);
  const ADMIN_NAV = [
    ['/admin', 'Dashboard'],
    ['/admin/users', 'Users'],
    ['/admin/invites', 'Invites'],
    ['/admin/waitlist', 'Waitlist'],
    ['/admin/models', 'Models'],
    ['/admin/plans', 'Plans'],
    ['/admin/usage', 'Usage'],
    ['/admin/flags', 'Flags'],
    ['/admin/audit', 'Audit log'],
  ] as const;

  const route = $derived(loc.path);
  const isAdminRoute = $derived(route === '/admin' || route.startsWith('/admin/'));
  const needsAuth = $derived(!PUBLIC.has(route));

  // Guard: send signed-out visitors to the login page with a relative `next`.
  $effect(() => {
    if (!session.ready) return;
    if (needsAuth && !session.user) {
      const next = window.location.pathname + window.location.search;
      navigate(`/login?next=${encodeURIComponent(next)}`, { replace: true });
    } else if (route === '/' && session.user) {
      navigate(session.isAdmin ? '/admin' : '/account', { replace: true });
    }
  });

  // Move focus to the main region after client-side navigation (screen readers, keyboard).
  let main: HTMLElement | undefined = $state();
  let first = true;
  $effect(() => {
    void route;
    if (first) {
      first = false;
      return;
    }
    void tick().then(() => main?.focus());
  });

  function decodeKey(s: string): string {
    try {
      return decodeURIComponent(s);
    } catch {
      return s;
    }
  }

  function current(path: string): 'page' | undefined {
    return route === path ? 'page' : undefined;
  }

  let retrying = $state(false);

  async function logout(): Promise<void> {
    await signOut();
    navigate('/login', { replace: true });
  }

  async function retrySignOut(): Promise<void> {
    retrying = true;
    await signOut();
    retrying = false;
  }
</script>

<a class="skip" href="#main">Skip to content</a>
<header class="top">
  <a class="brand" href={href('/')}>Manthan</a>
  {#if session.user}
    <nav aria-label="Main">
      <ul>
        <li><a href={href('/account')} aria-current={current('/account')}>Account</a></li>
        {#if session.isAdmin}<li><a href={href('/admin')} aria-current={isAdminRoute ? 'page' : undefined}>Admin</a></li>{/if}
      </ul>
    </nav>
    <span class="who">{session.user.email}</span>
    <button type="button" class="secondary small" onclick={logout}>Sign out</button>
  {/if}
</header>

<div class="layout">
  {#if isAdminRoute && session.isAdmin}
    <nav class="side" aria-label="Admin">
      <ul>
        {#each ADMIN_NAV as [path, label] (path)}
          <li><a href={href(path)} aria-current={current(path) ?? (path === '/admin/flags' && route.startsWith('/admin/flags/') ? 'page' : undefined)}>{label}</a></li>
        {/each}
      </ul>
    </nav>
  {/if}
  <main id="main" tabindex="-1" bind:this={main}>
    {#if session.signOutFailed}
      <div class="notice error" role="alert" data-testid="signout-failed">
        <p>Sign-out did not reach the server, so this browser may still be signed in.</p>
        <button type="button" disabled={retrying} onclick={retrySignOut}>{retrying ? 'Trying…' : 'Try again'}</button>
        <button type="button" class="secondary" onclick={() => (session.signOutFailed = false)}>Dismiss</button>
      </div>
    {/if}
    {#if !session.ready}
      <p class="muted" role="status">Loading…</p>
    {:else if needsAuth && !session.user}
      <p class="muted" role="status">Redirecting to sign in…</p>
    {:else if isAdminRoute && !session.isAdmin}
      <h1>Admins only</h1>
      <p>Your account cannot open the admin pages.</p>
    {:else if route === '/login'}
      <Login />
    {:else if route === '/signup'}
      <Signup />
    {:else if route === '/verify-email'}
      <VerifyEmail />
    {:else if route === '/reset-password'}
      <ResetPassword />
    {:else if route === '/device'}
      <Device />
    {:else if route === '/account'}
      <Account />
    {:else if route === '/'}
      <p class="muted" role="status">Loading…</p>
    {:else if route === '/admin'}
      <Dashboard />
    {:else if route === '/admin/users'}
      <Users />
    {:else if route === '/admin/invites'}
      <Invites />
    {:else if route === '/admin/waitlist'}
      <Waitlist />
    {:else if route === '/admin/models'}
      <Models />
    {:else if route === '/admin/plans'}
      <Plans />
    {:else if route === '/admin/usage'}
      <Usage />
    {:else if route === '/admin/flags'}
      <Flags />
    {:else if route.startsWith('/admin/flags/')}
      <FlagDetail flagKey={decodeKey(route.slice('/admin/flags/'.length))} />
    {:else if route === '/admin/audit'}
      <Audit />
    {:else}
      <NotFound />
    {/if}
  </main>
</div>
