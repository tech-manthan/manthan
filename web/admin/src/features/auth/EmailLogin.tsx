// /login/email: sign in without a password. Ask for a link or a six-digit code by email; the
// link opens /login/email#token=…, which signs in at once. Either can lead to the second step.
import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Link, useRouter } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { MailCheck } from 'lucide-react';
import { isMfaRequired } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { MfaRequired } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { useFragmentParam } from '../../app/fragment';
import { base } from '../../lib/base';
import { CenteredLayout } from './layout';
import { SecondStep } from './SecondStep';

function useHome() {
  const router = useRouter();
  return () => router.history.replace(`${base()}/`);
}

export function EmailLogin() {
  const token = useFragmentParam('token');
  const { user } = useSession();
  const home = useHome();
  const methods = useQuery({ queryKey: qk.signInMethods, queryFn: () => ep.signInMethods(), staleTime: 60_000, retry: false }).data;
  const [email, setEmail] = useState('');
  const [sent, setSent] = useState<{ email: string; challenge?: string | null } | null>(null);
  const [code, setCode] = useState('');
  const [step, setStep] = useState<MfaRequired | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const used = useRef(false);

  useEffect(() => {
    if (user) home();
  }, [user]);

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

  async function finish(body: { token?: string; challenge_id?: string; code?: string }): Promise<void> {
    const res = await ep.emailLoginFinish(body);
    if (isMfaRequired(res)) setStep(res);
  }

  // The link from the email: sign in once.
  useEffect(() => {
    if (!token || used.current) return;
    used.current = true;
    void run(() => finish({ token }));
  }, [token]);

  if (step) {
    return (
      <CenteredLayout>
        <div className="card box">
          <SecondStep step={step} onSignedIn={() => setStep(null)} onCancel={() => setStep(null)} />
        </div>
      </CenteredLayout>
    );
  }

  if (token) {
    return (
      <CenteredLayout>
        <section className="card box" aria-labelledby="el-h">
          <h1 id="el-h">{error ? 'This link did not work' : 'Signing you in…'}</h1>
          <Notice kind="error">{error}</Notice>
          {error ? (
            <p>
              Links work once and expire after a few minutes. <Link to="/login/email">Ask for a new one</Link>.
            </p>
          ) : null}
        </section>
      </CenteredLayout>
    );
  }

  const linkOn = methods?.magic_link ?? false;
  const codeOn = methods?.email_code ?? false;
  const method: 'link' | 'code' = linkOn ? 'link' : 'code';

  async function send(e?: FormEvent, how: 'link' | 'code' = method): Promise<void> {
    e?.preventDefault();
    const to = email.trim();
    await run(async () => {
      const res = await ep.emailLoginStart({ email: to, method: how });
      setSent({ email: to, challenge: res.challenge_id });
    });
  }

  if (sent) {
    return (
      <CenteredLayout>
        <section className="card box" aria-labelledby="el-sent-h">
          <MailCheck size={48} aria-hidden="true" />
          <div>
            <h1 id="el-sent-h">Check your email</h1>
            <p className="sub">
              If {sent.email} has an account here, {sent.challenge ? 'a code is on its way.' : 'a sign-in link is on its way. It works once.'}
            </p>
          </div>
          {sent.challenge ? (
            <form
              className="form"
              onSubmit={(e) => {
                e.preventDefault();
                void run(() => finish({ challenge_id: sent.challenge ?? undefined, code: code.trim() }));
              }}
            >
              <Field label="Code" id="el-code">
                {(ids) => <Input {...ids} className="lg mono" inputMode="numeric" autoComplete="one-time-code" required value={code} onChange={(e) => setCode(e.target.value)} />}
              </Field>
              <Button type="submit" variant="primary" disabled={busy || !code.trim()}>
                Sign in
              </Button>
            </form>
          ) : null}
          <Notice kind="error">{error}</Notice>
          <div className="row-gap">
            <Button variant="ghost" disabled={busy} onClick={() => void send()}>
              Send it again
            </Button>
            <Link to="/login" className="btn ghost">
              Back to sign in
            </Link>
          </div>
        </section>
      </CenteredLayout>
    );
  }

  return (
    <CenteredLayout>
      <form className="card box" aria-labelledby="el-h" onSubmit={(e) => void send(e)}>
        <div>
          <h1 id="el-h">Sign in by email</h1>
          <p className="sub">Type the email you sign in with. If it has an account here, we’ll send {linkOn ? 'a link that signs you in' : 'a code'}.</p>
        </div>
        {methods && !linkOn && !codeOn ? <Notice kind="warning">Sign-in by email is turned off on this server.</Notice> : null}
        <Field label="Email" id="el-email">
          {(ids) => <Input {...ids} type="email" autoComplete="username" required value={email} onChange={(e) => setEmail(e.target.value)} />}
        </Field>
        <Notice kind="error">{error}</Notice>
        <Button type="submit" variant="primary" disabled={busy || (!!methods && !linkOn && !codeOn)}>
          {linkOn ? 'Email me a link' : 'Email me a code'}
        </Button>
        {linkOn && codeOn ? (
          <button type="button" className="link quiet" disabled={busy} onClick={() => void send(undefined, 'code')}>
            Send a code instead
          </button>
        ) : null}
        <Link to="/login">Back to sign in</Link>
      </form>
    </CenteredLayout>
  );
}
