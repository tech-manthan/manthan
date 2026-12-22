<!-- /admin: live numbers from GET /admin/stats, refreshed every 10 s while the tab is visible. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { AdminStats } from '../../lib/api/types';
  import { duration, errorText, num } from '../../lib/format';
  import Notice from '../../components/Notice.svelte';

  let stats = $state<AdminStats | null>(null);
  let error = $state<string | null>(null);

  async function load(): Promise<void> {
    if (document.visibilityState === 'hidden') return;
    try {
      stats = await ep.stats();
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(() => {
    void load();
    const t = setInterval(load, 10_000);
    return () => clearInterval(t);
  });
</script>

<h1>Dashboard</h1>
<Notice kind="error" text={error} />
{#if stats}
  <ul class="tiles" aria-label="Server numbers">
    <li><span class="tile-label">Models up</span><span class="tile-value">{stats.models.ready} / {stats.models.total}</span>
      {#if stats.models.loading}<span class="muted">{stats.models.loading} loading</span>{/if}</li>
    <li><span class="tile-label">Active streams</span><span class="tile-value">{num(stats.active_streams)}</span></li>
    <li><span class="tile-label">Queued requests</span><span class="tile-value">{num(stats.queued)}</span></li>
    <li><span class="tile-label">Tokens today</span><span class="tile-value">{num(stats.tokens_today)}</span></li>
    <li><span class="tile-label">Requests today</span><span class="tile-value">{num(stats.requests_today)}</span></li>
    <li><span class="tile-label">Users</span><span class="tile-value">{num(stats.users.total)}</span>
      <span class="muted">{num(stats.users.active_today)} active today</span></li>
  </ul>
  <h2>Checks</h2>
  <dl class="facts">
    {#each Object.entries(stats.checks) as [name, state] (name)}
      <dt>{name}</dt><dd class={state === 'ok' ? 'ok' : 'bad'}>{state}</dd>
    {/each}
    <dt>Version</dt><dd>{stats.version}</dd>
    <dt>Uptime</dt><dd>{duration(stats.uptime_s)}</dd>
  </dl>
{:else if !error}
  <p class="muted">Loading…</p>
{/if}
