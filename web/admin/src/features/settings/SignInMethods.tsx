// /admin/settings/sign-in: the sign-in methods this server has, each a runtime flag. Passkeys,
// social and company sign-in, email links and two-factor from the design need the server first
// (requests 123 and 128).
import { Link } from '@tanstack/react-router';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { FlagSetting } from './FlagSetting';

export function SignInMethods() {
  return (
    <SettingsFrame>
      <Sec title="Sign-in methods" sub="The sign-in page shows only the methods that are on.">
        <FlagSetting flagKey="auth.providers.password.enabled" label="Email and password" hint="Off: nobody can sign in or sign up with a password." />
        <FlagSetting flagKey="auth.device_flow.enabled" label="Sign in from the command line" hint="People type a short code on this site to sign in the manthan CLI." />
        <FlagSetting flagKey="auth.device_flow.allow_admin" label="Command-line sessions may use admin pages" hint="Off is safer: admin work then needs a browser session." />
        <FlagSetting flagKey="auth.email_verification.required" label="People must confirm their email" hint="Until they do, they can sign in but not use models or make keys." />
        <FlagSetting
          flagKey="auth.signup.captcha"
          label="CAPTCHA on sign-up and the waitlist"
          options={[
            { value: 'off', label: 'Off' },
            { value: 'turnstile', label: 'Cloudflare Turnstile', hint: 'Needs the site and secret keys in the config file' },
          ]}
        />
        <p className="lbl">
          Who may make an account is set in{' '}
          <Link to="/admin/people/invites" className="link">
            People › Invites and waitlist
          </Link>
          . Passkeys, two-factor, Google, GitHub and company single sign-on are not available on this server yet.
        </p>
      </Sec>
    </SettingsFrame>
  );
}
