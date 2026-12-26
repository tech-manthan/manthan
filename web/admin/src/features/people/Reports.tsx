// /admin/people/reports: the abuse report queue. People report a chat, a message, a shared link or
// a person from the web chat; here an admin reads what was reported and decides: dismiss, revoke
// the shared link, or disable the person behind it. Every decision is in the audit log.
import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { Report, ReportAction, ReportReason, ReportTarget } from '../../lib/api/types';
import { errorText, when } from '../../lib/format';
import { DOCS } from '../../lib/docsLinks';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Select, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { LearnMore } from '../../components/DocsLink';
import { PeopleFrame, Sec } from '../../app/shell/Section';
import { PageLoading } from '../../app/shell/states';
import { FlagSetting } from '../settings/FlagSetting';

export const TARGETS: Record<ReportTarget, string> = {
  conversation: 'Chat',
  message: 'Message',
  share_link: 'Shared link',
  user: 'Person',
};

export const REASONS: Record<ReportReason, string> = {
  spam: 'Spam',
  harassment: 'Harassment',
  illegal: 'Illegal content',
  sexual: 'Sexual content',
  other: 'Something else',
};

/** What happened to a report, in words. */
export function outcomeText(r: Pick<Report, 'status' | 'action'>): string {
  if (r.status === 'open') return 'Waiting for a decision';
  if (r.status === 'dismissed') return 'Dismissed';
  if (r.action === 'revoke_share') return 'Resolved: link revoked';
  if (r.action === 'disable_user') return 'Resolved: account disabled';
  return 'Resolved';
}

/** The actions that fit a report: revoking only for links, disabling only when someone is behind it. */
export function actionsFor(r: Report): ReportAction[] {
  const out: ReportAction[] = ['none'];
  if (r.target_kind === 'share_link' && r.excerpt != null) out.push('revoke_share');
  if (r.target_user_id) out.push('disable_user');
  return out;
}

const ACTION_LABEL: Record<ReportAction, string> = {
  none: 'No action, just close it',
  revoke_share: 'Revoke the shared link',
  disable_user: 'Disable the account behind it',
};

type View = 'open' | 'resolved' | 'dismissed' | 'all';

type Decision = { report: Report; kind: 'resolve' | 'dismiss' };

export function Reports() {
  const qc = useQueryClient();
  const [view, setView] = useState<View>('open');
  const [kind, setKind] = useState<ReportTarget | ''>('');
  const [decision, setDecision] = useState<Decision | null>(null);
  const [action, setAction] = useState<ReportAction>('none');
  const [note, setNote] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);

  const query = { ...(view === 'all' ? {} : { status: view }), ...(kind ? { kind } : {}), limit: 100 };
  const reportsQ = useQuery({ queryKey: [...qk.reports, view, kind], queryFn: () => ep.reports(query) });

  const decide = useMutation({
    mutationFn: (d: Decision) =>
      ep.resolveReport(d.report.id, d.kind === 'dismiss' ? { status: 'dismissed', note } : { status: 'resolved', action, note }),
    onMutate: () => {
      setErr(null);
      setInfo(null);
    },
    onSuccess: (r) => {
      setInfo(`Report ${r.id}: ${outcomeText(r).toLowerCase()}.`);
      setDecision(null);
      void qc.invalidateQueries({ queryKey: qk.reports });
    },
    onError: (e) => setErr(errorText(e)),
  });

  const open = (report: Report, k: Decision['kind']) => {
    setDecision({ report, kind: k });
    setAction('none');
    setNote('');
  };

  const reports = reportsQ.data?.data ?? [];

  return (
    <PeopleFrame>
      <Sec
        title="Reports"
        sub="What people reported from the web chat: chats, messages, shared links and people. The text shown is what the reported item says now."
        aside={<LearnMore to={DOCS.reports}>How reports work</LearnMore>}
      >
        <div className="row-gap">
          <Field label="Show" id="rp-view">
            {(p) => (
              <Select {...p} value={view} onChange={(e) => setView(e.target.value as View)}>
                <option value="open">Waiting for a decision</option>
                <option value="resolved">Resolved</option>
                <option value="dismissed">Dismissed</option>
                <option value="all">All reports</option>
              </Select>
            )}
          </Field>
          <Field label="What was reported" id="rp-kind">
            {(p) => (
              <Select {...p} value={kind} onChange={(e) => setKind(e.target.value as ReportTarget | '')}>
                <option value="">Anything</option>
                {(Object.keys(TARGETS) as ReportTarget[]).map((k) => (
                  <option key={k} value={k}>
                    {TARGETS[k]}
                  </option>
                ))}
              </Select>
            )}
          </Field>
        </div>
        <Notice kind="error">{err}</Notice>
        <Notice kind="success">{info}</Notice>
        {reportsQ.isPending ? <PageLoading label="Loading the reports" /> : null}
        {reportsQ.isError ? (
          <section className="state" aria-labelledby="rp-err">
            <h2 id="rp-err">The reports did not load</h2>
            <p>{errorText(reportsQ.error)}</p>
            <Button onClick={() => void reportsQ.refetch()}>Try again</Button>
          </section>
        ) : null}
        {reportsQ.data && reports.length === 0 ? (
          <p className="lbl">{view === 'open' ? 'No reports are waiting.' : 'No reports match.'}</p>
        ) : null}
        {reports.length ? (
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">Reports</caption>
              <thead>
                <tr>
                  <th scope="col">Reported</th>
                  <th scope="col">Why</th>
                  <th scope="col">Filed</th>
                  <th scope="col">State</th>
                  <th scope="col" className="actions">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {reports.map((r) => (
                  <tr key={r.id} data-testid="report-row">
                    <td>
                      <span className="chip">{TARGETS[r.target_kind]}</span> <span className="mono">{r.target_id}</span>
                      {r.excerpt != null ? (
                        <span className="lbl block report-excerpt">“{r.excerpt}”</span>
                      ) : (
                        <span className="lbl block">No longer exists</span>
                      )}
                      {r.target_user_id ? <span className="lbl block mono">Owner {r.target_user_id}</span> : null}
                    </td>
                    <td>
                      {REASONS[r.reason]}
                      {r.details ? <span className="lbl block">“{r.details}”</span> : null}
                    </td>
                    <td>
                      {when(r.created_at)}
                      <span className="lbl block mono">{r.reporter_id ?? 'erased account'}</span>
                    </td>
                    <td>
                      {outcomeText(r)}
                      {r.note ? <span className="lbl block">“{r.note}”</span> : null}
                    </td>
                    <td className="actions">
                      {r.status === 'open' ? (
                        <div className="row-gap end">
                          <Button size="sm" variant="ghost" onClick={() => open(r, 'dismiss')} aria-label={`Dismiss report ${r.id}`}>
                            Dismiss
                          </Button>
                          <Button size="sm" variant="primary" onClick={() => open(r, 'resolve')} aria-label={`Act on report ${r.id}`}>
                            Act on it
                          </Button>
                        </div>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : null}
      </Sec>

      <Sec title="Who can report" sub="People report from the web chat. Off by default; reports filed earlier stay here.">
        <FlagSetting flagKey="abuse.reports.enabled" label="Let signed-in people report chats, messages, shared links and people" />
        <FlagSetting flagKey="abuse.reports.per_day" label="Reports one person may file per day" />
      </Sec>

      <Dialog
        open={decision !== null}
        onClose={() => setDecision(null)}
        title={decision?.kind === 'dismiss' ? 'Dismiss this report?' : 'Act on this report'}
        description={
          decision?.kind === 'dismiss'
            ? 'Nothing changes for the reported item. The decision is kept in the audit log.'
            : 'Disabling an account ends its sessions and stops its API keys at once; you can enable it again under People.'
        }
      >
        {decision ? (
          <form
            className="form-grid"
            onSubmit={(e) => {
              e.preventDefault();
              decide.mutate(decision);
            }}
          >
            {decision.kind === 'resolve' ? (
              <Field label="Action" id="rp-action">
                {(p) => (
                  <Select {...p} value={action} onChange={(e) => setAction(e.target.value as ReportAction)}>
                    {actionsFor(decision.report).map((a) => (
                      <option key={a} value={a}>
                        {ACTION_LABEL[a]}
                      </option>
                    ))}
                  </Select>
                )}
              </Field>
            ) : null}
            <Field label="Note for the audit log (optional)" id="rp-note">
              {(p) => <Textarea {...p} rows={2} maxLength={2000} value={note} onChange={(e) => setNote(e.target.value)} />}
            </Field>
            <div className="dlg-foot span-2">
              <Button variant="ghost" onClick={() => setDecision(null)}>
                Cancel
              </Button>
              <Button type="submit" variant={action === 'none' ? 'primary' : 'danger'} disabled={decide.isPending}>
                {decision.kind === 'dismiss' ? 'Dismiss report' : action === 'none' ? 'Close report' : ACTION_LABEL[action]}
              </Button>
            </div>
          </form>
        ) : null}
      </Dialog>
    </PeopleFrame>
  );
}
