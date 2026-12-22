<!-- /signup#invite=mki_…: sign up with an invite, open sign-up, or the waitlist (api.md § Auth).
     The invite code is read from the fragment (never sent to the server in the URL) and then
     removed from the address bar. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../lib/api/endpoints';
  import type { AuthConfig } from '../lib/api/types';
  import { api } from '../lib/api/client';
  import { errorText } from '../lib/format';
  import { fragmentParams } from '../lib/nav';
  import { clearFragment, href, navigate } from '../lib/router.svelte';
  import Notice from '../components/Notice.svelte';

  let config = $state<AuthConfig | null>(null);
  let invite = $state('');
  let email = $state('');
  let displayName = $state('');
  let password = $state('');
  let message = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let done = $state<string | null>(null);

  onMount(() => {
    invite = fragmentParams(window.location.hash).get('invite') ?? '';
    clearFragment();
    ep.authConfig().then(
      (c) => (config = c),
      (e) => (error = errorText(e)),
    );
  });

  const canSignup = $derived(!!config && config.signup_mode !== 'closed' && (invite !== '' || config.signup_mode === 'open' || config.signup_mode === 'approval'));
  const waitlistOnly = $derived(
    !!config && invite === '' && config.signup_mode !== 'open' && config.signup_mode !== 'approval' && config.waitlist_enabled,
  );

  async function signup(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      const res = await ep.signup({
        email: email.trim(),
        password,
        display_name: displayName.trim() || undefined,
        invite_code: invite || undefined,
      });
      password = '';
      if ('access_token' in res) {
        api.acceptTokens(res);
        navigate(res.user.email_verified ? '/account' : '/account?welcome=verify');
      } else {
        done = 'Thanks. You are on the waitlist; we will email you when an admin approves it.';
      }
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }

  async function join(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await ep.joinWaitlist({ email: email.trim(), display_name: displayName.trim() || undefined, message: message.trim() || undefined });
      done = 'Thanks. You are on the waitlist; we will email you when an admin approves it.';
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<section class="narrow">
  <h1>{waitlistOnly ? 'Join the waitlist' : 'Create an account'}</h1>
  {#if done}
    <Notice kind="success" text={done} />
  {:else if !config}
    <Notice kind="error" text={error} />
    {#if !error}<p class="muted">Loading…</p>{/if}
  {:else if canSignup}
    {#if invite}<p class="muted">You are signing up with an invite.</p>{/if}
    {#if config.signup_mode === 'approval' && !invite}
      <p class="muted">New accounts need an admin's approval: you will join the waitlist.</p>
    {/if}
    <form onsubmit={signup}>
      <label for="su-email">Email</label>
      <input id="su-email" type="email" autocomplete="email" required bind:value={email} />
      <label for="su-name">Display name <span class="muted">(optional)</span></label>
      <input id="su-name" type="text" autocomplete="name" maxlength="100" bind:value={displayName} />
      <label for="su-password">Password</label>
      <input
        id="su-password"
        type="password"
        autocomplete="new-password"
        required
        minlength={config.password_min_length}
        maxlength={config.password_max_length}
        aria-describedby="su-password-hint"
        bind:value={password}
      />
      <p id="su-password-hint" class="muted">{config.password_min_length}–{config.password_max_length} characters.</p>
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy}>Create account</button>
    </form>
  {:else if waitlistOnly}
    <p>Sign-up is by invitation. Leave your address and an admin may invite you.</p>
    <form onsubmit={join}>
      <label for="wl-email">Email</label>
      <input id="wl-email" type="email" autocomplete="email" required bind:value={email} />
      <label for="wl-name">Name <span class="muted">(optional)</span></label>
      <input id="wl-name" type="text" autocomplete="name" maxlength="100" bind:value={displayName} />
      <label for="wl-message">Message <span class="muted">(optional)</span></label>
      <textarea id="wl-message" maxlength="1000" rows="3" bind:value={message}></textarea>
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy}>Join the waitlist</button>
    </form>
  {:else}
    <p>Sign-up is closed. You need an invite link to create an account.</p>
  {/if}
  <p>Already have an account? <a href={href('/login')}>Sign in</a></p>
</section>
