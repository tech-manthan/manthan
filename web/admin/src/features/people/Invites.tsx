// /admin/people/invites: who can make an account (the sign-up flags), invite links (rows 44–47)
// and the waitlist (rows 48–50). Links are shown in full only when made; the list has a hint.
import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { Invite, InviteStatus, WaitlistEntry } from '../../lib/api/types';
import { errorText, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PeopleFrame, Sec } from '../../app/shell/Section';
import { FlagSetting } from '../settings/FlagSetting';
import { InviteDialog } from './InviteDialog';
import { inviteStatusText } from './peopleText';

export const SIGNUP_MODES = [
  { value: 'invite_only', label: 'Invite only', hint: 'People need a link from an admin' },
  { value: 'open', label: 'Open', hint: 'Anyone who can reach the server, or only the email domains below' },
  { value: 'approval', label: 'Ask to join', hint: 'Anyone can ask; an admin approves each person' },
  { value: 'closed', label: 'Closed', hint: 'No new accounts, not even with a link' },
];

type Decide = { entry: WaitlistEntry; kind: 'approve' | 'deny' } | null;

export function Invites() {
  const qc = useQueryClient();
  const [inviting, setInviting] = useState(false);
  const [status, setStatus] = useState<InviteStatus | ''>('active');
  const [revoking, setRevoking] = useState<Invite | null>(null);
  const [decide, setDecide] = useState<Decide>(null);
  const [note, setNote] = useState('');
  const [plan, setPlan] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const now = Math.floor(Date.now() / 1000);

  const invitesQ = useQuery({ queryKey: [...qk.invites, status], queryFn: () => ep.invites({ ...(status ? { status } : {}), limit: 100 }) });
  const waitQ = useQuery({ queryKey: [...qk.waitlist, 'pending'], queryFn: () => ep.waitlist({ status: 'pending', limit: 100 }) });
  const plansQ = useQuery({ queryKey: qk.plans, queryFn: () => ep.plans() });

  const revoke = useMutation({
    mutationFn: (i: Invite) => ep.revokeInvite(i.id),
    onSuccess: () => {
      setRevoking(null);
      void qc.invalidateQueries({ queryKey: qk.invites });
    },
    onError: (e) => {
      setRevoking(null);
      setErr(errorText(e));
    },
  });
  const decideM = useMutation({
    mutationFn: (d: NonNullable<Decide>) =>
      d.kind === 'approve' ? ep.approveWaitlist(d.entry.id, { ...(plan ? { plan } : {}), ...(note.trim() ? { note: note.trim() } : {}) }) : ep.denyWaitlist(d.entry.id, note.trim()),
    onSuccess: (_r, d) => {
      setDecide(null);
      setInfo(d.kind === 'approve' ? `${d.entry.email} gets an invite by email.` : `${d.entry.email} was turned down. No email is sent.`);
      void qc.invalidateQueries({ queryKey: qk.waitlist });
      void qc.invalidateQueries({ queryKey: qk.invites });
    },
    onError: (e) => {
      setDecide(null);
      setErr(errorText(e));
    },
  });

  const open = (entry: WaitlistEntry, kind: 'approve' | 'deny') => {
    setNote('');
    setPlan('');
    setDecide({ entry, kind });
  };

  const invites = invitesQ.data?.data ?? [];
  const waiting = waitQ.data?.data ?? [];

  return (
    <PeopleFrame
      actions={
        <Button variant="primary" onClick={() => setInviting(true)}>
          <Plus className="ico" aria-hidden="true" />
          Make an invite link
        </Button>
      }
    >
      <Notice kind="error">{err}</Notice>
      <Notice kind="success">{info}</Notice>
      <Sec title="Who can make an account" sub="Changes apply to new sign-ups straight away. People who already have an account keep it.">
        <FlagSetting flagKey="auth.signup.mode" label="Sign-up mode" options={SIGNUP_MODES} />
        <FlagSetting flagKey="auth.signup.email_domains_allow" label="Only allow these email domains" hint="Used by every mode, invites included. Leave it empty to allow any address." />
        <FlagSetting flagKey="auth.waitlist.enabled" label="Let people ask to join while sign-up is invite only or closed" />
        <FlagSetting flagKey="auth.invites.enabled" label="Invite links work" />
      </Sec>

      <Sec
        title="Invite links"
        aside={
          <Field label="Show" id="inv-status" className="compact">
            {(p) => (
              <Select {...p} value={status} onChange={(e) => setStatus(e.target.value as InviteStatus | '')}>
                <option value="active">Working</option>
                <option value="used_up">Used up</option>
                <option value="expired">Expired</option>
                <option value="revoked">Revoked</option>
                <option value="">All</option>
              </Select>
            )}
          </Field>
        }
      >
        <Notice kind="error">{invitesQ.isError ? errorText(invitesQ.error) : null}</Notice>
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Invite links</caption>
            <thead>
              <tr>
                <th scope="col">Link</th>
                <th scope="col">For</th>
                <th scope="col">Role, plan</th>
                <th scope="col">Used</th>
                <th scope="col">Expires</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {invites.map((i) => (
                <tr key={i.id} className={i.status === 'active' ? undefined : 'dim'} data-testid="invite-row">
                  <td className="mono">…{i.code_hint}</td>
                  <td>
                    {i.email ?? 'Anyone with the link'}
                    {i.note ? <span className="lbl block">{i.note}</span> : null}
                  </td>
                  <td>
                    {i.role === 'admin' ? 'Admin' : 'Member'}, {i.plan}
                  </td>
                  <td className="mono">
                    {i.uses_count} of {i.max_uses}
                  </td>
                  <td>{inviteStatusText(i, now)}</td>
                  <td className="actions">
                    {i.status === 'active' ? (
                      <Button size="sm" variant="ghost" onClick={() => setRevoking(i)} aria-label={`Revoke invite …${i.code_hint}`}>
                        Revoke
                      </Button>
                    ) : null}
                  </td>
                </tr>
              ))}
              {invitesQ.data && invites.length === 0 ? (
                <tr>
                  <td colSpan={6} className="dim">
                    No invite links here.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
        <p className="lbl">The full link is shown once, when it is made. Make a new one if it was lost.</p>
      </Sec>

      <Sec title="Waitlist" aside={waiting.length ? <span className="chip">{waiting.length} waiting</span> : null} sub="People who asked to join from the sign-in page.">
        <Notice kind="error">{waitQ.isError ? errorText(waitQ.error) : null}</Notice>
        {waitQ.data && waiting.length === 0 ? (
          <p className="lbl">Nobody is waiting.</p>
        ) : (
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">Waitlist</caption>
              <thead>
                <tr>
                  <th scope="col">Email</th>
                  <th scope="col">Asked</th>
                  <th scope="col">Their note</th>
                  <th scope="col" className="actions">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {waiting.map((w) => (
                  <tr key={w.id} data-testid="waitlist-row">
                    <td>
                      {w.email}
                      {w.display_name ? <span className="lbl block">{w.display_name}</span> : null}
                    </td>
                    <td>{when(w.created_at)}</td>
                    <td>{w.message ? `“${w.message}”` : <span className="lbl">No note</span>}</td>
                    <td className="actions">
                      <div className="row-gap end">
                        <Button size="sm" variant="ghost" onClick={() => open(w, 'deny')} aria-label={`Turn down ${w.email}`}>
                          Turn down
                        </Button>
                        <Button size="sm" variant="primary" onClick={() => open(w, 'approve')} aria-label={`Let ${w.email} in`}>
                          Let them in
                        </Button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Sec>

      <InviteDialog open={inviting} onClose={() => setInviting(false)} />
      <Dialog open={revoking !== null} onClose={() => setRevoking(null)} title="Revoke this invite?" description="The link stops working straight away. Accounts already made with it stay.">
        {revoking ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setRevoking(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={revoke.isPending} onClick={() => revoke.mutate(revoking)}>
              Revoke invite
            </Button>
          </div>
        ) : null}
      </Dialog>
      <Dialog
        open={decide !== null}
        onClose={() => setDecide(null)}
        title={decide?.kind === 'approve' ? `Let ${decide.entry.email} in?` : `Turn down ${decide?.entry.email ?? ''}?`}
        description={decide?.kind === 'approve' ? 'They get a single-use invite by email, for their address only.' : 'No email is sent.'}
      >
        {decide ? (
          <form
            className="form-grid"
            onSubmit={(e) => {
              e.preventDefault();
              decideM.mutate(decide);
            }}
          >
            {decide.kind === 'approve' ? (
              <Field label="Plan" id="wl-plan">
                {(p) => (
                  <Select {...p} value={plan} onChange={(e) => setPlan(e.target.value)}>
                    <option value="">The default plan for new people</option>
                    {(plansQ.data?.data ?? []).map((pl) => (
                      <option key={pl.id} value={pl.name}>
                        {pl.display_name}
                      </option>
                    ))}
                  </Select>
                )}
              </Field>
            ) : null}
            <Field label="Note for the audit log (optional)" id="wl-note">
              {(p) => <Input {...p} value={note} onChange={(e) => setNote(e.target.value)} />}
            </Field>
            <div className="dlg-foot span-2">
              <Button variant="ghost" onClick={() => setDecide(null)}>
                Cancel
              </Button>
              <Button type="submit" variant={decide.kind === 'approve' ? 'primary' : 'danger'} disabled={decideM.isPending}>
                {decide.kind === 'approve' ? 'Let them in' : 'Turn down'}
              </Button>
            </div>
          </form>
        ) : null}
      </Dialog>
    </PeopleFrame>
  );
}
