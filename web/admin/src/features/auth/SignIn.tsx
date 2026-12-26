// /login: email + password in cookie mode, then the safe `next` target (T-UI-03). A CAPTCHA is
// asked for only after the server answers 400 captcha_failed; tokens are single-use, so
// each attempt gets a fresh widget. Below the form: the other sign-in methods this server has
// turned on (passkey, email link or code, providers, directory). A 202 `mfa_required`, or a
// provider sign-in that comes back with `#mfa=…`, shows the second step.
import { useEffect, useState, type FormEvent } from 'react';
import { Link, useRouter, useSearch } from '@tanstack/react-router';
import { useQuery } from '@tanstack/react-query';
import { api, ApiError, isMfaRequired } from '../../lib/api/client';
import { enc, ep } from '../../lib/api/endpoints';
import type { MfaRequired, SignInMethods, SignInProvider } from '../../lib/api/types';
import { base, chatBase } from '../../lib/base';
import { captchaInfo } from '../../lib/captcha';
import { errorText } from '../../lib/format';
import { getPasskey, passkeyErrorText, passkeysSupported } from '../../lib/passkey';
import { fragmentParams, isUnder, safeNext } from '../../lib/nav';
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
import { SecondStep, stepFromHash } from './SecondStep';

/**
 * Goes to a full in-app path (checked by safeNext) through the router's history, or to the web
 * chat with a full page load when `next` points there.
 */
export function useGoNext() {
  const router = useRouter();
  return (raw: string | null | undefined) => {
    const chat = chatBase();
    const target = safeNext(raw, base(), window.location.origin, chat ? [chat] : []);
    if (isUnder(target, chat)) window.location.assign(target);
    else router.history.replace(target);
  };
}

function hasOthers(m: SignInMethods): boolean {
  return m.passkey || m.magic_link || m.email_code || m.providers.length > 0;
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

/** Plain words for the `#error=<code>` a provider sign-in comes back with. */
export function providerErrorText(code: string): string {
  switch (code) {
    case 'invalid_token':
      return 'That sign-in took too long or was already used. Try again.';
    case 'signup_closed':
    case 'forbidden':
      return 'This account cannot sign in here. Ask your admin for access.';
    case 'feature_disabled':
      return 'That sign-in method is turned off on this server.';
    case 'account_disabled':
    case 'invalid_credentials':
      return 'The provider did not confirm this sign-in. Try again or ask your admin.';
    default:
      return 'The sign-in with the provider did not work. Try again or ask your admin.';
  }
}

/** `/auth/sso/{slug}/start`: a full page load, since the provider takes over. */
function ssoHref(p: SignInProvider): string {
  return `/auth/sso/${enc(p.slug)}/start`;
}

function Directory({ provider, onStep, onBack }: { provider: SignInProvider; onStep: (s: MfaRequired) => void; onBack: () => void }) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  async function submit(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const res = await ep.ldapLogin(provider.slug, username.trim(), password);
      setPassword('');
      if (isMfaRequired(res)) onStep(res);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }
  return (
    <form className="form" aria-labelledby="ldap-h" onSubmit={submit}>
      <div>
        <h1 id="ldap-h">{provider.display_name}</h1>
        <p className="sub">Sign in with your directory user name and password.</p>
      </div>
      <Field label="User name" id="ldap-user">
        {(ids) => <Input {...ids} className="lg" autoComplete="username" required value={username} onChange={(e) => setUsername(e.target.value)} />}
      </Field>
      <Field label="Password" id="ldap-password">
        {(ids) => <Input {...ids} className="lg" type="password" autoComplete="current-password" required value={password} onChange={(e) => setPassword(e.target.value)} />}
      </Field>
      <Notice kind="error">{error}</Notice>
      <Button type="submit" variant="primary" size="lg" block disabled={busy}>
        {busy ? 'Signing in…' : 'Sign in'}
      </Button>
      <div>
        <button type="button" className="link quiet" onClick={onBack}>
          Other ways to sign in
        </button>
      </div>
    </form>
  );
}

/** The other sign-in methods, each shown only when the server has it on. */
function OtherMethods({ methods, onStep, onDirectory, onError }: { methods: SignInMethods; onStep: (s: MfaRequired) => void; onDirectory: (p: SignInProvider) => void; onError: (e: string | null) => void }) {
  const [busy, setBusy] = useState(false);
  const passkey = methods.passkey && passkeysSupported();
  const email = methods.magic_link || methods.email_code;
  if (!passkey && !email && methods.providers.length === 0) return null;

  async function withPasskey(): Promise<void> {
    setBusy(true);
    onError(null);
    try {
      const opts = await ep.passkeyLoginStart();
      const credential = await getPasskey(opts.public_key);
      const res = await ep.passkeyLoginFinish({ challenge_id: opts.challenge_id, credential });
      if (isMfaRequired(res)) onStep(res);
    } catch (e) {
      onError(passkeyErrorText(e) ?? errorText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="method-list" aria-label="Other ways to sign in" role="group">
      {methods.password ? <p className="or-line">or</p> : null}
      {passkey ? (
        <Button size="lg" block disabled={busy} onClick={() => void withPasskey()}>
          Sign in with a passkey
        </Button>
      ) : null}
      {methods.providers.map((p) =>
        p.kind === 'ldap' ? (
          <Button key={p.slug} size="lg" block onClick={() => onDirectory(p)}>
            {p.display_name}
          </Button>
        ) : (
          <Button key={p.slug} size="lg" block asChild>
            <a href={ssoHref(p)}>Continue with {p.display_name}</a>
          </Button>
        ),
      )}
      {email ? (
        <Button size="lg" block asChild>
          <Link to="/login/email">{methods.magic_link ? 'Email me a sign-in link' : 'Email me a sign-in code'}</Link>
        </Button>
      ) : null}
    </div>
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
  const methodsQ = useQuery({ queryKey: qk.signInMethods, queryFn: () => ep.signInMethods(), staleTime: 60_000, retry: false });
  const router = useRouter();
  // A provider sign-in comes back with `#mfa=…` or `#error=…`: read it once, then drop it from
  // the address so a reload does not repeat it.
  const [arrival] = useState(() => {
    const loc = router.history.location;
    const hash = loc.hash ? `#${loc.hash.replace(/^#/, '')}` : '';
    const out = { step: stepFromHash(hash), error: fragmentParams(hash).get('error') };
    if (out.step || out.error) router.history.replace(`${loc.pathname}${loc.search ?? ''}`);
    return out;
  });
  const [step, setStep] = useState<MfaRequired | null>(arrival.step);
  const [directory, setDirectory] = useState<SignInProvider | null>(null);

  useEffect(() => {
    if (user) goNext(next);
  }, [user]);

  useEffect(() => {
    if (arrival.error) setError(providerErrorText(arrival.error));
  }, []);

  if (step || directory) {
    return (
      <SplitLayout label="About this server" panel={<SignInPanel />}>
        {step ? (
          <SecondStep
            step={step}
            onSignedIn={() => setStep(null)}
            onCancel={() => {
              setStep(null);
              setDirectory(null);
            }}
          />
        ) : directory ? (
          <Directory provider={directory} onStep={setStep} onBack={() => setDirectory(null)} />
        ) : null}
      </SplitLayout>
    );
  }

  async function submit(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const res = await api.login(email.trim(), password, captchaWanted ? (captchaToken ?? undefined) : undefined);
      setPassword('');
      if (isMfaRequired(res)) setStep(res);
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

  // The password form goes away only when the server says so and offers something else.
  const showPassword = !(methodsQ.data && !methodsQ.data.password && hasOthers(methodsQ.data));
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
        {cfg && !cfg.password_login && !(methodsQ.data && hasOthers(methodsQ.data)) ? (
          <Notice kind="warning">Password sign-in is turned off on this server. Ask your admin how to sign in.</Notice>
        ) : null}
        {showPassword ? (
          <>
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
          </>
        ) : null}
        {methodsQ.data ? <OtherMethods methods={methodsQ.data} onStep={setStep} onDirectory={setDirectory} onError={setError} /> : null}
      </form>
    </SplitLayout>
  );
}
