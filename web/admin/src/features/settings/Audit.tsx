// /admin/settings/audit: who changed what (row 77). Filters (who, what, when) apply when submitted;
// "Load more" pages through the submitted filter. Each event opens in a drawer with its recorded
// details as text.
import { useMemo, useState, type FormEvent } from 'react';
import { ErrorText } from '../../components/DocsLink';
import { useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { Download } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { AuditEntry } from '../../lib/api/types';
import { when } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { auditLabel } from '../overview/summary';
import { downloadText, toCsv } from '../usage/usageText';
import { useFlag } from './FlagSetting';

export const ACTIONS = [
  { value: '', label: 'Any action' },
  { value: 'auth.', label: 'Sign-ins and sign-ups' },
  { value: 'user.', label: 'People' },
  { value: 'invite.', label: 'Invites' },
  { value: 'waitlist.', label: 'Waitlist' },
  { value: 'api_key.', label: 'Keys' },
  { value: 'model.', label: 'Models' },
  { value: 'catalog.', label: 'Model installs' },
  { value: 'plan.', label: 'Plans' },
  { value: 'flag.', label: 'Settings and flags' },
];

const WHEN = [
  { value: '1', label: 'Today' },
  { value: '7', label: 'Last 7 days' },
  { value: '30', label: 'Last 30 days' },
  { value: '', label: 'Any time' },
];

interface Filter {
  actor?: string;
  action?: string;
  from?: number;
}

function since(days: string): number | undefined {
  if (!days) return undefined;
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  d.setDate(d.getDate() - (Number(days) - 1));
  return Math.floor(d.getTime() / 1000);
}

export function Audit() {
  const [actor, setActor] = useState('');
  const [action, setAction] = useState('');
  const [period, setPeriod] = useState('7');
  const [filter, setFilter] = useState<Filter>({ from: since('7') });
  const [open, setOpen] = useState<AuditEntry | null>(null);
  const retention = useFlag('privacy.audit_retention_days');
  const usersQ = useQuery({ queryKey: [...qk.users, 'all'], queryFn: () => ep.users({ limit: 200 }) });
  const names = useMemo(() => new Map((usersQ.data?.data ?? []).map((u) => [u.id, u.display_name || u.email])), [usersQ.data]);

  const q = useInfiniteQuery({
    queryKey: [...qk.audit, 'list', filter],
    queryFn: ({ pageParam }) => ep.audit({ ...filter, limit: 50, after: pageParam }),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => (last.has_more && last.last_id ? last.last_id : undefined),
  });
  const rows = q.data?.pages.flatMap((p) => p.data) ?? [];

  const who = (e: AuditEntry) => (e.actor_kind === 'system' ? 'The server' : e.actor_user_id ? names.get(e.actor_user_id) ?? e.actor_user_id : e.actor_kind);

  function apply(e: FormEvent): void {
    e.preventDefault();
    setFilter({ ...(actor.trim() ? { actor: actor.trim() } : {}), ...(action ? { action } : {}), from: since(period) });
  }

  function exportCsv(): void {
    const out = rows.map((r) => ({ ...r, time: new Date(r.occurred_at * 1000).toISOString(), who: who(r), details: JSON.stringify(r.details) }));
    downloadText('audit.csv', toCsv(out, ['time', 'who', 'actor_user_id', 'action', 'outcome', 'target_kind', 'target_id', 'ip', 'user_agent', 'request_id', 'details']));
  }

  const days = typeof retention.data?.value === 'number' ? retention.data.value : null;
  return (
    <SettingsFrame>
      <Sec
        title="Audit log"
        sub={`Who changed what${days ? `, kept for ${days} days` : ''}. Nobody can edit it from here.`}
        aside={
          <Button size="sm" onClick={exportCsv} disabled={rows.length === 0}>
            <Download className="ico" aria-hidden="true" />
            Download CSV
          </Button>
        }
      >
        <form className="filters inline-form" onSubmit={apply} role="search" aria-label="Filter the log">
          <Field label="Who (user id)" id="a-actor">
            {(p) => <Input {...p} className="mono" value={actor} onChange={(e) => setActor(e.target.value)} placeholder="usr_…" />}
          </Field>
          <Field label="What" id="a-action">
            {(p) => (
              <Select {...p} value={action} onChange={(e) => setAction(e.target.value)}>
                {ACTIONS.map((a) => (
                  <option key={a.value} value={a.value}>
                    {a.label}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <Field label="When" id="a-when">
            {(p) => (
              <Select {...p} value={period} onChange={(e) => setPeriod(e.target.value)}>
                {WHEN.map((w) => (
                  <option key={w.value} value={w.value}>
                    {w.label}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <Button type="submit">Show</Button>
        </form>
        <Notice kind="error">{q.isError ? <ErrorText error={q.error} /> : null}</Notice>
        <div className="table-scroll">
          <table className="t audit-table">
            <caption className="sr-only">Audit log</caption>
            <thead>
              <tr>
                <th scope="col">Time</th>
                <th scope="col">Who</th>
                <th scope="col">What</th>
                <th scope="col">On</th>
                <th scope="col">IP address</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Details</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {q.isPending ? (
                <tr>
                  <td colSpan={6} className="dim" role="status">
                    Loading the log…
                  </td>
                </tr>
              ) : null}
              {rows.map((r) => (
                <tr key={r.id} data-testid="audit-row" className={r.outcome === 'failure' ? 'bad-row' : undefined}>
                  <td className="mono">{when(r.occurred_at)}</td>
                  <td>{who(r)}</td>
                  <td>{auditLabel(r.action, r.outcome)}</td>
                  <td className="mono">{r.target_id ? `${r.target_kind} ${r.target_id}` : r.target_kind || '–'}</td>
                  <td className="mono">{r.ip || '–'}</td>
                  <td className="actions">
                    <Button size="sm" variant="ghost" onClick={() => setOpen(r)} aria-label={`Details of ${auditLabel(r.action, r.outcome)} at ${when(r.occurred_at)}`}>
                      Details
                    </Button>
                  </td>
                </tr>
              ))}
              {q.data && rows.length === 0 ? (
                <tr>
                  <td colSpan={6} className="dim">
                    Nothing matches.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
        {q.hasNextPage ? (
          <Button onClick={() => void q.fetchNextPage()} disabled={q.isFetchingNextPage}>
            Load more
          </Button>
        ) : null}
      </Sec>
      <Dialog open={open !== null} onClose={() => setOpen(null)} variant="drawer" title={open ? auditLabel(open.action, open.outcome) : 'Event'} description={open ? when(open.occurred_at) : undefined}>
        {open ? (
          <div className="drawer-body">
            <dl className="facts">
              <dt>Who</dt>
              <dd>{who(open)}</dd>
              <dt>From</dt>
              <dd>
                <span className="mono">{open.ip || '–'}</span>
                {open.user_agent ? <span className="lbl block">{open.user_agent}</span> : null}
              </dd>
              <dt>On</dt>
              <dd className="mono">
                {open.target_kind} {open.target_id}
              </dd>
              <dt>Result</dt>
              <dd>{open.outcome}</dd>
              <dt>Action</dt>
              <dd className="mono">{open.action}</dd>
              <dt>Event</dt>
              <dd className="mono">{open.id}</dd>
              <dt>Request</dt>
              <dd className="mono">{open.request_id}</dd>
            </dl>
            <p className="lbl">As recorded</p>
            <pre className="snippet mono" data-testid="audit-json">
              {JSON.stringify(open, null, 2)}
            </pre>
            <CopyButton value={JSON.stringify(open, null, 2)} label="Copy as JSON" />
          </div>
        ) : null}
      </Dialog>
    </SettingsFrame>
  );
}
