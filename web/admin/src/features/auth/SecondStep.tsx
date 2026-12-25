// The second sign-in step, after a 202 `mfa_required`: a code from the authenticator app, a
// recovery code, or a passkey. When the server requires two-step sign-in and the account has
// no authenticator app yet, the person sets one up here before the sign-in finishes.
import { useState, type FormEvent } from 'react';
import { isMfaRequired } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { MfaRequired, RecoveryCodes, TotpSetup } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { getPasskey, passkeyErrorText, passkeysSupported } from '../../lib/passkey';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';

/** The `#mfa=…&methods=…&setup=…` fragment a provider sign-in comes back with. */
export function stepFromHash(hash: string): MfaRequired | null {
  const p = new URLSearchParams(hash.replace(/^#/, ''));
  const id = p.get('mfa');
  if (!id) return null;
  const methods = (p.get('methods') ?? '').split(',').filter((m): m is MfaRequired['methods'][number] => m === 'totp' || m === 'recovery_code' || m === 'passkey');
  return { status: 'mfa_required', challenge_id: id, methods, expires_at: 0, setup_required: p.get('setup') === '1' };
}

/** Recovery codes, shown once. */
export function CodesList({ codes }: { codes: string[] }) {
  return (
    <div className="field-row">
      <ul className="codes mono" aria-label="Recovery codes">
        {codes.map((c) => (
          <li key={c}>{c}</li>
        ))}
      </ul>
      <div className="row-gap">
        <CopyButton value={codes.join('\n')} label="Copy codes" />
      </div>
      <p className="hint">Keep them somewhere safe. Each one signs you in once if you lose your authenticator app. They are shown only now.</p>
    </div>
  );
}

function Setup({ step, onSignedIn }: { step: MfaRequired; onSignedIn: () => void }) {
  const [setup, setSetup] = useState<TotpSetup | null>(null);
  const [codes, setCodes] = useState<RecoveryCodes | null>(null);
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function run(f: () => Promise<void>): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  if (codes) {
    return (
      <div className="form">
        <div>
          <h1 id="mfa-h">Save your recovery codes</h1>
        </div>
        <CodesList codes={codes.codes} />
        <Notice kind="error">{error}</Notice>
        <Button
          variant="primary"
          size="lg"
          block
          disabled={busy}
          onClick={() =>
            void run(async () => {
              const res = await ep.mfaVerify({ challenge_id: step.challenge_id });
              if (!isMfaRequired(res)) onSignedIn();
            })
          }
        >
          I saved them, continue
        </Button>
      </div>
    );
  }

  return (
    <form
      className="form"
      aria-labelledby="mfa-h"
      onSubmit={(e) => {
        e.preventDefault();
        void run(async () => setCodes(await ep.totpEnable(code.trim(), step.challenge_id)));
      }}
    >
      <div>
        <h1 id="mfa-h">Set up two-step sign-in</h1>
        <p className="sub">This server asks for a code from an authenticator app each time you sign in.</p>
      </div>
      {setup ? (
        <>
          <ol className="setup-steps">
            <li>
              Open your authenticator app and add an account with this key, or open the link on the device that has the app.
              <div className="row-gap">
                <code className="mono">{setup.secret}</code>
                <CopyButton value={setup.secret} label="Copy key" />
              </div>
              <a className="link" href={setup.otpauth_uri}>
                Open in authenticator app
              </a>
            </li>
            <li>Type the {setup.digits}-digit code the app shows.</li>
          </ol>
          <Field label="Code" id="mfa-setup-code">
            {(ids) => <Input {...ids} className="lg mono" inputMode="numeric" autoComplete="one-time-code" required value={code} onChange={(e) => setCode(e.target.value)} />}
          </Field>
          <Notice kind="error">{error}</Notice>
          <Button type="submit" variant="primary" size="lg" block disabled={busy || !code.trim()}>
            Turn on and continue
          </Button>
        </>
      ) : (
        <>
          <Notice kind="error">{error}</Notice>
          <Button variant="primary" size="lg" block disabled={busy} onClick={() => void run(async () => setSetup(await ep.totpSetup(step.challenge_id)))}>
            Start
          </Button>
        </>
      )}
    </form>
  );
}

export function SecondStep({ step, onSignedIn, onCancel }: { step: MfaRequired; onSignedIn: () => void; onCancel: () => void }) {
  const hasTotp = step.methods.includes('totp');
  const hasPasskey = step.methods.includes('passkey') && passkeysSupported();
  const [recovery, setRecovery] = useState(!hasTotp && step.methods.includes('recovery_code'));
  const [code, setCode] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (step.setup_required) return <Setup step={step} onSignedIn={onSignedIn} />;

  async function finish(f: () => Promise<unknown>): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      const res = await f();
      if (!isMfaRequired(res)) onSignedIn();
    } catch (e) {
      setError(passkeyErrorText(e) ?? errorText(e));
    } finally {
      setBusy(false);
    }
  }

  function submit(e: FormEvent): void {
    e.preventDefault();
    const c = code.trim();
    void finish(() => ep.mfaVerify({ challenge_id: step.challenge_id, ...(recovery ? { recovery_code: c } : { code: c }) }));
  }

  async function passkey(): Promise<unknown> {
    const opts = await ep.passkeyLoginStart({ mfa_challenge_id: step.challenge_id });
    const credential = await getPasskey(opts.public_key);
    return ep.passkeyLoginFinish({ challenge_id: opts.challenge_id, credential });
  }

  return (
    <form className="form" aria-labelledby="mfa-h" onSubmit={submit}>
      <div>
        <h1 id="mfa-h">Two-step sign-in</h1>
        <p className="sub">{recovery ? 'Type one of your recovery codes.' : hasTotp ? 'Type the code from your authenticator app.' : 'Use your passkey to finish signing in.'}</p>
      </div>
      {hasTotp || recovery ? (
        <>
          <Field label={recovery ? 'Recovery code' : 'Code'} id="mfa-code">
            {(ids) => (
              <Input {...ids} className="lg mono" inputMode={recovery ? 'text' : 'numeric'} autoComplete="one-time-code" required value={code} onChange={(e) => setCode(e.target.value)} />
            )}
          </Field>
          <Button type="submit" variant="primary" size="lg" block disabled={busy || !code.trim()}>
            {busy ? 'Checking…' : 'Continue'}
          </Button>
        </>
      ) : null}
      {hasPasskey ? (
        <Button variant={hasTotp ? 'ghost' : 'primary'} size="lg" block disabled={busy} onClick={() => void finish(passkey)}>
          Use a passkey
        </Button>
      ) : null}
      <Notice kind="error">{error}</Notice>
      <div className="row-gap">
        {step.methods.includes('recovery_code') && hasTotp ? (
          <button
            type="button"
            className="link quiet"
            onClick={() => {
              setRecovery(!recovery);
              setCode('');
            }}
          >
            {recovery ? 'Use the authenticator app' : 'Use a recovery code'}
          </button>
        ) : null}
        <button type="button" className="link quiet" onClick={onCancel}>
          Start over
        </button>
      </div>
    </form>
  );
}
