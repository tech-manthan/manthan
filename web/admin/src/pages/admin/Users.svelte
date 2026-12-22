<!-- /admin/users: list with filters; change role and plan, disable/enable, revoke sessions,
     send a reset link. Every field is rendered as text. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ep } from '../../lib/api/endpoints';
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
  let q = $state('');
  let role = $state('');
  let status = $state('');
  let plan = $state('');

  async function load(reset = true): Promise<void> {
    busy = true;
    error = null;
    try {
      const page = await ep.users({ q: q.trim() || undefined, role: role || undefined, status: status || undefined, plan: plan || undefined, after: reset ? null : cursor });
      users = reset ? page.data : [...users, ...page.data];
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
  }

  async function update(u: AdminUser, body: { role?: Role; plan?: string; status?: UserStatus }, what: string): Promise<void> {
    error = info = null;
    try {
      replace(await ep.updateUser(u.id, body));
      info = `${u.email}: ${what}.`;
    } catch (e) {
      error = errorText(e);
      await load();
    }
  }

  async function toggleStatus(u: AdminUser): Promise<void> {
    const next: UserStatus = u.status === 'active' ? 'disabled' : 'active';
    if (next === 'disabled' && !window.confirm(`Disable ${u.email}? They are signed out at once.`)) return;
    await update(u, { status: next }, next === 'disabled' ? 'disabled' : 'enabled');
  }

  async function changeRole(u: AdminUser, r: Role): Promise<void> {
    if (r === u.role) return;
    if (!window.confirm(`Make ${u.email} ${r === 'admin' ? 'an admin' : 'a member'}? Their sessions are revoked.`)) {
      await load();
      return;
    }
    await update(u, { role: r }, `role set to ${r}`);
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

  function search(e: SubmitEvent): void {
    e.preventDefault();
    void load();
  }

  onMount(() => {
    void load();
    ep.plans().then((p) => (plans = p.data), () => {});
  });
</script>

<h1>Users</h1>
<form class="filters" onsubmit={search} aria-label="Filter users">
  <div><label for="u-q">Search</label><input id="u-q" type="search" placeholder="email or name" bind:value={q} /></div>
  <div><label for="u-role">Role</label>
    <select id="u-role" bind:value={role}><option value="">any</option><option value="admin">admin</option><option value="member">member</option></select></div>
  <div><label for="u-status">Status</label>
    <select id="u-status" bind:value={status}><option value="">any</option><option value="active">active</option><option value="disabled">disabled</option></select></div>
  <div><label for="u-plan">Plan</label>
    <select id="u-plan" bind:value={plan}><option value="">any</option>{#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}</select></div>
  <button type="submit">Filter</button>
</form>
<Notice kind="error" text={error} />
<Notice kind="success" text={info} />
<div class="table-wrap">
  <table>
    <caption class="sr-only">Users</caption>
    <thead>
      <tr><th scope="col">Email</th><th scope="col">Name</th><th scope="col">Role</th><th scope="col">Plan</th><th scope="col">Status</th><th scope="col">Verified</th><th scope="col">Keys</th><th scope="col">Last login</th><th scope="col">Actions</th></tr>
    </thead>
    <tbody>
      {#each users as u (u.id)}
        <tr>
          <td>{u.email}</td>
          <td>{u.display_name}</td>
          <td>
            <select aria-label={`Role of ${u.email}`} value={u.role} disabled={u.id === session.user?.id} onchange={(e) => changeRole(u, e.currentTarget.value as Role)}>
              <option value="member">member</option><option value="admin">admin</option>
            </select>
          </td>
          <td>
            <select aria-label={`Plan of ${u.email}`} value={u.plan.name} onchange={(e) => update(u, { plan: e.currentTarget.value }, `plan set to ${e.currentTarget.value}`)}>
              {#each plans as p (p.id)}<option value={p.name}>{p.display_name}</option>{/each}
              {#if !plans.some((p) => p.name === u.plan.name)}<option value={u.plan.name}>{u.plan.display_name}</option>{/if}
            </select>
          </td>
          <td>{u.deleted_at ? 'deleted' : u.status}</td>
          <td>{u.email_verified ? 'yes' : 'no'}</td>
          <td>{num(u.active_api_keys)}</td>
          <td>{when(u.last_login_at)}</td>
          <td class="actions">
            <button type="button" class="small {u.status === 'active' ? 'danger' : 'secondary'}" disabled={u.id === session.user?.id} onclick={() => toggleStatus(u)}>{u.status === 'active' ? 'Disable' : 'Enable'}</button>
            <button type="button" class="small secondary" onclick={() => revoke(u)}>Sign out</button>
            <button type="button" class="small secondary" onclick={() => reset(u)}>Reset link</button>
          </td>
        </tr>
      {:else}
        <tr><td colspan="9" class="muted">{busy ? 'Loading…' : 'No users match.'}</td></tr>
      {/each}
    </tbody>
  </table>
</div>
<LoadMore {more} {busy} onmore={() => load(false)} />
