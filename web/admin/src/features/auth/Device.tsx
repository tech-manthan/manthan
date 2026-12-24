// /device?user_code=…: approve or deny a device-flow sign-in (RFC 8628, api.md § device).
// The code is pre-filled for members only; an admin must type the code shown on their device
// (R4-2). The phishing warning is always shown (GAP-07).
import { useState, type FormEvent } from 'react';
import { LearnMore } from '../../components/DocsLink';
import { DOCS } from '../../lib/docsLinks';
import { useNavigate, useSearch } from '@tanstack/react-router';
import { Ban, Check } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import type { DeviceLookup } from '../../lib/api/types';
import { errorText, when } from '../../lib/format';
import { signOut, useSession } from '../../lib/session';
import { DEVICE_WARNING } from '../../lib/strings';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { SplitLayout } from './layout';
import { base } from '../../lib/base';

/** Upper-case, no spaces, and the dash put back when it was left out (`wdjbmjht` → `WDJB-MJHT`). */
export function normaliseUserCode(raw: string): string {
  const c = raw.replace(/\s+/g, '').toUpperCase();
  return /^[A-Z0-9]{8}$/.test(c) ? `${c.slice(0, 4)}-${c.slice(4)}` : c;
}

function TerminalPanel() {
  const host = window.location.origin;
  return (
    <>
      <div className="pitch">
        <h2 className="big">Sign in the coding agent, without pasting a key.</h2>
        <figure className="term" aria-label="What your terminal shows">
          <div className="term-bar">
            <span className="dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </span>
            <span>Terminal</span>
          </div>
          <pre className="mono">
            $ manthan login {host}
            {'\n'}Open {host}
            {base()}/device{'\n'}and enter this code:{'\n\n'}
            {'    '}
            <span className="em">XXXX-XXXX</span>
            {'\n\n'}
            <span className="kw">Waiting for you to allow it</span> <Lamp state="live" small />
          </pre>
        </figure>
      </div>
      <p className="lead">The code works for a few minutes. Only someone at your terminal can see it.</p>
    </>
  );
}

export function Device() {
  const { user_code } = useSearch({ from: '/device' });
  const { user } = useSession();
  const navigate = useNavigate();
  const isAdmin = user?.role === 'admin';
  const prefilled = user_code ?? '';
  const [code, setCode] = useState(isAdmin ? '' : prefilled);
  const [lookup, setLookup] = useState<DeviceLookup | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<'approve' | 'deny' | null>(null);

  async function check(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      setLookup(await ep.deviceLookup(normaliseUserCode(code)));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  async function decide(decision: 'approve' | 'deny'): Promise<void> {
    if (!lookup) return;
    setBusy(true);
    setError(null);
    try {
      await ep.deviceDecide(lookup.user_code, decision);
      setResult(decision);
      setLookup(null);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  async function switchAccount(): Promise<void> {
    await signOut();
    await navigate({ to: '/login', search: { next: `${base()}/device` } });
  }

  const warning = (
    <Notice kind="warning">
      <span data-testid="device-warning">
        <strong>Warning:</strong> {DEVICE_WARNING}
      </span>
    </Notice>
  );

  let body;
  if (result === 'approve')
    body = (
      <section className="form" aria-labelledby="dev-done-h">
        <div className="done-mark">
          <Check className="ico" aria-hidden="true" />
          Allowed
        </div>
        <div>
          <h1 id="dev-done-h">You’re signed in</h1>
          <p className="sub">
            Go back to your terminal: <span className="mono">manthan</span> is ready. You can close this tab.
          </p>
        </div>
      </section>
    );
  else if (result === 'deny')
    body = (
      <section className="form" aria-labelledby="dev-denied-h">
        <div className="done-mark">
          <Ban className="ico" aria-hidden="true" />
          Not allowed
        </div>
        <h1 id="dev-denied-h">The device was not signed in</h1>
        <p className="sub">If someone sent you this code, they may be trying to get into your account. Tell your admin.</p>
      </section>
    );
  else if (lookup)
    body = (
      <section className="form" aria-labelledby="allow-h">
        <div>
          <h1 id="allow-h">
            Allow <span className="mono">{lookup.client_id}</span> on this device?
          </h1>
          <p className="sub">
            Only allow it if you just ran <span className="mono">manthan login</span> yourself.
          </p>
        </div>
        {warning}
        <dl className="card device-facts">
          <div>
            <dt className="lbl">Application</dt>
            <dd className="mono">{lookup.client_id}</dd>
          </div>
          <div>
            <dt className="lbl">From</dt>
            <dd className="mono">{lookup.ip}</dd>
          </div>
          <div>
            <dt className="lbl">Code</dt>
            <dd className="mono">{lookup.user_code}</dd>
          </div>
          <div>
            <dt className="lbl">Signs in as</dt>
            <dd>{user?.email}</dd>
          </div>
          <div>
            <dt className="lbl">Expires</dt>
            <dd>{when(lookup.expires_at)}</dd>
          </div>
        </dl>
        <div className="field-row">
          <span className="label">It will be able to</span>
          <div className="can-list">
            <div>
              <Check className="ico" aria-hidden="true" />
              <span>Use the models you can use, as you, within your plan</span>
            </div>
            <div>
              <Check className="ico" aria-hidden="true" />
              <span>See which models are available</span>
            </div>
            <div>
              <Ban className="ico" aria-hidden="true" />
              <span>Not create API keys or invites, or change settings or people</span>
            </div>
          </div>
        </div>
        <Notice kind="error">{error}</Notice>
        <div className="row-gap">
          <Button variant="ghost" disabled={busy} onClick={() => void decide('deny')}>
            Don’t allow
          </Button>
          <Button variant="primary" disabled={busy} onClick={() => void decide('approve')}>
            Allow
          </Button>
          <Button variant="ghost" disabled={busy} onClick={() => setLookup(null)}>
            Back
          </Button>
        </div>
      </section>
    );
  else
    body = (
      <form className="form" aria-labelledby="code-h" onSubmit={check}>
        <div>
          <h1 id="code-h">Enter the code shown in your terminal</h1>
          <p className="sub">
            Signed in as <strong>{user?.display_name || user?.email}</strong>. Not you?{' '}
            <button type="button" className="link" onClick={() => void switchAccount()}>
              Switch account
            </button>{' '}
            <LearnMore to={DOCS.device} />
          </p>
        </div>
        {warning}
        {isAdmin && prefilled ? (
          <p className="hint" data-testid="admin-no-prefill">
            You are an admin, so the code from the link is not used. Type the code shown on your device.
          </p>
        ) : null}
        <Field label="Code" id="device-code" hint="8 letters. The dash is optional.">
          {(ids) => (
            <Input
              {...ids}
              name="user_code"
              className="code"
              autoComplete="one-time-code"
              autoCapitalize="characters"
              spellCheck={false}
              placeholder="ABCD-EFGH"
              required
              value={code}
              onChange={(e) => setCode(e.target.value)}
            />
          )}
        </Field>
        <Notice kind="error">{error}</Notice>
        <Button type="submit" variant="primary" size="lg" block disabled={busy}>
          Continue
        </Button>
      </form>
    );

  return (
    <SplitLayout label="Your terminal" panel={<TerminalPanel />}>
      {body}
    </SplitLayout>
  );
}
