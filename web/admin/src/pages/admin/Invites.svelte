<!-- /admin/invites: create (role, plan, uses, expiry, email lock, note), copy the link once,
     list by status, revoke. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
  import type { CreatedInvite, Invite, Plan, Role } from '../../lib/api/types';
  import { errorText, when } from '../../lib/format';
  import Notice from '../../components/Notice.svelte';
  import Secret from '../../components/Secret.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  let invites = $state<Invite[]>([]);
  let plans = $state<Plan[]>([]);
  let more = $state(false);
  let cursor: string | null = null;
  let busy = $state(false);
  let error = $state<string | null>(null);
  let filter = $state('active');

  let role = $state<Role>('member');
  let plan = $state('');
  let maxUses = $state(1);
  let expiresIn = $state('7d');
  let email = $state('');
  let note = $state('');
  let created = $state<CreatedInvite | null>(null);
  let createErr = $state<string | null>(null);

  const adminInvite = $derived(role === 'admin');

  async function load(reset = true): Promise<void> {
    busy = true;
    error = null;
    try {
      const page = await ep.invites({ status: filter || undefined, after: reset ? null : cursor });
      invites = reset ? page.data : [...invites, ...page.data];
      more = !!page.has_more;
      cursor = page.last_id ?? null;
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  async function create(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    createErr = null;
    try {
      created = await ep.createInvite({
        role,
        plan: plan || undefined,
        max_uses: adminInvite ? 1 : maxUses,
        expires_in: expiresIn.trim() || undefined,
        email: email.trim() || undefined,
        note: note.trim() || undefined,
      });
      email = note = '';
      await load();
    } catch (err) {
      createErr = errorText(err);
    }
  }

  async function revoke(i: Invite): Promise<void> {
    if (!window.confirm(`Revoke the invite ending in ${i.code_hint}?`)) return;
    try {
      await ep.revokeInvite(i.id);
      await load();
    } catch (e) {
      error = errorText(e);
    }
  }

  onMount(() => {
    void load();
    ep.plans().then((p) => (plans = p.data), () => {});
  });
</script>

<div class="page-head"><div><h1>Invites</h1><p>An invite link lets one person, or a set number of people, create an account.</p></div></div>
<section class="sheet" aria-labelledby="h-new-invite">
  <h2 id="h-new-invite">New invite</h2>
  {#if created}
    <Secret label="Invite link" value={created.url} hint="Copy it now: the link is shown only once." />
    <button type="button" class="secondary" onclick={() => (created = null)}>Done</button>
  {/if}
  <form class="inline-form" onsubmit={create}>
    <div><label for="ai-role">Role</label>
      <select id="ai-role" bind:value={role}><option value="member">member</option><option value="admin">admin</option></select></div>
    <div><label for="ai-plan">Plan</label>
      <select id="ai-plan" bind:value={plan}><option value="">server default</option>{#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}</select></div>
    <div><label for="ai-uses">Uses</label>
      <input id="ai-uses" type="number" min="1" required disabled={adminInvite} bind:value={maxUses} /></div>
    <div><label for="ai-exp">Expires in</label><input id="ai-exp" type="text" placeholder="7d" bind:value={expiresIn} /></div>
    <div><label for="ai-email">Lock to email{adminInvite ? '' : ' (optional)'}</label>
      <input id="ai-email" type="email" required={adminInvite} bind:value={email} /></div>
    <div><label for="ai-note">Note</label><input id="ai-note" type="text" maxlength="500" bind:value={note} /></div>
    {#if adminInvite}<p class="muted">Admin invites must be locked to one email and are single-use.</p>{/if}
    <Notice kind="error" text={createErr} />
    <button type="submit">Create invite</button>
  </form>
</section>

<section aria-labelledby="h-invite-list">
  <h2 id="h-invite-list">Invites</h2>
  <div class="filters">
    <div><label for="ai-filter">Status</label>
      <select id="ai-filter" bind:value={filter} onchange={() => load()}>
        <option value="">all</option><option value="active">active</option><option value="expired">expired</option><option value="used_up">used up</option><option value="revoked">revoked</option>
      </select></div>
  </div>
  <Notice kind="error" text={error} />
  <div class="table-wrap">
    <table>
      <caption class="sr-only">Invites</caption>
      <thead><tr><th scope="col">Code ends</th><th scope="col">Role</th><th scope="col">Plan</th><th scope="col">Email</th><th scope="col" class="num">Uses</th><th scope="col">Note</th><th scope="col">Created</th><th scope="col">Expires</th><th scope="col">Status</th><th scope="col"><span class="sr-only">Actions</span></th></tr></thead>
      <tbody>
        {#each invites as i (i.id)}
          <tr>
            <td class="mono">…{i.code_hint}</td>
            <td>{i.role}</td>
            <td>{i.plan}</td>
            <td>{i.email ?? 'anyone'}</td>
            <td class="num">{i.uses_count} / {i.max_uses}</td>
            <td>{i.note}</td>
            <td>{when(i.created_at)}</td>
            <td>{when(i.expires_at)}</td>
            <td><span class="badge {i.status === 'active' ? 'ok' : ''}">{i.status === 'used_up' ? 'used up' : i.status}</span></td>
            <td>{#if i.status === 'active'}<button type="button" class="small danger" onclick={() => revoke(i)} aria-label={`Revoke invite ending ${i.code_hint}`}>Revoke</button>{/if}</td>
          </tr>
        {:else}
          <tr><td colspan="10" class="empty">{busy ? 'Loading…' : 'No invites.'}</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  <LoadMore {more} {busy} onmore={() => load(false)} />
</section>
