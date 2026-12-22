<!-- /admin/audit: filterable audit log. `details` is shown as JSON text only. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { AuditEntry } from '../../lib/api/types';
  import { dateToUnix, errorText, when } from '../../lib/format';
  import Notice from '../../components/Notice.svelte';
  import JsonText from '../../components/JsonText.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  let entries = $state<AuditEntry[]>([]);
  let more = $state(false);
  let cursor: string | null = null;
  let busy = $state(false);
  let error = $state<string | null>(null);
  let actor = $state('');
  let action = $state('');
  let targetKind = $state('');
  let targetId = $state('');
  let from = $state('');
  let to = $state('');

  // The filter last submitted; "Load more" pages through it, not through unsent edits.
  let applied: Parameters<typeof ep.audit>[0] = {};

  async function load(reset = true): Promise<void> {
    busy = true;
    error = null;
    if (reset) {
      applied = {
        actor: actor.trim() || undefined,
        action: action.trim() || undefined,
        target_kind: targetKind.trim() || undefined,
        target_id: targetId.trim() || undefined,
        from: dateToUnix(from),
        to: dateToUnix(to, true),
      };
    }
    try {
      const page = await ep.audit({ ...applied, after: reset ? null : cursor });
      entries = reset ? page.data : [...entries, ...page.data];
      more = !!page.has_more;
      cursor = page.last_id ?? null;
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  function search(e: SubmitEvent): void {
    e.preventDefault();
    void load();
  }

  onMount(() => void load());
</script>

<div class="page-head"><div><h1>Audit log</h1><p>Who did what and when, newest first.</p></div></div>
<form class="filters" onsubmit={search} aria-label="Filter the audit log">
  <div><label for="a-actor">Actor</label><input id="a-actor" type="text" placeholder="usr_…" bind:value={actor} /></div>
  <div><label for="a-action">Action starts with</label><input id="a-action" type="text" placeholder="auth.login" bind:value={action} /></div>
  <div><label for="a-tk">Target kind</label><input id="a-tk" type="text" bind:value={targetKind} /></div>
  <div><label for="a-tid">Target id</label><input id="a-tid" type="text" bind:value={targetId} /></div>
  <div><label for="a-from">From</label><input id="a-from" type="date" bind:value={from} /></div>
  <div><label for="a-to">To</label><input id="a-to" type="date" bind:value={to} /></div>
  <button type="submit">Filter</button>
</form>
<Notice kind="error" text={error} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Audit entries, newest first</caption>
    <thead><tr><th scope="col">When</th><th scope="col">Action</th><th scope="col">Outcome</th><th scope="col">Actor</th><th scope="col">Target</th><th scope="col">IP</th><th scope="col">User agent</th><th scope="col">Details</th></tr></thead>
    <tbody>
      {#each entries as a (a.id)}
        <tr>
          <td>{when(a.occurred_at)}</td>
          <td class="mono">{a.action}</td>
          <td><span class="badge {a.outcome === 'success' ? 'ok' : a.outcome === 'failure' || a.outcome === 'denied' ? 'bad' : ''}">{a.outcome}</span></td>
          <td class="mono">{a.actor_user_id ?? a.actor_api_key_id ?? a.actor_kind}</td>
          <td class="mono">{a.target_kind}{a.target_id ? `: ${a.target_id}` : ''}</td>
          <td class="mono">{a.ip}</td>
          <td class="wrap">{a.user_agent}</td>
          <td class="wrap"><JsonText value={a.details} /></td>
        </tr>
      {:else}
        <tr><td colspan="8" class="empty">{busy ? 'Loading…' : 'No entries match.'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
<LoadMore {more} {busy} onmore={() => load(false)} />
