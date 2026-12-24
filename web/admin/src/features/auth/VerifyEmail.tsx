// /verify-email#token=…: confirms the address. The token is POSTed only after the person
// presses the button, so email scanners that open links cannot confirm it for them.
import { useState } from 'react';
import { Link } from '@tanstack/react-router';
import { useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { session, useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { Notice } from '../../components/ui/notice';
import { useFragmentParam } from '../../app/fragment';
import { FirstKey } from './FirstKey';
import { OnlineLine, SplitLayout } from './layout';

export function VerifyEmail() {
  const token = useFragmentParam('token');
  const { user } = useSession();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [ok, setOk] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function verify(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await ep.verifyEmail(token);
      setOk(true);
      // A signed-in user's record still says "not verified": fetch it again.
      if (session.get().user) {
        try {
          const me = await ep.me();
          session.set({ user: me });
          qc.setQueryData(qk.me, me);
        } catch {
          // The page still says it worked; the account page loads the user anyway.
        }
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  let body;
  if (ok && user) body = <FirstKey confirmed />;
  else if (ok)
    body = (
      <section className="form" aria-labelledby="ok-h">
        <h1 id="ok-h">Email confirmed</h1>
        <Notice kind="success">Your email address is verified.</Notice>
        <Link to="/login" className="btn primary lg">
          Sign in
        </Link>
      </section>
    );
  else if (token)
    body = (
      <section className="form" aria-labelledby="confirm-h">
        <div>
          <h1 id="confirm-h">Confirm your email</h1>
          <p className="sub">
            Press the button to confirm {user ? <strong>{user.email}</strong> : 'this address'} belongs to you.
          </p>
        </div>
        <Notice kind="error">{error}</Notice>
        <Button variant="primary" size="lg" block disabled={busy} onClick={() => void verify()}>
          Confirm my email
        </Button>
        <p className="hint">We ask you to press it so that email scanners that open links can’t confirm the address for you.</p>
      </section>
    );
  else
    body = (
      <section className="form" aria-labelledby="nt-h">
        <h1 id="nt-h">This link is not complete</h1>
        <Notice kind="error">This link has no verification token. Open the link from the email again.</Notice>
      </section>
    );

  return (
    <SplitLayout
      label="About this server"
      panel={
        <>
          <div className="pitch">
            <h2 className="big">One more step.</h2>
            <p className="lead">Confirming your address lets this server send you sign-in links and tell you when keys are made.</p>
          </div>
          <OnlineLine />
        </>
      }
    >
      {body}
    </SplitLayout>
  );
}
