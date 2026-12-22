<!-- /admin/plans: list, create, edit and delete plans. The name is fixed once created; built-in
     plans and plans with users cannot be deleted (409 plan_builtin / plan_in_use). -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiError } from '../../lib/api/client';
  import { ep } from '../../lib/api/endpoints';
  import type { Plan, PlanFields, Priority } from '../../lib/api/types';
  import { errorText, num } from '../../lib/format';
  import { validPlanName } from '../../lib/validate';
  import Notice from '../../components/Notice.svelte';

  let plans = $state<Plan[]>([]);
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let info = $state<string | null>(null);

  async function load(): Promise<void> {
    try {
      plans = (await ep.plans()).data;
      error = null;
    } catch (e) {
      error = errorText(e);
    } finally {
      loaded = true;
    }
  }

  // One form for create (editing === null) and edit.
  interface Form {
    name: string;
    display_name: string;
    description: string;
    rpm: number | null;
    tokens_per_day: number | null;
    concurrent_streams: number | null;
    max_context: number | null;
    max_output_tokens: number | null;
    allowed_models: string;
    priority_max: Priority;
  }
  const blank = (): Form => ({
    name: '', display_name: '', description: '', rpm: 30, tokens_per_day: 300000, concurrent_streams: 2,
    max_context: 16384, max_output_tokens: 4096, allowed_models: '*', priority_max: 'interactive',
  });
  let form = $state<Form>(blank());
  let editing = $state<Plan | null>(null);
  let open = $state(false);
  let formErr = $state<string | null>(null);

  function startCreate(): void {
    editing = null;
    form = blank();
    formErr = null;
    open = true;
  }

  function startEdit(p: Plan): void {
    editing = p;
    form = {
      name: p.name, display_name: p.display_name, description: p.description ?? '', rpm: p.rpm,
      tokens_per_day: p.tokens_per_day, concurrent_streams: p.concurrent_streams, max_context: p.max_context,
      max_output_tokens: p.max_output_tokens, allowed_models: p.allowed_models.join(', '), priority_max: p.priority_max,
    };
    formErr = null;
    open = true;
  }

  function fields(): PlanFields | string {
    const ints = ['rpm', 'tokens_per_day', 'concurrent_streams', 'max_context', 'max_output_tokens'] as const;
    for (const k of ints) {
      const v = form[k];
      if (v === null || !Number.isInteger(v) || v < 0) return `${k.replaceAll('_', ' ')} must be a whole number of 0 or more.`;
    }
    if (!form.display_name.trim()) return 'Display name is required.';
    const models = form.allowed_models.split(/[\s,]+/).map((m) => m.trim()).filter(Boolean);
    return {
      display_name: form.display_name.trim(),
      description: form.description.trim(),
      rpm: form.rpm!,
      tokens_per_day: form.tokens_per_day!,
      concurrent_streams: form.concurrent_streams!,
      max_context: form.max_context!,
      max_output_tokens: form.max_output_tokens!,
      allowed_models: models.length ? models : ['*'],
      priority_max: form.priority_max,
    };
  }

  async function save(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    formErr = info = null;
    const f = fields();
    if (typeof f === 'string') {
      formErr = f;
      return;
    }
    try {
      if (editing) {
        await ep.updatePlan(editing.id, f);
        info = `${editing.name}: saved.`;
      } else {
        const name = form.name.trim();
        if (!validPlanName(name)) {
          formErr = 'Plan names are lowercase letters, digits, "-" and "_".';
          return;
        }
        await ep.createPlan({ name, ...f });
        info = `${name}: created.`;
      }
      open = false;
      await load();
    } catch (err) {
      formErr = errorText(err);
    }
  }

  async function remove(p: Plan): Promise<void> {
    if (!window.confirm(`Delete the plan ${p.name}?`)) return;
    error = info = null;
    try {
      await ep.deletePlan(p.id);
      info = `${p.name}: deleted.`;
      await load();
    } catch (e) {
      if (e instanceof ApiError && e.code === 'plan_in_use') error = `${e.message} Move its users to another plan first.`;
      else if (e instanceof ApiError && e.code === 'plan_builtin') error = `${e.message} Built-in plans cannot be deleted.`;
      else error = errorText(e);
    }
  }

  onMount(load);
</script>

<div class="page-head"><div><h1>Plans</h1><p>Limits that apply to everyone on a plan: rate, daily tokens, streams and models.</p></div>{#if !open}<div class="row"><button type="button" onclick={startCreate}>New plan</button></div>{/if}</div>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
{#if open}
  <section class="sheet" aria-labelledby="h-plan-form">
    <h2 id="h-plan-form">{editing ? `Edit ${editing.name}` : 'New plan'}</h2>
    <form class="inline-form" onsubmit={save}>
      {#if !editing}
        <div><label for="pl-name">Name</label><input id="pl-name" type="text" required maxlength="64" class="mono" bind:value={form.name} /></div>
      {/if}
      <div><label for="pl-display">Display name</label><input id="pl-display" type="text" required maxlength="100" bind:value={form.display_name} /></div>
      <div><label for="pl-desc">Description</label><input id="pl-desc" type="text" maxlength="500" bind:value={form.description} /></div>
      <div><label for="pl-rpm">Requests per minute</label><input id="pl-rpm" type="number" min="0" required bind:value={form.rpm} /></div>
      <div><label for="pl-tpd">Tokens per day</label><input id="pl-tpd" type="number" min="0" required bind:value={form.tokens_per_day} /></div>
      <div><label for="pl-cs">Concurrent streams</label><input id="pl-cs" type="number" min="0" required bind:value={form.concurrent_streams} /></div>
      <div><label for="pl-ctx">Max context</label><input id="pl-ctx" type="number" min="0" required bind:value={form.max_context} /></div>
      <div><label for="pl-out">Max output tokens</label><input id="pl-out" type="number" min="0" required bind:value={form.max_output_tokens} /></div>
      <div><label for="pl-models">Allowed models <span class="muted">(comma-separated, * for all)</span></label><input id="pl-models" type="text" bind:value={form.allowed_models} /></div>
      <div><label for="pl-prio">Highest priority</label>
        <select id="pl-prio" bind:value={form.priority_max}><option value="interactive">interactive</option><option value="agent">agent</option><option value="batch">batch</option></select></div>
      <Notice kind="error" text={formErr} />
      <button type="submit">{editing ? 'Save plan' : 'Create plan'}</button>
      <button type="button" class="secondary" onclick={() => (open = false)}>Cancel</button>
    </form>
  </section>
{/if}

<div class="table-wrap">
  <table>
    <caption class="sr-only">Plans</caption>
    <thead><tr><th scope="col">Name</th><th scope="col" class="num">Requests/min</th><th scope="col" class="num">Tokens/day</th><th scope="col" class="num">Streams</th><th scope="col" class="num">Context</th><th scope="col" class="num">Max output</th><th scope="col">Models</th><th scope="col">Priority</th><th scope="col" class="num">Users</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
    <tbody>
      {#each plans as p (p.id)}
        <tr>
          <td><strong>{p.display_name}</strong> {#if p.builtin}<span class="badge">Built-in</span>{/if}<span class="sub mono">{p.name}</span>
            {#if p.description}<span class="sub">{p.description}</span>{/if}</td>
          <td class="num">{num(p.rpm)}</td>
          <td class="num">{num(p.tokens_per_day)}</td>
          <td class="num">{num(p.concurrent_streams)}</td>
          <td class="num">{num(p.max_context)}</td>
          <td class="num">{num(p.max_output_tokens)}</td>
          <td>{p.allowed_models.join(', ')}</td>
          <td>{p.priority_max}</td>
          <td class="num">{num(p.users_count)}</td>
          <td class="actions">
            <button type="button" class="small secondary" onclick={() => startEdit(p)} aria-label={`Edit plan ${p.name}`}>Edit</button>
            {#if !p.builtin}<button type="button" class="small danger" onclick={() => remove(p)} aria-label={`Delete plan ${p.name}`}>Delete</button>{/if}
          </td>
        </tr>
      {:else}
        <tr><td colspan="10" class="empty">{loaded ? 'No plans.' : 'Loading…'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
