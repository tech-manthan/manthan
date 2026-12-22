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
  import Captcha from '../components/Captcha.svelte';
  import { ApiError } from '../lib/api/client';
  import { captchaInfo, signupNeedsCaptcha } from '../lib/captcha';
  import { CAPTCHA_FAILED, CAPTCHA_UNAVAILABLE } from '../lib/strings';

  let config = $state<AuthConfig | null>(null);
  let invite = $state('');
  let email = $state('');
  let displayName = $state('');
  let password = $state('');
  let message = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let done = $state<string | null>(null);

  // Sign-up and the waitlist need a token while flag auth.signup.captcha is on.
  let captchaToken = $state<string | null>(null);
  let attempt = $state(0);
  const needCaptcha = $derived(signupNeedsCaptcha(config));
  const info = $derived(captchaInfo(config));
  const blocked = $derived(needCaptcha && (!info || !captchaToken));

  function failed(err: unknown): void {
    if (err instanceof ApiError && err.code === 'captcha_failed') {
      error = info ? CAPTCHA_FAILED : CAPTCHA_UNAVAILABLE;
      captchaToken = null;
      attempt += 1;
    } else error = errorText(err);
  }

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
        captcha_token: needCaptcha ? (captchaToken ?? undefined) : undefined,
      });
      password = '';
      if ('access_token' in res) {
        api.acceptTokens(res);
        navigate(res.user.email_verified ? '/account' : '/account?welcome=verify');
      } else {
        done = 'Thanks. You are on the waitlist; we will email you when an admin approves it.';
      }
    } catch (err) {
      failed(err);
    } finally {
      busy = false;
    }
  }

  async function join(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await ep.joinWaitlist({
        email: email.trim(),
        display_name: displayName.trim() || undefined,
        message: message.trim() || undefined,
        captcha_token: needCaptcha ? (captchaToken ?? undefined) : undefined,
      });
      done = 'Thanks. You are on the waitlist; we will email you when an admin approves it.';
    } catch (err) {
      failed(err);
    } finally {
      busy = false;
    }
  }
</script>

<section>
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
      <p id="su-password-hint" class="hint">{config.password_min_length}–{config.password_max_length} characters.</p>
      {#if needCaptcha}
        {#if info}{#key attempt}<Captcha {info} ontoken={(t) => (captchaToken = t)} />{/key}{:else}<Notice kind="error" text={CAPTCHA_UNAVAILABLE} />{/if}
      {/if}
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy || blocked}>Create account</button>
    </form>
  {:else if waitlistOnly}
    <p class="lede">Sign-up is by invitation. Leave your address and an admin may invite you.</p>
    <form onsubmit={join}>
      <label for="wl-email">Email</label>
      <input id="wl-email" type="email" autocomplete="email" required bind:value={email} />
      <label for="wl-name">Name <span class="muted">(optional)</span></label>
      <input id="wl-name" type="text" autocomplete="name" maxlength="100" bind:value={displayName} />
      <label for="wl-message">Message <span class="muted">(optional)</span></label>
      <textarea id="wl-message" maxlength="1000" rows="3" bind:value={message}></textarea>
      {#if needCaptcha}
        {#if info}{#key attempt}<Captcha {info} ontoken={(t) => (captchaToken = t)} />{/key}{:else}<Notice kind="error" text={CAPTCHA_UNAVAILABLE} />{/if}
      {/if}
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy || blocked}>Join the waitlist</button>
    </form>
  {:else}
    <p class="lede">Sign-up is closed. You need an invite link to create an account.</p>
  {/if}
  <p class="after">Already have an account? <a href={href('/login')}>Sign in</a></p>
</section>
