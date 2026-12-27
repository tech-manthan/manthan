// /account: profile and security. Profile facts and email verification, password change,
// two-step sign-in, passkeys, linked sign-ins, the invites you made, and (behind their flags)
// downloading your data and deleting your account. The session list from
// the design needs server support first, so it is not shown.
import { useState, type FormEvent } from 'react';
import { Link, useNavigate, useSearch } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { BadgeCheck } from 'lucide-react';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CreatedInvite, Invite } from '../../lib/api/types';
import { errorText, num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { session, signOut, useSession } from '../../lib/session';
import { Button } from '../../components/ui/button';
import { CheckRow } from '../../components/ui/checkbox';
import { CopyButton } from '../../components/ui/copy-button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { PageHead } from '../../app/shell/PageHead';
import { StrengthMeter } from '../auth/Password';
import { LinkedSignIns, Passkeys, TwoStep } from './Security';
import { Privacy, usePrivacyFlags } from './Privacy';

function Profile() {
  const { user } = useSession();
  const [msg, setMsg] = useState<{ kind: 'success' | 'error'; text: string } | null>(null);
  if (!user) return null;
  async function resend(): Promise<void> {
    try {
      await ep.resendVerification();
      setMsg({ kind: 'success', text: 'Sent. Check your inbox for the verification link.' });
    } catch (e) {
      setMsg({ kind: 'error', text: errorText(e) });
    }
  }
  const p = user.plan;
  return (
    <section id="profile" className="card sec" aria-labelledby="p-h">
      <div className="sec-head">
        <h2 id="p-h">Profile</h2>
      </div>
      <dl className="facts">
        <dt>Name</dt>
        <dd>{user.display_name || '—'}</dd>
        <dt>Email</dt>
        <dd>
          {user.email}{' '}
          {user.email_verified ? (
            <span className="chip ok">
              <BadgeCheck className="ico" aria-hidden="true" />
              Verified
            </span>
          ) : (
            <span className="chip bad">Not verified</span>
          )}
        </dd>
        <dt>Role</dt>
        <dd>{user.role === 'admin' ? 'Admin' : 'Member'}</dd>
        <dt>Plan</dt>
        <dd>
          {p.display_name} · {num(p.rpm)} requests a minute, {num(p.tokens_per_day)} tokens a day
        </dd>
        <dt>Tokens today</dt>
        <dd className="mono">{num(user.usage_today.total_tokens)}</dd>
        <dt>Prompt logging</dt>
        <dd>{user.prompt_logging ? 'On: this server logs your prompts' : 'Off'}</dd>
        <dt>Member since</dt>
        <dd>{when(user.created_at)}</dd>
      </dl>
      <p className="hint">To change your name or email, ask an admin. Editing them here needs a server update.</p>
      {!user.email_verified ? (
        <div className="row-gap">
          <Button variant="ghost" onClick={() => void resend()}>
            Resend verification email
          </Button>
        </div>
      ) : null}
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
    </section>
  );
}

function PasswordSection() {
  const qc = useQueryClient();
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 }).data;
  const min = cfg?.password_min_length ?? 8;
  const [cur, setCur] = useState('');
  const [next, setNext] = useState('');
  const [again, setAgain] = useState('');
  const [revokeKeys, setRevokeKeys] = useState(true);
  const [msg, setMsg] = useState<{ kind: 'success' | 'error'; text: string } | null>(null);
  const m = useMutation({
    mutationFn: () => ep.changePassword({ current_password: cur, new_password: next, revoke_api_keys: revokeKeys }),
    onSuccess: () => {
      setCur('');
      setNext('');
      setAgain('');
      setMsg({
        kind: 'success',
        text: revokeKeys
          ? 'Password changed. Other sessions were signed out and your API keys were revoked.'
          : 'Password changed. Other sessions were signed out.',
      });
      if (revokeKeys) void qc.invalidateQueries({ queryKey: qk.keys });
    },
    onError: (e) => setMsg({ kind: 'error', text: errorText(e) }),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    setMsg(null);
    if (next !== again) {
      setMsg({ kind: 'error', text: 'The two new passwords do not match.' });
      return;
    }
    m.mutate();
  }

  return (
    <form id="password" className="card sec" aria-labelledby="pw-h" onSubmit={submit}>
      <div className="sec-head">
        <h2 id="pw-h">Password</h2>
      </div>
      <div className="grid-3">
        <Field label="Current password" id="cp-cur">
          {(ids) => <Input {...ids} type="password" autoComplete="current-password" required value={cur} onChange={(e) => setCur(e.target.value)} />}
        </Field>
        <Field label="New password" id="cp-new" hint={`At least ${min} characters`}>
          {(ids) => (
            <>
              <Input {...ids} type="password" autoComplete="new-password" required minLength={min} value={next} onChange={(e) => setNext(e.target.value)} />
              <StrengthMeter password={next} min={min} />
            </>
          )}
        </Field>
        <Field label="Type it again" id="cp-again">
          {(ids) => <Input {...ids} type="password" autoComplete="new-password" required value={again} onChange={(e) => setAgain(e.target.value)} />}
        </Field>
      </div>
      <CheckRow checked={revokeKeys} onCheckedChange={setRevokeKeys}>
        Also revoke all my API keys
      </CheckRow>
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
      <div>
        <Button type="submit" disabled={m.isPending}>
          Change password
        </Button>
      </div>
    </form>
  );
}

function Invites() {
  const { user } = useSession();
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.myInvites, queryFn: () => ep.myInvites({ limit: 50 }), retry: false });
  const [email, setEmail] = useState('');
  const [uses, setUses] = useState(1);
  const [expires, setExpires] = useState('7d');
  const [note, setNote] = useState('');
  const [created, setCreated] = useState<CreatedInvite | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const create = useMutation({
    mutationFn: () => ep.createMyInvite({ email: email.trim() || undefined, max_uses: uses, expires_in: expires.trim() || undefined, note: note.trim() || undefined }),
    onSuccess: (inv) => {
      setCreated(inv);
      setEmail('');
      setNote('');
      void qc.invalidateQueries({ queryKey: qk.myInvites });
    },
    onError: (e) => setErr(errorText(e)),
  });
  const revoke = useMutation({
    mutationFn: (i: Invite) => ep.revokeMyInvite(i.id),
    onSuccess: () => void qc.invalidateQueries({ queryKey: qk.myInvites }),
    onError: (e) => setErr(errorText(e)),
  });

  const e = q.error;
  if (e instanceof ApiError && e.code === 'invites_disabled') return null;
  const head = (
    <div className="sec-head">
      <h2 id="inv-h">Your invites</h2>
    </div>
  );
  if (e instanceof ApiError && e.code === 'email_not_verified')
    return (
      <section id="invites" className="card sec" aria-labelledby="inv-h">
        {head}
        <p data-testid="invites-need-verify">
          Verify your email address to invite people. Use the link in the verification email{user?.email_verified ? '' : ', or resend it above'}.
        </p>
      </section>
    );

  return (
    <section id="invites" className="card sec" aria-labelledby="inv-h">
      {head}
      {created ? (
        <div className="field-row">
          <label htmlFor="inv-link">Invite link</label>
          <div className="row-gap">
            <Input id="inv-link" readOnly value={created.url} className="mono" onFocus={(ev) => ev.currentTarget.select()} />
            <CopyButton value={created.url} label="Copy link" />
          </div>
          <p className="hint">Send this link to the person you invite. It is shown only once.</p>
          <div>
            <Button size="sm" variant="ghost" onClick={() => setCreated(null)}>
              Done
            </Button>
          </div>
        </div>
      ) : null}
      <form
        className="grid-3"
        onSubmit={(ev) => {
          ev.preventDefault();
          setErr(null);
          create.mutate();
        }}
      >
        <Field label={<>Only for this email <span className="muted">(optional)</span></>} id="inv-email">
          {(ids) => <Input {...ids} type="email" value={email} onChange={(ev) => setEmail(ev.target.value)} />}
        </Field>
        <Field label="Uses" id="inv-uses">
          {(ids) => <Input {...ids} type="number" min={1} required value={uses} onChange={(ev) => setUses(Number(ev.target.value) || 1)} />}
        </Field>
        <Field label="Expires in" id="inv-exp" hint="For example 7d or 12h">
          {(ids) => <Input {...ids} value={expires} onChange={(ev) => setExpires(ev.target.value)} />}
        </Field>
        <Field label={<>Note <span className="muted">(optional)</span></>} id="inv-note">
          {(ids) => <Input {...ids} maxLength={500} value={note} onChange={(ev) => setNote(ev.target.value)} />}
        </Field>
        <div className="field-row">
          <span className="label" aria-hidden="true">
            &nbsp;
          </span>
          <Button type="submit" variant="primary" disabled={create.isPending}>
            Create invite
          </Button>
        </div>
      </form>
      <Notice kind="error">{err ?? (e ? errorText(e) : null)}</Notice>
      <div className="table-scroll">
        <table className="t">
          <caption className="sr-only">Your invites</caption>
          <thead>
            <tr>
              <th scope="col">Code ends</th>
              <th scope="col">For</th>
              <th scope="col">Uses</th>
              <th scope="col">Expires</th>
              <th scope="col">Status</th>
              <th scope="col" className="actions">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {(q.data?.data ?? []).map((i) => (
              <tr key={i.id}>
                <td className="mono">…{i.code_hint}</td>
                <td>{i.email ?? 'Anyone with the link'}</td>
                <td className="mono">
                  {i.uses_count} / {i.max_uses}
                </td>
                <td>{when(i.expires_at)}</td>
                <td>{i.status}</td>
                <td className="actions">
                  {i.status === 'active' ? (
                    <Button size="sm" variant="ghost" aria-label={`Revoke invite ending ${i.code_hint}`} onClick={() => revoke.mutate(i)}>
                      Revoke
                    </Button>
                  ) : null}
                </td>
              </tr>
            ))}
            {q.data && q.data.data.length === 0 ? (
              <tr>
                <td colSpan={6} className="dim">
                  No invites yet.
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>
      </div>
    </section>
  );
}

export function Account() {
  const { user } = useSession();
  const privacy = usePrivacyFlags();
  const { welcome } = useSearch({ from: '/shell/account' });
  const navigate = useNavigate();
  // The record from the last token response may be stale (verification, plan changes).
  const meQ = useQuery({
    queryKey: qk.me,
    queryFn: async () => {
      const me = await ep.me();
      session.set({ user: me });
      return me;
    },
  });
  if (!user) return null;
  return (
    <>
      <PageHead
        title="Your account"
        sub={
          <>
            {user.display_name || user.email} · {user.email} · {user.role === 'admin' ? 'Admin' : 'Member'}
          </>
        }
        actions={
          <Button
            variant="ghost"
            onClick={async () => {
              await signOut();
              await navigate({ to: '/login', replace: true });
            }}
          >
            Sign out
          </Button>
        }
      />
      {welcome === 'verify' && !user.email_verified ? (
        <Notice kind="success">Welcome! We sent you an email: open its link to verify your address.</Notice>
      ) : null}
      {meQ.isError ? <Notice kind="error">{errorText(meQ.error)}</Notice> : null}
      <div className="cols">
        <nav aria-label="Account sections" className="side">
          <a href="#profile">Profile</a>
          <a href="#password">Password</a>
          <a href="#two-step">Two-step sign-in</a>
          <a href="#passkeys">Passkeys</a>
          <a href="#invites">Invites</a>
          {privacy.exportOn || privacy.deleteOn ? <a href="#privacy">Your data</a> : null}
          <Link to="/keys">API keys</Link>
        </nav>
        <div className="main-col">
          <Profile />
          <PasswordSection />
          <TwoStep enabled={null} />
          <Passkeys />
          <LinkedSignIns />
          <Invites />
          <Privacy />
        </div>
      </div>
    </>
  );
}
