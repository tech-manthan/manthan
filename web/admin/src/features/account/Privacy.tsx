// The account page's privacy section: download your data and delete your account. Each part
// shows only while its flag (features.account_export, features.account_delete) is on.
import { useState, type FormEvent } from 'react';
import { useNavigate } from '@tanstack/react-router';
import { useMutation, useQuery } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { signOut, useSession } from '../../lib/session';
import { downloadText } from '../usage/usageText';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';

/** Which of the two privacy actions this server offers, from the client flags. */
export function usePrivacyFlags(): { exportOn: boolean; deleteOn: boolean } {
  const q = useQuery({ queryKey: qk.clientFlags, queryFn: () => ep.clientFlags(), staleTime: 5 * 60_000, retry: false });
  const flags = q.data?.flags ?? {};
  return { exportOn: flags['features.account_export'] === true, deleteOn: flags['features.account_delete'] === true };
}

function ExportData() {
  const [msg, setMsg] = useState<{ kind: 'success' | 'error'; text: string } | null>(null);
  const m = useMutation({
    mutationFn: () => ep.exportMyData(),
    onSuccess: (data) => {
      downloadText('account-export.json', JSON.stringify(data, null, 2), 'application/json');
      setMsg({ kind: 'success', text: 'Your data was downloaded as account-export.json.' });
    },
    onError: (e) => setMsg({ kind: 'error', text: errorText(e) }),
  });
  return (
    <div className="field-row">
      <h3>Download your data</h3>
      <p className="hint">
        One JSON file with your profile, sign-in methods, API keys (names and dates, never the keys), usage, sessions, and the chats, projects and files you made outside an organisation.
      </p>
      <div>
        <Button onClick={() => m.mutate()} disabled={m.isPending}>
          {m.isPending ? 'Preparing…' : 'Download my data'}
        </Button>
      </div>
      {msg ? <Notice kind={msg.kind}>{msg.text}</Notice> : null}
    </div>
  );
}

function DeleteAccount({ email }: { email: string }) {
  const navigate = useNavigate();
  const [typed, setTyped] = useState('');
  const [password, setPassword] = useState('');
  const [needsPassword, setNeedsPassword] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const matches = typed.trim().toLowerCase() === email.trim().toLowerCase();
  const m = useMutation({
    mutationFn: () => ep.deleteMyAccount({ confirm: typed.trim(), ...(password ? { current_password: password } : {}) }),
    onSuccess: async () => {
      await signOut();
      await navigate({ to: '/login', replace: true });
    },
    onError: (e) => {
      if (e instanceof ApiError && e.code === 'reauthentication_required') {
        setNeedsPassword(true);
        setError('For your safety, type your password, or sign out and sign in again, then delete.');
        return;
      }
      setError(errorText(e));
    },
  });
  function submit(e: FormEvent): void {
    e.preventDefault();
    setError(null);
    if (matches) m.mutate();
  }
  return (
    <form className="field-row" onSubmit={submit} aria-labelledby="del-h">
      <h3 id="del-h">Delete your account</h3>
      <Notice kind="warning">
        This cannot be undone. Your sign-ins, sessions and API keys stop working at once, and your personal chats, projects, files and chat memory are deleted. Chats and files you made in an
        organisation stay with the organisation. If you are the only owner of an organisation, make someone else an owner first.
      </Notice>
      <Field label={`Type your email address (${email}) to confirm`} id="del-confirm">
        {(ids) => <Input {...ids} type="email" autoComplete="off" value={typed} onChange={(ev) => setTyped(ev.target.value)} />}
      </Field>
      {needsPassword ? (
        <Field label="Your password" id="del-password">
          {(ids) => <Input {...ids} type="password" autoComplete="current-password" value={password} onChange={(ev) => setPassword(ev.target.value)} />}
        </Field>
      ) : null}
      <Notice kind="error">{error}</Notice>
      <div>
        <Button type="submit" variant="danger" disabled={!matches || m.isPending}>
          Delete my account
        </Button>
      </div>
    </form>
  );
}

/** Shown only when at least one of the two flags is on. */
export function Privacy() {
  const { user } = useSession();
  const { exportOn, deleteOn } = usePrivacyFlags();
  if (!user || (!exportOn && !deleteOn)) return null;
  return (
    <section id="privacy" className="card sec" aria-labelledby="priv-h">
      <div className="sec-head">
        <h2 id="priv-h">Your data</h2>
      </div>
      {exportOn ? <ExportData /> : null}
      {deleteOn ? <DeleteAccount email={user.email} /> : null}
    </section>
  );
}
