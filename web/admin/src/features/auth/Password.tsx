// /forgot-password (ask for a link, "check your email") and /reset-password#token=… (choose a
// new password; the server signs out every session and revokes every API key).
import { useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { MailCheck } from 'lucide-react';
import { ep } from '../../lib/api/endpoints';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { useFragmentParam } from '../../app/fragment';
import { CenteredLayout } from './layout';
import { passwordStrength } from './strength';

export function ForgotPassword() {
  const [email, setEmail] = useState('');
  const [sent, setSent] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function send(e?: FormEvent): Promise<void> {
    e?.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await ep.forgotPassword(email.trim());
      setSent(email.trim());
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <CenteredLayout>
      {sent ? (
        <section className="card box" aria-labelledby="sent-h">
          <MailCheck size={48} aria-hidden="true" />
          <div>
            <h1 id="sent-h">Check your email</h1>
            <p className="sub">If {sent} has an account here, a link is on its way. It works once.</p>
          </div>
          <p>Nothing after a few minutes? Check spam, or ask your admin: this server may not send email yet.</p>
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
      ) : (
        <form className="card box" aria-labelledby="forgot-h" onSubmit={send}>
          <div>
            <h1 id="forgot-h">Forgot your password?</h1>
            <p className="sub">Type the email you sign in with. If it has an account here, we’ll send a link to choose a new password.</p>
          </div>
          <Field label="Email" id="forgot-email">
            {(ids) => <Input {...ids} type="email" autoComplete="username" required value={email} onChange={(e) => setEmail(e.target.value)} />}
          </Field>
          <Notice kind="error">{error}</Notice>
          <Button type="submit" variant="primary" disabled={busy}>
            Send reset link
          </Button>
          <Link to="/login">Back to sign in</Link>
        </form>
      )}
    </CenteredLayout>
  );
}

/** Four bars and a word: how strong a new password looks (the server checks it again). */
export function StrengthMeter({ password, min }: { password: string; min: number }) {
  const s = passwordStrength(password, min);
  return (
    <>
      <div className="meter4" aria-hidden="true">
        {[1, 2, 3, 4].map((i) => (
          <span key={i} className={i <= s.score ? 'on' : undefined} />
        ))}
      </div>
      {password ? <span className="sr-only">Strength: {s.label}</span> : null}
    </>
  );
}

export function ResetPassword() {
  const token = useFragmentParam('token');
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 }).data;
  const min = cfg?.password_min_length ?? 8;
  const [password, setPassword] = useState('');
  const [again, setAgain] = useState('');
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(e: FormEvent): Promise<void> {
    e.preventDefault();
    setError(null);
    if (password !== again) {
      setError('The two passwords do not match.');
      return;
    }
    setBusy(true);
    try {
      await ep.resetPassword(token, password);
      setDone(true);
      setPassword('');
      setAgain('');
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const strength = passwordStrength(password, min);
  return (
    <CenteredLayout>
      {done ? (
        <section className="card box" aria-labelledby="done-h">
          <div>
            <h1 id="done-h">Password changed</h1>
            <p className="sub">You can sign in with your new password now. You were signed out on every device and your API keys were revoked.</p>
          </div>
          <Link to="/login" className="btn primary">
            Go to sign in
          </Link>
        </section>
      ) : token ? (
        <form className="card box" aria-labelledby="reset-h" onSubmit={submit}>
          <div>
            <h1 id="reset-h">Choose a new password</h1>
            <p className="sub">Saving it signs you out on every device and revokes all your API keys.</p>
          </div>
          <Field
            label="New password"
            id="reset-new"
            hint={`${password ? `${strength.label}. ` : ''}At least ${min} characters; a few random words work well.`}
          >
            {(ids) => (
              <>
                <Input
                  {...ids}
                  type="password"
                  autoComplete="new-password"
                  required
                  minLength={min}
                  maxLength={cfg?.password_max_length}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                />
                <StrengthMeter password={password} min={min} />
              </>
            )}
          </Field>
          <Field label="Type it again" id="reset-again">
            {(ids) => <Input {...ids} type="password" autoComplete="new-password" required value={again} onChange={(e) => setAgain(e.target.value)} />}
          </Field>
          <Notice kind="error">{error}</Notice>
          <Button type="submit" variant="primary" disabled={busy}>
            Save new password
          </Button>
        </form>
      ) : (
        <section className="card box" aria-labelledby="nolink-h">
          <h1 id="nolink-h">This link is not complete</h1>
          <Notice kind="error">This link has no reset token. Open the link from the email again, or ask for a new one.</Notice>
          <Link to="/forgot-password" className="btn primary">
            Ask for a new link
          </Link>
        </section>
      )}
    </CenteredLayout>
  );
}
