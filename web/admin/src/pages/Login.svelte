<!-- /login: email + password (cookie mode), then the safe `next` target. Also "forgot password". -->
<script lang="ts">
  import { api } from '../lib/api/client';
  import { ep } from '../lib/api/endpoints';
  import { errorText } from '../lib/format';
  import { href, loc, navigateNext } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import Notice from '../components/Notice.svelte';

  let email = $state('');
  let password = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let forgot = $state(false);
  let forgotSent = $state(false);

  $effect(() => {
    if (session.user) navigateNext(loc.query.get('next'));
  });

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await api.login(email.trim(), password);
      password = '';
    } catch (err) {
      error = errorText(err);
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

<section class="narrow">
  {#if !forgot}
    <h1>Sign in</h1>
    <form onsubmit={submit}>
      <label for="login-email">Email</label>
      <input id="login-email" type="email" autocomplete="username" required bind:value={email} />
      <label for="login-password">Password</label>
      <input id="login-password" type="password" autocomplete="current-password" required bind:value={password} />
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
    </form>
    <p>
      <button type="button" class="linklike" onclick={() => ((forgot = true), (error = null))}>Forgot your password?</button>
    </p>
    <p>No account? <a href={href('/signup')}>Sign up or join the waitlist</a></p>
  {:else}
    <h1>Reset your password</h1>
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
    <p><button type="button" class="linklike" onclick={() => ((forgot = false), (forgotSent = false))}>Back to sign in</button></p>
  {/if}
</section>
