// One person's details in a drawer (native <dialog>): role and plan (saved together with one
// PATCH), today's use against the plan, and the account actions: password reset link, sign out
// of every device, revoke their keys, disable or enable, delete, remove personal data.
import { useEffect, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { AdminUser, Plan, Role } from '../../lib/api/types';
import { errorText, num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { initials, userChanges } from './peopleText';

type Confirm = 'delete' | 'anonymise' | 'keys' | null;

const LAST_ADMIN = 'A server always keeps at least one active admin, and you cannot remove or demote yourself here.';

export function PersonDrawer({ person, plans, onClose, onChanged }: { person: AdminUser | null; plans: Plan[]; onClose: () => void; onChanged: (u: AdminUser) => void }) {
  const qc = useQueryClient();
  const { user: me } = useSession();
  const [role, setRole] = useState<Role>('member');
  const [plan, setPlan] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<Confirm>(null);
  const [typed, setTyped] = useState('');

  useEffect(() => {
    if (!person) return;
    setRole(person.role);
    setPlan(person.plan.name);
    setErr(null);
    setInfo(null);
    setConfirm(null);
    setTyped('');
  }, [person?.id]); // reset when another person opens

  const keysQ = useQuery({ queryKey: [...qk.users, person?.id, 'keys'], queryFn: () => ep.userKeys(person!.id, { limit: 200 }), enabled: !!person });
  const activeKeys = (keysQ.data?.data ?? []).filter((k) => !k.revoked_at && (k.expires_at === null || k.expires_at * 1000 > Date.now()));

  const refresh = () => void qc.invalidateQueries({ queryKey: qk.users });
  const fail = (e: unknown) => {
    const m = errorText(e);
    setErr(/last|yourself/i.test(m) ? `${m} ${LAST_ADMIN}` : m);
  };
  const run = useMutation({
    mutationFn: async (what: 'save' | 'reset' | 'sessions' | 'keys' | 'disable' | 'enable' | 'delete' | 'anonymise' | 'verify') => {
      const id = person!.id;
      switch (what) {
        case 'save': return { what, user: await ep.updateUser(id, userChanges({ role: person!.role, plan: person!.plan.name }, { role, plan })) };
        case 'verify': return { what, user: await ep.updateUser(id, { email_verified: true }) };
        case 'disable': return { what, user: await ep.updateUser(id, { status: 'disabled' }) };
        case 'enable': return { what, user: await ep.updateUser(id, { status: 'active' }) };
        case 'reset': await ep.sendPasswordReset(id); return { what };
        case 'sessions': return { what, n: (await ep.revokeSessions(id)).revoked };
        case 'keys': for (const k of activeKeys) await ep.adminRevokeKey(k.id); return { what, n: activeKeys.length };
        case 'delete': await ep.deleteUser(id); return { what };
        case 'anonymise': await ep.anonymiseUser(id); return { what };
      }
    },
    onMutate: () => {
      setErr(null);
      setInfo(null);
    },
    onSuccess: (r) => {
      setConfirm(null);
      refresh();
      if ('user' in r && r.user) onChanged(r.user);
      if (r.what === 'reset') setInfo('A password reset link is on its way to their address.');
      if (r.what === 'sessions') setInfo(`Signed out of ${num(r.n ?? 0)} session${r.n === 1 ? '' : 's'}.`);
      if (r.what === 'keys') {
        setInfo(`Revoked ${num(r.n ?? 0)} key${r.n === 1 ? '' : 's'}.`);
        void keysQ.refetch();
      }
      if (r.what === 'save') setInfo('Saved. Changing the role signs them out everywhere.');
      if (r.what === 'delete' || r.what === 'anonymise') onClose();
    },
    onError: (e) => {
      setConfirm(null);
      fail(e);
    },
  });

  if (!person) return <Dialog open={false} onClose={onClose} variant="drawer" title="Person">{null}</Dialog>;
  const self = person.id === me?.id;
  const changes = userChanges({ role: person.role, plan: person.plan.name }, { role, plan });
  const lim = person.plan.tokens_per_day;
  const used = person.usage_today.total_tokens;

  return (
    <Dialog open onClose={onClose} variant="drawer" title={person.display_name || person.email} description={`${person.email} · joined ${when(person.created_at)}`}>
      <div className="drawer-body">
        <div className="row-gap">
          <span className="avatar" aria-hidden="true">
            {initials(person.display_name, person.email)}
          </span>
          <span className="chip">{person.status === 'active' ? 'Active' : 'Disabled'}</span>
          <span className="chip">{person.email_verified ? 'Email confirmed' : 'Email not confirmed'}</span>
          <span className="chip">
            {num(person.active_api_keys)} key{person.active_api_keys === 1 ? '' : 's'}
          </span>
          {self ? <span className="chip">You</span> : null}
        </div>
        <Notice kind="error">{err}</Notice>
        <Notice kind="success">{info}</Notice>
        <div className="form-grid">
          <Field label="Role" id="pd-role">
            {(p) => (
              <Select {...p} aria-label={`Role of ${person.email}`} value={role} onChange={(e) => setRole(e.target.value as Role)} disabled={self}>
                <option value="member">Member</option>
                <option value="admin">Admin</option>
              </Select>
            )}
          </Field>
          <Field label="Plan" id="pd-plan">
            {(p) => (
              <Select {...p} aria-label={`Plan of ${person.email}`} value={plan} onChange={(e) => setPlan(e.target.value)}>
                {plans.map((pl) => (
                  <option key={pl.id} value={pl.name}>
                    {pl.display_name}
                  </option>
                ))}
                {plans.some((pl) => pl.name === person.plan.name) ? null : <option value={person.plan.name}>{person.plan.display_name}</option>}
              </Select>
            )}
          </Field>
          <div className="span-2 row-gap">
            <Button variant="primary" disabled={run.isPending || Object.keys(changes).length === 0} onClick={() => run.mutate('save')}>
              Save
            </Button>
          </div>
        </div>
        <dl className="readout two">
          <div>
            <dd className="mono">{num(used)}</dd>
            <dt>tokens today{lim ? `, of ${num(lim)}` : ''}</dt>
          </div>
          <div>
            <dd className="mono">{when(person.last_login_at)}</dd>
            <dt>last signed in</dt>
          </div>
        </dl>
        <div className="drawer-actions">
          {!person.email_verified ? (
            <Button onClick={() => run.mutate('verify')} disabled={run.isPending}>
              Mark the email as confirmed
            </Button>
          ) : null}
          <Button onClick={() => run.mutate('reset')} disabled={run.isPending}>
            Send a password reset link
          </Button>
          <Button onClick={() => run.mutate('sessions')} disabled={run.isPending}>
            Sign out of every device
          </Button>
          <Button onClick={() => setConfirm('keys')} disabled={run.isPending || activeKeys.length === 0}>
            Revoke all {activeKeys.length} key{activeKeys.length === 1 ? '' : 's'}
          </Button>
          {person.status === 'active' ? (
            <Button variant="danger" onClick={() => run.mutate('disable')} disabled={run.isPending || self}>
              Disable account
            </Button>
          ) : (
            <Button onClick={() => run.mutate('enable')} disabled={run.isPending}>
              Turn the account back on
            </Button>
          )}
          <p className="lbl">Disabled people can’t sign in and their keys stop working. You can turn it back on later.</p>
          <Button variant="danger" onClick={() => setConfirm('delete')} disabled={run.isPending || self} aria-label={`Delete ${person.email}`}>
            Delete account
          </Button>
          <Button variant="ghost" onClick={() => setConfirm('anonymise')} disabled={run.isPending || self}>
            Remove their personal data
          </Button>
        </div>

        {confirm === 'keys' ? (
          <div className="confirm" role="group" aria-label="Confirm revoking keys">
            <p>Revoke all {activeKeys.length} of their keys? Apps using them stop working straight away.</p>
            <div className="row-gap">
              <Button variant="ghost" onClick={() => setConfirm(null)}>
                Cancel
              </Button>
              <Button variant="danger" onClick={() => run.mutate('keys')}>
                Revoke keys
              </Button>
            </div>
          </div>
        ) : null}
        {confirm === 'delete' ? (
          <div className="confirm" role="group" aria-label="Confirm deleting the account">
            <p>Delete {person.email}? They are signed out and their keys are revoked. Their usage history stays.</p>
            <div className="row-gap">
              <Button variant="ghost" onClick={() => setConfirm(null)}>
                Cancel
              </Button>
              <Button variant="danger" onClick={() => run.mutate('delete')}>
                Delete account
              </Button>
            </div>
          </div>
        ) : null}
        {confirm === 'anonymise' ? (
          <div className="confirm" role="group" aria-label="Confirm removing personal data">
            <p>
              This removes the email, name and password of <strong>{person.email}</strong> for good. It cannot be undone. Type the address to confirm.
            </p>
            <Field label="Their email address" id="pd-typed">
              {(p) => <Input {...p} value={typed} onChange={(e) => setTyped(e.target.value)} autoComplete="off" />}
            </Field>
            <div className="row-gap">
              <Button variant="ghost" onClick={() => setConfirm(null)}>
                Cancel
              </Button>
              <Button variant="danger" disabled={typed.trim().toLowerCase() !== person.email.toLowerCase()} onClick={() => run.mutate('anonymise')}>
                Remove personal data
              </Button>
            </div>
          </div>
        ) : null}
      </div>
    </Dialog>
  );
}
