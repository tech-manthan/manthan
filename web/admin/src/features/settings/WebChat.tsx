// /admin/settings/web-chat: the web chat's features per plan. Each feature is a flag; what
// everyone gets is the flag's value, and a plan that differs gets a rule matching that plan.
// This page reads and writes exactly those rules and overrides through /admin/flags, so it and
// the Feature flags page always show the same thing.
import { useState } from 'react';
import { Link } from '@tanstack/react-router';
import { useMutation, useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { FlagView, Json, Plan } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Switch } from '../../components/ui/checkbox';
import { Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { OVERRIDE_NOTE } from './FlagSetting';
import { valueText } from './flagText';
import { CHAT_FEATURES, planValue, planWrite, type ChatFeature } from './webChatText';

const VOICE_TEXT: Record<string, string> = { off: 'Off', server: 'Server', browser: 'Browser' };

function Control({ flag, value, label, disabled, onChange }: { flag: FlagView; value: Json; label: string; disabled: boolean; onChange: (v: Json) => void }) {
  if (flag.type === 'bool') return <Switch checked={value === true} disabled={disabled} aria-label={label} onCheckedChange={(on) => onChange(on)} />;
  if (flag.type === 'enum' && flag.allowed) {
    return (
      <Select aria-label={label} className="compact" value={String(value)} disabled={disabled} onChange={(e) => onChange(e.target.value)}>
        {flag.allowed.map((a) => (
          <option key={a} value={a}>
            {VOICE_TEXT[a] ?? a}
          </option>
        ))}
      </Select>
    );
  }
  return <span className="mono">{valueText(flag.type, value)}</span>;
}

function Row({ feature, flag, plans, onError }: { feature: ChatFeature; flag: FlagView; plans: Plan[]; onError: (m: string | null) => void }) {
  const qc = useQueryClient();
  const done = () => {
    onError(null);
    void qc.invalidateQueries({ queryKey: qk.flag(flag.key) });
    void qc.invalidateQueries({ queryKey: qk.flags });
  };
  const fail = (e: unknown) => onError(`${feature.label}: ${errorText(e)}`);
  const base = useMutation({ mutationFn: (v: Json) => ep.setOverride(flag.key, v, OVERRIDE_NOTE), onSuccess: done, onError: fail });
  const write = useMutation({
    mutationFn: async ({ plan, value }: { plan: string; value: Json }) => {
      const w = planWrite(flag, plan, value);
      if (w.kind === 'create') await ep.createRule(flag.key, w.body);
      else if (w.kind === 'update') await ep.updateRule(flag.key, w.id, { value: w.value });
      else if (w.kind === 'delete') await ep.deleteRule(flag.key, w.id);
    },
    onSuccess: done,
    onError: fail,
  });
  const busy = base.isPending || write.isPending;
  const planScoped = flag.scopes.includes('plan');
  return (
    <tr data-testid="chat-feature-row">
      <th scope="row">
        {feature.label}
        <Link to="/admin/settings/flags/$key" params={{ key: flag.key }} className="mono link quiet block">
          {flag.key}
        </Link>
      </th>
      <td>
        <Control flag={flag} value={flag.value} label={`${feature.label} for everyone`} disabled={busy} onChange={(v) => base.mutate(v)} />
      </td>
      {plans.map((p) => {
        if (!planScoped) {
          return (
            <td key={p.id} className="lbl">
              Same for every plan
            </td>
          );
        }
        const pv = planValue(flag, p.name);
        return (
          <td key={p.id}>
            {pv.from === 'rule' ? (
              <span>
                <span className="mono">{valueText(flag.type, pv.value)}</span>{' '}
                <Link to="/admin/settings/flags/$key" params={{ key: flag.key }} className="link lbl" aria-label={`${feature.label} for ${p.display_name} is set by another rule: open the flag`}>
                  By another rule
                </Link>
              </span>
            ) : (
              <Control
                flag={flag}
                value={pv.value}
                label={`${feature.label} for ${p.display_name}`}
                disabled={busy}
                onChange={(v) => write.mutate({ plan: p.name, value: v })}
              />
            )}
            {pv.from === 'own' ? <span className="lbl block">Differs from everyone</span> : null}
            {pv.partial ? <span className="lbl block">Some people differ by rule</span> : null}
          </td>
        );
      })}
    </tr>
  );
}

export function WebChat() {
  const plansQ = useQuery({ queryKey: qk.plans, queryFn: () => ep.plans() });
  const uiQ = useQuery({ queryKey: qk.flag('features.web_chat_ui'), queryFn: () => ep.flag('features.web_chat_ui'), retry: false });
  const flagQs = useQueries({ queries: CHAT_FEATURES.map((f) => ({ queryKey: qk.flag(f.key), queryFn: () => ep.flag(f.key), retry: false })) });
  const [err, setErr] = useState<string | null>(null);
  const plans = plansQ.data?.data ?? [];
  const loading = plansQ.isPending || flagQs.some((q) => q.isPending);
  const failed = flagQs.find((q) => q.isError && !(q.error instanceof ApiError && q.error.code === 'flag_not_found'));

  return (
    <SettingsFrame>
      <Notice kind="error">{err ?? (plansQ.isError ? errorText(plansQ.error) : failed ? errorText(failed.error) : null)}</Notice>
      {uiQ.data && uiQ.data.value !== true ? (
        <Notice kind="warning">
          The web chat is off on this server. Turn on{' '}
          <Link to="/admin/settings/flags/$key" params={{ key: 'features.web_chat_ui' }} className="link">
            features.web_chat_ui
          </Link>{' '}
          to open it; these settings apply once it is on.
        </Notice>
      ) : null}
      <Sec
        title="Web chat features per plan"
        sub="“Everyone” is what each person gets unless their plan differs. A different value for a plan is saved as a flag rule that matches the plan, so the Feature flags page shows the same."
      >
        {loading ? (
          <p className="lbl" role="status">
            Loading…
          </p>
        ) : (
          <div className="table-scroll">
            <table className="t plans-table">
              <caption className="sr-only">Web chat features for everyone and for each plan</caption>
              <thead>
                <tr>
                  <th scope="col">Feature</th>
                  <th scope="col">Everyone</th>
                  {plans.map((p) => (
                    <th key={p.id} scope="col">
                      {p.display_name}
                      <span className="lbl block mono">{p.name}</span>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {CHAT_FEATURES.map((f, i) => {
                  const flag = flagQs[i]?.data;
                  if (!flag) return null;
                  return <Row key={f.key} feature={f} flag={flag} plans={plans} onError={setErr} />;
                })}
              </tbody>
            </table>
          </div>
        )}
        <p className="hint">
          Web search also needs a search provider, uploads need the Files API (features.files), and voice on the server needs a transcription model. Memory must still be turned on by each person.
        </p>
      </Sec>
    </SettingsFrame>
  );
}
