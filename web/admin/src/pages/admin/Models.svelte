<!-- /admin/models: runtime state, load/unload, enable/disable (a flag override). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { AdminModel } from '../../lib/api/types';
  import { errorText, when } from '../../lib/format';
  import Notice from '../../components/Notice.svelte';

  let models = $state<AdminModel[]>([]);
  let error = $state<string | null>(null);
  let info = $state<string | null>(null);
  let busyId = $state<string | null>(null);
  let loaded = $state(false);

  async function load(): Promise<void> {
    try {
      models = (await ep.models()).data;
      error = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      loaded = true;
    }
  }

  async function act(m: AdminModel, what: string, f: () => Promise<AdminModel>): Promise<void> {
    busyId = m.id;
    error = info = null;
    try {
      const updated = await f();
      models = models.map((x) => (x.id === m.id ? updated : x));
      info = `${m.name}: ${what}.`;
    } catch (e) {
      error = errorText(e);
    } finally {
      busyId = null;
    }
  }

  function unload(m: AdminModel): void {
    const force = m.runtime.slots_busy > 0
      ? window.confirm(`${m.name} has ${m.runtime.slots_busy} requests in flight. OK cancels them now; Cancel waits for them to finish.`)
      : false;
    void act(m, 'unloading', () => ep.unloadModel(m.id, force));
  }

  onMount(() => {
    void load();
    const t = setInterval(() => document.visibilityState === 'visible' && load(), 5000);
    return () => clearInterval(t);
  });
</script>

<h1>Models</h1>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Models</caption>
    <thead><tr><th scope="col">Name</th><th scope="col">State</th><th scope="col">Enabled</th><th scope="col">Load mode</th><th scope="col">Slots busy</th><th scope="col">Queue</th><th scope="col">Context</th><th scope="col">Loaded</th><th scope="col">Source</th><th scope="col">Actions</th></tr></thead>
    <tbody>
      {#each models as m (m.id)}
        <tr>
          <td><strong>{m.name}</strong>{#if m.display_name && m.display_name !== m.name}<br /><span class="muted">{m.display_name}</span>{/if}
            {#if m.aliases.length}<br /><span class="muted">aliases: {m.aliases.join(', ')}</span>{/if}</td>
          <td><span class="state state-{m.runtime.state}">{m.runtime.state}</span>
            {#if m.runtime.last_error}<br /><span class="bad">{m.runtime.last_error}</span>{/if}</td>
          <td>{m.effective.enabled ? 'yes' : 'no'}</td>
          <td>{m.effective.load_mode}</td>
          <td>{m.runtime.slots_busy} / {m.runtime.slots_total}</td>
          <td>{m.runtime.queue_depth}</td>
          <td>{m.effective.max_context}</td>
          <td>{when(m.runtime.loaded_at)}</td>
          <td>{m.source}</td>
          <td class="actions">
            {#if m.runtime.state === 'ready' || m.runtime.state === 'loading'}
              <button type="button" class="small secondary" disabled={busyId === m.id} onclick={() => unload(m)}>Unload</button>
            {:else}
              <button type="button" class="small" disabled={busyId === m.id || !m.effective.enabled} onclick={() => act(m, 'loading', () => ep.loadModel(m.id))}>Load</button>
            {/if}
            <button type="button" class="small {m.effective.enabled ? 'danger' : 'secondary'}" disabled={busyId === m.id}
              onclick={() => act(m, m.effective.enabled ? 'disabled' : 'enabled', () => ep.updateModel(m.id, { enabled: !m.effective.enabled }))}>
              {m.effective.enabled ? 'Disable' : 'Enable'}
            </button>
          </td>
        </tr>
      {:else}
        <tr><td colspan="10" class="muted">{loaded ? 'No models.' : 'Loading…'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
