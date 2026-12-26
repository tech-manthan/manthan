// /admin/settings/connectors: remote MCP servers whose tools the web chat may use. Each is added,
// tested (which also reads its tool list), turned on and off, limited to plans and roles, and
// removed here. Tokens and client secrets are sent once, stored sealed, and never shown again.
import { useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { Connector, ConnectorAuth, CreateConnector, Role, UpdateConnector } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow, Switch } from '../../components/ui/checkbox';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';

export const AUTH_TEXT: Record<ConnectorAuth, string> = {
  none: 'None',
  bearer: 'Bearer token',
  oauth_client_credentials: 'OAuth client credentials',
};

/** A comma or space separated list, trimmed, without empty or repeated entries. */
export function splitList(s: string): string[] {
  return [...new Set(s.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean))];
}

const text = (e: unknown): string => {
  if (e instanceof ApiError && e.code === 'feature_disabled') return 'Set a sealing key (secrets.sealing_key) first: connector tokens are stored sealed.';
  if (e instanceof ApiError && e.code === 'already_exists') return 'A connector with this name already exists.';
  return errorText(e);
};

function ConnectorForm({ editing, onDone }: { editing: Connector | null; onDone: () => void }) {
  const qc = useQueryClient();
  const [name, setName] = useState(editing?.name ?? '');
  const [title, setTitle] = useState(editing?.title ?? '');
  const [url, setUrl] = useState(editing?.url ?? '');
  const [auth, setAuth] = useState<ConnectorAuth>(editing?.auth ?? 'none');
  const [secret, setSecret] = useState('');
  const [tokenUrl, setTokenUrl] = useState(editing?.oauth?.token_url ?? '');
  const [clientId, setClientId] = useState(editing?.oauth?.client_id ?? '');
  const [scope, setScope] = useState(editing?.oauth?.scope ?? '');
  const [plans, setPlans] = useState((editing?.allowed_plans ?? []).join(', '));
  const [admins, setAdmins] = useState(editing?.allowed_roles.includes('admin') ?? false);
  const [members, setMembers] = useState(editing?.allowed_roles.includes('member') ?? false);
  const [readOnly, setReadOnly] = useState<string[]>(editing?.read_only_tools ?? []);
  const [logArgs, setLogArgs] = useState(editing?.log_arguments ?? false);
  const [error, setError] = useState<string | null>(null);

  const save = useMutation({
    mutationFn: async () => {
      const roles: Role[] = [...(admins ? (['admin'] as Role[]) : []), ...(members ? (['member'] as Role[]) : [])];
      const body: UpdateConnector = {
        name: name.trim(),
        title: title.trim() || undefined,
        url: url.trim(),
        auth,
        allowed_plans: splitList(plans),
        allowed_roles: roles,
        read_only_tools: readOnly,
        log_arguments: logArgs,
        ...(auth === 'oauth_client_credentials'
          ? { oauth: { token_url: tokenUrl.trim(), client_id: clientId.trim(), ...(scope.trim() ? { scope: scope.trim() } : {}) } }
          : {}),
        ...(secret ? { secret } : {}),
      };
      if (editing) return ep.updateConnector(editing.id, body);
      return ep.createConnector({ ...body, enabled: true } as CreateConnector);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.connectors });
      onDone();
    },
    onError: (e) => setError(text(e)),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    setError(null);
    if (auth !== 'none' && !secret && !editing?.has_secret) {
      setError(auth === 'bearer' ? 'Type the token.' : 'Type the client secret.');
      return;
    }
    save.mutate();
  }

  const needsSecret = auth !== 'none';
  return (
    <form className="form" onSubmit={submit}>
      <div className="grid-3">
        <Field label="Name" id="con-name" hint="Lowercase letters, digits, - and _; the model sees tools as name__tool">
          {(ids) => <Input {...ids} required pattern="[a-z0-9][a-z0-9_\-]*" maxLength={32} value={name} onChange={(e) => setName(e.target.value)} />}
        </Field>
        <Field label="Title" id="con-title" hint="Shown in the chat's tools menu">
          {(ids) => <Input {...ids} maxLength={80} value={title} onChange={(e) => setTitle(e.target.value)} />}
        </Field>
      </div>
      <Field label="Server URL" id="con-url" hint="The MCP endpoint (Streamable HTTP), the address that ends in /mcp on most servers">
        {(ids) => <Input {...ids} required type="url" value={url} onChange={(e) => setUrl(e.target.value)} />}
      </Field>
      <Field label="Sign-in" id="con-auth">
        {(ids) => (
          <Select {...ids} value={auth} onChange={(e) => setAuth(e.target.value as ConnectorAuth)}>
            {(Object.keys(AUTH_TEXT) as ConnectorAuth[]).map((k) => (
              <option key={k} value={k}>
                {AUTH_TEXT[k]}
              </option>
            ))}
          </Select>
        )}
      </Field>
      {auth === 'oauth_client_credentials' ? (
        <div className="grid-3">
          <Field label="Token URL" id="con-token-url">
            {(ids) => <Input {...ids} required type="url" value={tokenUrl} onChange={(e) => setTokenUrl(e.target.value)} />}
          </Field>
          <Field label="Client ID" id="con-client-id">
            {(ids) => <Input {...ids} required value={clientId} onChange={(e) => setClientId(e.target.value)} />}
          </Field>
          <Field label="Scope" id="con-scope" hint="Optional">
            {(ids) => <Input {...ids} value={scope} onChange={(e) => setScope(e.target.value)} />}
          </Field>
        </div>
      ) : null}
      {needsSecret ? (
        <Field
          label={auth === 'bearer' ? 'Token' : 'Client secret'}
          id="con-secret"
          hint={editing?.has_secret ? 'A secret is stored. Type a new one to replace it.' : 'Stored sealed with the server’s sealing key; never shown again.'}
        >
          {(ids) => <Input {...ids} type="password" autoComplete="off" value={secret} onChange={(e) => setSecret(e.target.value)} />}
        </Field>
      ) : null}
      <Field label="Plans" id="con-plans" hint="Plan names, separated by commas. Empty: every plan.">
        {(ids) => <Input {...ids} value={plans} onChange={(e) => setPlans(e.target.value)} />}
      </Field>
      <div className="field-row">
        <span className="label">Roles (none ticked: everyone)</span>
        <CheckRow checked={admins} onCheckedChange={setAdmins}>
          Admins
        </CheckRow>
        <CheckRow checked={members} onCheckedChange={setMembers}>
          Members
        </CheckRow>
      </div>
      {editing?.tools.length ? (
        <div className="field-row">
          <span className="label">Tools that run without asking (read-only)</span>
          <p className="hint">Every other tool shows the person a card with Allow once and Deny. The server's own hints are shown, but only your choice counts.</p>
          {editing.tools.map((t) => (
            <CheckRow
              key={t.name}
              checked={readOnly.includes(t.name)}
              onCheckedChange={(on) => setReadOnly((r) => (on ? [...r, t.name] : r.filter((x) => x !== t.name)))}
            >
              <span className="mono">{t.name}</span>
              {t.read_only_hint ? <span className="dim"> (server says read-only)</span> : null}
              {t.destructive_hint ? <span className="dim"> (server says destructive)</span> : null}
            </CheckRow>
          ))}
        </div>
      ) : editing ? (
        <p className="hint">Test the connector to read its tools, then choose which may run without asking.</p>
      ) : null}
      <CheckRow checked={logArgs} onCheckedChange={setLogArgs}>
        Keep small tool arguments (up to 1 KB) in the audit log
      </CheckRow>
      <Notice kind="error">{error}</Notice>
      <div className="row-gap">
        <Button type="submit" variant="primary" disabled={save.isPending}>
          {editing ? 'Save' : 'Add connector'}
        </Button>
        <Button variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

export function Connectors() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.connectors, queryFn: () => ep.connectors(), retry: false });
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<Connector | null>(null);
  const [removing, setRemoving] = useState<Connector | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<string | null>(null);
  const refresh = () => void qc.invalidateQueries({ queryKey: qk.connectors });
  const toggle = useMutation({
    mutationFn: (c: Connector) => ep.updateConnector(c.id, { enabled: !c.enabled }),
    onSuccess: refresh,
    onError: (e) => setError(text(e)),
  });
  const test = useMutation({
    mutationFn: (c: Connector) => ep.testConnector(c.id),
    onSuccess: (r) => {
      setError(null);
      setResult(r.ok ? `${r.connector.title}: connected${r.server_name ? ` to ${r.server_name}` : ''}, ${r.connector.tools.length} tools.` : null);
      if (!r.ok) setError(`${r.connector.title}: ${r.error ?? 'the test failed.'}`);
      refresh();
    },
    onError: (e) => setError(text(e)),
  });
  const remove = useMutation({
    mutationFn: (c: Connector) => ep.deleteConnector(c.id),
    onSuccess: () => {
      setRemoving(null);
      refresh();
    },
    onError: (e) => setError(text(e)),
  });
  const list = q.data?.data ?? [];
  const close = () => {
    setAdding(false);
    setEditing(null);
  };

  return (
    <SettingsFrame>
      <Sec
        title="Connectors"
        sub="Remote MCP servers whose tools the web chat may use. The chat offers them only while the flag chat.tools.mcp.enabled is on."
        aside={<Button onClick={() => setAdding(true)}>Add connector</Button>}
      >
        <Notice kind="info">
          Turn on{' '}
          <Link to="/admin/settings/flags/$key" params={{ key: 'chat.tools.mcp.enabled' }} className="link">
            chat.tools.mcp.enabled
          </Link>{' '}
          for the plans that may use connectors.
        </Notice>
        <div className="table-scroll">
          <table className="t">
            <caption className="sr-only">Connectors</caption>
            <thead>
              <tr>
                <th scope="col">Name</th>
                <th scope="col">Server</th>
                <th scope="col">Sign-in</th>
                <th scope="col">Tools</th>
                <th scope="col">On</th>
                <th scope="col" className="actions">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {list.map((c) => (
                <tr key={c.id}>
                  <td>
                    {c.title} <span className="mono dim">{c.name}</span>
                  </td>
                  <td className="mono">{c.url}</td>
                  <td>{AUTH_TEXT[c.auth]}</td>
                  <td>{c.tools_checked_at ? c.tools.length : <span className="dim">not tested</span>}</td>
                  <td>
                    <Switch checked={c.enabled} onCheckedChange={() => toggle.mutate(c)} aria-label={`${c.title} on`} />
                  </td>
                  <td className="actions">
                    <Button size="sm" variant="ghost" aria-label={`Test ${c.title}`} disabled={test.isPending} onClick={() => test.mutate(c)}>
                      Test
                    </Button>
                    <Button size="sm" variant="ghost" aria-label={`Edit ${c.title}`} onClick={() => setEditing(c)}>
                      Edit
                    </Button>
                    <Button size="sm" variant="ghost" aria-label={`Remove ${c.title}`} onClick={() => setRemoving(c)}>
                      Remove
                    </Button>
                  </td>
                </tr>
              ))}
              {q.data && list.length === 0 ? (
                <tr>
                  <td colSpan={6} className="dim">
                    No connectors yet.
                  </td>
                </tr>
              ) : null}
            </tbody>
          </table>
        </div>
        <Notice kind="success">{result}</Notice>
        <Notice kind="error">{error ?? (q.error ? text(q.error) : null)}</Notice>
      </Sec>
      <Dialog open={adding || editing !== null} onClose={close} title={editing ? editing.title : 'Add connector'} wide>
        {adding || editing ? <ConnectorForm key={editing?.id ?? 'new'} editing={editing} onDone={close} /> : null}
      </Dialog>
      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        title={removing ? `Remove ${removing.title}?` : 'Remove'}
        description="The chat stops offering its tools at once. Its stored token is deleted."
      >
        <div className="row-gap">
          <Button variant="danger" disabled={remove.isPending} onClick={() => removing && remove.mutate(removing)}>
            Remove
          </Button>
          <Button variant="ghost" onClick={() => setRemoving(null)}>
            Cancel
          </Button>
        </div>
      </Dialog>
    </SettingsFrame>
  );
}
