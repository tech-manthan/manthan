// "Invite people" (row 45): one single-use invite locked to each address, or one link for anyone
// when no address is given. The links are shown once, here: the server keeps only a hint.
// An admin invite always needs an address and one use (R4-3).
// Sending the link by email from here needs the server to mail invites (request 128).
import { useEffect, useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { CreatedInvite, CreateInviteRequest, Role } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select, Textarea } from '../../components/ui/field';
import { useFlag } from '../settings/FlagSetting';
import { EXPIRY_OPTIONS, parseEmails } from './peopleText';

export function InviteDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const plansQ = useQuery({ queryKey: qk.plans, queryFn: () => ep.plans(), enabled: open });
  const defaultPlan = useFlag('plans.invited');
  const [emails, setEmails] = useState('');
  const [role, setRole] = useState<Role>('member');
  const [plan, setPlan] = useState('');
  const [expires, setExpires] = useState('7d');
  const [uses, setUses] = useState('1');
  const [err, setErr] = useState<string | null>(null);
  const [made, setMade] = useState<CreatedInvite[] | null>(null);

  useEffect(() => {
    if (!open) return;
    setEmails('');
    setRole('member');
    setExpires('7d');
    setUses('1');
    setErr(null);
    setMade(null);
  }, [open]);
  const planValue = plan || (typeof defaultPlan.data?.value === 'string' ? defaultPlan.data.value : '') || plansQ.data?.data[0]?.name || '';

  const create = useMutation({
    mutationFn: async (bodies: CreateInviteRequest[]) => {
      const out: CreatedInvite[] = [];
      for (const b of bodies) out.push(await ep.createInvite(b));
      return out;
    },
    onSuccess: (r) => {
      setMade(r);
      void qc.invalidateQueries({ queryKey: qk.invites });
    },
    onError: (e) => setErr(errorText(e)),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    const { emails: list, bad } = parseEmails(emails);
    if (bad.length) return setErr(`These are not email addresses: ${bad.join(', ')}`);
    if (role === 'admin' && list.length === 0) return setErr('An admin invite needs the person’s email address.');
    const n = Number(uses);
    if (list.length === 0 && (!Number.isInteger(n) || n < 1 || n > 1000)) return setErr('Uses is a whole number from 1 to 1000.');
    if (list.length > 50) return setErr('Invite at most 50 people at once.');
    setErr(null);
    const common = { role, ...(planValue ? { plan: planValue } : {}), expires_in: expires };
    create.mutate(list.length ? list.map((email) => ({ ...common, email, max_uses: 1 })) : [{ ...common, max_uses: n }]);
  }

  const count = parseEmails(emails).emails.length;
  return (
    <Dialog open={open} onClose={onClose} title="Invite people" description="Each person gets their own link. Links work once, for the address they were made for.">
      {made ? (
        <div className="invite-made">
          <p>Copy each link and send it to the person. You will not see these links again.</p>
          <ul className="link-list">
            {made.map((i) => (
              <li key={i.id}>
                <span>{i.email ?? `Anyone, ${i.max_uses} use${i.max_uses === 1 ? '' : 's'}`}</span>
                <code className="mono" data-testid="invite-url">
                  {i.url}
                </code>
                <CopyButton value={i.url} label={`Copy the link for ${i.email ?? 'anyone'}`} iconOnly />
              </li>
            ))}
          </ul>
          <div className="dlg-foot">
            <Button variant="primary" onClick={onClose}>
              Done
            </Button>
          </div>
        </div>
      ) : (
        <form className="form-grid" onSubmit={submit} noValidate>
          <Field label="Email addresses" hint="Separate them with commas or new lines. Leave empty for one link anyone can use." id="inv-emails" className="span-2">
            {(p) => <Textarea {...p} rows={3} value={emails} onChange={(e) => setEmails(e.target.value)} autoComplete="off" />}
          </Field>
          <Field label="Role" id="inv-role">
            {(p) => (
              <Select {...p} value={role} onChange={(e) => setRole(e.target.value as Role)}>
                <option value="member">Member</option>
                <option value="admin">Admin</option>
              </Select>
            )}
          </Field>
          <Field label="Plan" id="inv-plan">
            {(p) => (
              <Select {...p} value={planValue} onChange={(e) => setPlan(e.target.value)}>
                {(plansQ.data?.data ?? []).map((pl) => (
                  <option key={pl.id} value={pl.name}>
                    {pl.display_name}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <Field label="Links stop working after" id="inv-exp">
            {(p) => (
              <Select {...p} value={expires} onChange={(e) => setExpires(e.target.value)}>
                {EXPIRY_OPTIONS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          {count === 0 ? (
            <Field label="How many people can use the link" id="inv-uses">
              {(p) => <Input {...p} type="number" min={1} max={1000} value={uses} onChange={(e) => setUses(e.target.value)} disabled={role === 'admin'} />}
            </Field>
          ) : null}
          {err ? (
            <p className="hint error span-2" role="alert">
              {err}
            </p>
          ) : null}
          <div className="dlg-foot span-2">
            <Button variant="ghost" onClick={onClose}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={create.isPending}>
              {count > 1 ? `Make ${count} invite links` : 'Make an invite link'}
            </Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}
