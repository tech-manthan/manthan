<!-- Shell: skip link, header and navigation, route guard, and the page for the current route. -->
<script lang="ts">
  import { tick } from 'svelte';
  import Icon, { type IconName } from './components/Icon.svelte';
  import Mark from './components/Mark.svelte';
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
  import Catalog from './pages/admin/Catalog.svelte';
  import Flags from './pages/admin/Flags.svelte';
  import FlagDetail from './pages/admin/FlagDetail.svelte';
  import Audit from './pages/admin/Audit.svelte';
  import Plans from './pages/admin/Plans.svelte';
  import Usage from './pages/admin/Usage.svelte';

  const PUBLIC = new Set(['/login', '/signup', '/verify-email', '/reset-password']);
  // Pages shown in the split layout (what this server is, beside the form). /device needs a
  // session but is a single focused task, often opened from the CLI.
  const FOCUSED = new Set([...PUBLIC, '/device']);
  const ADMIN_NAV: [string, string, IconName][] = [
    ['/admin', 'Dashboard', 'dashboard'],
    ['/admin/models', 'Models', 'models'],
    ['/admin/catalog', 'Model catalog', 'catalog'],
    ['/admin/users', 'Users', 'users'],
    ['/admin/invites', 'Invites', 'invites'],
    ['/admin/waitlist', 'Waitlist', 'waitlist'],
    ['/admin/plans', 'Plans', 'plans'],
    ['/admin/flags', 'Flags', 'flags'],
    ['/admin/usage', 'Usage', 'usage'],
    ['/admin/audit', 'Audit log', 'audit'],
  ];
  const host = window.location.host;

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
    if (route === path) return 'page';
    if (path === '/admin/flags' && route.startsWith('/admin/flags/')) return 'page';
    return undefined;
  }

  const focused = $derived(FOCUSED.has(route));
  const initial = $derived((session.user?.display_name || session.user?.email || '?').trim().charAt(0).toUpperCase());

  // Mobile navigation drawer and the user menu: closed on navigation, Escape and outside clicks.
  let navOpen = $state(false);
  let menuOpen = $state(false);
  let navButton: HTMLButtonElement | undefined = $state();
  let menuButton: HTMLButtonElement | undefined = $state();
  let menuBox: HTMLElement | undefined = $state();
  let sidebar: HTMLElement | undefined = $state();

  $effect(() => {
    void route;
    navOpen = false;
    menuOpen = false;
  });

  function toggleNav(): void {
    navOpen = !navOpen;
    if (navOpen) void tick().then(() => sidebar?.querySelector<HTMLElement>('a')?.focus());
  }

  function onKey(e: KeyboardEvent): void {
    if (e.key !== 'Escape') return;
    if (menuOpen) {
      menuOpen = false;
      menuButton?.focus();
    } else if (navOpen) {
      navOpen = false;
      navButton?.focus();
    }
  }

  function onWindowClick(e: MouseEvent): void {
    if (menuOpen && menuBox && !menuBox.contains(e.target as Node)) menuOpen = false;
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

<svelte:window onkeydown={onKey} onclick={onWindowClick} />

<a class="skip" href="#main">Skip to content</a>

{#snippet signOutNotice()}
  {#if session.signOutFailed}
    <div class="notice error banner" role="alert" data-testid="signout-failed">
      <p>Sign-out did not reach the server, so this browser may still be signed in.</p>
      <div class="row">
        <button type="button" disabled={retrying} onclick={retrySignOut}>{retrying ? 'Trying…' : 'Try again'}</button>
        <button type="button" class="secondary" onclick={() => (session.signOutFailed = false)}>Dismiss</button>
      </div>
    </div>
  {/if}
{/snippet}

{#if !session.ready || (needsAuth && !session.user) || route === '/'}
  <main id="main" class="boot" tabindex="-1" bind:this={main}>
    {@render signOutNotice()}
    <p class="boot-status" role="status">
      <Mark />
      <span>{!session.ready || route === '/' ? 'Loading…' : 'Redirecting to sign in…'}</span>
    </p>
  </main>
{:else if focused}
  <div class="split">
    <aside class="split-about" aria-label="About this server">
      <a class="brand" href={href('/')}><Mark /><span>Manthan</span></a>
      <div class="about-copy">
        <p class="about-lead">A private server for language models.</p>
        <p>It runs open-weight models on its owner's computer and answers OpenAI-compatible API requests from the people they invite.</p>
        <p>Sign in to create API keys, invite people, and approve sign-ins from the <span class="mono">manthan</span> command line.</p>
      </div>
      <dl class="about-host">
        <dt>You are on</dt>
        <dd class="mono">{host}</dd>
      </dl>
      {#if session.user}
        <p class="about-back"><a href={href(session.isAdmin ? '/admin' : '/account')}>Back to {session.isAdmin ? 'the dashboard' : 'your account'}</a></p>
      {/if}
    </aside>
    <main id="main" class="split-main" tabindex="-1" bind:this={main}>
      <div class="split-form">
        {@render signOutNotice()}
        {#if route === '/login'}
          <Login />
        {:else if route === '/signup'}
          <Signup />
        {:else if route === '/verify-email'}
          <VerifyEmail />
        {:else if route === '/reset-password'}
          <ResetPassword />
        {:else if route === '/device'}
          <Device />
        {/if}
      </div>
    </main>
  </div>
{:else}
  <div class={['shell', navOpen && 'nav-open']}>
    <nav class="sidebar" id="sidebar" aria-label="Main" bind:this={sidebar}>
      <a class="brand" href={href('/')}><Mark /><span>Manthan</span></a>
      {#if session.isAdmin}
        <ul class="nav-list">
          {#each ADMIN_NAV as [path, label, icon] (path)}
            <li><a href={href(path)} aria-current={current(path)}><Icon name={icon} /><span>{label}</span></a></li>
          {/each}
        </ul>
        <p class="nav-group" id="nav-you">You</p>
        <ul class="nav-list" aria-labelledby="nav-you">
          <li><a href={href('/account')} aria-current={current('/account')}><Icon name="account" /><span>Account</span></a></li>
        </ul>
      {:else}
        <ul class="nav-list">
          <li><a href={href('/account')} aria-current={current('/account')}><Icon name="account" /><span>Account</span></a></li>
        </ul>
      {/if}
    </nav>
    {#if navOpen}<button type="button" class="scrim" tabindex="-1" aria-hidden="true" onclick={() => (navOpen = false)}></button>{/if}
    <div class="shell-body">
      <header class="topbar">
        <button type="button" class="icon-button nav-toggle" aria-expanded={navOpen} aria-controls="sidebar" bind:this={navButton} onclick={toggleNav}>
          <Icon name={navOpen ? 'close' : 'menu'} /><span class="sr-only">{navOpen ? 'Close navigation' : 'Open navigation'}</span>
        </button>
        <a class="brand topbar-brand" href={href('/')}><Mark /><span>Manthan</span></a>
        <span class="topbar-host mono">{host}</span>
        <div class="user-menu" bind:this={menuBox}>
          <button type="button" class="user-button" aria-expanded={menuOpen} aria-controls="user-menu" bind:this={menuButton} onclick={() => (menuOpen = !menuOpen)}>
            <span class="avatar" aria-hidden="true">{initial}</span>
            <span class="user-email">{session.user?.email}</span>
            <Icon name="chevron" />
            <span class="sr-only">Account menu</span>
          </button>
          {#if menuOpen}
            <div class="menu" id="user-menu">
              <p class="menu-who">
                <span>{session.user?.display_name || session.user?.email}</span>
                <span class="muted">{session.isAdmin ? 'Admin' : 'Member'}</span>
              </p>
              <ul>
                <li><a href={href('/account')}><Icon name="account" />Your account</a></li>
                <li><a href={href('/device')}><Icon name="device" />Approve a device</a></li>
                <li><button type="button" onclick={logout}><Icon name="signout" />Sign out</button></li>
              </ul>
            </div>
          {/if}
        </div>
      </header>
      <main id="main" tabindex="-1" bind:this={main}>
        {@render signOutNotice()}
        {#if isAdminRoute && !session.isAdmin}
          <h1>Admins only</h1>
          <p>Your account cannot open the admin pages. <a href={href('/account')}>Go to your account</a></p>
        {:else if route === '/account'}
          <Account />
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
        {:else if route === '/admin/catalog'}
          <Catalog />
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
  </div>
{/if}
