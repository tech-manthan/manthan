// /signup#invite=mki_…: create an account (with an invite, open sign-up or approval), join the
// waitlist, or learn that sign-up is closed. Then "check your email" (or straight to the first
// key when no verification is needed). While the server hides existing accounts (flag
// auth.signup.hide_existing_accounts, request 10) it answers 202 check_email for a new and a taken
// address alike, with no session, so the page says the same in both cases. The invite code is read from the fragment, never sent
// in a URL, and removed from the address bar.
import { useState, type FormEvent } from 'react';
import { Link, useNavigate } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { MailCheck } from 'lucide-react';
import { api, ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import { captchaInfo, signupNeedsCaptcha } from '../../lib/captcha';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { signOut } from '../../lib/session';
import { CAPTCHA_FAILED, CAPTCHA_UNAVAILABLE } from '../../lib/strings';
import { Captcha } from '../../components/Captcha';
import { Button } from '../../components/ui/button';
import { Field, Input, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { useFragmentParam } from '../../app/fragment';
import { FirstKey } from './FirstKey';
import { OnlineLine, SplitLayout } from './layout';
import { StrengthMeter } from './Password';
import { passwordStrength } from './strength';

type Step = 'form' | 'check' | 'mailed' | 'waitlisted' | 'done';

function SignUpPanel({ invite }: { invite: boolean }) {
  return (
    <>
      <div className="pitch">
        <span className="chip">{invite ? 'You have an invite' : 'Join this server'}</span>
        <h2 className="big">Your own seat on a private AI server.</h2>
        <ol className="perks wide-only">
          <li>
            <span className="mono n">01</span>
            <span>
              <strong>Create your account.</strong> <span className="sub">Takes a minute, then confirm your email.</span>
            </span>
          </li>
          <li>
            <span className="mono n">02</span>
            <span>
              <strong>Make an API key.</strong> <span className="sub">Use it in an OpenAI SDK, your editor or the manthan agent.</span>
            </span>
          </li>
          <li>
            <span className="mono n">03</span>
            <span>
              <strong>Start asking.</strong> <span className="sub">The models run here, so your prompts stay on this server.</span>
            </span>
          </li>
        </ol>
      </div>
      <OnlineLine />
    </>
  );
}

export function SignUp() {
  const invite = useFragmentParam('invite');
  const navigate = useNavigate();
  const cfgQ = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const cfg = cfgQ.data ?? null;

  const [step, setStep] = useState<Step>('form');
  const [email, setEmail] = useState('');
  const [name, setName] = useState('');
  const [password, setPassword] = useState('');
  const [message, setMessage] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [resent, setResent] = useState<string | null>(null);
  const [captchaToken, setCaptchaToken] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  const needCaptcha = signupNeedsCaptcha(cfg);
  const info = captchaInfo(cfg);
  const blocked = needCaptcha && (!info || !captchaToken);
  const min = cfg?.password_min_length ?? 8;

  const canSignup = !!cfg && cfg.signup_mode !== 'closed' && (invite !== '' || cfg.signup_mode === 'open' || cfg.signup_mode === 'approval');
  const waitlistOnly = !!cfg && invite === '' && cfg.signup_mode !== 'open' && cfg.signup_mode !== 'approval' && cfg.waitlist_enabled;

  function failed(err: unknown): void {
    if (err instanceof ApiError && err.code === 'captcha_failed') {
      setError(info ? CAPTCHA_FAILED : CAPTCHA_UNAVAILABLE);
      setCaptchaToken(null);
      setAttempt((a) => a + 1);
    } else if (err instanceof ApiError && err.code === 'email_taken') {
      // Only while the server reveals existing accounts (the flag is off).
      setError('This email already has an account. Sign in, or reset your password from the sign-in page.');
    } else setError(errorText(err));
  }

  async function signup(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const res = await ep.signup({
        email: email.trim(),
        password,
        display_name: name.trim() || undefined,
        invite_code: invite || undefined,
        captcha_token: needCaptcha ? (captchaToken ?? undefined) : undefined,
      });
      setPassword('');
      if ('access_token' in res) {
        api.acceptTokens(res);
        setStep(res.user.email_verified ? 'done' : 'check');
      } else setStep(res.status === 'check_email' ? 'mailed' : 'waitlisted');
    } catch (err) {
      failed(err);
    } finally {
      setBusy(false);
    }
  }

  async function join(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await ep.joinWaitlist({
        email: email.trim(),
        display_name: name.trim() || undefined,
        message: message.trim() || undefined,
        captcha_token: needCaptcha ? (captchaToken ?? undefined) : undefined,
      });
      setStep('waitlisted');
    } catch (err) {
      failed(err);
    } finally {
      setBusy(false);
    }
  }

  async function resend(): Promise<void> {
    setResent(null);
    try {
      await ep.resendVerification();
      setResent('Sent again. Check your inbox.');
    } catch (err) {
      setResent(errorText(err));
    }
  }

  async function anotherEmail(): Promise<void> {
    await signOut();
    setStep('form');
    setEmail('');
  }

  const captcha = needCaptcha ? (
    info ? (
      <Captcha key={attempt} info={info} onToken={setCaptchaToken} />
    ) : (
      <Notice kind="error">{CAPTCHA_UNAVAILABLE}</Notice>
    )
  ) : null;

  const strength = passwordStrength(password, min);
  let body;
  if (step === 'done') body = <FirstKey confirmed={false} />;
  else if (step === 'check')
    body = (
      <section className="form" aria-labelledby="check-h">
        <MailCheck size={56} aria-hidden="true" />
        <div>
          <h1 id="check-h">Check your email</h1>
          <p className="sub">
            We sent a link to <strong>{email.trim()}</strong>. Open it on any device to confirm the address.
          </p>
        </div>
        <p className="hint">Nothing after a few minutes? Look in spam, or ask your admin: this server may not send email yet.</p>
        <Notice kind={resent?.startsWith('Sent') ? 'success' : 'error'}>{resent}</Notice>
        <div className="row-gap">
          <Button variant="ghost" onClick={() => void resend()}>
            Send it again
          </Button>
          <Button variant="ghost" onClick={() => void anotherEmail()}>
            Use another email
          </Button>
        </div>
        <Button variant="primary" onClick={() => void navigate({ to: '/account', search: { welcome: 'verify' } })}>
          Go to your account
        </Button>
      </section>
    );
  else if (step === 'mailed')
    body = (
      <section className="form" aria-labelledby="mailed-h">
        <MailCheck size={56} aria-hidden="true" />
        <div>
          <h1 id="mailed-h">Check your email</h1>
          <p className="sub">
            We sent a message to <strong>{email.trim()}</strong>. Open the link in it to finish signing up, then sign in.
          </p>
        </div>
        <p className="hint">
          Already have an account with this address? The message says how to sign in or reset your password. Nothing after a few
          minutes? Look in spam, or ask your admin: this server may not send email yet.
        </p>
        <div className="row-gap">
          <Button variant="ghost" onClick={() => setStep('form')}>
            Use another email
          </Button>
        </div>
        <Link to="/login">Back to sign in</Link>
      </section>
    );
  else if (step === 'waitlisted')
    body = (
      <section className="form" aria-labelledby="wl-done-h">
        <h1 id="wl-done-h">You’re on the waitlist</h1>
        <Notice kind="success">Thanks. We will email you when an admin approves it.</Notice>
        <Link to="/login">Back to sign in</Link>
      </section>
    );
  else if (!cfg)
    body = (
      <div className="form">
        <h1>Create your account</h1>
        {cfgQ.isError ? <Notice kind="error">{errorText(cfgQ.error)}</Notice> : <p className="muted" role="status">Loading…</p>}
      </div>
    );
  else if (canSignup)
    body = (
      <form className="form" aria-labelledby="su-h" onSubmit={signup}>
        <div>
          <h1 id="su-h">Create your account</h1>
          <p className="sub">
            {invite
              ? 'You’re joining with an invite.'
              : cfg.signup_mode === 'approval'
                ? 'New accounts need an admin’s approval: you will join the waitlist first.'
                : 'Anyone can sign up on this server.'}
          </p>
        </div>
        <Field label="Email" id="su-email">
          {(ids) => <Input {...ids} className="lg" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />}
        </Field>
        <Field label={<>Your name <span className="muted">(optional)</span></>} id="su-name">
          {(ids) => <Input {...ids} className="lg" autoComplete="name" maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />}
        </Field>
        <Field
          label="Password"
          id="su-password"
          hint={`${password ? `${strength.label}. ` : ''}At least ${min} characters. The server also checks it isn’t on a list of leaked passwords.`}
        >
          {(ids) => (
            <>
              <Input
                {...ids}
                className="lg"
                type="password"
                autoComplete="new-password"
                required
                minLength={min}
                maxLength={cfg.password_max_length}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
              <StrengthMeter password={password} min={min} />
            </>
          )}
        </Field>
        {captcha}
        <Notice kind="error">{error}</Notice>
        <Button type="submit" variant="primary" size="lg" block disabled={busy || blocked}>
          {busy ? 'Creating…' : 'Create account'}
        </Button>
      </form>
    );
  else if (waitlistOnly)
    body = (
      <form className="form" aria-labelledby="wl-h" onSubmit={join}>
        <div>
          <h1 id="wl-h">Join the waitlist</h1>
          <p className="sub">Sign-up is by invitation. Leave your address and an admin may invite you.</p>
        </div>
        <Field label="Email" id="wl-email">
          {(ids) => <Input {...ids} className="lg" type="email" autoComplete="email" required value={email} onChange={(e) => setEmail(e.target.value)} />}
        </Field>
        <Field label={<>Name <span className="muted">(optional)</span></>} id="wl-name">
          {(ids) => <Input {...ids} className="lg" autoComplete="name" maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />}
        </Field>
        <Field label={<>Message <span className="muted">(optional)</span></>} id="wl-message">
          {(ids) => <Textarea {...ids} maxLength={1000} rows={3} value={message} onChange={(e) => setMessage(e.target.value)} />}
        </Field>
        {captcha}
        <Notice kind="error">{error}</Notice>
        <Button type="submit" variant="primary" size="lg" block disabled={busy || blocked}>
          Join the waitlist
        </Button>
      </form>
    );
  else
    body = (
      <section className="form" aria-labelledby="closed-h">
        <h1 id="closed-h">Sign-up is closed</h1>
        <p className="sub">You need an invite link from an admin to create an account here.</p>
      </section>
    );

  return (
    <SplitLayout
      label={invite ? 'Your invite' : 'About this server'}
      panel={<SignUpPanel invite={invite !== ''} />}
      top={
        <>
          <span>Already have an account?</span>
          <Link to="/login">Sign in</Link>
        </>
      }
    >
      {body}
    </SplitLayout>
  );
}
