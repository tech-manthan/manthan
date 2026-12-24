// /login: email + password in cookie mode, then the safe `next` target (T-UI-03). A CAPTCHA is
// asked for only after the server answers 400 captcha_failed (R4-4); tokens are single-use, so
// each attempt gets a fresh widget.
import { useEffect, useState, type FormEvent } from 'react';
import { Link, useRouter, useSearch } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { api, ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import { base } from '../../lib/base';
import { captchaInfo } from '../../lib/captcha';
import { errorText } from '../../lib/format';
import { safeNext } from '../../lib/nav';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { CAPTCHA_FAILED, CAPTCHA_UNAVAILABLE } from '../../lib/strings';
import { useTheme } from '../../lib/theme/provider';
import { Captcha } from '../../components/Captcha';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { OnlineLine, SplitLayout } from './layout';
import { QuickstartFigure } from './Quickstart';

/** Goes to a full in-app path (already checked by safeNext) through the router's history. */
export function useGoNext() {
  const router = useRouter();
  return (raw: string | null | undefined) => {
    router.history.replace(safeNext(raw, base(), window.location.origin));
  };
}

function SignInPanel() {
  const { theme } = useTheme();
  return (
    <>
      <div className="pitch">
        <h2 className="big">{theme.signInHeadline}</h2>
        <p className="lead">Point any OpenAI-compatible client at this address and it just works. Your prompts and answers stay on this server.</p>
        <QuickstartFigure />
        <ul className="chips wide-only" aria-label="Works with">
          <li>OpenAI SDKs</li>
          <li>VS Code and Cursor</li>
          <li>
            <span className="mono">manthan</span> coding agent
          </li>
        </ul>
      </div>
      <OnlineLine />
    </>
  );
}

export function SignIn() {
  const { next } = useSearch({ from: '/login' });
  const { user } = useSession();
  const goNext = useGoNext();
  const cfgQ = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const cfg = cfgQ.data ?? null;

  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [captchaWanted, setCaptchaWanted] = useState(false);
  const [captchaToken, setCaptchaToken] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const info = captchaInfo(cfg);

  useEffect(() => {
    if (user) goNext(next);
  }, [user]);

  async function submit(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api.login(email.trim(), password, captchaWanted ? (captchaToken ?? undefined) : undefined);
      setPassword('');
    } catch (err) {
      if (err instanceof ApiError && err.code === 'captcha_failed') {
        const c = cfg ?? (await cfgQ.refetch().then((r) => r.data ?? null, () => null));
        setError(captchaInfo(c) ? CAPTCHA_FAILED : CAPTCHA_UNAVAILABLE);
        setCaptchaWanted(true);
        setCaptchaToken(null);
        setAttempt((a) => a + 1);
      } else setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const mode = cfg?.signup_mode;
  const newHere =
    mode === 'open' || mode === 'approval' ? (
      <>
        New here? <Link to="/signup">Create an account</Link>
      </>
    ) : cfg?.waitlist_enabled ? (
      <>
        New here? You need an invite from your admin. <Link to="/signup">Join the waitlist</Link>
      </>
    ) : cfg ? (
      <>New here? You need an invite from your admin.</>
    ) : null;

  return (
    <SplitLayout label="About this server" panel={<SignInPanel />}>
      <form className="form" aria-labelledby="signin-h" onSubmit={submit} noValidate={false}>
        <div>
          <h1 id="signin-h">Sign in</h1>
          {newHere ? <p className="sub">{newHere}</p> : null}
        </div>
        {cfg && !cfg.password_login ? <Notice kind="warning">Password sign-in is turned off on this server. Ask your admin how to sign in.</Notice> : null}
        <Field label="Email" id="login-email">
          {(ids) => <Input {...ids} className="lg" type="email" autoComplete="username" required value={email} onChange={(e) => setEmail(e.target.value)} />}
        </Field>
        <Field
          label="Password"
          id="login-password"
          aside={
            <Link to="/forgot-password" className="link quiet">
              Forgot it?
            </Link>
          }
        >
          {(ids) => (
            <Input {...ids} className="lg" type="password" autoComplete="current-password" required value={password} onChange={(e) => setPassword(e.target.value)} />
          )}
        </Field>
        {captchaWanted && info ? <Captcha key={attempt} info={info} onToken={setCaptchaToken} /> : null}
        <Notice kind="error">{error}</Notice>
        <Button type="submit" variant="primary" size="lg" block disabled={busy || (captchaWanted && !!info && !captchaToken)}>
          {busy ? 'Signing in…' : 'Sign in'}
        </Button>
      </form>
    </SplitLayout>
  );
}
