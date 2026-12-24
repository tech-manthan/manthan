// /keys: your API keys (TanStack Table), create (dialog, with re-authentication when the
// server asks), the shown-once reveal, revoke, and the connection details for apps.
// "Everyone's keys" from the design needs an admin endpoint first (request 124).
import { useMemo, useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { createColumnHelper, tableFeatures, useTable } from '@tanstack/react-table';
import { Plus } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { ApiKey, CreatedApiKey } from '../../lib/api/types';
import { errorText, num } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { PageHead } from '../../app/shell/PageHead';
import { CreateKeyDialog, RevealKeyDialog } from './KeyDialogs';
import { ago, expiryText, keyState, scopeLabel } from './keyText';

const features = tableFeatures({});
const col = createColumnHelper<typeof features, ApiKey>();

export function Keys() {
  const { user } = useSession();
  const qc = useQueryClient();
  const keysQ = useQuery({ queryKey: qk.keys, queryFn: () => ep.myKeys({ limit: 200 }) });
  const modelsQ = useQuery({ queryKey: qk.myModels, queryFn: () => ep.myModels(), retry: false });
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<CreatedApiKey | null>(null);
  const [revoking, setRevoking] = useState<ApiKey | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const now = Math.floor(Date.now() / 1000);

  const revoke = useMutation({
    mutationFn: (k: ApiKey) => ep.revokeKey(k.id),
    onSuccess: () => {
      setRevoking(null);
      void qc.invalidateQueries({ queryKey: qk.keys });
    },
    onError: (e) => setErr(errorText(e)),
  });

  // Revoked keys are history: listed last, dimmed.
  const data = useMemo(() => {
    const all = keysQ.data?.data ?? [];
    return [...all].sort((a, b) => Number(!!a.revoked_at) - Number(!!b.revoked_at) || b.created_at - a.created_at);
  }, [keysQ.data]);

  const columns = useMemo(
    () => col.columns([
      col.accessor('name', { header: 'Name', cell: (c) => <span className="key-name">{c.getValue()}</span> }),
      col.accessor('prefix', { header: 'Key', cell: (c) => <span className="mono">{c.getValue()}…</span> }),
      col.accessor('scopes', {
        header: 'Can use',
        cell: (c) => (
          <div className="row-gap chips-row">
            {c.getValue().map((s) => (
              <span key={s} className="chip">
                {scopeLabel(s)}
              </span>
            ))}
          </div>
        ),
      }),
      col.accessor('last_used_at', {
        header: 'Last used',
        cell: (c) => {
          const v = c.getValue();
          const recent = v !== null && now - v < 300;
          return (
            <span className="row-gap">
              {recent ? <Lamp state="live" small /> : null}
              {ago(v, now)}
            </span>
          );
        },
      }),
      col.display({
        id: 'expires',
        header: 'Expires',
        cell: (c) => {
          const k = c.row.original;
          const st = keyState(k, now);
          if (st === 'revoked') return <span>Revoked</span>;
          return <span className={st === 'expired' ? 'bad' : undefined}>{expiryText(k.expires_at, now)}</span>;
        },
      }),
      col.display({
        id: 'actions',
        header: () => <span className="sr-only">Actions</span>,
        cell: (c) => {
          const k = c.row.original;
          if (k.revoked_at) return null;
          return (
            <Button size="sm" variant="ghost" aria-label={`Revoke key ${k.name}`} onClick={() => setRevoking(k)}>
              Revoke
            </Button>
          );
        },
      }),
    ]),
    [now],
  );

  const table = useTable({ features, data, columns });
  const plan = user?.plan;
  const baseUrl = `${window.location.origin}/v1`;
  const myModels = modelsQ.data?.data.map((m) => m.id) ?? [];

  return (
    <>
      <PageHead
        title="Keys"
        sub="Use a key wherever an app asks for an OpenAI API key."
        actions={
          <Button variant="primary" onClick={() => setCreating(true)}>
            <Plus className="ico" aria-hidden="true" />
            Create a key
          </Button>
        }
      />
      <nav className="tabs" aria-label="Whose keys">
        <a href="#keys" aria-current="page">
          Your keys <span className="mono lbl">{num(data.filter((k) => !k.revoked_at).length)}</span>
        </a>
      </nav>
      <Notice kind="error">{err ?? (keysQ.isError ? errorText(keysQ.error) : null)}</Notice>
      {keysQ.data && data.length === 0 ? (
        <section className="state" aria-labelledby="nokeys-h">
          <h2 id="nokeys-h">No keys yet</h2>
          <p>Make a key for each app or machine, so you can revoke one without breaking the others.</p>
          <Button variant="primary" onClick={() => setCreating(true)}>
            Create a key
          </Button>
        </section>
      ) : (
        <div className="table-scroll" id="keys">
          <table className="t keys-table">
            <caption className="sr-only">Your API keys</caption>
            <thead>
              {table.getHeaderGroups().map((hg) => (
                <tr key={hg.id}>
                  {hg.headers.map((h) => (
                    <th key={h.id} scope="col" className={h.column.id === 'actions' ? 'actions' : undefined}>
                      <table.FlexRender header={h} />
                    </th>
                  ))}
                </tr>
              ))}
            </thead>
            <tbody>
              {keysQ.isPending ? (
                <tr>
                  <td colSpan={columns.length} className="dim" role="status">
                    Loading your keys…
                  </td>
                </tr>
              ) : null}
              {table.getRowModel().rows.map((row) => (
                <tr key={row.id} className={row.original.revoked_at || keyState(row.original, now) === 'expired' ? 'dim' : undefined} data-testid="key-row">
                  {row.getAllCells().map((cell) => (
                    <td key={cell.id} className={cell.column.id === 'actions' ? 'actions' : undefined}>
                      <table.FlexRender cell={cell} />
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <section className="card strip" aria-label="Connection details">
        <div>
          <span className="k">Base URL</span>
          <div className="row-gap">
            <code className="mono">{baseUrl}</code>
            <CopyButton value={baseUrl} label="Copy base URL" iconOnly />
          </div>
        </div>
        <div>
          <span className="k">Models you can use</span>
          <span className="mono">{modelsQ.isError ? '—' : myModels.length ? myModels.join(', ') : modelsQ.data ? 'None yet' : '…'}</span>
        </div>
        {plan ? (
          <div>
            <span className="k">Your plan</span>
            <span>
              {plan.display_name} · {num(plan.rpm)} requests a minute, {num(plan.tokens_per_day)} tokens a day
            </span>
          </div>
        ) : null}
      </section>

      <CreateKeyDialog
        open={creating}
        onClose={() => setCreating(false)}
        onCreated={(k) => {
          setCreating(false);
          setCreated(k);
        }}
      />
      <RevealKeyDialog created={created} model={myModels[0] ?? null} onDone={() => setCreated(null)} />
      <Dialog open={revoking !== null} onClose={() => setRevoking(null)} title="Revoke this key?" description="Programs using it stop working straight away. This cannot be undone.">
        {revoking ? (
          <>
            <p>
              <strong>{revoking.name}</strong> <span className="mono muted">{revoking.prefix}…</span>
            </p>
            <div className="dlg-foot">
              <Button variant="ghost" onClick={() => setRevoking(null)}>
                Cancel
              </Button>
              <Button variant="danger" disabled={revoke.isPending} onClick={() => revoke.mutate(revoking)}>
                Revoke key
              </Button>
            </div>
          </>
        ) : null}
      </Dialog>
    </>
  );
}
