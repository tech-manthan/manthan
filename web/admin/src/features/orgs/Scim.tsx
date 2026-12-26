// /orgs/$orgId/scim: SCIM tokens, which let an identity provider add and remove the
// organisation's members and teams. Admins only. The token is shown once, when it is made.
import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Plus } from 'lucide-react';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CreatedScimToken, Organization, ScimToken } from '../../lib/api/types';
import { when } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow } from '../../components/ui/checkbox';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input } from '../../components/ui/field';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { Sec } from '../../app/shell/Section';
import { OrgFrame } from './OrgFrame';
import { canManage, orgErrorText } from './orgText';

/** The new token, shown once; Done stays off until the person says they saved it. */
function RevealScimToken({ created, onDone }: { created: CreatedScimToken | null; onDone: () => void }) {
  const [saved, setSaved] = useState(false);
  const done = () => {
    setSaved(false);
    onDone();
  };
  return (
    <Dialog open={created !== null} onClose={done} locked={!saved} title="Copy the SCIM token now" description="This is the only time it is shown. Paste it into your identity provider as the bearer token.">
      {created ? (
        <>
          <div className="plate secret">
            <Lamp state="live" />
            <code className="mono" data-testid="new-scim-token">
              {created.token}
            </code>
            <CopyButton value={created.token} label="Copy token" variant="onPlate" />
          </div>
          <CheckRow checked={saved} onCheckedChange={setSaved}>
            I’ve put this token in the identity provider or saved it somewhere safe
          </CheckRow>
          <div className="dlg-foot">
            <Button variant="primary" disabled={!saved} onClick={done}>
              Done
            </Button>
          </div>
        </>
      ) : null}
    </Dialog>
  );
}

function ScimBody({ org }: { org: Organization }) {
  const qc = useQueryClient();
  const manage = canManage(org.role);
  const q = useQuery({ queryKey: qk.scimTokens(org.id), queryFn: () => ep.scimTokens(org.id), enabled: manage, retry: false });
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [created, setCreated] = useState<CreatedScimToken | null>(null);
  const [revoking, setRevoking] = useState<ScimToken | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [formErr, setFormErr] = useState<string | null>(null);

  const create = useMutation({
    mutationFn: () => ep.createScimToken(org.id, name.trim()),
    onSuccess: (t) => {
      setCreating(false);
      setName('');
      setCreated(t);
      void qc.invalidateQueries({ queryKey: qk.scimTokens(org.id) });
    },
    onError: (e) => setFormErr(orgErrorText(e)),
  });
  const revoke = useMutation({
    mutationFn: (t: ScimToken) => ep.revokeScimToken(org.id, t.id),
    onSuccess: () => {
      setRevoking(null);
      void qc.invalidateQueries({ queryKey: qk.scimTokens(org.id) });
    },
    onError: (e) => {
      setRevoking(null);
      setErr(orgErrorText(e));
    },
  });

  if (!manage) return <Notice kind="info">Only owners and admins of the organisation see its SCIM tokens.</Notice>;

  const off = q.error instanceof ApiError && q.error.code === 'feature_disabled';
  const tokens = q.data?.data ?? [];
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return setFormErr('Give the token a name, for example the directory’s.');
    setFormErr(null);
    create.mutate();
  };
  return (
    <>
      <Notice kind="error">{err ?? (q.isError && !off ? orgErrorText(q.error) : null)}</Notice>
      {off ? (
        <Notice kind="warning">SCIM is off on this server. A server admin turns on the flag orgs.scim.enabled first.</Notice>
      ) : (
        <Sec
          title="SCIM tokens"
          sub="Your identity provider uses a token to add and remove members and teams of this organisation."
          aside={
            <Button
              variant="primary"
              size="sm"
              onClick={() => {
                setFormErr(null);
                setCreating(true);
              }}
            >
              <Plus className="ico" aria-hidden="true" />
              New token
            </Button>
          }
        >
          <p className="hint">
            SCIM base URL: <code className="mono">{`${window.location.origin}/scim/v2`}</code>
          </p>
          <div className="table-scroll">
            <table className="t">
              <caption className="sr-only">SCIM tokens of {org.name}</caption>
              <thead>
                <tr>
                  <th scope="col">Name</th>
                  <th scope="col">Token</th>
                  <th scope="col">Made</th>
                  <th scope="col">Last used</th>
                  <th scope="col" className="actions">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {tokens.map((t) => (
                  <tr key={t.id} data-testid="scim-row">
                    <td>{t.name}</td>
                    <td className="mono">{t.prefix}…</td>
                    <td>{when(t.created_at)}</td>
                    <td>{t.last_used_at ? when(t.last_used_at) : 'Never'}</td>
                    <td className="actions">
                      <Button size="sm" variant="ghost" aria-label={`Revoke the SCIM token ${t.name}`} onClick={() => setRevoking(t)}>
                        Revoke
                      </Button>
                    </td>
                  </tr>
                ))}
                {q.data && tokens.length === 0 ? (
                  <tr>
                    <td colSpan={5} className="dim">
                      No SCIM tokens.
                    </td>
                  </tr>
                ) : null}
              </tbody>
            </table>
          </div>
        </Sec>
      )}
      <Dialog open={creating} onClose={() => setCreating(false)} title="New SCIM token">
        <form className="dlg-body" onSubmit={submit} noValidate aria-label="New SCIM token">
          <Field label="Name" id="scim-name" hint="For example the directory’s: Entra ID, Okta">
            {(p) => <Input {...p} maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />}
          </Field>
          <Notice kind="error">{formErr}</Notice>
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setCreating(false)}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={create.isPending}>
              {create.isPending ? 'Creating…' : 'Create token'}
            </Button>
          </div>
        </form>
      </Dialog>
      <RevealScimToken created={created} onDone={() => setCreated(null)} />
      <Dialog open={revoking !== null} onClose={() => setRevoking(null)} title={revoking ? `Revoke ${revoking.name}?` : 'Revoke token'} description="The identity provider using it can no longer change this organisation. Members it added stay.">
        {revoking ? (
          <div className="dlg-foot">
            <Button variant="ghost" onClick={() => setRevoking(null)}>
              Cancel
            </Button>
            <Button variant="danger" disabled={revoke.isPending} onClick={() => revoke.mutate(revoking)}>
              Revoke token
            </Button>
          </div>
        ) : null}
      </Dialog>
    </>
  );
}

export function OrgScim() {
  return <OrgFrame>{(org) => <ScimBody org={org} />}</OrgFrame>;
}
