<!-- /admin/flags: every flag with its global value and the layer it comes from. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { FlagView } from '../../lib/api/types';
  import { errorText } from '../../lib/format';
  import { href } from '../../lib/router.svelte';
  import Notice from '../../components/Notice.svelte';
  import JsonText from '../../components/JsonText.svelte';

  let flags = $state<FlagView[]>([]);
  let prefix = $state('');
  let error = $state<string | null>(null);
  let loaded = $state(false);

  async function load(): Promise<void> {
    try {
      flags = (await ep.flags(prefix.trim() || undefined)).data;
      error = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      loaded = true;
    }
  }

  function search(e: SubmitEvent): void {
    e.preventDefault();
    void load();
  }

  onMount(load);
</script>

<div class="page-head"><div><h1>Flags</h1><p>Every setting, with the layer its value comes from. Open one to override it or add rules.</p></div></div>
<form class="filters" onsubmit={search} aria-label="Filter flags">
  <div><label for="f-prefix">Key prefix</label><input id="f-prefix" type="search" placeholder="auth." bind:value={prefix} /></div>
  <button type="submit">Filter</button>
</form>
<Notice kind="error" text={error} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Flags</caption>
    <thead><tr><th scope="col">Key</th><th scope="col">Value</th><th scope="col">Source</th><th scope="col">Type</th><th scope="col">Notes</th></tr></thead>
    <tbody>
      {#each flags as f (f.key)}
        <tr>
          <td><a href={href(`/admin/flags/${encodeURIComponent(f.key)}`)} class="mono">{f.key}</a></td>
          <td><JsonText value={f.value} /></td>
          <td><span class="layer layer-{f.source}">{f.source}</span></td>
          <td>{f.type}</td>
          <td>{f.pending_restart ? 'restart pending' : f.restart_required ? 'needs restart' : ''}</td>
        </tr>
      {:else}
        <tr><td colspan="5" class="empty">{loaded ? 'No flags match.' : 'Loading…'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
