<!-- /admin/flags/<key>: value and source layer, edit or clear the override, targeting rules,
     explain for one user, and the change history. -->
<script lang="ts">
  import { ep } from '../../lib/api/endpoints';
  import type { AuditEntry, FlagExplanation, FlagRule, FlagView, Role } from '../../lib/api/types';
  import { errorText, json, when } from '../../lib/format';
  import { parseInput, toInput } from '../../lib/flagvalue';
  import { href } from '../../lib/router.svelte';
  import Notice from '../../components/Notice.svelte';
  import JsonText from '../../components/JsonText.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  let { flagKey }: { flagKey: string } = $props();

  let flag = $state<FlagView | null>(null);
  let error = $state<string | null>(null);
  let info = $state<string | null>(null);

  let ovText = $state('');
  let ovNote = $state('');
  let ovErr = $state<string | null>(null);

  async function load(): Promise<void> {
    try {
      flag = await ep.flag(flagKey);
      ovText = toInput(flag.type, flag.override ? flag.override.value : flag.value);
      ovNote = flag.override?.note ?? '';
      error = null;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function saveOverride(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!flag) return;
    ovErr = info = null;
    const p = parseInput(flag.type, ovText, flag.allowed);
    if (!p.ok) {
      ovErr = p.error;
      return;
    }
    try {
      const v = await ep.setOverride(flag.key, p.value, ovNote.trim());
      flag = { ...v, rules: flag.rules };
      info = v.pending_restart ? 'Override saved; it takes effect after a restart.' : 'Override saved; it is live.';
      void loadHistory(true);
    } catch (err) {
      ovErr = errorText(err);
    }
  }

  async function clearOverride(): Promise<void> {
    if (!flag || !window.confirm(`Clear the override of ${flag.key}?`)) return;
    ovErr = info = null;
    try {
      const v = await ep.clearOverride(flag.key);
      flag = { ...v, rules: flag.rules };
      ovText = toInput(v.type, v.value);
      ovNote = '';
      info = 'Override cleared.';
      void loadHistory(true);
    } catch (err) {
      ovErr = errorText(err);
    }
  }

  // Rules
  const targetable = $derived((flag?.scopes ?? []).filter((s) => s !== 'global'));
  let rRoles = $state<Role[]>([]);
  let rPlans = $state('');
  let rUsers = $state('');
  let rPercent = $state<number | null>(null);
  let rValue = $state('');
  let rPriority = $state<number | null>(100);
  let rDescription = $state('');
  let ruleErr = $state<string | null>(null);

  function list(s: string): string[] | undefined {
    const v = s.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);
    return v.length ? v : undefined;
  }

  async function addRule(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    if (!flag) return;
    ruleErr = null;
    const p = parseInput(flag.type, rValue, flag.allowed);
    if (!p.ok) {
      ruleErr = p.error;
      return;
    }
    try {
      const rule = await ep.createRule(flag.key, {
        match: {
          roles: rRoles.length ? rRoles : undefined,
          plans: list(rPlans),
          users: list(rUsers),
          percent: rPercent === null ? undefined : Math.round(rPercent * 100),
        },
        value: p.value,
        // A cleared field is left out (the server's default, 100), never sent as null.
        priority: typeof rPriority === 'number' && Number.isFinite(rPriority) ? rPriority : undefined,
        enabled: true,
        description: rDescription.trim(),
      });
      flag = { ...flag, rules: [...(flag.rules ?? []), rule].sort((a, b) => a.priority - b.priority) };
      rRoles = [];
      rPlans = rUsers = rValue = rDescription = '';
      rPercent = null;
      void loadHistory(true);
    } catch (err) {
      ruleErr = errorText(err);
    }
  }

  async function toggleRule(r: FlagRule): Promise<void> {
    if (!flag) return;
    ruleErr = null;
    try {
      const u = await ep.updateRule(flag.key, r.id, { enabled: !r.enabled });
      flag = { ...flag, rules: (flag.rules ?? []).map((x) => (x.id === r.id ? u : x)) };
    } catch (err) {
      ruleErr = errorText(err);
    }
  }

  async function deleteRule(r: FlagRule): Promise<void> {
    if (!flag || !window.confirm(`Delete rule ${r.id}?`)) return;
    ruleErr = null;
    try {
      await ep.deleteRule(flag.key, r.id);
      flag = { ...flag, rules: (flag.rules ?? []).filter((x) => x.id !== r.id) };
    } catch (err) {
      ruleErr = errorText(err);
    }
  }

  function matchText(r: FlagRule): string {
    const parts: string[] = [];
    if (r.match.roles?.length) parts.push(`roles: ${r.match.roles.join(', ')}`);
    if (r.match.plans?.length) parts.push(`plans: ${r.match.plans.join(', ')}`);
    if (r.match.users?.length) parts.push(`users: ${r.match.users.join(', ')}`);
    if (r.match.percent !== undefined) parts.push(`${r.match.percent / 100}% of users`);
    return parts.join('; ') || 'everyone';
  }

  // Explain
  let exUser = $state('');
  let explained = $state<FlagExplanation | null>(null);
  let exErr = $state<string | null>(null);
  async function explain(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    exErr = null;
    try {
      explained = await ep.explainFlag(flagKey, exUser.trim());
    } catch (err) {
      exErr = errorText(err);
    }
  }

  // History
  let history = $state<AuditEntry[]>([]);
  let histMore = $state(false);
  let histCursor: string | null = null;
  async function loadHistory(reset = false): Promise<void> {
    try {
      const page = await ep.flagHistory(flagKey, { after: reset ? null : histCursor });
      history = reset ? page.data : [...history, ...page.data];
      histMore = !!page.has_more;
      histCursor = page.last_id ?? null;
    } catch {
      // history is secondary; the main error box covers a failing flag
    }
  }

  $effect(() => {
    void flagKey;
    flag = null;
    explained = null;
    void load();
    void loadHistory(true);
  });
</script>

<a class="back" href={href('/admin/flags')}>All flags</a>
<h1 class="mono">{flagKey}</h1>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
{#if flag}
  <p>{flag.description}</p>
  <dl class="facts">
    <dt>Value (global)</dt><dd><JsonText value={flag.value} /></dd>
    <dt>Source layer</dt><dd><span class="layer layer-{flag.source}">{flag.source}</span></dd>
    <dt>Default</dt><dd><JsonText value={flag.default} /></dd>
    <dt>Type</dt><dd>{flag.type}{flag.allowed ? ` (${flag.allowed.join(', ')})` : ''}</dd>
    <dt>Scopes</dt><dd>{flag.scopes.join(', ')}</dd>
    <dt>Visible to clients</dt><dd>{flag.client_visible ? 'yes' : 'no'}</dd>
    <dt>Restart</dt><dd>{flag.pending_restart ? 'pending: restart to apply' : flag.restart_required ? 'changes need a restart' : 'applies live'}</dd>
    {#if flag.override}
      <dt>Override</dt>
      <dd><JsonText value={flag.override.value} /> by {flag.override.updated_by ?? '—'} at {when(flag.override.updated_at)}
        {#if flag.override.note}<br /><span class="muted">{flag.override.note}</span>{/if}</dd>
    {/if}
  </dl>

  <section aria-labelledby="h-override">
    <h2 id="h-override">Override</h2>
    <form onsubmit={saveOverride}>
      <label for="ov-value">Value</label>
      {#if flag.type === 'bool'}
        <select id="ov-value" bind:value={ovText}><option value="true">true</option><option value="false">false</option></select>
      {:else if flag.type === 'enum' && flag.allowed}
        <select id="ov-value" bind:value={ovText}>{#each flag.allowed as a (a)}<option value={a}>{a}</option>{/each}</select>
      {:else if flag.type === 'list' || flag.type === 'json'}
        <textarea id="ov-value" rows="4" class="mono" aria-describedby="ov-hint" bind:value={ovText}></textarea>
      {:else}
        <input id="ov-value" type="text" class="mono" aria-describedby="ov-hint" bind:value={ovText} />
      {/if}
      <p id="ov-hint" class="muted">
        {#if flag.type === 'list'}One item per line.{:else if flag.type === 'duration'}For example 15m, 1h30m, 7d.{:else if flag.type === 'json'}JSON.{/if}
      </p>
      <label for="ov-note">Note</label>
      <input id="ov-note" type="text" maxlength="500" bind:value={ovNote} />
      <Notice kind="error" text={ovErr} />
      <div class="actions">
        <button type="submit">Save override</button>
        {#if flag.override}<button type="button" class="secondary" onclick={clearOverride}>Clear override</button>{/if}
      </div>
    </form>
  </section>

  <section aria-labelledby="h-rules">
    <h2 id="h-rules">Targeting rules</h2>
    {#if targetable.length === 0}
      <p class="muted">This flag is global: it takes no rules.</p>
    {:else}
      <div class="table-wrap">
        <table>
          <caption class="sr-only">Rules, lowest priority first</caption>
          <thead><tr><th scope="col" class="num">Priority</th><th scope="col">Match</th><th scope="col">Value</th><th scope="col">Enabled</th><th scope="col">Description</th><th scope="col">Source</th><th scope="col">Actions</th></tr></thead>
          <tbody>
            {#each flag.rules ?? [] as r (r.id)}
              <tr>
                <td class="num">{r.priority}</td>
                <td>{matchText(r)}</td>
                <td><JsonText value={r.value} /></td>
                <td>{r.enabled ? 'yes' : 'no'}</td>
                <td>{r.description}</td>
                <td>{r.source}</td>
                <td class="actions">
                  {#if r.source === 'db'}
                    <button type="button" class="small secondary" onclick={() => toggleRule(r)}>{r.enabled ? 'Disable' : 'Enable'}</button>
                    <button type="button" class="small danger" onclick={() => deleteRule(r)}>Delete</button>
                  {:else}
                    <span class="muted">from manthan.toml</span>
                  {/if}
                </td>
              </tr>
            {:else}
              <tr><td colspan="7" class="empty">No rules.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
      <h3>Add a rule</h3>
      <form class="inline-form" onsubmit={addRule}>
        {#if targetable.includes('role')}
          <fieldset><legend>Roles</legend>
            <label class="check"><input type="checkbox" value="admin" bind:group={rRoles} /> admin</label>
            <label class="check"><input type="checkbox" value="member" bind:group={rRoles} /> member</label>
          </fieldset>
        {/if}
        {#if targetable.includes('plan')}
          <div><label for="r-plans">Plans</label><input id="r-plans" type="text" placeholder="member, pro" bind:value={rPlans} /></div>
        {/if}
        {#if targetable.includes('user')}
          <div><label for="r-users">User ids</label><input id="r-users" type="text" placeholder="usr_…" bind:value={rUsers} /></div>
        {/if}
        {#if targetable.includes('percent')}
          <div><label for="r-percent">Percent of users</label><input id="r-percent" type="number" min="0" max="100" step="0.01" bind:value={rPercent} /></div>
        {/if}
        <div><label for="r-value">Value</label><input id="r-value" type="text" class="mono" required bind:value={rValue} /></div>
        <div><label for="r-priority">Priority</label><input id="r-priority" type="number" bind:value={rPriority} /></div>
        <div><label for="r-desc">Description</label><input id="r-desc" type="text" maxlength="500" bind:value={rDescription} /></div>
        <Notice kind="error" text={ruleErr} />
        <button type="submit">Add rule</button>
      </form>
    {/if}
  </section>

  <section aria-labelledby="h-explain">
    <h2 id="h-explain">Value for one user</h2>
    <form class="inline-form" onsubmit={explain}>
      <div><label for="ex-user">User id or email</label><input id="ex-user" type="text" required bind:value={exUser} /></div>
      <button type="submit">Explain</button>
    </form>
    <Notice kind="error" text={exErr} />
    {#if explained}
      <p>Value <JsonText value={explained.value} /> from <strong>{explained.source}</strong>{explained.rule_id ? ` (rule ${explained.rule_id})` : ''}.</p>
      <ol class="layers">
        {#each explained.layers as l, i (i)}<li><span class="layer layer-{l.source}">{l.source}</span> <JsonText value={l.value} /></li>{/each}
      </ol>
    {/if}
  </section>

  <section aria-labelledby="h-history">
    <h2 id="h-history">History</h2>
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Changes to this flag</caption>
        <thead><tr><th scope="col">When</th><th scope="col">Action</th><th scope="col">By</th><th scope="col">Details</th></tr></thead>
        <tbody>
          {#each history as h (h.id)}
            <tr><td>{when(h.occurred_at)}</td><td>{h.action}</td><td class="mono">{h.actor_user_id ?? h.actor_kind}</td><td><code class="json">{json(h.details)}</code></td></tr>
          {:else}
            <tr><td colspan="4" class="empty">No changes recorded.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
    <LoadMore more={histMore} onmore={() => loadHistory()} />
  </section>
{/if}
