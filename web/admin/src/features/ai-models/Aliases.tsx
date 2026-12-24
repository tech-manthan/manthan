// Aliases (rows 58–60): other model names apps may ask for, each mapped to a model here.
// Aliases from the config file are read-only.
import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { AdminModel, ModelAlias } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { validModelName } from '../../lib/validate';
import { Button } from '../../components/ui/button';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { Sec } from '../../app/shell/Section';

export function Aliases({ models }: { models: AdminModel[] }) {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.aliases, queryFn: () => ep.aliases() });
  const [alias, setAlias] = useState('');
  const [target, setTarget] = useState('');
  const [editing, setEditing] = useState<string | null>(null);
  const [editTarget, setEditTarget] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const names = models.map((m) => m.name);
  const chosen = target || names[0] || '';

  const done = () => void qc.invalidateQueries({ queryKey: qk.aliases }).then(() => qc.invalidateQueries({ queryKey: qk.models }));
  const put = useMutation({
    mutationFn: ({ a, m }: { a: string; m: string }) => ep.setAlias(a, m),
    onSuccess: () => {
      setAlias('');
      setEditing(null);
      done();
    },
    onError: (e) => setErr(errorText(e)),
  });
  const del = useMutation({ mutationFn: (a: string) => ep.deleteAlias(a), onSuccess: done, onError: (e) => setErr(errorText(e)) });

  function add(e: FormEvent): void {
    e.preventDefault();
    setErr(null);
    const a = alias.trim();
    if (!validModelName(a)) return setErr('Aliases are 1–64 lowercase letters, digits, "-", "_" or ".".');
    if (names.includes(a)) return setErr(`${a} is already the name of a model.`);
    if (!chosen) return setErr('Add a model first.');
    put.mutate({ a, m: chosen });
  }

  const rows: ModelAlias[] = q.data?.data ?? [];
  return (
    <Sec title="Aliases" sub="Apps that ask for another model name get the one you pick here.">
      <Notice kind="error">{err ?? (q.isError ? errorText(q.error) : null)}</Notice>
      {rows.length ? (
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Model aliases</caption>
            <thead>
              <tr>
                <th scope="col">When an app asks for</th>
                <th scope="col">It gets</th>
                <th scope="col">Set in</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.alias}>
                  <td className="mono">{r.alias}</td>
                  <td className="mono">
                    {editing === r.alias ? (
                      <Select aria-label={`Model for ${r.alias}`} value={editTarget} onChange={(e) => setEditTarget(e.target.value)}>
                        {names.map((n) => (
                          <option key={n} value={n}>
                            {n}
                          </option>
                        ))}
                      </Select>
                    ) : (
                      r.model
                    )}
                  </td>
                  <td>{r.source === 'config' ? 'Config file' : 'Here'}</td>
                  <td className="actions">
                    {r.source === 'config' ? (
                      <span className="lbl">Read only</span>
                    ) : editing === r.alias ? (
                      <div className="row-gap end">
                        <Button size="sm" variant="ghost" onClick={() => setEditing(null)}>
                          Cancel
                        </Button>
                        <Button size="sm" variant="primary" disabled={put.isPending} onClick={() => put.mutate({ a: r.alias, m: editTarget })}>
                          Save
                        </Button>
                      </div>
                    ) : (
                      <div className="row-gap end">
                        <Button
                          size="sm"
                          variant="ghost"
                          aria-label={`Edit alias ${r.alias}`}
                          onClick={() => {
                            setEditing(r.alias);
                            setEditTarget(r.model);
                          }}
                        >
                          Edit
                        </Button>
                        <Button size="sm" variant="ghost" aria-label={`Delete alias ${r.alias}`} disabled={del.isPending} onClick={() => del.mutate(r.alias)}>
                          Remove
                        </Button>
                      </div>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : q.data ? (
        <p className="lbl">No aliases yet.</p>
      ) : null}
      <form className="inline-form" onSubmit={add} noValidate>
        <Field label="Alias" id="al-name" hint="For example gpt-4o-mini">
          {(p) => <Input {...p} className="mono" value={alias} onChange={(e) => setAlias(e.target.value)} autoComplete="off" spellCheck={false} />}
        </Field>
        <Field label="Gets the model" id="al-model">
          {(p) => (
            <Select {...p} value={chosen} onChange={(e) => setTarget(e.target.value)}>
              {names.map((n) => (
                <option key={n} value={n}>
                  {n}
                </option>
              ))}
            </Select>
          )}
        </Field>
        <Button type="submit" disabled={put.isPending}>
          Add an alias
        </Button>
      </form>
    </Sec>
  );
}
