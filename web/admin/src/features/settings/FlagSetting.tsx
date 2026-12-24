// One runtime setting backed by a feature flag (GET/PUT/DELETE /admin/flags/{key}): reads the
// value in effect and where it comes from, saves an override, and can drop the override so the
// config file's value applies again. Used by Settings, Invites and Plans.
import { useEffect, useId, useState, type ReactNode } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { FlagView, Json } from '../../lib/api/types';
import { errorText, when } from '../../lib/format';
import { parseInput, toInput } from '../../lib/flagvalue';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Switch } from '../../components/ui/checkbox';
import { Input, Textarea } from '../../components/ui/field';
import { sourceLabel, valueText } from './flagText';

export const OVERRIDE_NOTE = 'Changed in the web UI';

export function useFlag(key: string) {
  return useQuery({ queryKey: qk.flag(key), queryFn: () => ep.flag(key), retry: false });
}

/** Saves and clears the override of one flag, keeping the cached views in step. */
export function useFlagWrite(key: string) {
  const qc = useQueryClient();
  const done = (v: FlagView) => {
    qc.setQueryData(qk.flag(key), (old: FlagView | undefined) => ({ ...old, ...v }));
    void qc.invalidateQueries({ queryKey: qk.flags });
  };
  const set = useMutation({ mutationFn: (value: Json) => ep.setOverride(key, value, OVERRIDE_NOTE), onSuccess: done });
  const clear = useMutation({ mutationFn: () => ep.clearOverride(key), onSuccess: done });
  return { set, clear };
}

export interface Option {
  value: string;
  label: ReactNode;
  hint?: ReactNode;
}

interface Props {
  flagKey: string;
  label: ReactNode;
  hint?: ReactNode;
  /** For enum flags: the choices in words, shown as radio buttons. */
  options?: Option[];
}

/** Where the value comes from, and a way back to the config value when it is set here. */
export function FlagSource({ flag, onClear, clearing }: { flag: FlagView; onClear?: () => void; clearing?: boolean }) {
  return (
    <p className="lbl flag-src">
      <span>
        {sourceLabel(flag.source)}
        {flag.override ? ` · ${when(flag.override.updated_at)}` : null}
      </span>
      {flag.pending_restart ? <span className="chip">Takes effect after a restart</span> : null}
      {flag.override && onClear ? (
        <Button size="sm" variant="ghost" onClick={onClear} disabled={clearing}>
          Use the config value
        </Button>
      ) : null}
      <Link to="/admin/settings/flags/$key" params={{ key: flag.key }} className="mono link quiet">
        {flag.key}
      </Link>
    </p>
  );
}

export function FlagSetting({ flagKey, label, hint, options }: Props) {
  const q = useFlag(flagKey);
  const { set, clear } = useFlagWrite(flagKey);
  const [draft, setDraft] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const id = `fs${useId().replace(/:/g, '')}`;
  const flag = q.data;

  useEffect(() => {
    if (flag) setDraft(toInput(flag.type, flag.value));
  }, [flag?.value, flag?.type]);

  const save = (value: Json) => {
    setErr(null);
    set.mutate(value, { onError: (e) => setErr(errorText(e)) });
  };

  if (q.isPending) {
    return (
      <div className="setting" role="status">
        <span className="setting-label">{label}</span>
        <span className="lbl">Loading…</span>
      </div>
    );
  }
  if (q.isError || !flag) {
    const missing = q.error instanceof ApiError && q.error.code === 'flag_not_found';
    return (
      <div className="setting">
        <span className="setting-label">{label}</span>
        <span className="lbl">{missing ? 'This server does not have this setting.' : errorText(q.error)}</span>
      </div>
    );
  }

  const busy = set.isPending || clear.isPending;
  const footer = (
    <>
      {err ? (
        <p className="hint error" role="alert">
          {err}
        </p>
      ) : null}
      <FlagSource flag={flag} clearing={busy} onClear={() => clear.mutate(undefined, { onError: (e) => setErr(errorText(e)) })} />
    </>
  );

  if (flag.type === 'bool') {
    return (
      <div className="setting">
        <div className="setting-row">
          <div>
            <label className="setting-label" htmlFor={id}>
              {label}
            </label>
            {hint ? <p className="hint">{hint}</p> : null}
          </div>
          <Switch id={id} checked={flag.value === true} onCheckedChange={(on) => save(on)} aria-label={typeof label === 'string' ? label : undefined} />
        </div>
        {footer}
      </div>
    );
  }

  if ((flag.type === 'enum' || flag.type === 'string') && options) {
    return (
      <fieldset className="setting choices">
        <legend className="setting-label">{label}</legend>
        {hint ? <p className="hint">{hint}</p> : null}
        {options.map((o) => (
          <label key={o.value} className="radio-row">
            <input type="radio" name={id} value={o.value} checked={draft === o.value} onChange={() => setDraft(o.value)} />
            <span>
              <span className="choice-title">{o.label}</span>
              {o.hint ? <span className="lbl"> {o.hint}</span> : null}
            </span>
          </label>
        ))}
        <div className="row-gap">
          <Button variant="primary" size="sm" disabled={busy || draft === flag.value} onClick={() => save(draft)}>
            Save
          </Button>
          {draft !== flag.value ? <span className="lbl">Now: {valueText(flag.type, flag.value)}</span> : null}
        </div>
        {footer}
      </fieldset>
    );
  }

  const parsed = parseInput(flag.type, draft, flag.allowed);
  const dirty = draft !== toInput(flag.type, flag.value);
  return (
    <form
      className="setting"
      onSubmit={(e) => {
        e.preventDefault();
        if (!parsed.ok) {
          setErr(parsed.error);
          return;
        }
        save(parsed.value);
      }}
    >
      <label className="setting-label" htmlFor={id}>
        {label}
      </label>
      {hint ? <p className="hint">{hint}</p> : null}
      <div className="row-gap setting-input">
        {flag.type === 'enum' && flag.allowed ? (
          <select id={id} className="input" value={draft} onChange={(e) => setDraft(e.target.value)}>
            {flag.allowed.map((a) => (
              <option key={a} value={a}>
                {a}
              </option>
            ))}
          </select>
        ) : flag.type === 'list' || flag.type === 'json' ? (
          <Textarea id={id} rows={3} value={draft} onChange={(e) => setDraft(e.target.value)} aria-describedby={flag.type === 'list' ? `${id}-l` : undefined} />
        ) : (
          <Input id={id} value={draft} inputMode={flag.type === 'int' ? 'numeric' : undefined} onChange={(e) => setDraft(e.target.value)} />
        )}
        <Button type="submit" variant="primary" size="sm" disabled={busy || !dirty}>
          Save
        </Button>
      </div>
      {flag.type === 'list' ? (
        <p id={`${id}-l`} className="hint">
          One per line, or separated by commas.
        </p>
      ) : null}
      {footer}
    </form>
  );
}
