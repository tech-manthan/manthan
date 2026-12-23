<!-- /admin/users: list with filters; create a user; per row, change role and plan (applied
     with an explicit Save), disable/enable, revoke sessions, send a reset link, delete.
     The server refuses to demote, disable or delete yourself or the last active admin
     (422 invalid_state_change); that message is shown as it comes. Every field is text. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiError } from '../../lib/api/client';
  import { ep, type UserFilter } from '../../lib/api/endpoints';
  import type { AdminUser, Plan, Role, UserStatus } from '../../lib/api/types';
  import { errorText, num, when } from '../../lib/format';
  import { session } from '../../lib/session.svelte';
  import Notice from '../../components/Notice.svelte';
  import LoadMore from '../../components/LoadMore.svelte';

  let users = $state<AdminUser[]>([]);
  let plans = $state<Plan[]>([]);
  let more = $state(false);
  let cursor: string | null = null;
  let busy = $state(false);
  let error = $state<string | null>(null);
  let info = $state<string | null>(null);

  // Filter fields as edited, and the filter last submitted (used by "Load more").
  let q = $state('');
  let role = $state('');
  let status = $state('');
  let plan = $state('');
  let includeDeleted = $state(false);
  let applied: UserFilter = {};

  // Per-row edits, saved with the row's Save button.
  let drafts = $state<Record<string, { role: Role; plan: string }>>({});

  const LAST_ADMIN_HINT = 'You cannot demote, disable or delete yourself or the last active admin.';

  function explain(e: unknown): string {
    if (e instanceof ApiError && e.code === 'invalid_state_change') return `${e.message} ${LAST_ADMIN_HINT}`;
    return errorText(e);
  }

  function edit(u: AdminUser, field: 'role' | 'plan', value: string): void {
    const d = drafts[u.id] ?? { role: u.role, plan: u.plan.name };
    drafts[u.id] = field === 'role' ? { ...d, role: value as Role } : { ...d, plan: value };
  }

  function dirty(u: AdminUser): boolean {
    const d = drafts[u.id];
    return !!d && (d.role !== u.role || d.plan !== u.plan.name);
  }

  async function load(reset = true): Promise<void> {
    busy = true;
    error = null;
    if (reset) {
      applied = {
        q: q.trim() || undefined,
        role: role || undefined,
        status: status || undefined,
        plan: plan || undefined,
        include_deleted: includeDeleted || undefined,
      };
    }
    try {
      const page = await ep.users({ ...applied, after: reset ? null : cursor });
      users = reset ? page.data : [...users, ...page.data];
      if (reset) drafts = {};
      more = !!page.has_more;
      cursor = page.last_id ?? null;
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }

  function replace(u: AdminUser): void {
    users = users.map((x) => (x.id === u.id ? u : x));
    drafts[u.id] = { role: u.role, plan: u.plan.name };
  }

  async function save(u: AdminUser): Promise<void> {
    const d = drafts[u.id];
    if (!d || !dirty(u)) return;
    const body: { role?: Role; plan?: string } = {};
    if (d.role !== u.role) body.role = d.role;
    if (d.plan !== u.plan.name) body.plan = d.plan;
    if (body.role && !window.confirm(`Make ${u.email} ${body.role === 'admin' ? 'an admin' : 'a member'}? Their sessions are revoked.`)) return;
    error = info = null;
    try {
      replace(await ep.updateUser(u.id, body));
      info = `${u.email}: saved.`;
    } catch (e) {
      error = explain(e);
    }
  }

  function revert(u: AdminUser): void {
    drafts[u.id] = { role: u.role, plan: u.plan.name };
  }

  async function toggleStatus(u: AdminUser): Promise<void> {
    const next: UserStatus = u.status === 'active' ? 'disabled' : 'active';
    if (next === 'disabled' && !window.confirm(`Disable ${u.email}? They are signed out at once.`)) return;
    error = info = null;
    try {
      replace(await ep.updateUser(u.id, { status: next }));
      info = `${u.email}: ${next === 'disabled' ? 'disabled' : 'enabled'}.`;
    } catch (e) {
      error = explain(e);
    }
  }

  async function revoke(u: AdminUser): Promise<void> {
    if (!window.confirm(`Sign ${u.email} out of every session?`)) return;
    error = info = null;
    try {
      const r = await ep.revokeSessions(u.id);
      info = `${u.email}: ${r.revoked} sessions revoked.`;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function reset(u: AdminUser): Promise<void> {
    if (!window.confirm(`Email ${u.email} a password reset link?`)) return;
    error = info = null;
    try {
      await ep.sendPasswordReset(u.id);
      info = `${u.email}: reset link queued.`;
    } catch (e) {
      error = errorText(e);
    }
  }

  async function remove(u: AdminUser): Promise<void> {
    if (!window.confirm(`Delete ${u.email}? The account is soft-deleted: sessions and API keys are revoked and they can no longer sign in.`)) return;
    error = info = null;
    try {
      await ep.deleteUser(u.id);
      info = `${u.email}: deleted.`;
      await load();
    } catch (e) {
      error = explain(e);
    }
  }

  // Create
  let showCreate = $state(false);
  let cEmail = $state('');
  let cName = $state('');
  let cRole = $state<Role>('member');
  let cPlan = $state('');
  let cPassword = $state('');
  let cSendReset = $state(true);
  let cVerified = $state(false);
  let cErr = $state<string | null>(null);

  async function create(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    cErr = null;
    if (cRole === 'admin' && !window.confirm(`Create ${cEmail.trim()} as an admin? Every other admin is notified.`)) return;
    try {
      const u = await ep.createUser({
        email: cEmail.trim(),
        display_name: cName.trim() || undefined,
        role: cRole,
        plan: cPlan || undefined,
        password: cPassword || undefined,
        send_reset_link: cSendReset,
        email_verified: cVerified,
      });
      cEmail = cName = cPassword = '';
      showCreate = false;
      info = `${u.email}: created.`;
      await load();
    } catch (err) {
      cErr = errorText(err);
    }
  }

  function search(e: SubmitEvent): void {
    e.preventDefault();
    void load();
  }

  onMount(() => {
    void load();
    ep.plans().then((p) => (plans = p.data), () => {});
  });
</script>

<div class="page-head"><div><h1>Users</h1><p>Change roles and plans, disable accounts and send password links.</p></div>{#if !showCreate}<div class="row"><button type="button" onclick={() => (showCreate = true)}>New user</button></div>{/if}</div>
{#if showCreate}
  <section class="sheet" aria-labelledby="h-new-user">
    <h2 id="h-new-user">New user</h2>
    <form class="inline-form" onsubmit={create}>
      <div><label for="cu-email">Email</label><input id="cu-email" type="email" required bind:value={cEmail} /></div>
      <div><label for="cu-name">Display name</label><input id="cu-name" type="text" maxlength="100" bind:value={cName} /></div>
      <div><label for="cu-role">Role</label>
        <select id="cu-role" bind:value={cRole}><option value="member">member</option><option value="admin">admin</option></select></div>
      <div><label for="cu-plan">Plan</label>
        <select id="cu-plan" bind:value={cPlan}><option value="">server default</option>{#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}</select></div>
      <div><label for="cu-pw">Password <span class="muted">(optional)</span></label>
        <input id="cu-pw" type="password" autocomplete="new-password" bind:value={cPassword} /></div>
      <label class="check"><input type="checkbox" bind:checked={cSendReset} /> Email them a link to set a password</label>
      <label class="check"><input type="checkbox" bind:checked={cVerified} /> Mark the email as verified</label>
      <Notice kind="error" text={cErr} />
      <div class="form-actions"><button type="submit">Create user</button>
      <button type="button" class="secondary" onclick={() => (showCreate = false)}>Cancel</button></div>
    </form>
  </section>
{/if}

<form class="filters" onsubmit={search} aria-label="Filter users">
  <div><label for="u-q">Search</label><input id="u-q" type="search" placeholder="email or name" bind:value={q} /></div>
  <div><label for="u-role">Role</label>
    <select id="u-role" bind:value={role}><option value="">any</option><option value="admin">admin</option><option value="member">member</option></select></div>
  <div><label for="u-status">Status</label>
    <select id="u-status" bind:value={status}><option value="">any</option><option value="active">active</option><option value="disabled">disabled</option></select></div>
  <div><label for="u-plan">Plan</label>
    <select id="u-plan" bind:value={plan}><option value="">any</option>{#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}</select></div>
  <label class="check"><input type="checkbox" bind:checked={includeDeleted} /> Include deleted</label>
  <button type="submit">Filter</button>
</form>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Users</caption>
    <thead>
      <tr><th scope="col">Email</th><th scope="col">Name</th><th scope="col">Role</th><th scope="col">Plan</th><th scope="col">Status</th><th scope="col">Verified</th><th scope="col" class="num">Keys</th><th scope="col">Last login</th><th scope="col"><span class="sr-only">Actions</span></th></tr>
    </thead>
    <tbody>
      {#each users as u (u.id)}
        <tr>
          <td>{u.email}</td>
          <td>{u.display_name}</td>
          <td>
            <select aria-label={`Role of ${u.email}`} value={drafts[u.id]?.role ?? u.role} onchange={(e) => edit(u, 'role', e.currentTarget.value)} disabled={u.id === session.user?.id || !!u.deleted_at}>
              <option value="member">member</option><option value="admin">admin</option>
            </select>
          </td>
          <td>
            <select aria-label={`Plan of ${u.email}`} value={drafts[u.id]?.plan ?? u.plan.name} onchange={(e) => edit(u, 'plan', e.currentTarget.value)} disabled={!!u.deleted_at}>
              {#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}
              {#if !plans.some((p) => p.name === u.plan.name)}<option value={u.plan.name}>{u.plan.display_name}</option>{/if}
            </select>
          </td>
          <td>{#if u.deleted_at}<span class="badge bad">Deleted</span>{:else if u.status === 'active'}<span class="badge ok">Active</span>{:else}<span class="badge">{u.status === 'disabled' ? 'Disabled' : u.status}</span>{/if}</td>
          <td>{u.email_verified ? 'Yes' : 'No'}</td>
          <td class="num">{num(u.active_api_keys)}</td>
          <td>{when(u.last_login_at)}</td>
          <td class="actions">
            {#if dirty(u)}
              <button type="button" class="small" onclick={() => save(u)} aria-label={`Save changes to ${u.email}`}>Save</button>
              <button type="button" class="small secondary" onclick={() => revert(u)}>Undo</button>
            {/if}
            {#if !u.deleted_at}
              <button type="button" class="small {u.status === 'active' ? 'danger' : 'secondary'}" disabled={u.id === session.user?.id} onclick={() => toggleStatus(u)}>{u.status === 'active' ? 'Disable' : 'Enable'}</button>
              <button type="button" class="small secondary" onclick={() => revoke(u)}>Sign out</button>
              <button type="button" class="small secondary" onclick={() => reset(u)}>Reset link</button>
              <button type="button" class="small danger" disabled={u.id === session.user?.id} onclick={() => remove(u)} aria-label={`Delete ${u.email}`}>Delete</button>
            {/if}
          </td>
        </tr>
      {:else}
        <tr><td colspan="9" class="empty">{busy ? 'Loading…' : 'No users match.'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
<LoadMore {more} {busy} onmore={() => load(false)} />
