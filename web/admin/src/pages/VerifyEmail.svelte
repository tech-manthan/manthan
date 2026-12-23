<!-- /verify-email#token=…: confirms the address. The token comes from the fragment and is
     only POSTed after the user presses the button (link scanners do not consume it). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../lib/api/endpoints';
  import { session } from '../lib/session.svelte';
  import { errorText } from '../lib/format';
  import { fragmentParams } from '../lib/nav';
  import { clearFragment, href } from '../lib/router.svelte';
  import Notice from '../components/Notice.svelte';

  let token = $state('');
  let busy = $state(false);
  let ok = $state(false);
  let error = $state<string | null>(null);

  onMount(() => {
    token = fragmentParams(window.location.hash).get('token') ?? '';
    clearFragment();
  });

  async function verify(): Promise<void> {
    busy = true;
    error = null;
    try {
      await ep.verifyEmail(token);
      ok = true;
      token = '';
      // A signed-in user's record still says "not verified": fetch it again.
      if (session.user) {
        try {
          session.user = await ep.me();
        } catch {
          // The page still says it worked; the account page reloads the user anyway.
        }
      }
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<section>
  <h1>Verify your email</h1>
  {#if ok}
    <Notice kind="success" text="Your email address is verified." />
    <p><a href={href('/account')}>Go to your account</a></p>
  {:else if token}
    <p class="lede">Press the button to confirm this email address.</p>
    <Notice kind="error" text={error} />
    <button type="button" class="wide" disabled={busy} onclick={verify}>Verify my email</button>
  {:else}
    <Notice kind="error" text="This link has no verification token. Open the link from the email again." />
  {/if}
</section>
