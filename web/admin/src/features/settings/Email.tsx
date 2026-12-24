// /admin/settings/email: email is configured in the config file (`[email]`; its SMTP password is a
// secret that never goes through the API). This page explains that and shows the email-related
// flags. Showing the mailer in use and sending a test message need the server first (request 128).
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { FlagSetting } from './FlagSetting';

export function Email() {
  return (
    <SettingsFrame>
      <Sec title="Email" sub="Used for confirming addresses, password resets and waitlist invites.">
        <p>
          How this server sends email is set in the config file, in the <span className="mono">[email]</span> section: <span className="mono">mailer = "log"</span> writes
          each message to <span className="mono">mail.log</span> in the data folder (for testing; nothing is sent), and <span className="mono">mailer = "smtp"</span> sends
          through your mail provider. The SMTP password is a secret and never passes through this page.
        </p>
        <p className="lbl">Which mailer is in use, and a test message, will show here once the server reports them.</p>
      </Sec>
      <Sec title="Links in emails">
        <FlagSetting flagKey="auth.email_verification.token_ttl" label="Confirmation links work for" hint="A duration such as 24h." />
        <FlagSetting flagKey="auth.password.reset_token_ttl" label="Password reset links work for" hint="A duration such as 1h." />
      </Sec>
    </SettingsFrame>
  );
}
