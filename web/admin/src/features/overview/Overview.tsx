// /admin: the Instrument overview. Live model plate (GET /admin/models every 5 s, tokens today
// per model from GET /admin/usage every 30 s), today's numbers (GET /admin/stats every 10 s),
// the "Finish setting up" checklist and today's log (GET /admin/audit). Polling pauses while
// the tab is hidden (TanStack Query, refetchIntervalInBackground: false).
import { useEffect, useRef, useState } from 'react';
import { LearnMore } from '../../components/DocsLink';
import { DOCS } from '../../lib/docsLinks';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { AlertTriangle } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { AdminModel, AdminStats, AuditEntry } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { panelOrder, record, startOfToday, stateLabel } from '../../lib/live';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { useTheme } from '../../lib/theme/provider';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { PageLoading } from '../../app/shell/states';
import { auditLabel, compact, failedShare, headline, isPublicOrigin, modelKind, runningFor, setupSteps } from './summary';

const BARS = 10;

function Lane({ m, samples, tokens }: { m: AdminModel; samples: number[]; tokens: number | undefined }) {
  const r = m.runtime;
  const loaded = r.state === 'ready' || r.slots_total > 0;
  const working = r.slots_busy > 0 || r.queue_depth > 0;
  const lamp = r.state === 'error' ? 'bad' : working ? 'live' : r.state === 'ready' ? 'on' : 'off';
  const bars = [...Array(Math.max(0, BARS - samples.length)).fill(0), ...samples.slice(-BARS)] as number[];
  let sub: string;
  if (!loaded) sub = r.state === 'error' ? 'not responding' : r.state === 'loading' ? 'loading' : `not loaded, ${m.effective.load_mode === 'always' ? 'loads at start' : 'loads on the first request'}`;
  else if (working) sub = `tokens today · ${r.slots_busy} of ${r.slots_total} slots busy${r.queue_depth ? `, ${r.queue_depth} waiting` : ''}`;
  else sub = `tokens today · idle, ${r.slots_total} ${r.slots_total === 1 ? 'slot' : 'slots'}`;
  return (
    <li className="lane" data-testid="lane">
      <div className="lane-head">
        <Lamp state={lamp} />
        <span className="name" title={m.name}>
          {m.name}
        </span>
        <span className="kind">
          {modelKind(m.capabilities)} · {stateLabel(r.state)}
        </span>
      </div>
      <div>
        <span className={`big-num${working ? '' : ' idle'}`}>{compact(tokens ?? 0)}</span>
        <div className="big-sub">{sub}</div>
      </div>
      {loaded ? (
        <div className="bars" aria-hidden="true">
          {bars.map((v, i) => (
            // Bar heights come from live data; React sets them through the CSSOM (CSP-safe).
            <span key={i} className={v > 0 ? 'hot' : undefined} style={{ height: `${Math.max(6, Math.round(v * 100))}%` }} />
          ))}
        </div>
      ) : null}
      {r.last_error ? <p className="lane-error">{r.last_error}</p> : null}
      <div className="lane-foot">
        <span>{m.effective.idle_unload && m.effective.idle_unload !== '0s' ? `Unloads after ${m.effective.idle_unload} idle` : 'Stays loaded'}</span>
        <span>{num(r.queue_depth)} waiting</span>
      </div>
    </li>
  );
}

function ServerLane({ stats }: { stats: AdminStats | undefined }) {
  if (!stats) return null;
  return (
    <li className="lane" aria-label="Server">
      <div className="lane-head">
        <Lamp state={Object.values(stats.checks).every((c) => c === 'ok') ? 'on' : 'bad'} />
        <span className="name">Server</span>
        <span className="kind mono">v{stats.version}</span>
      </div>
      <div>
        <span className={`big-num${stats.active_streams ? '' : ' idle'}`}>{num(stats.active_streams)}</span>
        <div className="big-sub">
          streams answering now{stats.queued ? `, ${num(stats.queued)} queued` : ''}
        </div>
      </div>
      <ul className="steps checks">
        {Object.entries(stats.checks).map(([name, state]) => (
          <li key={name}>
            <span className="mono">{name}</span>
            <span className="end">{state === 'ok' ? 'OK' : state}</span>
          </li>
        ))}
      </ul>
    </li>
  );
}

function who(e: AuditEntry, me: string | undefined): string {
  if (e.actor_user_id && e.actor_user_id === me) return 'You';
  if (e.actor_kind === 'anonymous') return 'Someone';
  if (e.actor_kind === 'system') return 'Server';
  return e.actor_user_id ?? e.actor_kind;
}

export function Overview() {
  const { user } = useSession();
  const { custom } = useTheme();
  const [history, setHistory] = useState(new Map<string, number[]>());

  const modelsQ = useQuery({ queryKey: qk.models, queryFn: () => ep.models(), refetchInterval: 5_000 });
  const statsQ = useQuery({ queryKey: qk.stats, queryFn: () => ep.stats(), refetchInterval: 10_000 });
  const from = startOfToday();
  const usageQ = useQuery({
    queryKey: qk.usageToday,
    queryFn: () => ep.usage({ from, to: Math.floor(Date.now() / 1000), group_by: 'model' }),
    refetchInterval: 30_000,
  });
  const auditQ = useQuery({ queryKey: qk.auditToday, queryFn: () => ep.audit({ from, limit: 6 }), refetchInterval: 30_000 });
  const invitesQ = useQuery({ queryKey: qk.invitesProbe, queryFn: () => ep.invites({ limit: 1 }) });

  // Busy history per model, one sample per poll, kept in this tab's memory only.
  const seen = useRef(0);
  useEffect(() => {
    if (!modelsQ.data || modelsQ.dataUpdatedAt === seen.current) return;
    seen.current = modelsQ.dataUpdatedAt;
    setHistory((h) => record(h, modelsQ.data.data));
  }, [modelsQ.data, modelsQ.dataUpdatedAt]);

  if (modelsQ.isPending && statsQ.isPending) return <PageLoading label="Loading the overview" />;

  const models = modelsQ.data ? panelOrder(modelsQ.data.data) : [];
  const stats = statsQ.data;
  const tokens = Object.fromEntries((usageQ.data?.data ?? []).map((r) => [r.bucket, r.prompt_tokens + r.completion_tokens]));
  const down = models.filter((m) => m.runtime.state === 'error');
  const steps = setupSteps({
    modelLoaded: (stats?.models.ready ?? 0) > 0 || models.some((m) => m.runtime.state === 'ready'),
    online: isPublicOrigin(window.location.protocol, window.location.hostname),
    invited: (stats?.users.total ?? 0) > 1 || (invitesQ.data?.data.length ?? 0) > 0,
    email: null,
    themed: custom,
  });
  const doneCount = steps.filter((s) => s.done).length;
  const today = new Date().toLocaleDateString(undefined, { weekday: 'long', day: 'numeric', month: 'long' });

  return (
    <>
      <section aria-label="Server" className="hero">
        <div>
          <p className="date">
            {today}
            {stats ? ` · ${runningFor(stats.uptime_s)}` : ''}
          </p>
          <h1>{modelsQ.data ? headline(models) : 'Checking the models…'}</h1>
          <LearnMore to={DOCS.overview}>How Manthan works</LearnMore>
        </div>
        <div className="row-gap">
          <Link to="/admin/people/invites" className="btn">
            Invite people
          </Link>
          <Link to="/admin/models/catalog" className="btn primary">
            Add a model
          </Link>
        </div>
      </section>

      {down.map((m) => (
        <div key={m.id} className="notice error" role="alert">
          <AlertTriangle className="ico" aria-hidden="true" />
          <div className="notice-body">
            <strong>
              The server can’t reach <span className="mono">{m.name}</span>.
            </strong>{' '}
            {m.runtime.last_error ? <span>{m.runtime.last_error}</span> : 'Requests to it are failing.'}{' '}
            <Link to="/admin/models">Open Models</Link>
          </div>
        </div>
      ))}

      {modelsQ.isError ? (
        <Notice kind="error">
          <span data-testid="models-stale">Not updating: {errorText(modelsQ.error)}</span>
        </Notice>
      ) : null}

      <section aria-label="Models" className="plate" data-testid="live-panel">
        {modelsQ.data && models.length === 0 ? (
          <div className="plate-empty" data-testid="no-models">
            <p>No models yet. Install one from the catalog, or list one in the config file and restart the server.</p>
            <Link to="/admin/models/catalog" className="btn on-plate">
              Open the catalog
            </Link>
          </div>
        ) : (
          <ul className="lanes">
            {models.map((m) => (
              <Lane key={m.id} m={m} samples={history.get(m.id) ?? []} tokens={tokens[m.name]} />
            ))}
            <ServerLane stats={stats} />
          </ul>
        )}
      </section>

      {statsQ.isError ? <Notice kind="error">{errorText(statsQ.error)}</Notice> : null}
      {stats ? (
        <dl className="readout" aria-label="Today">
          <div>
            <dt>requests today</dt>
            <dd>{compact(stats.requests_today)}</dd>
          </div>
          <div>
            <dt>tokens today</dt>
            <dd>{compact(stats.tokens_today)}</dd>
          </div>
          <div>
            <dt>people with access</dt>
            <dd>{num(stats.users.total)}</dd>
          </div>
          <div>
            <dt>requests failed</dt>
            <dd>{usageQ.data ? failedShare(usageQ.data.data) : '—'}</dd>
          </div>
        </dl>
      ) : null}

      <div className="below">
        <section aria-labelledby="setup-h" className="setup">
          <div className="setup-head">
            <h2 id="setup-h">Finish setting up</h2>
            <span className="mono" aria-label={`${doneCount} of ${steps.length} done`}>
              {doneCount} / {steps.length}
            </span>
          </div>
          {/* Width from live data, set through the CSSOM (CSP-safe). */}
          <div className="progress" role="progressbar" aria-label="Setup progress" aria-valuemin={0} aria-valuemax={steps.length} aria-valuenow={doneCount}>
            <span style={{ width: `${(100 * doneCount) / steps.length}%` }} />
          </div>
          <ol className="steps">
            {steps.map((s, i) => (
              <li key={s.id} className={s.done ? 'done' : undefined} data-testid={`step-${s.id}`}>
                <span className="mono n">{String(i + 1).padStart(2, '0')}</span>
                <span className="what">{s.text}</span>
                {s.done ? (
                  <span className="end">Done</span>
                ) : (
                  <Link to={s.to} className="end">
                    {s.action}
                  </Link>
                )}
              </li>
            ))}
          </ol>
        </section>
        <section aria-labelledby="log-h" className="log">
          <div className="log-head">
            <h2 id="log-h">Today’s log</h2>
          </div>
          {auditQ.isError ? (
            <Notice kind="error">{errorText(auditQ.error)}</Notice>
          ) : auditQ.data && auditQ.data.data.length === 0 ? (
            <p className="muted">Nothing has happened today yet.</p>
          ) : (
            <div className="table-scroll">
              <table className="t">
                <thead>
                  <tr>
                    <th scope="col">Time</th>
                    <th scope="col">Who</th>
                    <th scope="col">Event</th>
                  </tr>
                </thead>
                <tbody>
                  {(auditQ.data?.data ?? []).map((e) => (
                    <tr key={e.id}>
                      <td className="mono">{new Date(e.occurred_at * 1000).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}</td>
                      <td className={e.actor_user_id === user?.id ? undefined : 'mono'}>{who(e, user?.id)}</td>
                      <td>{auditLabel(e.action, e.outcome)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>
    </>
  );
}
