<!-- /device?user_code=…: approve or deny a device-flow login (RFC 8628, api.md § device).
     The code is pre-filled for members only; an admin must type the code shown on their
     device (R4-2). The phishing warning is always shown (GAP-07). -->
<script lang="ts">
  import { ep } from '../lib/api/endpoints';
  import type { DeviceLookup } from '../lib/api/types';
  import { errorText, when } from '../lib/format';
  import { loc } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import Notice from '../components/Notice.svelte';
  import { DEVICE_WARNING } from '../lib/strings';

  const prefilled = loc.query.get('user_code') ?? '';
  const isAdmin = session.user?.role === 'admin';
  let code = $state(isAdmin ? '' : prefilled);
  let lookup = $state<DeviceLookup | null>(null);
  let busy = $state(false);
  let error = $state<string | null>(null);
  let result = $state<string | null>(null);

  async function check(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      lookup = await ep.deviceLookup(code.trim());
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }

  async function decide(decision: 'approve' | 'deny'): Promise<void> {
    if (!lookup) return;
    busy = true;
    error = null;
    try {
      await ep.deviceDecide(lookup.user_code, decision);
      result = decision === 'approve' ? 'Approved. You can return to your device.' : 'Denied. The device was not signed in.';
      lookup = null;
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }
</script>

<section>
  <h1>Sign in a device</h1>
  <p class="lede">Approve a sign-in that you started on another device, such as the <span class="mono">manthan</span> command line.</p>
  <p class="warning" data-testid="device-warning"><strong>Warning:</strong> {DEVICE_WARNING}</p>
  {#if result}
    <Notice kind="success" text={result} />
  {:else if !lookup}
    {#if isAdmin && prefilled}
      <p class="muted" data-testid="admin-no-prefill">You are an admin, so the code from the link is not used. Type the code shown on your device.</p>
    {/if}
    <form onsubmit={check}>
      <label for="device-code">Code shown on your device</label>
      <input
        id="device-code"
        name="user_code"
        type="text"
        autocomplete="off"
        autocapitalize="characters"
        spellcheck="false"
        placeholder="ABCD-EFGH"
        required
        class="mono"
        bind:value={code}
      />
      <Notice kind="error" text={error} />
      <button type="submit" disabled={busy}>Look up the code</button>
    </form>
  {:else}
    <h2>Is this your device?</h2>
    <dl class="facts device-facts">
      <dt>Code</dt><dd class="mono">{lookup.user_code}</dd>
      <dt>Application</dt><dd>{lookup.client_id}</dd>
      <dt>Requested from IP</dt><dd class="mono">{lookup.ip}</dd>
      <dt>Requested at</dt><dd>{when(lookup.created_at)}</dd>
      <dt>Expires</dt><dd>{when(lookup.expires_at)}</dd>
    </dl>
    <Notice kind="error" text={error} />
    <div class="actions">
      <button type="button" disabled={busy} onclick={() => decide('approve')}>Approve</button>
      <button type="button" class="danger" disabled={busy} onclick={() => decide('deny')}>Deny</button>
      <button type="button" class="secondary" disabled={busy} onclick={() => (lookup = null)}>Back</button>
    </div>
  {/if}
</section>
