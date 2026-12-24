// /admin/settings/email: how this server sends mail (the `[email]` section of the config file; its
// SMTP password is a secret that never goes through the API), how delivery went since the start,
// a "Send test email" form (POST /admin/email/test) and the email-related flags.
import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ep } from '../../lib/api/endpoints';
import type { EmailErrorClass, EmailStatus, EmailTestResult } from '../../lib/api/types';
import { errorText, num, when } from '../../lib/format';
import { qk } from '../../lib/query';
import { useSession } from '../../lib/session';
import { DOCS } from '../../lib/docsLinks';
import { LearnMore } from '../../components/DocsLink';
import { Button } from '../../components/ui/button';
import { Field, Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { FlagSetting } from './FlagSetting';

/** Plain words for each error class (api.md § EmailErrorClass). */
export const EMAIL_ERROR_TEXT: Record<EmailErrorClass, string> = {
  connect: 'The mail server could not be reached',
  timeout: 'The mail server did not answer in time',
  tls: 'A secure connection (TLS) could not be set up',
  auth: 'The mail server refused the username or password',
  temporary: 'The mail server refused for now',
  rejected: 'The mail server refused the message',
  invalid: 'The message could not be built',
};

function Status({ status }: { status: EmailStatus }) {
  const smtp = status.mailer === 'smtp';
  return (
    <dl className="facts">
      <dt>Mailer</dt>
      <dd>
        {smtp ? 'SMTP' : 'Log file (testing: nothing is sent)'}
        {smtp ? null : (
          <span className="lbl block">
            Each message is written to <span className="mono">mail.log</span> in the data folder. Set <span className="mono">mailer = "smtp"</span> in the config file to send real mail.
          </span>
        )}
      </dd>
      <dt>From</dt>
      <dd className="mono">{status.from || '—'}</dd>
      {status.reply_to ? (
        <>
          <dt>Reply-To</dt>
          <dd className="mono">{status.reply_to}</dd>
        </>
      ) : null}
      {smtp ? (
        <>
          <dt>Server</dt>
          <dd className="mono">
            {status.host}:{status.port}
          </dd>
          <dt>Security</dt>
          <dd>
            {status.tls === 'starttls' ? 'STARTTLS' : status.tls === 'tls' ? 'TLS' : 'None (local server only)'}
            {status.authenticated ? ', signs in with a username and password' : ', no sign-in'}
          </dd>
        </>
      ) : null}
      <dt>Format</dt>
      <dd>{status.html ? 'Plain text and HTML' : 'Plain text only'}</dd>
      <dt>Since the server started</dt>
      <dd>
        {num(status.sent)} sent, {num(status.failed)} failed
      </dd>
      <dt>Last sent</dt>
      <dd>{when(status.last_success_at)}</dd>
      {status.last_failure_at ? (
        <>
          <dt>Last problem</dt>
          <dd>
            {when(status.last_failure_at)}
            {status.last_error ? ` · ${EMAIL_ERROR_TEXT[status.last_error]}` : null}
          </dd>
        </>
      ) : null}
    </dl>
  );
}

function TestEmail({ status }: { status: EmailStatus | undefined }) {
  const qc = useQueryClient();
  const { user } = useSession();
  const [to, setTo] = useState('');
  const [result, setResult] = useState<EmailTestResult | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const send = useMutation({
    mutationFn: (address: string) => ep.sendTestEmail(address || undefined),
    onSuccess: (r) => {
      setResult(r);
      void qc.invalidateQueries({ queryKey: qk.emailStatus });
    },
    onError: (e) => setErr(errorText(e)),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    setErr(null);
    setResult(null);
    const address = to.trim();
    if (address && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(address)) {
      setErr('Enter an email address, or leave it empty to send to yourself.');
      return;
    }
    send.mutate(address);
  }

  const log = status?.mailer === 'log';
  return (
    <form className="inline-form" onSubmit={submit} noValidate>
      <Field
        label="Send to"
        hint={`Leave empty to send to your own address${user?.email ? ` (${user.email})` : ''}.`}
        error={err}
      >
        {(ids) => <Input {...ids} type="email" autoComplete="email" value={to} placeholder={user?.email ?? 'you@example.com'} onChange={(e) => setTo(e.target.value)} />}
      </Field>
      <Button type="submit" variant="primary" disabled={send.isPending}>
        {send.isPending ? 'Sending…' : 'Send test email'}
      </Button>
      {result?.sent ? (
        <Notice kind="success">
          {log ? (
            <>
              Written to <span className="mono">mail.log</span> for {result.to}. The log mailer sends nothing; switch to SMTP to deliver real mail.
            </>
          ) : (
            <>The mail server accepted a test message for {result.to}. If it does not arrive in a few minutes, check the spam folder and your provider’s sending log.</>
          )}
        </Notice>
      ) : null}
      {result && !result.sent ? (
        <Notice kind="error">
          {result.error ? EMAIL_ERROR_TEXT[result.error] : 'The test message was not sent'}. {result.hint ?? ''}
        </Notice>
      ) : null}
    </form>
  );
}

export function Email() {
  const status = useQuery({ queryKey: qk.emailStatus, queryFn: () => ep.emailStatus() });
  return (
    <SettingsFrame>
      <Sec title="Email" sub="Used for confirming addresses, password resets, invites and security notices.">
        {status.data ? <Status status={status.data} /> : null}
        {status.isError ? <Notice kind="error">{errorText(status.error)}</Notice> : null}
        <p className="lbl">
          How this server sends email is set in the config file, in the <span className="mono">[email]</span> section. The SMTP password is a secret and never passes through this page.{' '}
          <LearnMore to={DOCS.email}>How to set up Amazon SES or another provider</LearnMore>
        </p>
      </Sec>
      <Sec title="Send a test email" sub="Sends one message now and shows what the mail server answered. At most a few an hour.">
        <TestEmail status={status.data} />
      </Sec>
      <Sec title="Messages">
        <FlagSetting flagKey="email.html" label="Send a formatted (HTML) version" hint="Off: plain text only. Both carry the same words and links; nothing is loaded from other sites." />
      </Sec>
      <Sec title="Links in emails">
        <FlagSetting flagKey="auth.email_verification.token_ttl" label="Confirmation links work for" hint="A duration such as 24h." />
        <FlagSetting flagKey="auth.password.reset_token_ttl" label="Password reset links work for" hint="A duration such as 1h." />
      </Sec>
    </SettingsFrame>
  );
}
