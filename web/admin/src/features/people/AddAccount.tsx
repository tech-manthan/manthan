// "Add an account" (row 36): makes the account directly, without an invite. The person sets their
// own password through a reset link (no password is typed or shown here).
import { useEffect, useState, type FormEvent } from 'react';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { CreateUserRequest, Plan, Role } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { parseEmails } from './peopleText';

export function AddAccountDialog({ open, onClose, plans }: { open: boolean; onClose: () => void; plans: Plan[] }) {
  const qc = useQueryClient();
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [role, setRole] = useState<Role>('member');
  const [plan, setPlan] = useState('');
  const [sendReset, setSendReset] = useState(true);
  const [verified, setVerified] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setEmail('');
    setName('');
    setRole('member');
    setPlan('');
    setSendReset(true);
    setVerified(false);
    setErr(null);
  }, [open]);

  const create = useMutation({
    mutationFn: (b: CreateUserRequest) => ep.createUser(b),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.users });
      onClose();
    },
    onError: (e) => setErr(errorText(e)),
  });

  const planValue = plan || plans[0]?.name || '';
  function submit(e: FormEvent): void {
    e.preventDefault();
    const { emails } = parseEmails(email);
    if (emails.length !== 1 || emails[0] !== email.trim()) return setErr('Enter one email address.');
    setErr(null);
    create.mutate({
      email: email.trim(),
      ...(name.trim() ? { display_name: name.trim() } : {}),
      role,
      ...(planValue ? { plan: planValue } : {}),
      send_reset_link: sendReset,
      email_verified: verified,
    });
  }

  return (
    <Dialog open={open} onClose={onClose} title="Add an account" description="For someone who should not need an invite link. They choose their password from the reset link.">
      <form className="form-grid" onSubmit={submit} noValidate>
        <Field label="Email address" id="cu-email">
          {(p) => <Input {...p} type="email" value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="off" />}
        </Field>
        <Field label="Name (optional)" id="cu-name">
          {(p) => <Input {...p} value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />}
        </Field>
        <Field label="Role" id="cu-role">
          {(p) => (
            <Select {...p} value={role} onChange={(e) => setRole(e.target.value as Role)}>
              <option value="member">Member</option>
              <option value="admin">Admin</option>
            </Select>
          )}
        </Field>
        <Field label="Plan" id="cu-plan">
          {(p) => (
            <Select {...p} value={planValue} onChange={(e) => setPlan(e.target.value)}>
              {plans.map((pl) => (
                <option key={pl.id} value={pl.name}>
                  {pl.display_name}
                </option>
              ))}
            </Select>
          )}
        </Field>
        <label className="check span-2">
          <input type="checkbox" checked={sendReset} onChange={(e) => setSendReset(e.target.checked)} />
          <span>Email them a link to choose a password</span>
        </label>
        <label className="check span-2">
          <input type="checkbox" checked={verified} onChange={(e) => setVerified(e.target.checked)} />
          <span>I know this address is theirs (mark it as confirmed)</span>
        </label>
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
            Add account
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
