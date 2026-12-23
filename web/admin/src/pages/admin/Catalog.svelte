<!-- /admin/catalog: install GGUF models from Hugging Face (curated list, search, a repo's
     variants with licence, gated state and memory estimate) or import them from the local
     Ollama store; follow and cancel the download jobs (api.md § Model catalog, rows 80–88).
     Each half is behind its own flag; when one is off the page names it instead of an error. -->
<script lang="ts">
  import { onMount, tick } from 'svelte';
  import { ApiError } from '../../lib/api/client';
  import { ep, validRepo } from '../../lib/api/endpoints';
  import type {
    CatalogModel, CatalogRepo, CatalogVariant, CuratedModel, Download, InstallFields, OllamaListing, OllamaModel,
  } from '../../lib/api/types';
  import {
    FLAG_CATALOG, FLAG_OLLAMA, bytes, disabledFlag, gatedLabel, isActive, licenceText, megabytes, ollamaName,
    percent, statusClass, statusLabel, suggestName,
  } from '../../lib/catalog';
  import { CAPABILITIES, validModelName } from '../../lib/validate';
  import { errorText, num, when } from '../../lib/format';
  import { href } from '../../lib/router.svelte';
  import Notice from '../../components/Notice.svelte';

  /** How often the download list is refreshed while a job is active (ms). */
  let { pollMs = 2000 }: { pollMs?: number } = $props();

  const AFTER = 'The model appears on the Models page once its download completes.';

  // Flags: null = on (or not known yet), otherwise the key of the flag that is off.
  let hfOff = $state<string | null>(null);
  let ollamaOff = $state<string | null>(null);
  let info = $state<string | null>(null);

  // ------------------------------------------------------------ downloads (84–86)
  let downloads = $state<Download[]>([]);
  let dlError = $state<string | null>(null);
  let dlLoaded = $state(false);
  let cancelling = $state<string | null>(null);
  const active = $derived(downloads.some(isActive));

  async function loadDownloads(): Promise<void> {
    if (hfOff && ollamaOff) return;
    try {
      downloads = (await ep.downloads({ limit: 50 })).data;
      dlError = null;
    } catch (e) {
      if (!disabledFlag(e)) dlError = errorText(e);
    } finally {
      dlLoaded = true;
    }
  }

  async function cancel(d: Download): Promise<void> {
    if (!window.confirm(`Cancel the download of ${d.model_name}? The partial file is deleted.`)) return;
    cancelling = d.id;
    dlError = null;
    try {
      const updated = await ep.cancelDownload(d.id);
      downloads = downloads.map((x) => (x.id === d.id ? updated : x));
    } catch (e) {
      dlError = errorText(e);
      await loadDownloads();
    } finally {
      cancelling = null;
    }
  }

  // Poll only while a job is moving and the tab is visible.
  $effect(() => {
    if (!active) return;
    const t = setInterval(() => {
      if (document.visibilityState === 'visible') void loadDownloads();
    }, pollMs);
    return () => clearInterval(t);
  });

  function onVisible(): void {
    if (document.visibilityState === 'visible' && active) void loadDownloads();
  }

  // ------------------------------------------------------------ Hugging Face (80–82)
  let curated = $state<CuratedModel[]>([]);
  let hfError = $state<string | null>(null);
  let query = $state('');
  let results = $state<CatalogModel[] | null>(null);
  let searching = $state(false);
  let repoInput = $state('');

  let repo = $state<CatalogRepo | null>(null);
  let repoLoading = $state(false);
  let repoError = $state<string | null>(null);
  let estimateCtx = $state<number | null>(8192);

  function hfFailed(e: unknown): string | null {
    const flag = disabledFlag(e);
    if (flag) {
      hfOff = flag;
      return null;
    }
    return errorText(e);
  }

  async function loadCurated(): Promise<void> {
    try {
      curated = (await ep.catalogCurated()).data;
      hfOff = null;
    } catch (e) {
      hfError = hfFailed(e);
    }
  }

  async function search(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    hfError = null;
    const q = query.trim();
    if (!q) {
      hfError = 'Type something to search for, for example qwen3 or gemma.';
      return;
    }
    searching = true;
    try {
      results = (await ep.catalogSearch(q, 20)).data;
    } catch (err) {
      hfError = hfFailed(err);
    } finally {
      searching = false;
    }
  }

  function openTyped(e: SubmitEvent): void {
    e.preventDefault();
    const r = repoInput.trim();
    if (!validRepo(r)) {
      repoError = 'A repo is owner/name, for example ggml-org/Qwen3-0.6B-GGUF.';
      repo = null;
      return;
    }
    void openRepo(r);
  }

  /** Loads a repo's files; with `pick`, opens the install form for the variant holding that file. */
  async function openRepo(id: string, pick?: CuratedModel): Promise<void> {
    repoError = null;
    repoLoading = true;
    install = null;
    try {
      const ctx = estimateCtx && estimateCtx >= 256 ? estimateCtx : undefined;
      repo = await ep.catalogFiles(id, { ctx_size: ctx });
      if (pick) {
        const v = repo.variants.find((x) => x.files.includes(pick.file));
        if (v) startHf(v, pick);
        else repoError = `${pick.file} is not in this repo any more; choose another file.`;
      }
    } catch (e) {
      repo = null;
      repoError = hfFailed(e);
    } finally {
      repoLoading = false;
    }
  }

  // ------------------------------------------------------------ Ollama (87–88)
  let ollama = $state<OllamaListing | null>(null);
  let ollamaError = $state<string | null>(null);

  async function loadOllama(): Promise<void> {
    try {
      ollama = await ep.ollamaModels();
      ollamaOff = null;
    } catch (e) {
      const flag = disabledFlag(e);
      if (flag) ollamaOff = flag;
      else ollamaError = errorText(e);
    }
  }

  // ------------------------------------------------------------ install form (83, 88)
  type Target =
    | { kind: 'hf'; repo: CatalogRepo; variant: CatalogVariant }
    | { kind: 'ollama'; model: OllamaModel };
  let install = $state<Target | null>(null);
  let fName = $state('');
  let fDisplay = $state('');
  let fCaps = $state<string[]>(['chat', 'completions']);
  let fCtx = $state<number | null>(8192);
  let fMmproj = $state('');
  let fLoad = $state(false);
  let fAccept = $state(false);
  let fErr = $state<string | null>(null);
  let fErrField = $state<string | null>(null);
  let fBusy = $state(false);

  function resetForm(name: string): void {
    fName = name;
    fDisplay = '';
    fCaps = ['chat', 'completions'];
    fMmproj = '';
    fLoad = false;
    fAccept = false;
    fErr = fErrField = null;
  }

  function startHf(variant: CatalogVariant, pick?: CuratedModel): void {
    if (!repo) return;
    resetForm(pick?.name ?? suggestName(variant.id));
    if (pick) {
      fDisplay = pick.display_name;
      fCaps = [...pick.capabilities];
    }
    fCtx = repo.ctx_size;
    install = { kind: 'hf', repo, variant };
    void focusForm();
  }

  /** The form opens above the lists: bring it into view and focus its first field. */
  async function focusForm(): Promise<void> {
    await tick();
    const input = document.getElementById('in-name');
    input?.scrollIntoView?.({ block: 'center' });
    input?.focus();
  }

  function startOllama(m: OllamaModel): void {
    resetForm(suggestName(`${m.ollama_name}-${m.tag}`));
    fCtx = 8192;
    install = { kind: 'ollama', model: m };
    void focusForm();
  }

  const licence = $derived(
    install?.kind === 'hf'
      ? licenceText(install.repo.license_name ?? install.repo.license)
      : licenceText(install?.model.license?.split('\n')[0]?.slice(0, 120)),
  );

  async function submitInstall(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!install) return;
    fErr = fErrField = null;
    const name = fName.trim();
    if (!validModelName(name)) {
      [fErrField, fErr] = ['name', 'Names are 1–64 lowercase letters, digits, "-", "_" or ".".'];
      return;
    }
    if (fCaps.length === 0) {
      [fErrField, fErr] = ['capabilities', 'Choose at least one capability.'];
      return;
    }
    if (!fCtx || fCtx < 256) {
      [fErrField, fErr] = ['ctx_size', 'The context size is at least 256 tokens.'];
      return;
    }
    if (!fAccept) {
      [fErrField, fErr] = ['accept_license', 'Tick the box to accept the licence first.'];
      return;
    }
    const fields: InstallFields = {
      name, display_name: fDisplay.trim() || undefined, capabilities: fCaps, ctx_size: fCtx,
      accept_license: true, load: fLoad,
    };
    fBusy = true;
    try {
      const job = install.kind === 'hf'
        ? await ep.startDownload({
          ...fields, repo: install.repo.repo, revision: install.repo.sha, files: install.variant.files,
          mmproj: fMmproj || undefined,
        })
        : await ep.importOllama({ ...fields, ollama_name: ollamaName(install.model), tag: install.model.tag });
      downloads = [job, ...downloads.filter((d) => d.id !== job.id)];
      info = `${job.model_name}: ${install.kind === 'hf' ? 'download' : 'import'} started. ${AFTER}`;
      install = null;
    } catch (err) {
      fErr = errorText(err);
      fErrField = err instanceof ApiError ? err.param : null;
      const flag = disabledFlag(err);
      if (flag === FLAG_CATALOG) hfOff = flag;
      if (flag === FLAG_OLLAMA) ollamaOff = flag;
    } finally {
      fBusy = false;
    }
  }

  onMount(() => {
    void Promise.all([loadCurated(), loadOllama()]).then(loadDownloads);
    document.addEventListener('visibilitychange', onVisible);
    return () => document.removeEventListener('visibilitychange', onVisible);
  });
</script>

{#snippet flagOff(flag: string, what: string)}
  <div class="warning" data-testid="flag-off">
    <p><strong>{what} is turned off.</strong> Turn on the flag
      <a class="mono" href={href(`/admin/flags/${encodeURIComponent(flag)}`)}>{flag}</a> to use it.</p>
  </div>
{/snippet}

<div class="page-head"><div><h1>Model catalog</h1><p>Install GGUF models from Hugging Face or import them from Ollama; the server checks each file and runs it with llama-server.</p></div></div>
<Notice kind="success" text={info} />

{#if !(hfOff && ollamaOff)}
  <section aria-labelledby="h-downloads">
    <div class="section-head"><h2 id="h-downloads">Downloads</h2><p class="hint">{AFTER}</p></div>
    <Notice kind="error" text={dlError} />
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Catalog downloads</caption>
        <thead><tr><th scope="col">Model</th><th scope="col">From</th><th scope="col">Status</th><th scope="col">Progress</th><th scope="col">Started</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
        <tbody>
          {#each downloads as d (d.id)}
            <tr>
              <td><strong class="mono">{d.model_name}</strong>{#if d.license}<span class="sub">Licence: {d.license}</span>{/if}</td>
              <td><span class="mono">{d.repo}</span><span class="sub">{d.source === 'ollama' ? 'Ollama store' : 'Hugging Face'}</span></td>
              <td><span class="badge {statusClass(d.status)}">{statusLabel(d.status)}</span>
                {#if d.error}<span class="sub bad">{d.error.message}</span>{/if}</td>
              <td class="progress-cell">
                <progress class="progress" max="100" value={percent(d)} aria-label={`${d.model_name}: ${percent(d)}%`}></progress>
                <span class="sub">{percent(d)}% · {bytes(d.bytes_done)} of {bytes(d.bytes_total)}</span>
              </td>
              <td>{when(d.created_at)}</td>
              <td class="actions">
                {#if isActive(d)}
                  <button type="button" class="small danger" disabled={cancelling === d.id} onclick={() => cancel(d)} aria-label={`Cancel download ${d.model_name}`}>Cancel</button>
                {:else if d.status === 'done'}
                  <a href={href('/admin/models')}>Models page</a>
                {/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan="6" class="empty">{dlLoaded ? 'No downloads yet.' : 'Loading…'}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>
{/if}

{#if install}
  <section class="sheet" aria-labelledby="h-install">
    <h2 id="h-install">{install.kind === 'hf' ? `Install ${install.variant.id}` : `Import ${install.model.ollama_name}:${install.model.tag}`}</h2>
    <dl class="facts">
      {#if install.kind === 'hf'}
        <dt>Repo</dt><dd class="mono">{install.repo.repo} @ {install.repo.sha.slice(0, 12)}</dd>
        <dt>Download</dt><dd>{bytes(install.variant.size)}{install.variant.shards > 1 ? ` in ${install.variant.shards} files` : ''}</dd>
        <dt>Memory estimate</dt><dd>{megabytes(install.variant.memory_estimate_mb)} at {num(install.repo.ctx_size)} tokens of context</dd>
      {:else}
        <dt>From</dt><dd>The Ollama store on the server (linked or copied, never changed)</dd>
        <dt>Size</dt><dd>{bytes(install.model.size)}</dd>
      {/if}
    </dl>
    {#if install.kind === 'hf' && !install.variant.fits}
      <p class="warning">This estimate is over the server's memory budget of {megabytes(install.repo.memory_budget_mb)}; loading it may fail or evict other models.</p>
    {/if}
    {#if install.kind === 'hf' && gatedLabel(install.repo.gated)}
      <p class="warning">{gatedLabel(install.repo.gated)}. The token is set in the server config (catalog.hf.token), never here.</p>
    {/if}
    <form class="inline-form" onsubmit={submitInstall} novalidate>
      <div><label for="in-name">Model name</label><input id="in-name" type="text" class="mono" maxlength="64" required aria-invalid={fErrField === 'name'} bind:value={fName} /></div>
      <div><label for="in-display">Display name <span class="muted">(optional)</span></label><input id="in-display" type="text" maxlength="100" bind:value={fDisplay} /></div>
      <div><label for="in-ctx">Context size</label><input id="in-ctx" type="number" min="256" required aria-invalid={fErrField === 'ctx_size'} bind:value={fCtx} /></div>
      {#if install.kind === 'hf' && install.repo.mmproj.length}
        <div><label for="in-mmproj">Vision projector <span class="muted">(optional)</span></label>
          <select id="in-mmproj" bind:value={fMmproj}>
            <option value="">none</option>
            {#each install.repo.mmproj as p (p.path)}<option value={p.path}>{p.path} ({bytes(p.size)})</option>{/each}
          </select></div>
      {/if}
      <fieldset><legend>Capabilities</legend>
        {#each CAPABILITIES as c (c)}<label class="check"><input type="checkbox" value={c} bind:group={fCaps} /> {c}</label>{/each}
      </fieldset>
      <fieldset><legend>After install</legend>
        <label class="check"><input id="in-load" type="checkbox" bind:checked={fLoad} /> Load the model when it is installed</label>
      </fieldset>
      <fieldset><legend>Licence</legend>
        <label class="check"><input id="in-accept" type="checkbox" aria-invalid={fErrField === 'accept_license'} bind:checked={fAccept} />
          I accept the licence of this model: <strong data-testid="licence">{licence}</strong></label>
        <p class="hint">Your acceptance is recorded with the model and in the audit log.</p>
      </fieldset>
      <p class="hint">{AFTER}</p>
      <Notice kind="error" text={fErr} />
      <div class="form-actions">
        <button type="submit" disabled={fBusy || !fAccept}>{install.kind === 'hf' ? 'Download and install' : 'Import'}</button>
        <button type="button" class="secondary" onclick={() => (install = null)}>Cancel</button>
      </div>
    </form>
  </section>
{/if}

<section aria-labelledby="h-hf">
  <div class="section-head"><h2 id="h-hf">Hugging Face</h2></div>
  {#if hfOff}
    {@render flagOff(hfOff, 'The Hugging Face catalog')}
  {:else}
    <h3>Suggested</h3>
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Suggested models</caption>
        <thead><tr><th scope="col">Model</th><th scope="col">Repo and file</th><th scope="col" class="num">Size</th><th scope="col">Licence</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
        <tbody>
          {#each curated as c (c.repo + c.file)}
            <tr>
              <td><strong>{c.display_name}</strong><span class="sub">{c.description}</span></td>
              <td><span class="mono">{c.repo}</span><span class="sub mono">{c.file}</span></td>
              <td class="num">~{megabytes(c.size_mb)}</td>
              <td>{c.license ?? '—'}</td>
              <td class="actions"><button type="button" class="small" onclick={() => openRepo(c.repo, c)} aria-label={`Install ${c.display_name}`}>Install…</button></td>
            </tr>
          {:else}
            <tr><td colspan="5" class="empty">No suggestions.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

    <h3>Search</h3>
    <form class="filters" onsubmit={search} role="search">
      <div><label for="hf-q">GGUF repos matching</label><input id="hf-q" type="search" maxlength="100" bind:value={query} /></div>
      <button type="submit" disabled={searching}>{searching ? 'Searching…' : 'Search'}</button>
    </form>
    <form class="filters" onsubmit={openTyped}>
      <div><label for="hf-repo">Or open a repo by id</label><input id="hf-repo" type="text" class="mono" placeholder="owner/name" bind:value={repoInput} /></div>
      <div><label for="hf-ctx">Estimate memory for a context of</label><input id="hf-ctx" type="number" min="256" bind:value={estimateCtx} /></div>
      <button type="submit" class="secondary">Show files</button>
    </form>
    <Notice kind="error" text={hfError} />
    {#if results}
      <div class="table-wrap">
        <table>
          <caption class="sr-only">Search results</caption>
          <thead><tr><th scope="col">Repo</th><th scope="col" class="num">Downloads</th><th scope="col" class="num">Likes</th><th scope="col">Licence</th><th scope="col">Access</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
          <tbody>
            {#each results as r (r.id)}
              <tr>
                <td class="mono">{r.id}</td>
                <td class="num">{num(r.downloads)}</td>
                <td class="num">{num(r.likes)}</td>
                <td>{r.license ?? '—'}</td>
                <td>{#if r.gated}<span class="badge accent">Gated</span>{:else}<span class="badge">Open</span>{/if}</td>
                <td class="actions"><button type="button" class="small secondary" onclick={() => openRepo(r.id)} aria-label={`Show files of ${r.id}`}>Files</button></td>
              </tr>
            {:else}
              <tr><td colspan="6" class="empty">No GGUF repos match.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}

    <Notice kind="error" text={repoError} />
    {#if repoLoading}<p class="muted" role="status">Loading the repo's files…</p>{/if}
    {#if repo}
      <section class="sheet" aria-labelledby="h-repo">
        <h3 id="h-repo" class="mono">{repo.repo}</h3>
        <dl class="facts">
          <dt>Commit</dt><dd class="mono">{repo.sha.slice(0, 12)} ({repo.revision})</dd>
          <dt>Licence</dt><dd>{licenceText(repo.license_name ?? repo.license)}</dd>
          <dt>Access</dt><dd>{gatedLabel(repo.gated) ?? 'Open'}</dd>
          <dt>Memory budget</dt><dd>{megabytes(repo.memory_budget_mb)}; estimates are for {num(repo.ctx_size)} tokens of context</dd>
        </dl>
        <div class="table-wrap">
          <table>
            <caption class="sr-only">Installable variants of {repo.repo}</caption>
            <thead><tr><th scope="col">File</th><th scope="col">Quantization</th><th scope="col" class="num">Size</th><th scope="col" class="num">Memory estimate</th><th scope="col">Fits</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
            <tbody>
              {#each repo.variants as v (v.id)}
                <tr>
                  <td class="mono">{v.id}{#if v.shards > 1}<span class="sub">{v.shards} files{v.complete ? '' : ', some missing'}</span>{/if}</td>
                  <td>{v.quantization ?? '—'}</td>
                  <td class="num">{bytes(v.size)}</td>
                  <td class="num">{megabytes(v.memory_estimate_mb)}</td>
                  <td>{#if v.fits}<span class="badge ok">Fits</span>{:else}<span class="badge bad">Over budget</span>{/if}</td>
                  <td class="actions"><button type="button" class="small" disabled={!v.complete} onclick={() => startHf(v)} aria-label={`Install ${v.id}`}>Install…</button></td>
                </tr>
              {:else}
                <tr><td colspan="6" class="empty">No GGUF files with a checksum in this repo.</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
        {#if repo.mmproj.length}<p class="hint">Vision projectors: {repo.mmproj.map((p) => p.path).join(', ')}. Pick one in the install form.</p>{/if}
      </section>
    {/if}
  {/if}
</section>

<section aria-labelledby="h-ollama">
  <div class="section-head"><h2 id="h-ollama">Ollama</h2></div>
  {#if ollamaOff}
    {@render flagOff(ollamaOff, 'Import from Ollama')}
  {:else}
    <Notice kind="error" text={ollamaError} />
    {#if ollama && !ollama.dir_found}
      <p class="muted" data-testid="no-ollama">No Ollama store was found on the server (catalog.ollama.dir, OLLAMA_MODELS or ~/.ollama/models).</p>
    {:else if ollama}
      <div class="table-wrap">
        <table>
          <caption class="sr-only">Models in the Ollama store</caption>
          <thead><tr><th scope="col">Model</th><th scope="col" class="num">Size</th><th scope="col">Architecture</th><th scope="col">Vision</th><th scope="col">Usable</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
          <tbody>
            {#each ollama.data as m (m.namespace + m.ollama_name + m.tag)}
              <tr>
                <td class="mono">{ollamaName(m)}:{m.tag}</td>
                <td class="num">{bytes(m.size)}</td>
                <td>{m.architecture ?? '—'}{#if m.gguf_version}<span class="sub">GGUF v{m.gguf_version}</span>{/if}</td>
                <td>{m.projector ? 'Projector' : '—'}</td>
                <td>{#if m.compatible}<span class="badge ok">Yes</span>{:else}<span class="badge bad">No</span><span class="sub">{m.note}</span>{/if}</td>
                <td class="actions"><button type="button" class="small" disabled={!m.compatible} onclick={() => startOllama(m)} aria-label={`Import ${ollamaName(m)}:${m.tag}`}>Import…</button></td>
              </tr>
            {:else}
              <tr><td colspan="6" class="empty">The Ollama store has no models.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <p class="muted" role="status">Loading…</p>
    {/if}
  {/if}
</section>
