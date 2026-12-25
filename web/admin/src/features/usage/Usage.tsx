// /admin/usage: requests and tokens for a period (today, 7, 14, 30 days or a custom range), by day,
// by model and by person, and the list of requests. A person's use today is shown
// against their plan's daily limit (from the users list).
// With the flag features.usage_dashboards on, also by organisation and by team, with an
// organisation filter that narrows every table.
// Not in the API yet: requests per hour, tokens a second per model.
import { useMemo, useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useInfiniteQuery, useQuery } from '@tanstack/react-query';
import { Download } from 'lucide-react';
import { ep, type UsageQuery } from '../../lib/api/endpoints';
import type { AdminUser, Organization, UsageBucket, UsageEvent } from '../../lib/api/types';
import { errorText, num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { lastDays, rangeOf } from '../../lib/range';
import { Button } from '../../components/ui/button';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PageHead } from '../../app/shell/PageHead';
import { Sec } from '../../app/shell/Section';
import { compact, failedShare } from '../overview/summary';
import { useFlag } from '../settings/FlagSetting';
import { dayBars, downloadText, median, PERIODS, periodRange, toCsv, totals, type Period } from './usageText';

interface Filter {
  from: number;
  to: number;
  user?: string;
  model?: string;
  org?: string;
  label: string;
}

function personName(u: AdminUser | undefined, id: string): string {
  if (!u) return id === '' || id === 'null' ? 'Deleted or unknown' : id;
  return u.display_name || u.email;
}

export function Usage() {
  const [period, setPeriod] = useState<Period | 'custom'>('7d');
  const [filter, setFilter] = useState<Filter>(() => ({ ...periodRange('7d'), label: 'Last 7 days' }));
  const init = lastDays(7);
  const [from, setFrom] = useState(init.from);
  const [to, setTo] = useState(init.to);
  const [userF, setUserF] = useState('');
  const [modelF, setModelF] = useState('');
  const [orgF, setOrgF] = useState('');
  const dashboards = useFlag('features.usage_dashboards').data?.value === true;
  const [rangeErr, setRangeErr] = useState<string | null>(null);

  const base: UsageQuery = { from: filter.from, to: filter.to, user: filter.user, model: filter.model, org: filter.org };
  const daysQ = useQuery({ queryKey: [...qk.usage, 'day', base], queryFn: () => ep.usage({ ...base, group_by: 'day' }), refetchInterval: 30_000 });
  const modelsQ = useQuery({ queryKey: [...qk.usage, 'model', base], queryFn: () => ep.usage({ ...base, group_by: 'model' }) });
  const peopleQ = useQuery({ queryKey: [...qk.usage, 'user', base], queryFn: () => ep.usage({ ...base, group_by: 'user' }) });
  const orgUsageQ = useQuery({ queryKey: [...qk.usage, 'org', base], queryFn: () => ep.usage({ ...base, group_by: 'org' }), enabled: dashboards });
  const teamUsageQ = useQuery({ queryKey: [...qk.usage, 'team', base], queryFn: () => ep.usage({ ...base, group_by: 'team' }), enabled: dashboards && !!filter.org });
  const orgsQ = useQuery({ queryKey: [...qk.orgs, 'all'], queryFn: () => ep.orgs({ limit: 200 }), enabled: dashboards, retry: false });
  const usersQ = useQuery({ queryKey: [...qk.users, 'all'], queryFn: () => ep.users({ limit: 200 }) });
  const serverModelsQ = useQuery({ queryKey: qk.models, queryFn: () => ep.models() });
  const eventsQ = useInfiniteQuery({
    queryKey: [...qk.usage, 'events', base],
    queryFn: ({ pageParam }) => ep.usageEvents({ ...base, limit: 50, after: pageParam }),
    initialPageParam: undefined as string | undefined,
    getNextPageParam: (last) => (last.has_more && last.last_id ? last.last_id : undefined),
  });

  const orgs = useMemo(() => new Map((orgsQ.data?.data ?? []).map((o) => [o.id, o])), [orgsQ.data]);
  const users = useMemo(() => new Map((usersQ.data?.data ?? []).map((u) => [u.id, u])), [usersQ.data]);
  const events: UsageEvent[] = eventsQ.data?.pages.flatMap((p) => p.data) ?? [];
  const t = totals(daysQ.data?.data ?? []);
  const typical = median(events.filter((e) => e.status === 'success' || e.status === 'ok').map((e) => e.duration_ms));
  const bars = dayBars(daysQ.data?.data ?? [], filter.from, filter.to);
  const maxBar = Math.max(1, ...bars.map((b) => b.tokens));
  const atLimit = [...users.values()].filter((u) => u.plan.tokens_per_day > 0 && u.usage_today.total_tokens >= u.plan.tokens_per_day);

  function choose(p: Period): void {
    setPeriod(p);
    setRangeErr(null);
    setFilter({ ...periodRange(p), label: p === 'today' ? 'Today' : `Last ${PERIODS.find((x) => x.id === p)?.label}`, user: filter.user, model: filter.model, org: filter.org });
  }

  function custom(e: FormEvent): void {
    e.preventDefault();
    const r = rangeOf(from, to);
    if (typeof r === 'string') return setRangeErr(r);
    setRangeErr(null);
    setPeriod('custom');
    setFilter({ ...r, label: `${from} to ${to}`, user: userF.trim() || undefined, model: modelF || undefined, org: orgF || undefined });
  }

  function exportCsv(): void {
    const rows = events.map((e) => ({ ...e, time: new Date(e.created_at * 1000).toISOString(), person: personName(users.get(e.user_id ?? ''), e.user_id ?? '') }));
    downloadText('usage.csv', toCsv(rows, ['time', 'person', 'user_id', 'model', 'requested_model', 'endpoint', 'status', 'error_code', 'prompt_tokens', 'completion_tokens', 'duration_ms', 'request_id']));
  }

  return (
    <>
      <PageHead
        title="Usage"
        sub={`${filter.label}${filter.model ? `, ${filter.model}` : ', every model'}${filter.user ? `, one person` : ' and every person'}`}
        actions={
          <Button onClick={exportCsv} disabled={events.length === 0}>
            <Download className="ico" aria-hidden="true" />
            Download CSV
          </Button>
        }
      />
      <div className="row-gap period" role="group" aria-label="Period">
        {PERIODS.map((p) => (
          <Button key={p.id} size="sm" variant={period === p.id ? 'primary' : 'ghost'} aria-pressed={period === p.id} onClick={() => choose(p.id)}>
            {p.label}
          </Button>
        ))}
      </div>
      <details className="card filters-box" open={period === 'custom' || undefined}>
        <summary>Choose dates, a model or a person</summary>
        <form className="filters inline-form" onSubmit={custom} noValidate>
          <Field label="From" id="us-from">
            {(p) => <Input {...p} type="date" value={from} onChange={(e) => setFrom(e.target.value)} />}
          </Field>
          <Field label="To" id="us-to">
            {(p) => <Input {...p} type="date" value={to} onChange={(e) => setTo(e.target.value)} />}
          </Field>
          <Field label="Model" id="us-model">
            {(p) => (
              <Select {...p} value={modelF} onChange={(e) => setModelF(e.target.value)}>
                <option value="">Every model</option>
                {(serverModelsQ.data?.data ?? []).map((m) => (
                  <option key={m.id} value={m.name}>
                    {m.name}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          {dashboards ? (
            <Field label="Organisation" id="us-org">
              {(p) => (
                <Select {...p} value={orgF} onChange={(e) => setOrgF(e.target.value)}>
                  <option value="">Every organisation and personal use</option>
                  {(orgsQ.data?.data ?? []).map((o) => (
                    <option key={o.id} value={o.id}>
                      {o.name}
                    </option>
                  ))}
                </Select>
              )}
            </Field>
          ) : null}
          <Field label="Person (id or email)" id="us-user">
            {(p) => <Input {...p} value={userF} onChange={(e) => setUserF(e.target.value)} />}
          </Field>
          <Button type="submit">Show</Button>
        </form>
        {rangeErr ? <Notice kind="error">{rangeErr}</Notice> : null}
      </details>
      <Notice kind="error">{daysQ.isError ? errorText(daysQ.error) : null}</Notice>

      <dl className="readout usage-readout card">
        <div>
          <dd className="mono">{daysQ.data ? compact(t.tokens) : '…'}</dd>
          <dt>tokens</dt>
        </div>
        <div>
          <dd className="mono">{daysQ.data ? num(t.requests) : '…'}</dd>
          <dt>requests</dt>
        </div>
        <div>
          <dd className="mono">{typical === null ? '–' : `${(typical / 1000).toFixed(1)} s`}</dd>
          <dt>typical answer time{events.length ? `, last ${events.length} requests` : ''}</dt>
        </div>
        <div>
          <dd className="mono">{daysQ.data ? failedShare(daysQ.data.data) : '…'}</dd>
          <dt>requests failed</dt>
        </div>
      </dl>

      <Sec title="Tokens a day">
        <div className="day-chart" aria-hidden="true">
          {bars.map((b) => (
            <div key={b.day} className="day-col" title={`${b.day}: ${num(b.tokens)} tokens`}>
              <span className="day-bar" style={{ height: `${Math.round((100 * b.tokens) / maxBar)}%` }} />
              <span className="lbl mono">{b.day.slice(8)}</span>
            </div>
          ))}
        </div>
        <table className="sr-only">
          <caption>Tokens a day</caption>
          <tbody>
            {bars.map((b) => (
              <tr key={b.day}>
                <th scope="row">{b.day}</th>
                <td>{num(b.tokens)} tokens</td>
                <td>{num(b.requests)} requests</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Sec>

      <div className="two-col">
        <Sec title="By model">
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">Usage by model</caption>
              <thead>
                <tr>
                  <th scope="col">Model</th>
                  <th scope="col">Requests</th>
                  <th scope="col">Tokens</th>
                  <th scope="col">Failed</th>
                </tr>
              </thead>
              <tbody>
                {(modelsQ.data?.data ?? []).map((r) => (
                  <tr key={r.bucket}>
                    <td className="mono">{r.bucket}</td>
                    <td className="mono">{num(r.requests)}</td>
                    <td className="mono">{compact(r.prompt_tokens + r.completion_tokens)}</td>
                    <td className="mono">{num(r.errors)}</td>
                  </tr>
                ))}
                {modelsQ.data?.data.length === 0 ? (
                  <tr>
                    <td colSpan={4} className="dim">
                      No requests in this period.
                    </td>
                  </tr>
                ) : null}
              </tbody>
            </table>
          </div>
        </Sec>
        <Sec title="By person" sub="Today’s tokens are counted against each plan’s daily limit.">
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">Usage by person</caption>
              <thead>
                <tr>
                  <th scope="col">Person</th>
                  <th scope="col">Requests</th>
                  <th scope="col">Tokens</th>
                  <th scope="col">Today, of daily limit</th>
                </tr>
              </thead>
              <tbody>
                {(peopleQ.data?.data ?? []).map((r) => {
                  const u = users.get(r.bucket);
                  const lim = u?.plan.tokens_per_day ?? 0;
                  const used = u?.usage_today.total_tokens ?? 0;
                  return (
                    <tr key={r.bucket}>
                      <td>{personName(u, r.bucket)}</td>
                      <td className="mono">{num(r.requests)}</td>
                      <td className="mono">{compact(r.prompt_tokens + r.completion_tokens)}</td>
                      <td>
                        {u && lim > 0 ? (
                          <span className="quota">
                            <span className="meter" aria-hidden="true">
                              <span className={used >= lim ? 'full' : undefined} style={{ width: `${Math.min(100, Math.round((100 * used) / lim))}%` }} />
                            </span>
                            <span className="mono lbl">
                              {compact(used)} / {compact(lim)}
                            </span>
                          </span>
                        ) : (
                          <span className="lbl">{u ? 'No tokens allowed' : '–'}</span>
                        )}
                      </td>
                    </tr>
                  );
                })}
                {peopleQ.data?.data.length === 0 ? (
                  <tr>
                    <td colSpan={4} className="dim">
                      No requests in this period.
                    </td>
                  </tr>
                ) : null}
              </tbody>
            </table>
          </div>
          {atLimit.length ? (
            <p className="notice warning" role="status">
              {atLimit.map((u) => u.display_name || u.email).join(', ')} reached their plan’s daily limit. New requests get a “limit reached” error until midnight UTC.{' '}
              <Link to="/admin/people/plans" className="link">
                Change plans
              </Link>
            </p>
          ) : null}
        </Sec>
      </div>

      {dashboards ? (
        <div className="two-col">
          <Sec title="By organisation" sub="Personal use, outside any organisation, is its own row.">
            <BucketTable caption="Usage by organisation" head="Organisation" rows={orgUsageQ.data?.data} name={(b) => orgName(orgs.get(b), b)} extra={(b) => budgetText(orgs.get(b))} extraHead="Budget a month" />
          </Sec>
          <Sec title="By team" sub={filter.org ? `In ${orgName(orgs.get(filter.org), filter.org)}.` : undefined}>
            {filter.org ? (
              <BucketTable caption="Usage by team" head="Team" rows={teamUsageQ.data?.data} name={(b) => (b === '' ? 'No team named' : b)} />
            ) : (
              <p className="dim">Choose an organisation above to see its teams.</p>
            )}
          </Sec>
        </div>
      ) : null}

      <Sec title="Requests" sub="Newest first. Only counts and timings are kept, never what was asked.">
        <Notice kind="error">{eventsQ.isError ? errorText(eventsQ.error) : null}</Notice>
        <div className="table-scroll">
          <table className="t events-table">
            <caption className="sr-only">Requests</caption>
            <thead>
              <tr>
                <th scope="col">Time</th>
                <th scope="col">Person</th>
                <th scope="col">Model</th>
                <th scope="col">Status</th>
                <th scope="col">Tokens in / out</th>
                <th scope="col">Took</th>
              </tr>
            </thead>
            <tbody>
              {events.map((e) => (
                <tr key={e.id} data-testid="usage-event">
                  <td className="mono">{when(e.created_at)}</td>
                  <td>{personName(users.get(e.user_id ?? ''), e.user_id ?? '')}</td>
                  <td className="mono">
                    {e.model}
                    {e.requested_model && e.requested_model !== e.model ? <span className="lbl"> (asked for {e.requested_model})</span> : null}
                  </td>
                  <td className={e.error_code ? 'bad' : undefined}>
                    {e.status}
                    {e.error_code ? <span className="lbl"> {e.error_code}</span> : null}
                  </td>
                  <td className="mono">
                    {num(e.prompt_tokens)} / {num(e.completion_tokens)}
                  </td>
                  <td className="mono">{(e.duration_ms / 1000).toFixed(1)} s</td>
                </tr>
              ))}
              {eventsQ.data && events.length === 0 ? (
                <tr>
                  <td colSpan={6} className="dim">
                    No requests in this period.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
        {eventsQ.hasNextPage ? (
          <Button onClick={() => void eventsQ.fetchNextPage()} disabled={eventsQ.isFetchingNextPage}>
            Load more
          </Button>
        ) : null}
      </Sec>
    </>
  );
}

function orgName(o: Organization | undefined, id: string): string {
  if (id === '') return 'Personal use';
  return o ? o.name : id;
}

function budgetText(o: Organization | undefined): string {
  if (!o) return '–';
  return o.budget_tokens_per_month > 0 ? compact(o.budget_tokens_per_month) : 'None';
}

/** One row per bucket: requests, tokens and failures, and an optional extra column. */
function BucketTable(props: {
  caption: string;
  head: string;
  rows: UsageBucket[] | undefined;
  name: (bucket: string) => string;
  extraHead?: string;
  extra?: (bucket: string) => string;
}) {
  const { caption, head, rows, name, extraHead, extra } = props;
  const cols = extra ? 5 : 4;
  return (
    <div className="table-scroll">
      <table className="t">
        <caption className="sr-only">{caption}</caption>
        <thead>
          <tr>
            <th scope="col">{head}</th>
            <th scope="col">Requests</th>
            <th scope="col">Tokens</th>
            <th scope="col">Failed</th>
            {extra ? <th scope="col">{extraHead}</th> : null}
          </tr>
        </thead>
        <tbody>
          {(rows ?? []).map((r) => (
            <tr key={r.bucket}>
              <td>{name(r.bucket)}</td>
              <td className="mono">{num(r.requests)}</td>
              <td className="mono">{compact(r.prompt_tokens + r.completion_tokens)}</td>
              <td className="mono">{num(r.errors)}</td>
              {extra ? <td className="mono">{extra(r.bucket)}</td> : null}
            </tr>
          ))}
          {rows?.length === 0 ? (
            <tr>
              <td colSpan={cols} className="dim">
                No requests in this period.
              </td>
            </tr>
          ) : null}
        </tbody>
      </table>
    </div>
  );
}
