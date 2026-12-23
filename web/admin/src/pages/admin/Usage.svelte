<!-- /admin/usage: totals by day, user, model or API key over a date range (at most 366 days),
     optionally for one user or model, plus the individual requests behind them. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep, type UsageQuery } from '../../lib/api/endpoints';
  import type { AdminModel, UsageBucket, UsageEvent, UsageGroupBy } from '../../lib/api/types';
  import { errorText, num, when } from '../../lib/format';
  import { lastDays, rangeOf } from '../../lib/range';
  import Notice from '../../components/Notice.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  const initial = lastDays(7);
  let from = $state(initial.from);
  let to = $state(initial.to);
  let groupBy = $state<UsageGroupBy>('day');
  let user = $state('');
  let model = $state('');
  let status = $state('');
  let models = $state<AdminModel[]>([]);

  let buckets = $state<UsageBucket[]>([]);
  let shownGroup = $state<UsageGroupBy>('day');
  let events = $state<UsageEvent[]>([]);
  let eventsMore = $state(false);
  let eventsCursor: string | null = null;
  let applied: UsageQuery & { status?: string } = {};
  let busy = $state(false);
  let error = $state<string | null>(null);

  const totals = $derived(
    buckets.reduce(
      (t, b) => ({
        requests: t.requests + b.requests,
        prompt: t.prompt + b.prompt_tokens,
        completion: t.completion + b.completion_tokens,
        errors: t.errors + b.errors,
        cancelled: t.cancelled + b.cancelled,
        rejected: t.rejected + b.rejected,
      }),
      { requests: 0, prompt: 0, completion: 0, errors: 0, cancelled: 0, rejected: 0 },
    ),
  );

  async function load(): Promise<void> {
    error = null;
    const r = rangeOf(from, to);
    if (typeof r === 'string') {
      error = r;
      return;
    }
    const u = user.trim();
    if (u && !/^usr_[A-Za-z0-9]+$/.test(u)) {
      error = 'User must be a user id (usr_…). Find it on the Users page.';
      return;
    }
    applied = { ...r, user: u || undefined, model: model || undefined, status: status || undefined };
    busy = true;
    try {
      const { status: st, ...q } = applied;
      const [b, e] = await Promise.all([ep.usage({ ...q, group_by: groupBy }), ep.usageEvents({ ...q, status: st })]);
      buckets = b.data;
      shownGroup = groupBy;
      events = e.data;
      eventsMore = !!e.has_more;
      eventsCursor = e.last_id ?? null;
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }

  async function moreEvents(): Promise<void> {
    busy = true;
    try {
      const page = await ep.usageEvents({ ...applied, after: eventsCursor });
      events = [...events, ...page.data];
      eventsMore = !!page.has_more;
      eventsCursor = page.last_id ?? null;
    } catch (err) {
      error = errorText(err);
    } finally {
      busy = false;
    }
  }

  function submit(e: SubmitEvent): void {
    e.preventDefault();
    void load();
  }

  const groupLabel: Record<UsageGroupBy, string> = { day: 'Day', user: 'User', model: 'Model', api_key: 'API key' };

  onMount(() => {
    void load();
    ep.models().then((m) => (models = m.data), () => {});
  });
</script>

<div class="page-head"><div><h1>Usage</h1><p>Requests and tokens over a date range, by day, user, model or API key.</p></div></div>
<form class="filters" onsubmit={submit} aria-label="Usage range and filters">
  <div><label for="us-from">From</label><input id="us-from" type="date" required bind:value={from} /></div>
  <div><label for="us-to">To</label><input id="us-to" type="date" required bind:value={to} /></div>
  <div><label for="us-group">Group by</label>
    <select id="us-group" bind:value={groupBy}><option value="day">day</option><option value="user">user</option><option value="model">model</option><option value="api_key">API key</option></select></div>
  <div><label for="us-user">User id</label><input id="us-user" type="text" class="mono" placeholder="usr_…" bind:value={user} /></div>
  <div><label for="us-model">Model</label>
    <select id="us-model" bind:value={model}><option value="">all</option>{#each models as m (m.id)}<option value={m.name}>{m.name}</option>{/each}</select></div>
  <div><label for="us-status">Request status</label>
    <select id="us-status" bind:value={status}><option value="">all</option><option value="ok">ok</option><option value="error">error</option><option value="cancelled">cancelled</option><option value="rejected">rejected</option></select></div>
  <button type="submit" disabled={busy}>Show</button>
</form>
<Notice kind="error" text={error} />

<section aria-labelledby="h-usage-totals">
  <h2 id="h-usage-totals">Totals by {groupLabel[shownGroup].toLowerCase()}</h2>
  <div class="table-wrap">
    <table>
      <caption class="sr-only">Usage totals</caption>
      <thead><tr><th scope="col">{groupLabel[shownGroup]}</th><th scope="col" class="num">Requests</th><th scope="col" class="num">Prompt tokens</th><th scope="col" class="num">Completion tokens</th><th scope="col" class="num">Errors</th><th scope="col" class="num">Cancelled</th><th scope="col" class="num">Rejected</th></tr></thead>
      <tbody>
        {#each buckets as b (b.bucket)}
          <tr><td class="mono">{b.bucket}</td><td class="num">{num(b.requests)}</td><td class="num">{num(b.prompt_tokens)}</td><td class="num">{num(b.completion_tokens)}</td><td class="num">{num(b.errors)}</td><td class="num">{num(b.cancelled)}</td><td class="num">{num(b.rejected)}</td></tr>
        {:else}
          <tr><td colspan="7" class="empty">{busy ? 'Loading…' : 'No usage in this range.'}</td></tr>
        {/each}
      </tbody>
      {#if buckets.length > 1}
        <tfoot><tr><th scope="row">Total</th><td class="num">{num(totals.requests)}</td><td class="num">{num(totals.prompt)}</td><td class="num">{num(totals.completion)}</td><td class="num">{num(totals.errors)}</td><td class="num">{num(totals.cancelled)}</td><td class="num">{num(totals.rejected)}</td></tr></tfoot>
      {/if}
    </table>
  </div>
</section>

<section aria-labelledby="h-usage-events">
  <h2 id="h-usage-events">Requests</h2>
  <div class="table-wrap">
    <table>
      <caption class="sr-only">Individual requests, newest first</caption>
      <thead><tr><th scope="col">When</th><th scope="col">User</th><th scope="col">Model</th><th scope="col">Endpoint</th><th scope="col">Status</th><th scope="col" class="num">Tokens in / out</th><th scope="col" class="num">Queue</th><th scope="col" class="num">First token</th><th scope="col" class="num">Duration</th></tr></thead>
      <tbody>
        {#each events as e (e.id)}
          <tr>
            <td>{when(e.created_at)}</td>
            <td class="mono">{e.user_id ?? '—'}</td>
            <td class="mono">{e.model}{e.requested_model && e.requested_model !== e.model ? ` (${e.requested_model})` : ''}</td>
            <td class="mono">{e.endpoint}{e.stream ? ' (stream)' : ''}</td>
            <td>{e.status}{e.error_code ? `: ${e.error_code}` : ''}</td>
            <td class="num">{num(e.prompt_tokens)} / {num(e.completion_tokens)}</td>
            <td class="num">{num(e.queue_ms)} ms</td>
            <td class="num">{e.ttft_ms === null ? '—' : `${num(e.ttft_ms)} ms`}</td>
            <td class="num">{num(e.duration_ms)} ms</td>
          </tr>
        {:else}
          <tr><td colspan="9" class="empty">{busy ? 'Loading…' : 'No requests.'}</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  <LoadMore more={eventsMore} {busy} onmore={moreEvents} />
</section>
