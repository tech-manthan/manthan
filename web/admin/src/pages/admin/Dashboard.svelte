<!-- /admin: the live model panel (GET /admin/models every 5 s, tokens today per model from
     GET /admin/usage every 30 s) above the server totals (GET /admin/stats every 10 s).
     Polling pauses while the tab is hidden. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { AdminModel, AdminStats } from '../../lib/api/types';
  import { duration, errorText, num } from '../../lib/format';
  import { panelOrder, record, startOfToday, stateLabel, tracePaths } from '../../lib/live';
  import { href } from '../../lib/router.svelte';
  import Notice from '../../components/Notice.svelte';

  let stats = $state<AdminStats | null>(null);
  let error = $state<string | null>(null);

  let models = $state<AdminModel[] | null>(null);
  let modelsErr = $state<string | null>(null);
  let history = $state(new Map<string, number[]>());
  let checkedAt = $state<Date | null>(null);
  let tokens = $state<Record<string, number>>({});

  const visible = (): boolean => document.visibilityState !== 'hidden';

  async function loadStats(): Promise<void> {
    if (!visible()) return;
    try {
      stats = await ep.stats();
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function loadModels(): Promise<void> {
    if (!visible()) return;
    try {
      const data = (await ep.models()).data;
      history = record(history, data);
      models = data;
      modelsErr = null;
      checkedAt = new Date();
    } catch (e) {
      modelsErr = errorText(e);
    }
  }

  async function loadTokens(): Promise<void> {
    if (!visible()) return;
    try {
      const rows = (await ep.usage({ from: startOfToday(), to: Math.floor(Date.now() / 1000), group_by: 'model' })).data;
      tokens = Object.fromEntries(rows.map((r) => [r.bucket, r.prompt_tokens + r.completion_tokens]));
    } catch {
      // The panel still works without per-model totals; the column shows a dash.
    }
  }

  onMount(() => {
    void loadModels();
    void loadStats();
    void loadTokens();
    const timers = [setInterval(loadModels, 5_000), setInterval(loadStats, 10_000), setInterval(loadTokens, 30_000)];
    return () => timers.forEach(clearInterval);
  });

  const ordered = $derived(models ? panelOrder(models) : []);
  const lanes = $derived(
    ordered.map((m) => ({ m, trace: tracePaths(history.get(m.id) ?? []), loaded: m.runtime.state === 'ready' || m.runtime.slots_total > 0 })),
  );
  const busy = $derived(ordered.reduce((n, m) => n + m.runtime.slots_busy, 0));
  const slots = $derived(ordered.reduce((n, m) => n + m.runtime.slots_total, 0));
  const waiting = $derived(ordered.reduce((n, m) => n + m.runtime.queue_depth, 0));
  const pulse = $derived(modelsErr ? 'stale' : busy > 0 || waiting > 0 ? 'working' : 'idle');
  const clock = $derived(checkedAt ? checkedAt.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' }) : '');

  function slotCells(total: number, used: number): boolean[] {
    return Array.from({ length: total }, (_, i) => i < used);
  }
</script>

<div class="page-head">
  <div>
    <h1>Dashboard</h1>
    {#if stats}<p>Version {stats.version}, up for {duration(stats.uptime_s)}.</p>{/if}
  </div>
</div>

<section class="instrument" aria-labelledby="h-live" data-testid="live-panel">
  <div class="instrument-head">
    <h2 id="h-live">Models</h2>
    <p class="pulse {pulse}">
      <span class="pulse-dot" aria-hidden="true"></span>
      <span>
        {#if pulse === 'stale'}Not updating: {modelsErr}
        {:else if pulse === 'working'}Generating, {busy} of {slots} slots busy{waiting ? `, ${waiting} waiting` : ''}
        {:else if models}Idle{:else}Connecting…{/if}
      </span>
      {#if clock}<span class="checked">checked {clock}</span>{/if}
    </p>
  </div>

  {#if models && ordered.length === 0}
    <div class="instrument-empty">
      <p>No models yet. Add a model on the <a href={href('/admin/models')}>Models page</a>, or list one in manthan.toml and restart the server.</p>
    </div>
  {:else if models}
    <ul class="lanes">
      {#each lanes as { m, trace, loaded } (m.id)}
        <li class="lane" data-testid="lane">
          <div class="lane-name">
            <strong>{m.name}</strong>
            <span class="lane-sub">
              <span class="state state-{m.runtime.state}">{stateLabel(m.runtime.state)}</span>
              {#if m.display_name && m.display_name !== m.name}<span>{m.display_name}</span>{/if}
            </span>
            {#if m.runtime.last_error}<p class="lane-error">{m.runtime.last_error}</p>{/if}
          </div>
          <div class="lane-slots">
            <span class="figure-label">Slots busy</span>
            {#if !loaded}
              <span class="count">Not loaded</span>
            {:else if m.runtime.slots_total <= 16}
              <span class="cells" aria-hidden="true">
                {#each slotCells(m.runtime.slots_total, m.runtime.slots_busy) as on, i (i)}<span class={['cell', on && 'busy']}></span>{/each}
              </span>
              <span class="count">{m.runtime.slots_busy} of {m.runtime.slots_total}</span>
            {:else}
              <span class="meter" aria-hidden="true"><svg class="meter-fill" viewBox="0 0 100 1" preserveAspectRatio="none" width="100%" height="100%"><rect width={(100 * m.runtime.slots_busy) / m.runtime.slots_total} height="1" /></svg></span>
              <span class="count">{m.runtime.slots_busy} of {m.runtime.slots_total}</span>
            {/if}
          </div>
          <div class="lane-trace">
            <span class="figure-label">Last 3 minutes</span>
            <svg class="trace" viewBox="0 0 100 40" preserveAspectRatio="none" aria-hidden="true" focusable="false">
              <line class="trace-base" x1="0" y1="38.5" x2="100" y2="38.5" vector-effect="non-scaling-stroke" />
              {#if trace.line && loaded}
                <path class="trace-area" d={trace.area} />
                <path class="trace-line" d={trace.line} />
              {/if}
            </svg>
          </div>
          <div class="lane-figure lane-queue">
            <span class="figure-label">Waiting</span>
            <span class={['value', m.runtime.queue_depth > 0 ? 'waiting' : 'zero']}>{num(m.runtime.queue_depth)}</span>
          </div>
          <div class="lane-figure lane-tokens">
            <span class="figure-label">Tokens today</span>
            <span class={['value', !tokens[m.name] && 'zero']}>{m.name in tokens ? num(tokens[m.name]) : '0'}</span>
          </div>
        </li>
      {/each}
    </ul>
  {:else if !modelsErr}
    <p class="instrument-empty">Loading models…</p>
  {/if}
</section>

<Notice kind="error" text={error} />
{#if stats}
  <dl class="readout" aria-label="Server totals">
    <div><dt>Requests today</dt><dd>{num(stats.requests_today)}</dd></div>
    <div><dt>Tokens today</dt><dd>{num(stats.tokens_today)}</dd></div>
    <div><dt>Active streams</dt><dd>{num(stats.active_streams)}</dd></div>
    <div><dt>Queued requests</dt><dd>{num(stats.queued)}</dd></div>
    <div><dt>Models up</dt><dd>{stats.models.ready} of {stats.models.total}{#if stats.models.loading}<span class="muted">{stats.models.loading} loading</span>{/if}</dd></div>
    <div><dt>Users</dt><dd>{num(stats.users.total)}<span class="muted">{num(stats.users.active_today)} active today</span></dd></div>
  </dl>
  <h2>Health checks</h2>
  <ul class="checks">
    {#each Object.entries(stats.checks) as [name, state] (name)}
      <li><span class="mono">{name}</span><span class="badge {state === 'ok' ? 'ok' : 'bad'}">{state === 'ok' ? 'OK' : state}</span></li>
    {/each}
  </ul>
{:else if !error}
  <p class="muted">Loading totals…</p>
{/if}
