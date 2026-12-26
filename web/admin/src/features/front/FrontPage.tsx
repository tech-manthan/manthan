// The public front page (design "B", flag features.front_page): what a visitor who is not signed
// in sees at `/`. Name and logo come from the theme, everything else from `GET /public/info`
// (description, sign-up mode, base URL, models, docs on/off) and the health routes. Links into
// the console are plain same-origin links under the base path: the page is shown outside the
// router at `/` (see App.tsx) and inside it at `{base}/welcome`.
import { useEffect, useState, type FormEvent } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { PublicInfo, PublicModel } from '../../lib/api/types';
import { base } from '../../lib/base';
import { signupNeedsCaptcha } from '../../lib/captcha';
import { DOCS } from '../../lib/docsLinks';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { useTheme } from '../../lib/theme/provider';
import { useScrolledFlag } from '../../lib/sticky';
import { Mark } from '../../components/Mark';
import { ThemeMenu } from '../../components/ThemeMenu';
import { Button } from '../../components/ui/button';
import { CopyButton } from '../../components/ui/copy-button';
import { Field, Input } from '../../components/ui/field';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../../components/ui/tabs';
import { LANGS, highlight, sample, sampleModel, type Lang } from './samples';
import './front.css';

const POLL = 30_000;

function stateText(state: string): string {
  switch (state) {
    case 'ready':
      return 'Ready';
    case 'loading':
      return 'Starting…';
    case 'error':
      return 'Unavailable';
    default:
      return 'Starts on first request';
  }
}

function stateLamp(state: string): 'on' | 'live' | 'off' | 'bad' {
  if (state === 'ready') return 'on';
  if (state === 'loading') return 'live';
  if (state === 'error') return 'bad';
  return 'off';
}

/** Seconds since `at`, re-rendered every few seconds. */
function useAgo(at: number): string {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = window.setInterval(() => setNow(Date.now()), 5_000);
    return () => window.clearInterval(t);
  }, []);
  if (!at) return 'Checking…';
  const s = Math.max(0, Math.round((now - at) / 1000));
  if (s < 5) return 'Checked just now';
  if (s < 90) return `Checked ${s} seconds ago`;
  return `Checked ${Math.round(s / 60)} minutes ago`;
}

function AccessCard({ info }: { info: PublicInfo }) {
  const b = base();
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const [email, setEmail] = useState('');
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const mode = info.signup_mode;
  const waitlist = info.waitlist_enabled && mode !== 'open';
  // With a CAPTCHA on sign-up, the full sign-up page asks for it; the card links there.
  const inline = waitlist && !signupNeedsCaptcha(cfg.data);
  const approval = mode === 'approval';

  let title: string;
  let text: string;
  if (mode === 'open') {
    title = 'Create an account';
    text = 'Anyone can sign up here. Make an account, then create an API key.';
  } else if (approval) {
    title = 'Request access';
    text = 'Leave your email. An admin reviews each request, and you get an email when you are in.';
  } else if (mode === 'invite_only') {
    title = 'Get access';
    text = waitlist
      ? 'Access is by invite. If you have an invite link, open it to create your account. Otherwise, join the waitlist and an admin may let you in.'
      : 'Access is by invite. If you have an invite link, open it to create your account.';
  } else {
    title = 'Sign-up is closed';
    text = waitlist
      ? 'New accounts are not being created right now. Join the waitlist to hear when that changes.'
      : 'New accounts are not being created right now.';
  }
  const action = approval ? 'Request access' : 'Join the waitlist';

  async function join(e: FormEvent): Promise<void> {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await ep.joinWaitlist({ email: email.trim() });
      setDone(true);
    } catch (err) {
      setError(err instanceof ApiError && err.code === 'captcha_failed' ? 'This server needs a check first: use the full sign-up page.' : errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="fp-card" aria-labelledby="fp-access">
      <h2 id="fp-access">{title}</h2>
      <p>{text}</p>
      {done ? (
        <Notice kind="success">{approval ? 'Request sent. ' : 'You are on the waitlist. '}We will email you when an admin approves it.</Notice>
      ) : mode === 'open' ? (
        <a className="btn accent lg block" href={`${b}/signup`}>
          Create an account
        </a>
      ) : inline ? (
        <form onSubmit={join} className="fp-form">
          <Field label="Email" id="fp-email">
            {(ids) => (
              <Input {...ids} className="lg" type="email" autoComplete="email" required placeholder="you@example.com" value={email} onChange={(e) => setEmail(e.target.value)} />
            )}
          </Field>
          <Notice kind="error">{error}</Notice>
          <Button type="submit" variant="accent" size="lg" block disabled={busy}>
            {busy ? 'Sending…' : action}
          </Button>
        </form>
      ) : waitlist ? (
        <a className="btn accent lg block" href={`${b}/signup`}>
          {action}
        </a>
      ) : null}
      <p className="fp-signin">
        Already have an account? <a href={`${b}/login`}>Sign in</a>
      </p>
    </section>
  );
}

function Models({ models }: { models: PublicModel[] }) {
  return (
    <section aria-labelledby="fp-models">
      <h2 className="fp-h" id="fp-models">
        Models available now <span className="fp-tag">live</span>
      </h2>
      {models.length === 0 ? (
        <p className="muted fp-empty">No models are set up yet.</p>
      ) : (
        <ul className="fp-models">
          {models.map((m) => (
            <li key={m.id}>
              <Lamp state={stateLamp(m.state)} small />
              <code className="mono">{m.id}</code>
              {m.capabilities.map((c) => (
                <span key={c} className="fp-tag">
                  {c}
                </span>
              ))}
              <span className={m.state === 'ready' ? 'fp-st' : 'fp-st muted'}>{stateText(m.state)}</span>
            </li>
          ))}
        </ul>
      )}
      <p className="muted fp-note">
        The models a new account can use, as in <code className="mono">GET /v1/models</code>. Refreshed every 30 seconds.
      </p>
    </section>
  );
}

function Connect({ info }: { info: PublicInfo }) {
  const [lang, setLang] = useState<Lang>('python');
  const model = sampleModel(info.models);
  return (
    <section aria-labelledby="fp-connect">
      <h2 className="fp-h" id="fp-connect">
        Connect
      </h2>
      <p className="fp-label" id="fp-base-label">
        Base URL
      </p>
      <div className="fp-url">
        <code className="mono" aria-labelledby="fp-base-label">
          {info.base_url}
        </code>
        <CopyButton value={info.base_url} label="Copy" aria-label="Copy the base URL" />
      </div>
      <Tabs value={lang} onValueChange={(v) => setLang(v as Lang)}>
        <figure className="term fp-code">
          <div className="term-bar">
            <span className="dots" aria-hidden="true">
              <span />
              <span />
              <span />
            </span>
            <TabsList label="Language">
              {LANGS.map((l) => (
                <TabsTrigger key={l.id} value={l.id}>
                  {l.label}
                </TabsTrigger>
              ))}
            </TabsList>
            <span className="fp-copy">
              <CopyButton value={sample(lang, info.base_url, model)} label="Copy" variant="onPlate" aria-label="Copy the code" />
            </span>
          </div>
          {LANGS.map((l) => (
            <TabsContent key={l.id} value={l.id}>
              <pre className="mono" tabIndex={0} aria-label={`${l.label} example`}>
                {highlight(sample(l.id, info.base_url, model)).map((t, i) =>
                  t.kind ? (
                    <span key={i} className={t.kind}>
                      {t.text}
                    </span>
                  ) : (
                    t.text
                  ),
                )}
              </pre>
            </TabsContent>
          ))}
        </figure>
      </Tabs>
      <p className="muted fp-note">
        You need an API key: sign in, then open API keys.
        {info.docs_enabled ? (
          <>
            {' '}
            <a href={DOCS.keys}>Full guide in the docs</a>
          </>
        ) : null}
      </p>
    </section>
  );
}

function Status({ info }: { info: PublicInfo | undefined }) {
  const health = useQuery({ queryKey: qk.health, queryFn: () => ep.health(), refetchInterval: POLL, retry: false });
  const ready = useQuery({ queryKey: qk.ready, queryFn: () => ep.ready(), refetchInterval: POLL, retry: false });
  const at = Math.max(health.dataUpdatedAt, health.errorUpdatedAt, ready.dataUpdatedAt, ready.errorUpdatedAt);
  const ago = useAgo(at);
  const up = health.isSuccess;
  const models = info?.models;
  const readyCount = models?.filter((m) => m.state === 'ready').length ?? 0;
  return (
    <section className="fp-band" id="status" aria-labelledby="fp-status">
      <div className="fp-box">
        <h2 className="fp-h" id="fp-status">
          Status
        </h2>
        <div className="fp-stat">
          <div className="fp-health">
            <b>
              <Lamp state={health.isPending ? 'off' : up ? 'on' : 'bad'} small />
              {health.isPending ? 'Checking…' : up ? (ready.isSuccess ? 'API online' : 'API online, not ready') : 'API not answering'}
            </b>
            <span>/healthz and /readyz</span>
          </div>
          {models ? (
            <div>
              <b>
                <Lamp state={readyCount > 0 ? 'on' : 'off'} small />
                {readyCount} of {models.length} {models.length === 1 ? 'model' : 'models'} ready
              </b>
              <span>{readyCount < models.length ? 'The others start when they are first asked' : 'All loaded'}</span>
            </div>
          ) : null}
          <div>
            <b>{ago}</b>
            <span>Every 30 seconds while this page is open</span>
          </div>
        </div>
      </div>
    </section>
  );
}

/** `standalone`: shown at `/` outside the router, so it brings its own skip link. */
export function FrontPage({ standalone = false }: { standalone?: boolean }) {
  const { theme } = useTheme();
  const { user } = useSession();
  const b = base();
  const q = useQuery({ queryKey: qk.publicInfo, queryFn: () => ep.publicInfo(), refetchInterval: POLL, retry: false });
  const info = q.data;
  const health = useQuery({ queryKey: qk.health, queryFn: () => ep.health(), refetchInterval: POLL, retry: false });
  const docs = info?.docs_enabled ?? false;
  useScrolledFlag();

  return (
    <div className="fp">
      {standalone ? (
        <a className="skip" href="#main">
          Skip to content
        </a>
      ) : null}
      <header className="fp-hd">
        <a href="/" className="fp-org">
          <Mark size={32} />
          <span>{theme.productName}</span>
        </a>
        <nav className="fp-nav" aria-label="Main">
          {docs ? (
            <a className="fp-l" href={DOCS.home}>
              Docs
            </a>
          ) : null}
          <a className="fp-l" href="#status">
            Status
          </a>
          <ThemeMenu />
          {user ? (
            <a className="btn" href={`${b}/`}>
              Open the console
            </a>
          ) : (
            <a className="btn" href={`${b}/login`}>
              Sign in
            </a>
          )}
        </nav>
      </header>

      <main id="main" tabIndex={-1}>
        <section className="fp-band fp-top">
          <div className="fp-box fp-hero">
            <div>
              <p className="fp-online">
                <Lamp state={health.isError ? 'bad' : 'on'} small />
                <span>{health.isError ? 'Not answering' : health.isPending ? 'Checking…' : 'Online'} · OpenAI-compatible API</span>
              </p>
              <h1>{theme.productName}</h1>
              {info?.description ? <p className="fp-lede">{info.description}</p> : null}
              <p className="muted fp-sub">Works with any OpenAI SDK or tool: point it at the base URL below and use your API key.</p>
            </div>
            {info ? (
              <AccessCard info={info} />
            ) : (
              <section className="fp-card" aria-label="Get access">
                {q.isError ? (
                  <Notice kind="error">
                    {q.error instanceof ApiError && q.error.status === 404 ? 'This page is turned off.' : errorText(q.error)}
                  </Notice>
                ) : (
                  <p className="muted" role="status">
                    Loading…
                  </p>
                )}
                <p className="fp-signin">
                  Already have an account? <a href={`${b}/login`}>Sign in</a>
                </p>
              </section>
            )}
          </div>
        </section>

        {info ? (
          <section className="fp-band fp-tight" aria-label="Models and connection">
            <div className={info.models ? 'fp-box fp-grid' : 'fp-box'}>
              {info.models ? <Models models={info.models} /> : null}
              <Connect info={info} />
            </div>
          </section>
        ) : null}

        <Status info={info} />
      </main>

      <footer className="fp-ft">
        <span>{theme.productName}</span>
        {docs ? <a href={DOCS.home}>Docs</a> : null}
        {info?.show_powered_by ? (
          <span className="fp-ro">
            <img className="mark-light" src={`${b}/brand/mark-small.svg`} width={18} height={18} alt="" />
            <img className="mark-dark" src={`${b}/brand/mark-small-on-dark.svg`} width={18} height={18} alt="" />
            Runs on Manthan
          </span>
        ) : null}
      </footer>
    </div>
  );
}
