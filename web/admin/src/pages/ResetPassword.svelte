<!-- /reset-password#token=…: sets a new password. All sessions and API keys are revoked. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../lib/api/endpoints';
  import { errorText } from '../lib/format';
  import { fragmentParams } from '../lib/nav';
  import { clearFragment, href } from '../lib/router.svelte';
  import Notice from '../components/Notice.svelte';

  let token = $state('');
  let password = $state('');
  let confirm = $state('');
  let busy = $state(false);
  let ok = $state(false);
  let error = $state<string | null>(null);

  onMount(() => {
    token = fragmentParams(window.location.hash).get('token') ?? '';
    clearFragment();
  });

  async function submit(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    error = null;
    if (password !== confirm) {
      error = 'The two passwords do not match.';
      return;
    }
    busy = true;
    try {
      await ep.resetPassword(token, password);
      ok = true;
      token = password = confirm = '';
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<section class="narrow">
  <h1>Choose a new password</h1>
  {#if ok}
    <Notice kind="success" text="Your password is changed. You were signed out everywhere and your API keys were revoked." />
    <p><a href={href('/login')}>Sign in</a></p>
  {:else if token}
    <form onsubmit={submit}>
      <label for="rp-new">New password</label>
      <input id="rp-new" type="password" autocomplete="new-password" required bind:value={password} />
      <label for="rp-confirm">Repeat the new password</label>
      <input id="rp-confirm" type="password" autocomplete="new-password" required bind:value={confirm} />
      <p class="muted">This signs you out on every device and revokes all your API keys.</p>
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy}>Set password</button>
    </form>
  {:else}
    <Notice kind="error" text="This link has no reset token. Open the link from the email again, or ask for a new one." />
  {/if}
</section>
