// /admin/settings/flags: every runtime setting (row 66) with its value and where it comes from,
// filtered by text, type and "only changed". Each opens its detail page.
import { useMemo, useState } from 'react';
import { ErrorText } from '../../components/DocsLink';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { FlagType } from '../../lib/api/types';
import { num } from '../../lib/format';
import { qk } from '../../lib/query';
import { CheckRow } from '../../components/ui/checkbox';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { matchesFlag, sourceLabel, typeLabel, valueText } from './flagText';

const TYPES: FlagType[] = ['bool', 'enum', 'int', 'duration', 'string', 'list', 'json'];

export function Flags() {
  const q = useQuery({ queryKey: [...qk.flags, 'list'], queryFn: () => ep.flags() });
  const [text, setText] = useState('');
  const [type, setType] = useState<FlagType | ''>('');
  const [changedOnly, setChangedOnly] = useState(false);
  const all = q.data?.data ?? [];
  const shown = useMemo(() => all.filter((f) => matchesFlag(f, { q: text, type, changedOnly })), [all, text, type, changedOnly]);

  return (
    <SettingsFrame>
      <Sec title="Feature flags" sub="Every setting, by its config name. A value set here wins over the config file, which wins over the default.">
        <div className="filters inline-form" role="search" aria-label="Find flags">
          <Field label="Search flags" id="fl-q">
            {(p) => <Input {...p} type="search" value={text} onChange={(e) => setText(e.target.value)} placeholder="Name or description" />}
          </Field>
          <Field label="Type" id="fl-type">
            {(p) => (
              <Select {...p} value={type} onChange={(e) => setType(e.target.value as FlagType | '')}>
                <option value="">Any type</option>
                {TYPES.map((t) => (
                  <option key={t} value={t}>
                    {typeLabel(t)}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <CheckRow checked={changedOnly} onCheckedChange={setChangedOnly}>
            Only changed
          </CheckRow>
        </div>
        <Notice kind="error">{q.isError ? <ErrorText error={q.error} /> : null}</Notice>
        <div className="table-scroll">
          <table className="t flags-table">
            <caption className="sr-only">Feature flags</caption>
            <thead>
              <tr>
                <th scope="col">Flag</th>
                <th scope="col">Value</th>
                <th scope="col">Set by</th>
              </tr>
            </thead>
            <tbody>
              {q.isPending ? (
                <tr>
                  <td colSpan={3} className="dim" role="status">
                    Loading flags…
                  </td>
                </tr>
              ) : null}
              {shown.map((f) => (
                <tr key={f.key} data-testid="flag-row">
                  <td>
                    <Link to="/admin/settings/flags/$key" params={{ key: f.key }} className="mono link">
                      {f.key}
                    </Link>
                    <span className="lbl block">
                      {typeLabel(f.type)}
                      {f.description ? ` · ${f.description}` : ''}
                    </span>
                  </td>
                  <td className="mono flag-value">{valueText(f.type, f.value)}</td>
                  <td>
                    {sourceLabel(f.source)}
                    {f.pending_restart ? <span className="lbl block">Takes effect after a restart</span> : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
        {q.data ? (
          <p className="lbl" role="status">
            Showing {num(shown.length)} of {num(all.length)} flags
          </p>
        ) : null}
      </Sec>
    </SettingsFrame>
  );
}
