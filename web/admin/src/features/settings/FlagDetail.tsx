// /admin/settings/flags/$key: one flag (rows 67–74): the value in effect and where it comes from,
// an override with a note, rules for roles, plans, people or a share of people, "what does one
// person get" (explain), and the history. Keys are checked before any request (validFlagKey).
import { useEffect, useState, type FormEvent } from 'react';
import { flagDoc } from '../../lib/docsLinks';
import { ErrorText, LearnMore } from '../../components/DocsLink';
import { Link, useParams } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep, validFlagKey } from '../../lib/api/endpoints';
import type { FlagRule, FlagView, Json, Role, RuleMatch, RuleRequest } from '../../lib/api/types';
import { errorText, json, when } from '../../lib/format';
import { parseInput, toInput } from '../../lib/flagvalue';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Switch } from '../../components/ui/checkbox';
import { Field, Input, Select, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { sourceLabel, typeLabel, valueText } from './flagText';
import { OVERRIDE_NOTE } from './FlagSetting';
import { auditLabel } from '../overview/summary';

/** A value editor that fits the flag's type. */
function ValueInput({ flag, id, value, onChange }: { flag: FlagView; id: string; value: string; onChange: (v: string) => void }) {
  if (flag.type === 'bool')
    return (
      <Select id={id} value={value} onChange={(e) => onChange(e.target.value)}>
        <option value="true">On (true)</option>
        <option value="false">Off (false)</option>
      </Select>
    );
  if (flag.type === 'enum' && flag.allowed)
    return (
      <Select id={id} value={value} onChange={(e) => onChange(e.target.value)}>
        {flag.allowed.map((a) => (
          <option key={a} value={a}>
            {a}
          </option>
        ))}
      </Select>
    );
  if (flag.type === 'list' || flag.type === 'json') return <Textarea id={id} rows={3} className="mono" value={value} onChange={(e) => onChange(e.target.value)} />;
  return <Input id={id} className="mono" value={value} onChange={(e) => onChange(e.target.value)} />;
}

export function matchText(m: RuleMatch): string {
  const parts: string[] = [];
  if (m.roles?.length) parts.push(`role ${m.roles.join(' or ')}`);
  if (m.plans?.length) parts.push(`plan ${m.plans.join(' or ')}`);
  if (m.users?.length) parts.push(`${m.users.length} named ${m.users.length === 1 ? 'person' : 'people'}`);
  if (m.percent !== undefined) parts.push(`${m.percent / 100}% of people`);
  return parts.join(', ') || 'everyone';
}

const list = (s: string) => s.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);

function RuleForm({ flag }: { flag: FlagView }) {
  const qc = useQueryClient();
  const [value, setValue] = useState(flag.type === 'bool' ? 'true' : toInput(flag.type, flag.default));
  const [roles, setRoles] = useState<Role[]>([]);
  const [plans, setPlans] = useState('');
  const [users, setUsers] = useState('');
  const [percent, setPercent] = useState('');
  const [priority, setPriority] = useState('100');
  const [description, setDescription] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const can = (s: string) => flag.scopes.includes(s as never);

  const create = useMutation({
    mutationFn: (body: RuleRequest) => ep.createRule(flag.key, body),
    onSuccess: () => {
      setDescription('');
      void qc.invalidateQueries({ queryKey: qk.flags });
    },
    onError: (e) => setErr(errorText(e)),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    const v = parseInput(flag.type, value, flag.allowed);
    if (!v.ok) return setErr(v.error);
    const match: RuleMatch = {};
    if (roles.length) match.roles = roles;
    if (list(plans).length) match.plans = list(plans);
    if (list(users).length) match.users = list(users);
    if (percent.trim()) {
      const p = Number(percent);
      if (!Number.isFinite(p) || p < 0 || p > 100) return setErr('The share is a number from 0 to 100.');
      match.percent = Math.round(p * 100);
    }
    if (Object.keys(match).length === 0) return setErr('Say who the rule is for.');
    const body: RuleRequest = { match, value: v.value, enabled: true, description: description.trim() };
    if (priority.trim()) {
      const n = Number(priority);
      if (!Number.isInteger(n)) return setErr('Priority is a whole number.');
      body.priority = n;
    }
    setErr(null);
    create.mutate(body);
  }

  return (
    <form className="form-grid" onSubmit={submit} noValidate aria-label="New rule">
      {can('role') ? (
        <fieldset className="choices">
          <legend>For these roles</legend>
          <div className="row-gap">
            {(['admin', 'member'] as Role[]).map((r) => (
              <label key={r} className="check">
                <input type="checkbox" checked={roles.includes(r)} onChange={(e) => setRoles(e.target.checked ? [...roles, r] : roles.filter((x) => x !== r))} />
                <span>{r === 'admin' ? 'Admins' : 'Members'}</span>
              </label>
            ))}
          </div>
        </fieldset>
      ) : null}
      {can('plan') ? (
        <Field label="For these plans" hint="Plan ids, separated by commas" id="r-plans">
          {(p) => <Input {...p} className="mono" value={plans} onChange={(e) => setPlans(e.target.value)} />}
        </Field>
      ) : null}
      {can('user') ? (
        <Field label="For these people" hint="User ids (usr_…), separated by commas" id="r-users">
          {(p) => <Input {...p} className="mono" value={users} onChange={(e) => setUsers(e.target.value)} />}
        </Field>
      ) : null}
      {can('percent') ? (
        <Field label="For a share of people, %" hint="The same people each time" id="r-percent">
          {(p) => <Input {...p} type="number" min={0} max={100} step="0.01" value={percent} onChange={(e) => setPercent(e.target.value)} />}
        </Field>
      ) : null}
      <Field label="Value" id="r-value">
        {(p) => <ValueInput flag={flag} id={p.id} value={value} onChange={setValue} />}
      </Field>
      <Field label="Priority" hint="Higher wins when rules overlap. Leave empty for the default." id="r-priority">
        {(p) => <Input {...p} type="number" value={priority} onChange={(e) => setPriority(e.target.value)} />}
      </Field>
      <Field label="Why (optional)" id="r-desc" className="span-2">
        {(p) => <Input {...p} value={description} onChange={(e) => setDescription(e.target.value)} />}
      </Field>
      {err ? (
        <p className="hint error span-2" role="alert">
          {err}
        </p>
      ) : null}
      <div className="span-2">
        <Button type="submit" disabled={create.isPending}>
          Add rule
        </Button>
      </div>
    </form>
  );
}

function Rules({ flag }: { flag: FlagView }) {
  const qc = useQueryClient();
  const [err, setErr] = useState<string | null>(null);
  const done = () => void qc.invalidateQueries({ queryKey: qk.flags });
  const toggle = useMutation({ mutationFn: (r: FlagRule) => ep.updateRule(flag.key, r.id, { enabled: !r.enabled }), onSuccess: done, onError: (e) => setErr(errorText(e)) });
  const del = useMutation({ mutationFn: (r: FlagRule) => ep.deleteRule(flag.key, r.id), onSuccess: done, onError: (e) => setErr(errorText(e)) });
  const rules = [...(flag.rules ?? [])].sort((a, b) => b.priority - a.priority);
  return (
    <Sec title="Rules" sub="A different value for some people. The highest-priority matching rule wins over the override.">
      <Notice kind="error">{err}</Notice>
      {rules.length ? (
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Rules</caption>
            <thead>
              <tr>
                <th scope="col">For</th>
                <th scope="col">Value</th>
                <th scope="col">Priority</th>
                <th scope="col">On</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {rules.map((r) => (
                <tr key={r.id} className={r.enabled ? undefined : 'dim'}>
                  <td>
                    {matchText(r.match)}
                    {r.description ? <span className="lbl block">{r.description}</span> : null}
                  </td>
                  <td className="mono">{valueText(flag.type, r.value)}</td>
                  <td className="mono">{r.priority}</td>
                  <td>
                    {r.source === 'file' ? (
                      <span className="lbl">{r.enabled ? 'On' : 'Off'} (config file)</span>
                    ) : (
                      <Switch checked={r.enabled} onCheckedChange={() => toggle.mutate(r)} aria-label={`Rule for ${matchText(r.match)} is on`} />
                    )}
                  </td>
                  <td className="actions">
                    {r.source === 'file' ? null : (
                      <Button size="sm" variant="ghost" onClick={() => del.mutate(r)} aria-label={`Delete the rule for ${matchText(r.match)}`}>
                        Delete
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p className="lbl">No rules.</p>
      )}
      <RuleForm flag={flag} />
    </Sec>
  );
}

function Explain({ flag }: { flag: FlagView }) {
  const [who, setWho] = useState('');
  const ask = useMutation({ mutationFn: (u: string) => ep.explainFlag(flag.key, u) });
  return (
    <Sec title="What one person gets">
      <form
        className="inline-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (who.trim()) ask.mutate(who.trim());
        }}
      >
        <Field label="Person (id or email)" id="ex-user">
          {(p) => <Input {...p} value={who} onChange={(e) => setWho(e.target.value)} />}
        </Field>
        <Button type="submit" disabled={ask.isPending}>
          Check
        </Button>
      </form>
      <Notice kind="error">{ask.isError ? <ErrorText error={ask.error} /> : null}</Notice>
      {ask.data ? (
        <dl className="facts" data-testid="explain">
          <dt>They get</dt>
          <dd className="mono">
            {valueText(flag.type, ask.data.value)} <span className="lbl">({sourceLabel(ask.data.source)})</span>
          </dd>
          {ask.data.layers.map((l, i) => (
            <div key={`${l.source}-${i}`} className="contents">
              <dt>{sourceLabel(l.source)}</dt>
              <dd className="mono">{valueText(flag.type, l.value)}</dd>
            </div>
          ))}
        </dl>
      ) : null}
    </Sec>
  );
}

function History({ flagKey }: { flagKey: string }) {
  const q = useQuery({ queryKey: [...qk.flag(flagKey), 'history'], queryFn: () => ep.flagHistory(flagKey, { limit: 50 }) });
  return (
    <Sec title="History">
      {q.isError ? <Notice kind="error"><ErrorText error={q.error} /></Notice> : null}
      {q.data?.data.length ? (
        <ol className="history">
          {q.data.data.map((h) => (
            <li key={h.id}>
              <span className="mono lbl">{when(h.occurred_at)}</span> {auditLabel(h.action, h.outcome)}
              {h.details && typeof h.details === 'object' && !Array.isArray(h.details) && 'new' in h.details ? <span className="mono"> → {json((h.details as Record<string, Json>).new)}</span> : null}
            </li>
          ))}
        </ol>
      ) : q.data ? (
        <p className="lbl">No changes recorded.</p>
      ) : null}
    </Sec>
  );
}

function Detail({ flagKey }: { flagKey: string }) {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.flag(flagKey), queryFn: () => ep.flag(flagKey), retry: false });
  const flag = q.data;
  const [value, setValue] = useState('');
  const [note, setNote] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  useEffect(() => {
    if (flag) setValue(toInput(flag.type, flag.override?.value ?? flag.value));
  }, [flag?.key, flag?.value]); // keep the editor on the value in effect

  const done = (v: FlagView, msg: string) => {
    qc.setQueryData(qk.flag(flagKey), (old: FlagView | undefined) => ({ ...old, ...v }));
    void qc.invalidateQueries({ queryKey: qk.flags });
    setInfo(v.pending_restart ? `${msg} It takes effect after a restart.` : msg);
  };
  const set = useMutation({ mutationFn: (v: Json) => ep.setOverride(flagKey, v, note.trim() || OVERRIDE_NOTE), onSuccess: (v) => done(v, 'Override saved.'), onError: (e) => setErr(errorText(e)) });
  const clear = useMutation({ mutationFn: () => ep.clearOverride(flagKey), onSuccess: (v) => done(v, 'Override removed.'), onError: (e) => setErr(errorText(e)) });

  if (q.isPending) return <p role="status">Loading the flag…</p>;
  if (q.isError || !flag) return <Notice kind="error"><ErrorText error={q.error} /></Notice>;

  function apply(e: FormEvent): void {
    e.preventDefault();
    setInfo(null);
    const v = parseInput(flag!.type, value, flag!.allowed);
    if (!v.ok) return setErr(v.error);
    setErr(null);
    set.mutate(v.value);
  }

  return (
    <>
      <Sec title={<span className="mono">{flag.key}</span>} aside={<LearnMore to={flagDoc(flag.key)}>In the reference</LearnMore>} sub={`${typeLabel(flag.type)}${flag.description ? ` · ${flag.description}` : ''}`}>
        <dl className="facts">
          <dt>In effect now</dt>
          <dd className="mono big-val">{valueText(flag.type, flag.value)}</dd>
          <dt>Comes from</dt>
          <dd>{sourceLabel(flag.source)}</dd>
          <dt>Built-in default</dt>
          <dd className="mono">{valueText(flag.type, flag.default)}</dd>
          <dt>Set here</dt>
          <dd>
            {flag.override ? (
              <>
                <span className="mono">{valueText(flag.type, flag.override.value)}</span>
                <span className="lbl block">
                  {when(flag.override.updated_at)}
                  {flag.override.note ? ` · ${flag.override.note}` : ''}
                </span>
              </>
            ) : (
              'Not set'
            )}
          </dd>
          <dt>Apps can read it</dt>
          <dd>{flag.client_visible ? 'Yes, with a key that may read settings' : 'No'}</dd>
          {flag.restart_required ? (
            <>
              <dt>Restart</dt>
              <dd>Changes take effect after a restart{flag.pending_restart ? ' (one is waiting)' : ''}.</dd>
            </>
          ) : null}
        </dl>
      </Sec>
      <Sec title="Override it here" sub="Wins over the config file and the default, for everyone. Rules can still change it for some people.">
        <Notice kind="success">{info}</Notice>
        <form className="form-grid" onSubmit={apply} noValidate>
          <Field label="Value" id="ov-value">
            {(p) => <ValueInput flag={flag} id={p.id} value={value} onChange={setValue} />}
          </Field>
          <Field label="Note for the history (optional)" id="ov-note">
            {(p) => <Input {...p} value={note} onChange={(e) => setNote(e.target.value)} />}
          </Field>
          {err ? (
            <p className="hint error span-2" role="alert">
              {err}
            </p>
          ) : null}
          <div className="row-gap span-2">
            <Button type="submit" variant="primary" disabled={set.isPending}>
              Apply override
            </Button>
            {flag.override ? (
              <Button variant="ghost" onClick={() => clear.mutate()} disabled={clear.isPending}>
                Remove the override
              </Button>
            ) : null}
          </div>
        </form>
      </Sec>
      {flag.scopes.some((s) => s !== 'global') ? <Rules flag={flag} /> : null}
      {flag.scopes.some((s) => s !== 'global') ? <Explain flag={flag} /> : null}
      <History flagKey={flag.key} />
    </>
  );
}

export function FlagDetail() {
  const { key } = useParams({ strict: false }) as { key?: string };
  const k = key ?? '';
  return (
    <SettingsFrame>
      <p>
        <Link to="/admin/settings/flags" className="link quiet">
          ← All flags
        </Link>
      </p>
      {validFlagKey(k) ? <Detail flagKey={k} /> : <Notice kind="error">This is not a valid flag key.</Notice>}
    </SettingsFrame>
  );
}
