// /admin/settings/sign-in: the sign-in methods this server has, each a runtime flag, plus the
// identity providers (Google, GitHub, Microsoft, Apple, GitLab, any OpenID Connect provider,
// LDAP and Active Directory).
import { Link } from '@tanstack/react-router';
import { SettingsFrame, Sec } from '../../app/shell/Section';
import { LearnMore } from '../../components/DocsLink';
import { DOCS } from '../../lib/docsLinks';
import { FlagSetting } from './FlagSetting';
import { IdentityProviders } from './IdentityProviders';

export function SignInMethods() {
  return (
    <SettingsFrame>
      <Sec title="Sign-in methods" sub="The sign-in page shows only the methods that are on.">
        <FlagSetting flagKey="auth.providers.password.enabled" label="Email and password" hint="Off: nobody can sign in or sign up with a password." />
        <FlagSetting
          flagKey="auth.providers.passkey.enabled"
          label="Passkeys"
          hint="Fingerprint, face or device PIN. Passkeys belong to this server’s address: after a change of public_url people add them again."
        />
        <FlagSetting flagKey="auth.providers.magic_link.enabled" label="Sign-in link by email" hint="Needs working email. The link works once." />
        <FlagSetting flagKey="auth.providers.email_code.enabled" label="Sign-in code by email" hint="A six-digit code instead of a link, for when the email opens on another device." />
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
          .
        </p>
      </Sec>
      <Sec title="Two-step sign-in" sub="A code from an authenticator app after the password. A passkey counts as both steps.">
        <FlagSetting flagKey="auth.mfa.totp.enabled" label="Authenticator apps" hint="People turn on two-step sign-in on their account page. Needs secrets.sealing_key in the config file." />
        <FlagSetting
          flagKey="auth.mfa.required"
          label="Everyone must use two-step sign-in"
          hint="People without it set it up at their next sign-in. An organisation can also require it for its members."
        />
      </Sec>
      <Sec
        title="Identity providers"
        sub={
          <>
            Sign in with Google, GitHub, Microsoft, Apple, GitLab, your company’s single sign-on or a directory. <LearnMore to={DOCS.providers}>Set-up guides</LearnMore>
          </>
        }
      >
        <FlagSetting flagKey="auth.providers.social.enabled" label="Google, GitHub, Microsoft, Apple and GitLab" />
        <FlagSetting flagKey="auth.providers.oidc.enabled" label="Company single sign-on (OpenID Connect)" hint="Keycloak, Zitadel, Authentik, Microsoft Entra ID and any other OpenID Connect provider." />
        <FlagSetting flagKey="auth.providers.ldap.enabled" label="LDAP and Active Directory" />
        <FlagSetting
          flagKey="auth.sso.jit_provisioning"
          label="Make accounts on first sign-in"
          hint="Also needs the provider’s own setting. Off: only people who already have an account can sign in this way."
        />
        <FlagSetting
          flagKey="auth.account_linking.by_verified_email"
          label="Link to an existing account with the same verified email"
          hint="Only when both the provider and this server have the address as verified."
        />
        <IdentityProviders />
        <p className="lbl">SAML is not available yet.</p>
      </Sec>
    </SettingsFrame>
  );
}
