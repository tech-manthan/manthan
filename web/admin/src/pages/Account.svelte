<!-- /account: own profile, email verification, password change, API keys and invites. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { ApiError } from '../lib/api/client';
  import { ep } from '../lib/api/endpoints';
  import type { ApiKey, ApiKeyScope, CreatedApiKey, CreatedInvite, Invite, Priority } from '../lib/api/types';
  import { errorText, num, when } from '../lib/format';
  import { loc } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import Notice from '../components/Notice.svelte';
  import Secret from '../components/Secret.svelte';
  import LoadMore from '../components/LoadMore.svelte';

  const user = $derived(session.user);

  // Verification
  let verifyMsg = $state<string | null>(null);
  async function resend(): Promise<void> {
    try {
      await ep.resendVerification();
      verifyMsg = 'Sent. Check your inbox for the verification link.';
    } catch (e) {
      verifyMsg = errorText(e);
    }
  }

  // Password change
  let curPw = $state('');
  let newPw = $state('');
  let revokeKeys = $state(true);
  let pwMsg = $state<string | null>(null);
  let pwErr = $state<string | null>(null);
  async function changePassword(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    pwMsg = pwErr = null;
    try {
      await ep.changePassword({ current_password: curPw, new_password: newPw, revoke_api_keys: revokeKeys });
      curPw = newPw = '';
      pwMsg = revokeKeys
        ? 'Password changed. Other sessions were signed out and your API keys were revoked.'
        : 'Password changed. Other sessions were signed out.';
      if (revokeKeys) void loadKeys(true);
    } catch (err) {
      pwErr = errorText(err);
    }
  }

  // API keys
  let keys = $state<ApiKey[]>([]);
  let keysMore = $state(false);
  let keysCursor: string | null = null;
  let keysErr = $state<string | null>(null);
  let keyName = $state('');
  let keyScopes = $state<ApiKeyScope[]>(['inference', 'flags:read', 'me:read']);
  let keyDays = $state<number | null>(null);
  let keyPriority = $state<Priority>('interactive');
  let keyPassword = $state('');
  let needPassword = $state(false);
  let created = $state<CreatedApiKey | null>(null);
  let keyErr = $state<string | null>(null);
  let busy = $state(false);

  async function loadKeys(reset = false): Promise<void> {
    keysErr = null;
    try {
      const page = await ep.myKeys({ after: reset ? null : keysCursor });
      keys = reset ? page.data : [...keys, ...page.data];
      keysMore = !!page.has_more;
      keysCursor = page.last_id ?? null;
    } catch (e) {
      keysErr = errorText(e);
    }
  }

  async function createKey(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    keyErr = null;
    busy = true;
    try {
      created = await ep.createKey({
        name: keyName.trim(),
        scopes: keyScopes,
        priority: keyPriority,
        expires_in_days: keyDays ?? undefined,
        current_password: needPassword && keyPassword ? keyPassword : undefined,
      });
      keyName = keyPassword = '';
      needPassword = false;
      await loadKeys(true);
    } catch (err) {
      if (err instanceof ApiError && err.code === 'reauthentication_required') {
        needPassword = true;
        keyErr = 'For safety, enter your password again to create a key.';
      } else keyErr = errorText(err);
    } finally {
      busy = false;
    }
  }

  async function revokeKey(k: ApiKey): Promise<void> {
    if (!window.confirm(`Revoke the key "${k.name}" (${k.prefix})? Programs using it stop working.`)) return;
    try {
      await ep.revokeKey(k.id);
      await loadKeys(true);
    } catch (e) {
      keysErr = errorText(e);
    }
  }

  // Invites
  let invites = $state<Invite[]>([]);
  let invitesMore = $state(false);
  let invitesCursor: string | null = null;
  let invitesAllowed = $state(true);
  /** 403 email_not_verified: invites need a verified address, always (R4-3). */
  let invitesNeedVerify = $state(false);
  let invitesErr = $state<string | null>(null);
  let invEmail = $state('');
  let invUses = $state(1);
  let invExpires = $state('7d');
  let invNote = $state('');
  let createdInvite = $state<CreatedInvite | null>(null);

  async function loadInvites(reset = false): Promise<void> {
    invitesErr = null;
    try {
      const page = await ep.myInvites({ after: reset ? null : invitesCursor });
      invites = reset ? page.data : [...invites, ...page.data];
      invitesMore = !!page.has_more;
      invitesCursor = page.last_id ?? null;
    } catch (e) {
      if (e instanceof ApiError && e.code === 'invites_disabled') invitesAllowed = false;
      else if (e instanceof ApiError && e.code === 'email_not_verified') invitesNeedVerify = true;
      else invitesErr = errorText(e);
    }
  }

  async function createInvite(e: SubmitEvent): Promise<void> {
    e.preventDefault();
    invitesErr = null;
    try {
      createdInvite = await ep.createMyInvite({
        email: invEmail.trim() || undefined,
        max_uses: invUses,
        expires_in: invExpires.trim() || undefined,
        note: invNote.trim() || undefined,
      });
      invEmail = invNote = '';
      await loadInvites(true);
    } catch (err) {
      invitesErr = errorText(err);
    }
  }

  async function revokeInvite(i: Invite): Promise<void> {
    if (!window.confirm(`Revoke the invite ending in ${i.code_hint}?`)) return;
    try {
      await ep.revokeMyInvite(i.id);
      await loadInvites(true);
    } catch (e) {
      invitesErr = errorText(e);
    }
  }

  onMount(() => {
    // The record from the last token response may be stale (verification, plan changes).
    ep.me().then((u) => (session.user = u), () => {});
    void loadKeys(true);
    void loadInvites(true);
  });

  const scopeList: ApiKeyScope[] = ['inference', 'flags:read', 'me:read'];
</script>

<div class="page-head"><div><h1>Your account</h1><p>Your profile, API keys, invites and password.</p></div></div>
{#if user}
  {#if loc.query.get('welcome') === 'verify' && !user.email_verified}
    <Notice kind="success" text="Welcome! We sent you an email: open its link to verify your address." />
  {/if}
  <section aria-labelledby="h-profile">
    <h2 id="h-profile">Profile</h2>
    <dl class="facts">
      <dt>Email</dt>
      <dd>{user.email} {user.email_verified ? '(verified)' : '(not verified)'}</dd>
      <dt>Name</dt><dd>{user.display_name || '—'}</dd>
      <dt>Role</dt><dd>{user.role}</dd>
      <dt>Plan</dt>
      <dd>{user.plan.display_name} — {num(user.plan.rpm)} requests/min, {num(user.plan.tokens_per_day)} tokens/day</dd>
      <dt>Tokens today</dt><dd>{num(user.usage_today.total_tokens)}</dd>
      <dt>Prompt logging</dt>
      <dd>{user.prompt_logging ? 'On: the server logs your prompts' : 'Off'}</dd>
      <dt>Member since</dt><dd>{when(user.created_at)}</dd>
    </dl>
    {#if !user.email_verified}
      <button type="button" class="secondary" onclick={resend}>Resend verification email</button>
      <Notice text={verifyMsg} />
    {/if}
  </section>

  <section aria-labelledby="h-keys">
    <h2 id="h-keys">API keys</h2>
    {#if created}
      <Secret label="Your new API key" value={created.key} hint="This is the only time the key is shown. Store it somewhere safe." />
      <button type="button" class="secondary" onclick={() => (created = null)}>Done</button>
    {/if}
    <form onsubmit={createKey} class="inline-form">
      <div>
        <label for="key-name">Name</label>
        <input id="key-name" type="text" maxlength="100" required bind:value={keyName} />
      </div>
      <fieldset>
        <legend>Scopes</legend>
        {#each scopeList as s (s)}
          <label class="check"><input type="checkbox" value={s} bind:group={keyScopes} /> {s}</label>
        {/each}
      </fieldset>
      <div>
        <label for="key-days">Expires in days <span class="muted">(blank: server default)</span></label>
        <input id="key-days" type="number" min="0" bind:value={keyDays} />
      </div>
      <div>
        <label for="key-priority">Priority</label>
        <select id="key-priority" bind:value={keyPriority}>
          <option value="interactive">interactive</option>
          <option value="agent">agent</option>
          <option value="batch">batch</option>
        </select>
      </div>
      {#if needPassword}
        <div>
          <label for="key-password">Current password</label>
          <input id="key-password" type="password" autocomplete="current-password" required bind:value={keyPassword} />
        </div>
      {/if}
      <Notice kind="error" text={keyErr} />
      <button type="submit" disabled={busy}>Create key</button>
    </form>
    <Notice kind="error" text={keysErr} />
    <div class="table-wrap">
      <table>
        <caption class="sr-only">Your API keys</caption>
        <thead>
          <tr><th scope="col">Name</th><th scope="col">Prefix</th><th scope="col">Scopes</th><th scope="col">Created</th><th scope="col">Expires</th><th scope="col">Last used</th><th scope="col">State</th><th scope="col"><span class="sr-only">Actions</span></th></tr>
        </thead>
        <tbody>
          {#each keys as k (k.id)}
            <tr>
              <td>{k.name}</td>
              <td class="mono">{k.prefix}</td>
              <td>{k.scopes.join(', ')}</td>
              <td>{when(k.created_at)}</td>
              <td>{k.expires_at ? when(k.expires_at) : 'never'}</td>
              <td>{when(k.last_used_at)}</td>
              <td>{#if k.revoked_at}<span class="badge">Revoked</span>{:else}<span class="badge ok">Active</span>{/if}</td>
              <td>
                {#if !k.revoked_at}
                  <button type="button" class="danger small" onclick={() => revokeKey(k)} aria-label={`Revoke key ${k.name}`}>Revoke</button>
                {/if}
              </td>
            </tr>
          {:else}
            <tr><td colspan="8" class="empty">No keys yet.</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
    <LoadMore more={keysMore} onmore={() => loadKeys()} />
  </section>

  {#if invitesNeedVerify}
    <section aria-labelledby="h-invites">
      <h2 id="h-invites">Your invites</h2>
      <p data-testid="invites-need-verify">Verify your email address to invite people. Use the link in the verification email{user.email_verified ? '' : ', or resend it above'}.</p>
    </section>
  {:else if invitesAllowed}
    <section aria-labelledby="h-invites">
      <h2 id="h-invites">Your invites</h2>
      {#if createdInvite}
        <Secret label="Invite link" value={createdInvite.url} hint="Send this link to the person you invite. It is shown only once." />
        <button type="button" class="secondary" onclick={() => (createdInvite = null)}>Done</button>
      {/if}
      <form onsubmit={createInvite} class="inline-form">
        <div>
          <label for="inv-email">Lock to email <span class="muted">(optional)</span></label>
          <input id="inv-email" type="email" bind:value={invEmail} />
        </div>
        <div>
          <label for="inv-uses">Uses</label>
          <input id="inv-uses" type="number" min="1" required bind:value={invUses} />
        </div>
        <div>
          <label for="inv-exp">Expires in</label>
          <input id="inv-exp" type="text" placeholder="7d" bind:value={invExpires} />
        </div>
        <div>
          <label for="inv-note">Note <span class="muted">(optional)</span></label>
          <input id="inv-note" type="text" maxlength="500" bind:value={invNote} />
        </div>
        <button type="submit">Create invite</button>
      </form>
      <Notice kind="error" text={invitesErr} />
      <div class="table-wrap">
        <table>
          <caption class="sr-only">Your invites</caption>
          <thead>
            <tr><th scope="col">Code ends</th><th scope="col">Email</th><th scope="col" class="num">Uses</th><th scope="col">Expires</th><th scope="col">Status</th><th scope="col"><span class="sr-only">Actions</span></th></tr>
          </thead>
          <tbody>
            {#each invites as i (i.id)}
              <tr>
                <td class="mono">…{i.code_hint}</td>
                <td>{i.email ?? 'anyone'}</td>
                <td class="num">{i.uses_count} / {i.max_uses}</td>
                <td>{when(i.expires_at)}</td>
                <td>{i.status}</td>
                <td>
                  {#if i.status === 'active'}
                    <button type="button" class="danger small" onclick={() => revokeInvite(i)} aria-label={`Revoke invite ending ${i.code_hint}`}>Revoke</button>
                  {/if}
                </td>
              </tr>
            {:else}
              <tr><td colspan="6" class="empty">No invites yet.</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
      <LoadMore more={invitesMore} onmore={() => loadInvites()} />
    </section>
  {/if}

  <section aria-labelledby="h-password">
    <h2 id="h-password">Change password</h2>
    <form onsubmit={changePassword}>
      <label for="cp-cur">Current password</label>
      <input id="cp-cur" type="password" autocomplete="current-password" required bind:value={curPw} />
      <label for="cp-new">New password</label>
      <input id="cp-new" type="password" autocomplete="new-password" required bind:value={newPw} />
      <label class="check"><input type="checkbox" bind:checked={revokeKeys} /> Also revoke all my API keys</label>
      <Notice kind="error" text={pwErr} />
      <Notice kind="success" text={pwMsg} />
      <button type="submit">Change password</button>
    </form>
  </section>
{/if}
