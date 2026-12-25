// /account security sections: two-step sign-in with an authenticator app and recovery codes,
// passkeys, and the external sign-ins linked to this account. Each section shows only when
// its method is on (the server answers 403 `feature_disabled` otherwise).
import { useState } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { Passkey, RecoveryCodes, TotpSetup } from '../../lib/api/types';
import { errorText, when } from '../../lib/format';
import { createPasskey, passkeyErrorText, passkeysSupported } from '../../lib/passkey';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { CodesList } from '../auth/SecondStep';

type Msg = { kind: 'success' | 'error'; text: string } | null;

const off = (e: unknown) => e instanceof ApiError && (e.code === 'feature_disabled' || e.status === 404);

/** Words for errors that have a clearer meaning here. */
function text(e: unknown): string {
  if (e instanceof ApiError && e.code === 'last_sign_in_method') return 'This is your only way to sign in. Add another one first.';
  return passkeyErrorText(e) ?? errorText(e);
}

export function TwoStep({ enabled }: { enabled: boolean | null }) {
  const qc = useQueryClient();
  const [setup, setSetup] = useState<TotpSetup | null>(null);
  const [codes, setCodes] = useState<RecoveryCodes | null>(null);
  const [code, setCode] = useState('');
  const [turningOff, setTurningOff] = useState(false);
  const [offCode, setOffCode] = useState('');
  const [offPassword, setOffPassword] = useState('');
  const [msg, setMsg] = useState<Msg>(null);
  const [hidden, setHidden] = useState(false);
  const [on, setOn] = useState<boolean | null>(enabled);

  const done = () => void qc.invalidateQueries({ queryKey: qk.me });
  const start = useMutation({
    mutationFn: () => ep.totpSetup(),
    onSuccess: (s) => {
      setSetup(s);
      setMsg(null);
    },
    onError: (e) => {
      if (off(e)) setHidden(true);
      else if (e instanceof ApiError && e.code === 'already_exists') setOn(true);
      else setMsg({ kind: 'error', text: text(e) });
    },
  });
  const enable = useMutation({
    mutationFn: () => ep.totpEnable(code.trim()),
    onSuccess: (c) => {
      setCodes(c);
      setSetup(null);
      setCode('');
      setOn(true);
      done();
    },
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });
  const regenerate = useMutation({
    mutationFn: () => ep.regenerateRecoveryCodes(code.trim()),
    onSuccess: (c) => {
      setCodes(c);
      setCode('');
    },
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });
  const disable = useMutation({
    mutationFn: () => ep.totpDisable(offCode.trim() ? { code: offCode.trim() } : { current_password: offPassword }),
    onSuccess: () => {
      setTurningOff(false);
      setOffCode('');
      setOffPassword('');
      setOn(false);
      setMsg({ kind: 'success', text: 'Two-step sign-in is off.' });
      done();
    },
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });

  if (hidden) return null;
  return (
    <section id="two-step" className="card sec" aria-labelledby="ts-h">
      <div className="sec-head">
        <h2 id="ts-h">Two-step sign-in</h2>
        <p>After your password, sign-in asks for a code from an authenticator app.</p>
      </div>
      {codes ? <CodesList codes={codes.codes} /> : null}
      {setup ? (
        <form
          className="field-row"
          onSubmit={(e) => {
            e.preventDefault();
            enable.mutate();
          }}
        >
          <ol className="setup-steps">
            <li>
              Add this key to your authenticator app, or open the link on the device that has the app.
              <div className="row-gap">
                <code className="mono">{setup.secret}</code>
                <CopyButton value={setup.secret} label="Copy key" />
              </div>
              <a className="link" href={setup.otpauth_uri}>
                Open in authenticator app
              </a>
            </li>
            <li>Type the {setup.digits}-digit code it shows.</li>
          </ol>
          <div className="row-gap">
            <Input aria-label="Code from the app" className="mono" inputMode="numeric" autoComplete="one-time-code" value={code} onChange={(e) => setCode(e.target.value)} />
            <Button type="submit" variant="primary" disabled={enable.isPending || !code.trim()}>
              Turn on
            </Button>
            <Button variant="ghost" onClick={() => setSetup(null)}>
              Cancel
            </Button>
          </div>
        </form>
      ) : on ? (
        <div className="field-row">
          <p>
            <span className="chip ok">On</span> Your account asks for a code from your authenticator app.
          </p>
          <div className="row-gap">
            <Input aria-label="Code for new recovery codes" className="mono" placeholder="Code from the app" inputMode="numeric" value={code} onChange={(e) => setCode(e.target.value)} />
            <Button variant="ghost" disabled={regenerate.isPending || !code.trim()} onClick={() => regenerate.mutate()}>
              New recovery codes
            </Button>
            <Button variant="danger" onClick={() => setTurningOff(true)}>
              Turn off
            </Button>
          </div>
        </div>
      ) : (
        <div>
          <Button variant="primary" disabled={start.isPending} onClick={() => start.mutate()}>
            Set up an authenticator app
          </Button>
        </div>
      )}
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
      <Dialog open={turningOff} onClose={() => setTurningOff(false)} title="Turn off two-step sign-in?" description="Confirm with a code from the app or your password.">
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            disable.mutate();
          }}
        >
          <Field label="Code from the app" id="ts-off-code">
            {(ids) => <Input {...ids} className="mono" inputMode="numeric" value={offCode} onChange={(e) => setOffCode(e.target.value)} />}
          </Field>
          <Field label="Or your password" id="ts-off-pw">
            {(ids) => <Input {...ids} type="password" autoComplete="current-password" value={offPassword} onChange={(e) => setOffPassword(e.target.value)} />}
          </Field>
          <div className="row-gap">
            <Button type="submit" variant="danger" disabled={disable.isPending || (!offCode.trim() && !offPassword)}>
              Turn off
            </Button>
            <Button variant="ghost" onClick={() => setTurningOff(false)}>
              Cancel
            </Button>
          </div>
        </form>
      </Dialog>
    </section>
  );
}

export function Passkeys() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.passkeys, queryFn: () => ep.passkeys(), retry: false });
  const [msg, setMsg] = useState<Msg>(null);
  const [renaming, setRenaming] = useState<Passkey | null>(null);
  const [name, setName] = useState('');
  const refresh = () => void qc.invalidateQueries({ queryKey: qk.passkeys });
  const add = useMutation({
    mutationFn: async () => {
      const opts = await ep.passkeyRegisterStart();
      const credential = await createPasskey(opts.public_key);
      return ep.passkeyRegisterFinish({ challenge_id: opts.challenge_id, credential, name: name.trim() || undefined });
    },
    onSuccess: (p) => {
      setMsg({ kind: 'success', text: `Added ${p.name}.` });
      setName('');
      refresh();
    },
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });
  const rename = useMutation({
    mutationFn: (p: Passkey) => ep.renamePasskey(p.id, name.trim()),
    onSuccess: () => {
      setRenaming(null);
      setName('');
      refresh();
    },
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });
  const remove = useMutation({
    mutationFn: (p: Passkey) => ep.deletePasskey(p.id),
    onSuccess: refresh,
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });

  if (off(q.error)) return null;
  const list = q.data?.data ?? [];
  const outdated = list.some((p) => p.outdated);
  return (
    <section id="passkeys" className="card sec" aria-labelledby="pk-h">
      <div className="sec-head">
        <h2 id="pk-h">Passkeys</h2>
        <p>Sign in with your fingerprint, face or device PIN instead of a password. A passkey counts as both steps.</p>
      </div>
      {outdated ? (
        <Notice kind="warning">
          Some passkeys were made for this server’s earlier address and no longer work. Add a new passkey on each device, then remove the old ones.
        </Notice>
      ) : null}
      <div className="table-scroll">
        <table className="t">
          <caption className="sr-only">Your passkeys</caption>
          <thead>
            <tr>
              <th scope="col">Name</th>
              <th scope="col">Added</th>
              <th scope="col">Last used</th>
              <th scope="col" className="actions">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {list.map((p) => (
              <tr key={p.id}>
                <td>
                  {p.name} {p.outdated ? <span className="chip bad">Old address</span> : null}
                </td>
                <td>{when(p.created_at)}</td>
                <td>{p.last_used_at ? when(p.last_used_at) : 'Never'}</td>
                <td className="actions">
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-label={`Rename ${p.name}`}
                    onClick={() => {
                      setRenaming(p);
                      setName(p.name);
                    }}
                  >
                    Rename
                  </Button>
                  <Button size="sm" variant="ghost" aria-label={`Remove ${p.name}`} onClick={() => remove.mutate(p)}>
                    Remove
                  </Button>
                </td>
              </tr>
            ))}
            {q.data && list.length === 0 ? (
              <tr>
                <td colSpan={4} className="dim">
                  No passkeys yet.
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>
      </div>
      {passkeysSupported() ? (
        <div className="row-gap">
          <Input aria-label="Name for the new passkey" placeholder="Name, for example Work laptop" maxLength={100} value={renaming ? '' : name} onChange={(e) => setName(e.target.value)} disabled={!!renaming} />
          <Button variant="primary" disabled={add.isPending || !!renaming} onClick={() => add.mutate()}>
            Add a passkey
          </Button>
        </div>
      ) : (
        <p className="hint">This browser cannot make passkeys.</p>
      )}
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
      <Dialog open={renaming !== null} onClose={() => setRenaming(null)} title="Rename passkey">
        <form
          className="form"
          onSubmit={(e) => {
            e.preventDefault();
            if (renaming) rename.mutate(renaming);
          }}
        >
          <Field label="Name" id="pk-name">
            {(ids) => <Input {...ids} required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />}
          </Field>
          <div className="row-gap">
            <Button type="submit" variant="primary" disabled={rename.isPending || !name.trim()}>
              Save
            </Button>
            <Button variant="ghost" onClick={() => setRenaming(null)}>
              Cancel
            </Button>
          </div>
        </form>
      </Dialog>
    </section>
  );
}

export function LinkedSignIns() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.identities, queryFn: () => ep.identities(), retry: false });
  const [msg, setMsg] = useState<Msg>(null);
  const unlink = useMutation({
    mutationFn: (id: string) => ep.unlinkIdentity(id),
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.identities }),
    onError: (e) => setMsg({ kind: 'error', text: text(e) }),
  });
  if (off(q.error)) return null;
  const list = q.data?.data ?? [];
  if (q.data && list.length === 0) return null;
  return (
    <section id="linked" className="card sec" aria-labelledby="li-h">
      <div className="sec-head">
        <h2 id="li-h">Linked sign-ins</h2>
        <p>Accounts at other services that sign you in here.</p>
      </div>
      <div className="table-scroll">
        <table className="t">
          <caption className="sr-only">Linked sign-ins</caption>
          <thead>
            <tr>
              <th scope="col">Service</th>
              <th scope="col">Email there</th>
              <th scope="col">Last used</th>
              <th scope="col" className="actions">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {list.map((i) => (
              <tr key={i.id}>
                <td>{i.provider_name}</td>
                <td>{i.email || '—'}</td>
                <td>{i.last_login_at ? when(i.last_login_at) : 'Never'}</td>
                <td className="actions">
                  <Button size="sm" variant="ghost" aria-label={`Unlink ${i.provider_name}`} onClick={() => unlink.mutate(i.id)}>
                    Unlink
                  </Button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
    </section>
  );
}
