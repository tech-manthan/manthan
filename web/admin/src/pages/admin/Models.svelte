<!-- /admin/models: runtime state, load/unload, enable/disable (a flag override); add and
     delete admin models; aliases. The form offers only what the API accepts: no URL, no
     openai_compat backend and no extra_args / api_key_env (those are config-only). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiError } from '../../lib/api/client';
  import { ep } from '../../lib/api/endpoints';
  import type { AdminModel, LoadMode, ModelAlias, Plan } from '../../lib/api/types';
  import { CAPABILITIES, modelFormError, validModelName } from '../../lib/validate';
  import { errorText, num, when } from '../../lib/format';
  import { stateLabel } from '../../lib/live';
  import Notice from '../../components/Notice.svelte';
  import { href } from '../../lib/router.svelte';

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

  async function remove(m: AdminModel): Promise<void> {
    if (!window.confirm(`Delete the model ${m.name}? It is unloaded first.`)) return;
    error = info = null;
    try {
      await ep.deleteModel(m.id);
      info = `${m.name}: deleted.`;
      await load();
      await loadAliases();
    } catch (e) {
      error = errorText(e);
    }
  }

  // New model
  let showCreate = $state(false);
  let plans = $state<Plan[]>([]);
  let mName = $state('');
  let mDisplay = $state('');
  let mBackend = $state<'llama_server' | 'mock'>('llama_server');
  let mCaps = $state<string[]>(['chat']);
  let mPath = $state('');
  let mMmproj = $state('');
  let mSha = $state('');
  let mCtx = $state<number | null>(8192);
  let mParallel = $state<number | null>(1);
  let mMaxOut = $state<number | null>(2048);
  let mLoadMode = $state<LoadMode>('on_demand');
  let mIdle = $state('10m');
  let mPlans = $state<string[]>([]);
  let mErr = $state<string | null>(null);
  let mErrField = $state<string | null>(null);

  async function create(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    mErr = mErrField = null;
    const form = {
      name: mName.trim(), backend: mBackend, capabilities: mCaps, path: mPath.trim(), mmproj_path: mMmproj.trim(),
      sha256: mSha.trim(), ctx_size: mCtx, max_output_tokens: mMaxOut, idle_unload: mIdle.trim(),
    };
    const problem = modelFormError(form);
    if (problem) {
      [mErrField, mErr] = problem;
      return;
    }
    try {
      const created = await ep.createModel({
        name: form.name,
        display_name: mDisplay.trim() || undefined,
        backend: mBackend,
        capabilities: mCaps,
        path: form.path || undefined,
        mmproj_path: form.mmproj_path || undefined,
        sha256: form.sha256 || undefined,
        ctx_size: form.ctx_size!,
        parallel: mParallel ?? undefined,
        max_output_tokens: form.max_output_tokens!,
        load_mode: mLoadMode,
        idle_unload: form.idle_unload || undefined,
        allowed_plans: mPlans.length ? mPlans : undefined,
      });
      info = `${created.name}: added.`;
      showCreate = false;
      mName = mDisplay = mPath = mMmproj = mSha = '';
      await load();
    } catch (err) {
      mErr = errorText(err);
      mErrField = err instanceof ApiError ? err.param : null;
    }
  }

  // Aliases
  let aliases = $state<ModelAlias[]>([]);
  let aName = $state('');
  let aModel = $state('');
  let aErr = $state<string | null>(null);

  async function loadAliases(): Promise<void> {
    try {
      aliases = (await ep.aliases()).data;
    } catch (e) {
      aErr = errorText(e);
    }
  }

  async function setAlias(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    aErr = null;
    const alias = aName.trim();
    if (!validModelName(alias)) {
      aErr = 'Aliases are lowercase letters, digits, "-", "_" and ".".';
      return;
    }
    if (models.some((m) => m.name === alias)) {
      aErr = 'An alias cannot have the name of a model.';
      return;
    }
    if (!aModel) {
      aErr = 'Choose the model the alias points to.';
      return;
    }
    try {
      await ep.setAlias(alias, aModel);
      aName = '';
      await loadAliases();
      await load();
    } catch (err) {
      aErr = errorText(err);
    }
  }

  async function deleteAlias(a: ModelAlias): Promise<void> {
    if (!window.confirm(`Delete the alias ${a.alias}?`)) return;
    aErr = null;
    try {
      await ep.deleteAlias(a.alias);
      await loadAliases();
      await load();
    } catch (err) {
      aErr = errorText(err);
    }
  }

  onMount(() => {
    void loadAliases();
    ep.plans().then((p) => (plans = p.data), () => {});
    void load();
    const t = setInterval(() => document.visibilityState === 'visible' && load(), 5000);
    return () => clearInterval(t);
  });
</script>

<div class="page-head"><div><h1>Models</h1><p>Load, unload and enable models, and point aliases at them. The dashboard shows them working; new ones come from the <a href={href('/admin/catalog')}>model catalog</a>.</p></div>{#if !showCreate}<div class="row"><button type="button" onclick={() => (showCreate = true)}>Add a model</button></div>{/if}</div>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Models</caption>
    <thead><tr><th scope="col">Name</th><th scope="col">State</th><th scope="col">Enabled</th><th scope="col">Load mode</th><th scope="col" class="num">Slots busy</th><th scope="col" class="num">Queue</th><th scope="col" class="num">Context</th><th scope="col">Loaded</th><th scope="col">Source</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
    <tbody>
      {#each models as m (m.id)}
        <tr>
          <td><strong>{m.name}</strong>{#if m.display_name && m.display_name !== m.name}<span class="sub">{m.display_name}</span>{/if}
            {#if m.aliases.length}<span class="sub">Aliases: {m.aliases.join(', ')}</span>{/if}</td>
          <td><span class="state state-{m.runtime.state}">{stateLabel(m.runtime.state)}</span>
            {#if m.runtime.last_error}<span class="sub bad">{m.runtime.last_error}</span>{/if}</td>
          <td>{#if m.effective.enabled}<span class="badge ok">Enabled</span>{:else}<span class="badge">Disabled</span>{/if}</td>
          <td>{m.effective.load_mode}</td>
          <td class="num">{m.runtime.slots_busy} / {m.runtime.slots_total}</td>
          <td class="num">{m.runtime.queue_depth}</td>
          <td class="num">{num(m.effective.max_context)}</td>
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
            {#if m.source === 'admin'}
              <button type="button" class="small danger" disabled={busyId === m.id} onclick={() => remove(m)} aria-label={`Delete model ${m.name}`}>Delete</button>
            {/if}
          </td>
        </tr>
      {:else}
        <tr><td colspan="10" class="empty">{loaded ? 'No models.' : 'Loading…'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>

{#if showCreate}
  <section class="sheet" aria-labelledby="h-new-model">
    <h2 id="h-new-model">Add a model</h2>
    <p class="muted">The file must already be in the server's models directory. Remote (openai_compat) models, URLs and extra llama-server arguments can only be set in manthan.toml.</p>
    <form class="inline-form" onsubmit={create} novalidate>
      <div><label for="m-name">Name</label><input id="m-name" type="text" class="mono" maxlength="64" required aria-invalid={mErrField === 'name'} bind:value={mName} /></div>
      <div><label for="m-display">Display name</label><input id="m-display" type="text" maxlength="100" bind:value={mDisplay} /></div>
      <div><label for="m-backend">Backend</label>
        <select id="m-backend" bind:value={mBackend}><option value="llama_server">llama_server</option><option value="mock">mock</option></select></div>
      <fieldset><legend>Capabilities</legend>
        {#each CAPABILITIES as c (c)}<label class="check"><input type="checkbox" value={c} bind:group={mCaps} /> {c}</label>{/each}
      </fieldset>
      <div><label for="m-path">File path <span class="muted">(relative to the models directory)</span></label>
        <input id="m-path" type="text" class="mono" aria-invalid={mErrField === 'path'} bind:value={mPath} /></div>
      <div><label for="m-mmproj">Vision projector path <span class="muted">(optional)</span></label>
        <input id="m-mmproj" type="text" class="mono" aria-invalid={mErrField === 'mmproj_path'} bind:value={mMmproj} /></div>
      <div><label for="m-sha">SHA-256 <span class="muted">(optional, checked at load)</span></label>
        <input id="m-sha" type="text" class="mono" maxlength="64" aria-invalid={mErrField === 'sha256'} bind:value={mSha} /></div>
      <div><label for="m-ctx">Context size</label><input id="m-ctx" type="number" min="1" required aria-invalid={mErrField === 'ctx_size'} bind:value={mCtx} /></div>
      <div><label for="m-parallel">Parallel slots</label><input id="m-parallel" type="number" min="1" max="64" bind:value={mParallel} /></div>
      <div><label for="m-maxout">Max output tokens</label><input id="m-maxout" type="number" min="1" required aria-invalid={mErrField === 'max_output_tokens'} bind:value={mMaxOut} /></div>
      <div><label for="m-load">Load mode</label>
        <select id="m-load" bind:value={mLoadMode}><option value="on_demand">on demand</option><option value="always">always</option></select></div>
      <div><label for="m-idle">Unload when idle for</label><input id="m-idle" type="text" aria-invalid={mErrField === 'idle_unload'} bind:value={mIdle} /></div>
      <fieldset><legend>Plans <span class="muted">(none ticked: all)</span></legend>
        {#each plans as p (p.id)}<label class="check"><input type="checkbox" value={p.name} bind:group={mPlans} /> {p.display_name}</label>{/each}
      </fieldset>
      <Notice kind="error" text={mErr} />
      <div class="form-actions"><button type="submit">Add model</button>
      <button type="button" class="secondary" onclick={() => (showCreate = false)}>Cancel</button></div>
    </form>
  </section>
{/if}

<section aria-labelledby="h-aliases">
  <h2 id="h-aliases">Aliases</h2>
  <div class="table-wrap">
    <table>
      <caption class="sr-only">Model aliases</caption>
      <thead><tr><th scope="col">Alias</th><th scope="col">Model</th><th scope="col">Source</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
      <tbody>
        {#each aliases as a (a.alias)}
          <tr>
            <td class="mono">{a.alias}</td>
            <td class="mono">{a.model}</td>
            <td>{a.source}</td>
            <td>{#if a.source === 'config'}<span class="muted">from manthan.toml</span>{:else}<button type="button" class="small danger" onclick={() => deleteAlias(a)} aria-label={`Delete alias ${a.alias}`}>Delete</button>{/if}</td>
          </tr>
        {:else}
          <tr><td colspan="4" class="empty">No aliases.</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  <h3>Set an alias</h3>
  <p class="muted">Creates the alias, or points an existing one at another model.</p>
  <form class="inline-form" onsubmit={setAlias}>
    <div><label for="al-name">Alias</label><input id="al-name" type="text" class="mono" maxlength="64" required bind:value={aName} /></div>
    <div><label for="al-model">Model</label>
      <select id="al-model" bind:value={aModel}><option value="">choose…</option>{#each models as m (m.id)}<option value={m.name}>{m.name}</option>{/each}</select></div>
    <Notice kind="error" text={aErr} />
    <button type="submit">Set alias</button>
  </form>
</section>
