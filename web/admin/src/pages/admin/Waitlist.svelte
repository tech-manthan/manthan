<!-- /admin/waitlist: approve (mails an email-locked single-use invite) or deny. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { Plan, WaitlistEntry } from '../../lib/api/types';
  import { errorText, when } from '../../lib/format';
  import Notice from '../../components/Notice.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  let entries = $state<WaitlistEntry[]>([]);
  let plans = $state<Plan[]>([]);
  let more = $state(false);
  let cursor: string | null = null;
  let busy = $state(false);
  let error = $state<string | null>(null);
  let info = $state<string | null>(null);
  let filter = $state('pending');
  let planFor = $state<Record<string, string>>({});

  async function load(reset = true): Promise<void> {
    busy = true;
    error = null;
    try {
      const page = await ep.waitlist({ status: filter || undefined, after: reset ? null : cursor });
      entries = reset ? page.data : [...entries, ...page.data];
      more = !!page.has_more;
      cursor = page.last_id ?? null;
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function approve(w: WaitlistEntry): Promise<void> {
    error = info = null;
    try {
      await ep.approveWaitlist(w.id, { plan: planFor[w.id] || undefined, role: 'member' });
      info = `${w.email}: approved; an invite was mailed.`;
      await load();
    } catch (e) {
      error = errorText(e);
    }
  }

  async function deny(w: WaitlistEntry): Promise<void> {
    const note = window.prompt(`Deny ${w.email}? Optional note (not sent to them):`, '');
    if (note === null) return;
    error = info = null;
    try {
      await ep.denyWaitlist(w.id, note);
      info = `${w.email}: denied.`;
      await load();
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(() => {
    void load();
    ep.plans().then((p) => (plans = p.data), () => {});
  });
</script>

<div class="page-head"><div><h1>Waitlist</h1><p>People who asked to join. Approving one sends them an invite.</p></div></div>
<div class="filters">
  <div><label for="wl-filter">Status</label>
    <select id="wl-filter" bind:value={filter} onchange={() => load()}>
      <option value="pending">pending</option><option value="approved">approved</option><option value="denied">denied</option>
    </select></div>
</div>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Waitlist entries</caption>
    <thead><tr><th scope="col">Email</th><th scope="col">Name</th><th scope="col">Message</th><th scope="col">Joined</th><th scope="col">Status</th><th scope="col">Decided</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
    <tbody>
      {#each entries as w (w.id)}
        <tr>
          <td>{w.email}</td>
          <td>{w.display_name}</td>
          <td class="wrap">{w.message}</td>
          <td>{when(w.created_at)}</td>
          <td><span class="badge {w.status === 'approved' ? 'ok' : w.status === 'pending' ? 'accent' : ''}">{w.status}</span></td>
          <td>{when(w.decided_at)} {w.decision_note ?? ''}</td>
          <td class="actions">
            {#if w.status === 'pending'}
              <label class="sr-only" for={`wl-plan-${w.id}`}>Plan for {w.email}</label>
              <select id={`wl-plan-${w.id}`} bind:value={planFor[w.id]}>
                <option value="">default plan</option>{#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}
              </select>
              <button type="button" class="small" onclick={() => approve(w)}>Approve</button>
              <button type="button" class="small danger" onclick={() => deny(w)}>Deny</button>
            {/if}
          </td>
        </tr>
      {:else}
        <tr><td colspan="7" class="empty">{busy ? 'Loading…' : 'Nobody is waiting.'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
<LoadMore {more} {busy} onmore={() => load(false)} />
