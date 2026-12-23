<!-- /login: email + password (cookie mode), then the safe `next` target. Also "forgot password". -->
<script lang="ts">
  import { api } from '../lib/api/client';
  import { ep } from '../lib/api/endpoints';
  import { errorText } from '../lib/format';
  import { href, loc, navigateNext } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import Notice from '../components/Notice.svelte';
  import Captcha from '../components/Captcha.svelte';
  import { ApiError } from '../lib/api/client';
  import type { AuthConfig } from '../lib/api/types';
  import { captchaInfo } from '../lib/captcha';
  import { CAPTCHA_FAILED, CAPTCHA_UNAVAILABLE } from '../lib/strings';

  let email = $state('');
  let password = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let forgot = $state(false);
  let forgotSent = $state(false);

  // A login asks for a CAPTCHA only after the server answers 400 captcha_failed (many failed
  // logins for the account, R4-4). Tokens are single-use, so each attempt gets a new widget.
  let config = $state<AuthConfig | null>(null);
  let captchaWanted = $state(false);
  let captchaToken = $state<string | null>(null);
  let attempt = $state(0);
  const info = $derived(captchaInfo(config));

  $effect(() => {
    if (session.user) navigateNext(loc.query.get('next'));
  });

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await api.login(email.trim(), password, captchaWanted ? (captchaToken ?? undefined) : undefined);
      password = '';
    } catch (err) {
      if (err instanceof ApiError && err.code === 'captcha_failed') {
        config ??= await ep.authConfig().catch(() => null);
        error = captchaInfo(config) ? CAPTCHA_FAILED : CAPTCHA_UNAVAILABLE;
        captchaWanted = true;
        captchaToken = null;
        attempt += 1;
      } else error = errorText(err);
    } finally {
      busy = false;
    }
  }

  async function sendReset(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await ep.forgotPassword(email.trim());
      forgotSent = true;
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<section>
  {#if !forgot}
    <h1>Sign in</h1>
    <p class="lede">Use the email and password for your account on this server.</p>
    <form onsubmit={submit}>
      <label for="login-email">Email</label>
      <input id="login-email" type="email" autocomplete="username" required bind:value={email} />
      <label for="login-password">Password</label>
      <input id="login-password" type="password" autocomplete="current-password" required bind:value={password} />
      {#if captchaWanted && info}
        {#key attempt}<Captcha {info} ontoken={(t) => (captchaToken = t)} />{/key}
      {/if}
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy || (captchaWanted && !!info && !captchaToken)}>{busy ? 'Signing in…' : 'Sign in'}</button>
    </form>
    <p>
      <button type="button" class="linklike" onclick={() => ((forgot = true), (error = null))}>Forgot your password?</button>
    </p>
    <p class="after">No account? <a href={href('/signup')}>Sign up or join the waitlist</a></p>
  {:else}
    <h1>Reset your password</h1>
    <p class="lede">We will email a link to set a new password, if an account uses this address.</p>
    {#if forgotSent}
      <Notice kind="success" text="If an account exists for that address, we sent it a link to reset the password." />
    {:else}
      <form onsubmit={sendReset}>
        <label for="forgot-email">Email</label>
        <input id="forgot-email" type="email" autocomplete="email" required bind:value={email} />
        <Notice kind="error" text={error} />
        <button type="submit" disabled={busy}>Send reset link</button>
      </form>
    {/if}
    <p class="after"><button type="button" class="linklike" onclick={() => ((forgot = false), (forgotSent = false))}>Back to sign in</button></p>
  {/if}
</section>
