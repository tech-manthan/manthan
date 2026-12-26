// /orgs/$orgId: the organisation's members. Admins add people by email, change roles up to
// their own (owners for owners) and remove people; anyone may leave. Viewers and members see
// the list only.
import { useEffect, useState, type FormEvent } from 'react';
import { useNavigate } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { UserPlus } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { OrgMember, OrgRole, Organization } from '../../lib/api/types';
import { when } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { Sec } from '../../app/shell/Section';
import { OrgFrame } from './OrgFrame';
import { ROLE_TEXT, SOURCE_TEXT, assignable, canManage, mayAssign, orgErrorText, roleLabel } from './orgText';

function AddMemberDialog({ org, open, onClose }: { org: Organization; open: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const roles = assignable(org.role, null);
  const [email, setEmail] = useState('');
  const [role, setRole] = useState<OrgRole>('member');
  const [err, setErr] = useState<string | null>(null);
  useEffect(() => {
    if (open) {
      setEmail('');
      setRole('member');
      setErr(null);
    }
  }, [open]);
  const add = useMutation({
    mutationFn: () => ep.addOrgMember(org.id, { email: email.trim(), role }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.orgMembers(org.id) });
      void qc.invalidateQueries({ queryKey: qk.org(org.id) });
      onClose();
    },
    onError: (e) => setErr(orgErrorText(e)),
  });
  function submit(e: FormEvent): void {
    e.preventDefault();
    if (!/^[^\s@]+@[^\s@]+$/.test(email.trim())) return setErr('Enter the email address of their account.');
    setErr(null);
    add.mutate();
  }
  return (
    <Dialog open={open} onClose={onClose} title={`Add someone to ${org.name}`} description="They need an account on this server already. They can use the organisation at once.">
      <form className="dlg-body" onSubmit={submit} noValidate aria-label="Add a member">
        <Field label="Email" id="om-email">
          {(p) => <Input {...p} type="email" autoComplete="off" value={email} onChange={(ev) => setEmail(ev.target.value)} />}
        </Field>
        <Field label="Role" id="om-role" hint={ROLE_TEXT[role].hint}>
          {(p) => (
            <Select {...p} value={role} onChange={(ev) => setRole(ev.target.value as OrgRole)}>
              {roles.map((r) => (
                <option key={r} value={r}>
                  {ROLE_TEXT[r].label}
                </option>
              ))}
            </Select>
          )}
        </Field>
        <Notice kind="error">{err}</Notice>
        <div className="dlg-foot">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={add.isPending}>
            {add.isPending ? 'Adding…' : 'Add to organisation'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function MembersBody({ org }: { org: Organization }) {
  const { user } = useSession();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const q = useQuery({ queryKey: qk.orgMembers(org.id), queryFn: () => ep.orgMembers(org.id, { limit: 200 }), retry: false });
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<OrgMember | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const manage = canManage(org.role);

  const setRole = useMutation({
    mutationFn: ({ m, role }: { m: OrgMember; role: OrgRole }) => ep.updateOrgMember(org.id, m.user_id, role),
    onSuccess: (m) => {
      setErr(null);
      setInfo(`${m.display_name || m.email} is now ${roleLabel(m.role).toLowerCase()}.`);
      void qc.invalidateQueries({ queryKey: qk.orgMembers(org.id) });
    },
    onError: (e) => {
      setInfo(null);
      setErr(orgErrorText(e));
    },
  });
  const remove = useMutation({
    mutationFn: (m: OrgMember) => ep.removeOrgMember(org.id, m.user_id),
    onSuccess: (_r, m) => {
      setRemoving(null);
      setErr(null);
      void qc.invalidateQueries({ queryKey: qk.org(org.id) });
      if (m.user_id === user?.id) {
        void qc.invalidateQueries({ queryKey: qk.myOrgs });
        void navigate({ to: '/orgs' });
        return;
      }
      setInfo(`${m.display_name || m.email} was removed. Their keys for this organisation stopped working.`);
      void qc.invalidateQueries({ queryKey: qk.orgMembers(org.id) });
    },
    onError: (e) => {
      setRemoving(null);
      setInfo(null);
      setErr(orgErrorText(e));
    },
  });

  const members = q.data?.data ?? [];
  return (
    <>
      <Notice kind="error">{err ?? (q.isError ? orgErrorText(q.error) : null)}</Notice>
      <Notice kind="success">{info}</Notice>
      <Sec
        title="Members"
        aside={
          manage ? (
            <Button variant="primary" size="sm" onClick={() => setAdding(true)}>
              <UserPlus className="ico" aria-hidden="true" />
              Add member
            </Button>
          ) : null
        }
        sub="Nobody can give a role above their own. Only owners make or remove owners."
      >
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Members of {org.name}</caption>
            <thead>
              <tr>
                <th scope="col">Person</th>
                <th scope="col">Role</th>
                <th scope="col">Joined</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {members.map((m) => {
                const self = m.user_id === user?.id;
                const choices = assignable(org.role, m.role);
                const canChange = !self && choices.length > 0 && choices.includes(m.role);
                const canRemove = self || mayAssign(org.role, m.role, m.role);
                const who = m.display_name || m.email;
                return (
                  <tr key={m.user_id} data-testid="member-row">
                    <td>
                      {who}
                      {self ? <span className="chip">You</span> : null}
                      <span className="lbl block">
                        {m.display_name ? `${m.email} · ` : ''}
                        {SOURCE_TEXT[m.source] ?? m.source}
                      </span>
                    </td>
                    <td>
                      {canChange ? (
                        <Select
                          aria-label={`Role of ${who}`}
                          value={m.role}
                          disabled={setRole.isPending}
                          onChange={(ev) => setRole.mutate({ m, role: ev.target.value as OrgRole })}
                        >
                          {choices.map((r) => (
                            <option key={r} value={r}>
                              {ROLE_TEXT[r].label}
                            </option>
                          ))}
                        </Select>
                      ) : (
                        roleLabel(m.role)
                      )}
                    </td>
                    <td>{when(m.joined_at)}</td>
                    <td className="actions">
                      {canRemove ? (
                        <Button size="sm" variant="ghost" aria-label={self ? `Leave ${org.name}` : `Remove ${who}`} onClick={() => setRemoving(m)}>
                          {self ? 'Leave' : 'Remove'}
                        </Button>
                      ) : null}
                    </td>
                  </tr>
                );
              })}
              {q.data && members.length === 0 ? (
                <tr>
                  <td colSpan={4} className="dim">
                    No members.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
        {q.data?.has_more ? <p className="lbl">Showing the first {members.length} members.</p> : null}
      </Sec>
      {manage ? <AddMemberDialog org={org} open={adding} onClose={() => setAdding(false)} /> : null}
      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        title={removing?.user_id === user?.id ? `Leave ${org.name}?` : `Remove ${removing?.display_name || removing?.email || ''}?`}
        description="Their teams in the organisation and their API keys for it end at once. What they made in it stays with the organisation. Their account and personal chats are not touched."
      >
        {removing ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={remove.isPending} onClick={() => remove.mutate(removing)}>
              {removing.user_id === user?.id ? 'Leave organisation' : 'Remove member'}
            </Button>
          </div>
        ) : null}
      </Dialog>
    </>
  );
}

export function OrgMembers() {
  return <OrgFrame>{(org) => <MembersBody org={org} />}</OrgFrame>;
}
