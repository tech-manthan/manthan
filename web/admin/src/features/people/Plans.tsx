// /admin/people/plans: plans side by side (rows 61–65), create, edit and delete, and which plan
// new people get (`plans.invited`, `plans.open_signup`).
// Not in the API yet (request 128): per-person exceptions, keys per person per plan, queueing at the limit.
import { useEffect, useState, type FormEvent, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CreatePlanRequest, Plan, PlanFields, Priority } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { qk } from '../../lib/query';
import { validPlanName } from '../../lib/validate';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PeopleFrame, Sec } from '../../app/shell/Section';
import { FlagSetting } from '../settings/FlagSetting';
import { compact } from '../overview/summary';

// 0 blocks model requests for that limit (db-schema.md § plans); it never means unlimited.
const unlimited = (n: number, unit = '') => (n <= 0 ? 'None' : `${compact(n)}${unit}`);

const ROWS: { label: string; cell: (p: Plan) => ReactNode }[] = [
  { label: 'Requests a minute', cell: (p) => unlimited(p.rpm) },
  { label: 'Tokens a day', cell: (p) => unlimited(p.tokens_per_day) },
  { label: 'Longest answer', cell: (p) => unlimited(p.max_output_tokens, ' tokens') },
  { label: 'Longest conversation', cell: (p) => unlimited(p.max_context, ' tokens') },
  { label: 'Requests at once', cell: (p) => unlimited(p.concurrent_streams) },
  { label: 'Models', cell: (p) => (p.allowed_models.includes('*') ? 'All models' : p.allowed_models.join(', ') || 'None') },
  { label: 'Highest priority', cell: (p) => p.priority_max },
  { label: 'People on it', cell: (p) => (p.users_count === undefined ? '–' : num(p.users_count)) },
];

interface Form {
  name: string;
  display_name: string;
  description: string;
  rpm: string;
  tokens_per_day: string;
  concurrent_streams: string;
  max_context: string;
  max_output_tokens: string;
  allowed_models: string;
  priority_max: Priority;
}

const blank: Form = {
  name: '', display_name: '', description: '', rpm: '60', tokens_per_day: '500000', concurrent_streams: '2', max_context: '8192',
  max_output_tokens: '2048', allowed_models: '*', priority_max: 'interactive',
};

const fromPlan = (p: Plan): Form => ({
  name: p.name, display_name: p.display_name, description: p.description ?? '', rpm: String(p.rpm), tokens_per_day: String(p.tokens_per_day),
  concurrent_streams: String(p.concurrent_streams), max_context: String(p.max_context), max_output_tokens: String(p.max_output_tokens),
  allowed_models: p.allowed_models.join(', '), priority_max: p.priority_max,
});

function PlanDialog({ editing, open, onClose }: { editing: Plan | null; open: boolean; onClose: () => void }) {
  const qc = useQueryClient();
  const [f, setF] = useState<Form>(blank);
  const [err, setErr] = useState<[string | null, string] | null>(null);
  useEffect(() => {
    if (open) {
      setF(editing ? fromPlan(editing) : blank);
      setErr(null);
    }
  }, [open, editing]);
  const set = (k: keyof Form) => (e: { target: { value: string } }) => setF((o) => ({ ...o, [k]: e.target.value }));

  const save = useMutation({
    mutationFn: (body: PlanFields & { name?: string }) => (editing ? ep.updatePlan(editing.id, body) : ep.createPlan(body as CreatePlanRequest)),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.plans });
      onClose();
    },
    onError: (e) => setErr([e instanceof ApiError ? e.param : null, errorText(e)]),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    if (!editing && !validPlanName(f.name.trim())) return setErr(['name', 'Plan names are lowercase letters, digits, "-" and "_".']);
    if (!f.display_name.trim()) return setErr(['display_name', 'Give the plan a name people will see.']);
    const ints: (keyof Form)[] = ['rpm', 'tokens_per_day', 'concurrent_streams', 'max_context', 'max_output_tokens'];
    for (const k of ints) {
      const v = Number(f[k]);
      if (!Number.isInteger(v) || v < 0) return setErr([k, 'Limits are whole numbers, 0 or more.']);
    }
    const models = f.allowed_models.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);
    setErr(null);
    save.mutate({
      ...(editing ? {} : { name: f.name.trim() }),
      display_name: f.display_name.trim(),
      ...(f.description.trim() ? { description: f.description.trim() } : {}),
      rpm: Number(f.rpm),
      tokens_per_day: Number(f.tokens_per_day),
      concurrent_streams: Number(f.concurrent_streams),
      max_context: Number(f.max_context),
      max_output_tokens: Number(f.max_output_tokens),
      allowed_models: models,
      priority_max: f.priority_max,
    });
  }

  const e = (k: string) => (err && err[0] === k ? err[1] : null);
  return (
    <Dialog open={open} onClose={onClose} wide title={editing ? `Edit ${editing.display_name}` : 'New plan'} description="Changes apply from the next request.">
      <form className="form-grid" onSubmit={submit} noValidate>
        {editing ? null : (
          <Field label="Plan id" hint="Lowercase, used in the config file and the API, for example team" error={e('name')} id="pl-name">
            {(p) => <Input {...p} className="mono" value={f.name} onChange={set('name')} autoComplete="off" />}
          </Field>
        )}
        <Field label="Name" error={e('display_name')} id="pl-display">
          {(p) => <Input {...p} value={f.display_name} onChange={set('display_name')} />}
        </Field>
        <Field label="Requests a minute" hint="0 blocks model requests" error={e('rpm')} id="pl-rpm">
          {(p) => <Input {...p} type="number" min={0} value={f.rpm} onChange={set('rpm')} />}
        </Field>
        <Field label="Tokens a day" hint="0 blocks model requests" error={e('tokens_per_day')} id="pl-tpd">
          {(p) => <Input {...p} type="number" min={0} value={f.tokens_per_day} onChange={set('tokens_per_day')} />}
        </Field>
        <Field label="Requests at once" error={e('concurrent_streams')} id="pl-streams">
          {(p) => <Input {...p} type="number" min={0} value={f.concurrent_streams} onChange={set('concurrent_streams')} />}
        </Field>
        <Field label="Longest conversation, tokens" error={e('max_context')} id="pl-ctx">
          {(p) => <Input {...p} type="number" min={0} value={f.max_context} onChange={set('max_context')} />}
        </Field>
        <Field label="Longest answer, tokens" error={e('max_output_tokens')} id="pl-out">
          {(p) => <Input {...p} type="number" min={0} value={f.max_output_tokens} onChange={set('max_output_tokens')} />}
        </Field>
        <Field label="Highest priority" id="pl-priority">
          {(p) => (
            <Select {...p} value={f.priority_max} onChange={(ev) => setF((o) => ({ ...o, priority_max: ev.target.value as Priority }))}>
              <option value="interactive">Interactive</option>
              <option value="agent">Agent</option>
              <option value="batch">Batch</option>
            </Select>
          )}
        </Field>
        <Field label="Models" hint="Model names separated by commas; * for all" error={e('allowed_models')} id="pl-models" className="span-2">
          {(p) => <Input {...p} className="mono" value={f.allowed_models} onChange={set('allowed_models')} />}
        </Field>
        <Field label="Description (optional)" id="pl-desc" className="span-2">
          {(p) => <Textarea {...p} rows={2} value={f.description} onChange={set('description')} />}
        </Field>
        {err ? (
          <p className="hint error span-2" role="alert">
            {err[1]}
          </p>
        ) : null}
        <div className="dlg-foot span-2">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={save.isPending}>
            {editing ? 'Save plan' : 'Create plan'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function Plans() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.plans, queryFn: () => ep.plans() });
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState<Plan | null>(null);
  const [deleting, setDeleting] = useState<Plan | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const del = useMutation({
    mutationFn: (p: Plan) => ep.deletePlan(p.id),
    onSuccess: () => {
      setDeleting(null);
      void qc.invalidateQueries({ queryKey: qk.plans });
    },
    onError: (e) => {
      setDeleting(null);
      const code = e instanceof ApiError ? e.code : null;
      setErr(code === 'plan_in_use' ? `${errorText(e)} Move its users to another plan first.` : code === 'plan_builtin' ? 'Built-in plans cannot be deleted.' : errorText(e));
    },
  });

  const plans = q.data?.data ?? [];
  const planOptions = plans.map((p) => ({ value: p.name, label: p.display_name }));
  return (
    <PeopleFrame
      actions={
        <Button
          variant="primary"
          onClick={() => {
            setEditing(null);
            setOpen(true);
          }}
        >
          <Plus className="ico" aria-hidden="true" />
          New plan
        </Button>
      }
    >
      <Notice kind="error">{err ?? (q.isError ? errorText(q.error) : null)}</Notice>
      <Sec title="Plans" sub="Each person is on one plan. Daily limits reset at midnight UTC.">
        <div className="table-scroll">
          <table className="t plans-table">
            <caption className="sr-only">Plans and their limits</caption>
            <thead>
              <tr>
                <th scope="col">Limit</th>
                {plans.map((p) => (
                  <th key={p.id} scope="col">
                    {p.display_name}
                    {p.builtin ? <span className="lbl block">Built in</span> : null}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {ROWS.map((r) => (
                <tr key={r.label}>
                  <th scope="row">{r.label}</th>
                  {plans.map((p) => (
                    <td key={p.id} className="mono">
                      {r.cell(p)}
                    </td>
                  ))}
                </tr>
              ))}
              <tr>
                <td>
                  <span className="sr-only">Actions</span>
                </td>
                {plans.map((p) => (
                  <td key={p.id}>
                    <div className="row-gap">
                      <Button
                        size="sm"
                        variant="ghost"
                        aria-label={`Edit plan ${p.name}`}
                        onClick={() => {
                          setEditing(p);
                          setOpen(true);
                        }}
                      >
                        Edit
                      </Button>
                      {p.builtin ? null : (
                        <Button size="sm" variant="ghost" aria-label={`Delete plan ${p.name}`} onClick={() => setDeleting(p)}>
                          Delete
                        </Button>
                      )}
                    </div>
                  </td>
                ))}
              </tr>
            </tbody>
          </table>
        </div>
      </Sec>
      <Sec title="Assigning plans">
        <FlagSetting flagKey="plans.invited" label="Plan for new invites" hint="Pre-filled when you make an invite; invites made by members always use it." options={planOptions.length ? planOptions : undefined} />
        <FlagSetting flagKey="plans.open_signup" label="Plan for open sign-ups and approved waitlist requests" options={planOptions.length ? planOptions : undefined} />
      </Sec>

      <PlanDialog open={open} editing={editing} onClose={() => setOpen(false)} />
      <Dialog open={deleting !== null} onClose={() => setDeleting(null)} title={deleting ? `Delete ${deleting.display_name}?` : 'Delete plan'} description="Only plans nobody is on can be deleted.">
        {deleting ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setDeleting(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={del.isPending} onClick={() => del.mutate(deleting)}>
              Delete plan
            </Button>
          </div>
        ) : null}
      </Dialog>
    </PeopleFrame>
  );
}
