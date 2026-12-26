// /orgs/$orgId/settings: name, short name, the second-step rule and the monthly budget (admins),
// and deleting the organisation (owners).
import { useEffect, useState, type FormEvent } from 'react';
import { useNavigate } from '@tanstack/react-router';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { Organization, UpdateOrganization } from '../../lib/api/types';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow } from '../../components/ui/checkbox';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { Sec } from '../../app/shell/Section';
import { OrgFrame } from './OrgFrame';
import { atLeast, canManage, orgErrorText, validSlug } from './orgText';

function SettingsBody({ org }: { org: Organization }) {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [name, setName] = useState(org.name);
  const [slug, setSlug] = useState(org.slug);
  const [mfa, setMfa] = useState(org.require_mfa);
  const [budget, setBudget] = useState(String(org.budget_tokens_per_month));
  const [alert, setAlert] = useState(String(org.budget_alert_percent));
  const [err, setErr] = useState<[string | null, string] | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [confirm, setConfirm] = useState('');
  useEffect(() => {
    setName(org.name);
    setSlug(org.slug);
    setMfa(org.require_mfa);
    setBudget(String(org.budget_tokens_per_month));
    setAlert(String(org.budget_alert_percent));
  }, [org]);

  const save = useMutation({
    mutationFn: (body: UpdateOrganization) => ep.updateOrg(org.id, body),
    onSuccess: (o) => {
      setErr(null);
      setInfo('Saved.');
      qc.setQueryData(qk.org(org.id), o);
      void qc.invalidateQueries({ queryKey: qk.myOrgs });
    },
    onError: (e) => {
      setInfo(null);
      setErr([e instanceof ApiError ? e.param : null, orgErrorText(e)]);
    },
  });
  const del = useMutation({
    mutationFn: () => ep.deleteOrg(org.id),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.myOrgs });
      void qc.invalidateQueries({ queryKey: qk.orgs });
      void navigate({ to: '/orgs' });
    },
    onError: (e) => {
      setDeleting(false);
      setErr([null, orgErrorText(e)]);
    },
  });

  if (!canManage(org.role)) return <Notice kind="info">Only owners and admins of the organisation change its settings.</Notice>;

  function submit(e: FormEvent): void {
    e.preventDefault();
    setInfo(null);
    if (!name.trim()) return setErr(['name', 'Give the organisation a name.']);
    if (!validSlug(slug.trim())) return setErr(['slug', 'The short name is 2 to 40 lowercase letters, digits and dashes.']);
    const b = Number(budget);
    if (!Number.isInteger(b) || b < 0) return setErr(['budget_tokens_per_month', 'The budget is a whole number of tokens, 0 for none.']);
    const a = Number(alert);
    if (!Number.isInteger(a) || a < 1 || a > 100) return setErr(['budget_alert_percent', 'Between 1 and 100.']);
    const body: UpdateOrganization = {};
    if (name.trim() !== org.name) body.name = name.trim();
    if (slug.trim() !== org.slug) body.slug = slug.trim();
    if (mfa !== org.require_mfa) body.require_mfa = mfa;
    if (b !== org.budget_tokens_per_month) body.budget_tokens_per_month = b;
    if (a !== org.budget_alert_percent) body.budget_alert_percent = a;
    setErr(null);
    if (Object.keys(body).length === 0) return setInfo('Nothing changed.');
    save.mutate(body);
  }
  const e = (k: string) => (err && err[0] === k ? err[1] : null);
  const general = err && !['name', 'slug', 'budget_tokens_per_month', 'budget_alert_percent'].includes(err[0] ?? '') ? err[1] : null;

  return (
    <>
      <Notice kind="error">{general}</Notice>
      <Notice kind="success">{info}</Notice>
      <Sec title="Organisation">
        <form className="form-grid" onSubmit={submit} noValidate aria-label="Organisation settings">
          <Field label="Name" id="os-name" error={e('name')}>
            {(p) => <Input {...p} maxLength={80} value={name} onChange={(ev) => setName(ev.target.value)} />}
          </Field>
          <Field label="Short name" id="os-slug" error={e('slug')}>
            {(p) => <Input {...p} className="mono" autoComplete="off" value={slug} onChange={(ev) => setSlug(ev.target.value)} />}
          </Field>
          <Field label="Monthly token budget" id="os-budget" hint="0 for none. Enforced while the flag orgs.budgets.enabled is on." error={e('budget_tokens_per_month')}>
            {(p) => <Input {...p} type="number" min={0} value={budget} onChange={(ev) => setBudget(ev.target.value)} />}
          </Field>
          <Field label="Email owners at this percentage" id="os-alert" error={e('budget_alert_percent')}>
            {(p) => <Input {...p} type="number" min={1} max={100} value={alert} onChange={(ev) => setAlert(ev.target.value)} />}
          </Field>
          <div className="span-2">
            <CheckRow checked={mfa} onCheckedChange={setMfa}>
              Members must use a second sign-in step
            </CheckRow>
          </div>
          <div className="dlg-foot span-2">
            <Button type="submit" variant="primary" disabled={save.isPending}>
              {save.isPending ? 'Saving…' : 'Save settings'}
            </Button>
          </div>
        </form>
      </Sec>
      {atLeast(org.role, 'owner') ? (
        <Sec title="Delete the organisation" sub="It disappears at once, with its teams, API keys and SCIM tokens. Usage records stay.">
          <Button variant="danger" onClick={() => setDeleting(true)}>
            Delete organisation
          </Button>
        </Sec>
      ) : null}
      <Dialog
        open={deleting}
        onClose={() => {
          setDeleting(false);
          setConfirm('');
        }}
        title={`Delete ${org.name}?`}
        description="This cannot be undone from the console."
      >
        <form
          className="dlg-body"
          aria-label="Delete organisation"
          onSubmit={(ev) => {
            ev.preventDefault();
            if (confirm === org.slug) del.mutate();
          }}
        >
          <Field label={`Type ${org.slug} to confirm`} id="os-confirm">
            {(p) => <Input {...p} className="mono" autoComplete="off" value={confirm} onChange={(ev) => setConfirm(ev.target.value)} />}
          </Field>
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setDeleting(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="danger" disabled={confirm !== org.slug || del.isPending}>
              Delete organisation
            </Button>
          </div>
        </form>
      </Dialog>
    </>
  );
}

export function OrgSettings() {
  return <OrgFrame>{(org) => <SettingsBody org={org} />}</OrgFrame>;
}
