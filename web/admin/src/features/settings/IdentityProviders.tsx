// Identity providers on the sign-in settings page: the list (from the config file and from
// here), adding one from a preset, editing, turning on and off, and removing. Client secrets
// and bind passwords are sent once and stored sealed; they are never shown again.
import { useState, type FormEvent } from 'react';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { CreateIdentityProvider, IdentityProvider, ProviderKind, ProviderPreset } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow, Switch } from '../../components/ui/checkbox';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select, Textarea } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { useFlag } from './FlagSetting';

/** The flag that links a provider sign-in to an existing account by its verified email. */
export const LINK_BY_EMAIL = 'auth.account_linking.by_verified_email';

/**
 * Whether the provider's addresses count as verified without the provider saying so: the
 * `trust_email` setting, which is on by default for directories and off for the others.
 */
export function trustsEmail(kind: ProviderKind, settings: Record<string, unknown>): boolean {
  if (kind === 'oauth') return false;
  const t = settings.trust_email;
  return kind === 'ldap' ? t !== false : t === true;
}

/** True while linking by verified email is on. */
function useLinkByEmail(): boolean {
  return useFlag(LINK_BY_EMAIL).data?.value === true;
}

const TRUST_RISK =
  'If people can type any address at the provider, they can take over the account here that has that address. Turn trust_email off unless the provider itself controls every address.';
const TRUST_WARNING = `Linking by verified email is on and this provider’s addresses count as verified without the provider checking them (trust_email). ${TRUST_RISK}`;

type Choice = { id: string; label: string; kind: ProviderKind; preset?: ProviderPreset; flag: string };

/** What can be added, and the flag each needs. */
export const CHOICES: Choice[] = [
  { id: 'google', label: 'Google', kind: 'oidc', preset: 'google', flag: 'auth.providers.social.enabled' },
  { id: 'github', label: 'GitHub', kind: 'oauth', preset: 'github', flag: 'auth.providers.social.enabled' },
  { id: 'microsoft', label: 'Microsoft (personal and work accounts)', kind: 'oidc', preset: 'microsoft', flag: 'auth.providers.social.enabled' },
  { id: 'apple', label: 'Apple', kind: 'oidc', preset: 'apple', flag: 'auth.providers.social.enabled' },
  { id: 'gitlab', label: 'GitLab', kind: 'oidc', preset: 'gitlab', flag: 'auth.providers.social.enabled' },
  { id: 'entra', label: 'Microsoft Entra ID (one organisation)', kind: 'oidc', preset: 'entra', flag: 'auth.providers.oidc.enabled' },
  { id: 'keycloak', label: 'Keycloak', kind: 'oidc', preset: 'keycloak', flag: 'auth.providers.oidc.enabled' },
  { id: 'zitadel', label: 'Zitadel', kind: 'oidc', preset: 'zitadel', flag: 'auth.providers.oidc.enabled' },
  { id: 'authentik', label: 'Authentik', kind: 'oidc', preset: 'authentik', flag: 'auth.providers.oidc.enabled' },
  { id: 'oidc', label: 'Any OpenID Connect provider', kind: 'oidc', flag: 'auth.providers.oidc.enabled' },
  { id: 'ldap', label: 'LDAP or Active Directory', kind: 'ldap', flag: 'auth.providers.ldap.enabled' },
];

type FieldDef = { key: string; label: string; hint?: string; required?: boolean };

/** The settings fields each choice asks for (the rest go in the JSON box). */
export function fieldsFor(c: Choice): FieldDef[] {
  if (c.kind === 'ldap')
    return [
      { key: 'url', label: 'Server URL', hint: 'ldaps://host:636, or ldap://host:389 with StartTLS', required: true },
      { key: 'bind_dn', label: 'Service account DN', hint: 'Leave empty to search anonymously' },
      { key: 'search_base', label: 'Search base', hint: 'For example ou=people,dc=example,dc=com', required: true },
      { key: 'user_filter', label: 'User filter', hint: '{username} is replaced. Default (uid={username})' },
      { key: 'email_attribute', label: 'Email attribute', hint: 'Default mail' },
      { key: 'group_attribute', label: 'Group attribute', hint: 'For example memberOf' },
    ];
  const id: FieldDef = { key: 'client_id', label: 'Client ID', required: true };
  switch (c.preset) {
    case 'google':
      return [id];
    case 'gitlab':
      return [id, { key: 'issuer', label: 'GitLab address', hint: 'Only for your own GitLab; default gitlab.com' }];
    case 'github':
      return [id, { key: 'web_url', label: 'GitHub Enterprise address', hint: 'Only for GitHub Enterprise Server' }];
    case 'microsoft':
      return [id, { key: 'tenant', label: 'Tenant', hint: 'common, organizations, consumers, or a tenant id' }];
    case 'entra':
      return [id, { key: 'tenant', label: 'Tenant ID', hint: 'The directory (tenant) id of your organisation', required: true }];
    case 'apple':
      return [id, { key: 'team_id', label: 'Team ID', required: true }, { key: 'key_id', label: 'Key ID', required: true }];
    default:
      return [{ key: 'issuer', label: 'Issuer URL', hint: 'The address that serves .well-known/openid-configuration', required: true }, id];
  }
}

function secretLabel(c: Choice): string {
  if (c.kind === 'ldap') return 'Service account password';
  if (c.preset === 'apple') return 'Private key (.p8 file contents)';
  return 'Client secret';
}

/** `{public_url}/auth/callback/{slug}`: this page is served at the public address. */
export function redirectUrl(slug: string): string {
  return `${window.location.origin}/auth/callback/${slug || '<slug>'}`;
}

const text = (e: unknown) =>
  e instanceof ApiError && e.code === 'read_only_resource' ? 'This provider comes from the config file: only “on” can be changed here.' : errorText(e);

function ProviderForm({ choice, editing, onDone }: { choice: Choice; editing: IdentityProvider | null; onDone: () => void }) {
  const qc = useQueryClient();
  const known = fieldsFor(choice);
  const initial = editing?.settings ?? {};
  const [slug, setSlug] = useState(editing?.slug ?? choice.id);
  const [name, setName] = useState(editing?.display_name ?? choice.label.replace(/ \(.*\)$/, ''));
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(known.map((f) => [f.key, typeof initial[f.key] === 'string' ? (initial[f.key] as string) : ''])),
  );
  const extraInitial = Object.fromEntries(Object.entries(initial).filter(([k]) => !known.some((f) => f.key === k)));
  const [extra, setExtra] = useState(Object.keys(extraInitial).length ? JSON.stringify(extraInitial, null, 2) : '');
  const [secret, setSecret] = useState('');
  const [clearSecret, setClearSecret] = useState(false);
  const [jit, setJit] = useState(editing?.jit_provisioning ?? false);
  const [error, setError] = useState<string | null>(null);
  const readOnly = editing?.source === 'config';
  const linkByEmail = useLinkByEmail();
  const extraSettings = (() => {
    try {
      const v: unknown = extra.trim() ? JSON.parse(extra) : {};
      return typeof v === 'object' && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
    } catch {
      return extraInitial;
    }
  })();
  const trustWarning = linkByEmail && trustsEmail(choice.kind, extraSettings);

  const save = useMutation({
    mutationFn: async () => {
      let more: unknown = {};
      if (extra.trim()) {
        try {
          more = JSON.parse(extra);
        } catch {
          throw new Error('The extra settings are not valid JSON.');
        }
        if (typeof more !== 'object' || more === null || Array.isArray(more)) throw new Error('The extra settings must be a JSON object.');
      }
      const settings: Record<string, unknown> = { ...(more as Record<string, unknown>) };
      for (const f of known) {
        const v = values[f.key]?.trim();
        if (v) settings[f.key] = v;
      }
      if (editing) {
        return ep.updateIdentityProvider(editing.id, {
          display_name: name.trim(),
          settings,
          jit_provisioning: jit,
          ...(secret ? { secret } : {}),
          ...(clearSecret ? { clear_secret: true } : {}),
        });
      }
      const body: CreateIdentityProvider = {
        slug: slug.trim(),
        kind: choice.kind,
        ...(choice.preset ? { preset: choice.preset } : {}),
        display_name: name.trim(),
        settings,
        enabled: true,
        jit_provisioning: jit,
        ...(secret ? { secret } : {}),
      };
      return ep.createIdentityProvider(body);
    },
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.identityProviders });
      void qc.invalidateQueries({ queryKey: qk.signInMethods });
      onDone();
    },
    onError: (e) => setError(text(e)),
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    setError(null);
    save.mutate();
  }

  return (
    <form className="form idp-form" onSubmit={submit}>
      {readOnly ? <Notice kind="warning">This provider comes from the config file. Change it there and restart; here you can only turn it on or off.</Notice> : null}
      <div className="grid-3">
        <Field label="Name on the sign-in page" id="idp-name">
          {(ids) => <Input {...ids} required maxLength={100} disabled={readOnly} value={name} onChange={(e) => setName(e.target.value)} />}
        </Field>
        <Field label="Slug" id="idp-slug" hint="Lowercase letters, digits and dashes; part of the redirect URL">
          {(ids) => <Input {...ids} required pattern="[a-z0-9][a-z0-9\-]*" maxLength={40} disabled={!!editing} value={slug} onChange={(e) => setSlug(e.target.value)} />}
        </Field>
      </div>
      {choice.kind !== 'ldap' ? (
        <div className="field-row">
          <span className="label">Redirect URL to give the provider</span>
          <div className="row-gap">
            <code className="mono">{redirectUrl(slug.trim())}</code>
            <CopyButton value={redirectUrl(slug.trim())} label="Copy" />
          </div>
        </div>
      ) : null}
      <div className="grid-3">
        {known.map((f) => (
          <Field key={f.key} label={f.label} id={`idp-${f.key}`} hint={f.hint}>
            {(ids) => (
              <Input
                {...ids}
                required={f.required}
                disabled={readOnly}
                value={values[f.key] ?? ''}
                onChange={(e) => setValues((v) => ({ ...v, [f.key]: e.target.value }))}
              />
            )}
          </Field>
        ))}
      </div>
      <Field
        label={secretLabel(choice)}
        id="idp-secret"
        hint={editing?.has_secret ? 'A secret is stored. Type a new one to replace it.' : 'Stored sealed with the server’s sealing key; never shown again.'}
      >
        {(ids) =>
          choice.preset === 'apple' ? (
            <Textarea {...ids} className="mono" rows={4} disabled={readOnly} value={secret} onChange={(e) => setSecret(e.target.value)} />
          ) : (
            <Input {...ids} type="password" autoComplete="off" disabled={readOnly} value={secret} onChange={(e) => setSecret(e.target.value)} />
          )
        }
      </Field>
      {editing?.has_secret && !readOnly ? (
        <CheckRow checked={clearSecret} onCheckedChange={setClearSecret}>
          Remove the stored secret
        </CheckRow>
      ) : null}
      <Field
        label="Extra settings (JSON)"
        id="idp-extra"
        hint='For example {"allowed_email_domains": ["example.com"], "group_roles": [{"group": "staff", "org": "<org slug>", "role": "member"}]}'
      >
        {(ids) => <Textarea {...ids} className="mono" rows={4} disabled={readOnly} value={extra} onChange={(e) => setExtra(e.target.value)} />}
      </Field>
      {trustWarning ? <Notice kind="warning">{TRUST_WARNING}</Notice> : null}
      <CheckRow checked={jit} onCheckedChange={setJit} disabled={readOnly}>
        Make an account on first sign-in (also needs “Make accounts on first sign-in” above)
      </CheckRow>
      <Notice kind="error">{error}</Notice>
      <div className="row-gap">
        {!readOnly ? (
          <Button type="submit" variant="primary" disabled={save.isPending}>
            {editing ? 'Save' : 'Add provider'}
          </Button>
        ) : null}
        <Button variant="ghost" onClick={onDone}>
          {readOnly ? 'Close' : 'Cancel'}
        </Button>
      </div>
    </form>
  );
}

const GENERIC = CHOICES.find((c) => c.id === 'oidc') as Choice;

function choiceOf(p: IdentityProvider): Choice {
  return CHOICES.find((c) => (p.preset ? c.preset === p.preset : c.kind === p.kind && !c.preset)) ?? GENERIC;
}

export function IdentityProviders() {
  const qc = useQueryClient();
  const q = useQuery({ queryKey: qk.identityProviders, queryFn: () => ep.identityProviders(), retry: false });
  const [adding, setAdding] = useState<Choice | null>(null);
  const [pick, setPick] = useState('google');
  const [editing, setEditing] = useState<IdentityProvider | null>(null);
  const [removing, setRemoving] = useState<IdentityProvider | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: qk.identityProviders });
    void qc.invalidateQueries({ queryKey: qk.signInMethods });
  };
  const toggle = useMutation({
    mutationFn: (p: IdentityProvider) => ep.updateIdentityProvider(p.id, { enabled: !p.enabled }),
    onSuccess: refresh,
    onError: (e) => setError(text(e)),
  });
  const remove = useMutation({
    mutationFn: (p: IdentityProvider) => ep.deleteIdentityProvider(p.id),
    onSuccess: () => {
      setRemoving(null);
      refresh();
    },
    onError: (e) => setError(text(e)),
  });
  const list = q.data?.data ?? [];
  const linkByEmail = useLinkByEmail();
  const trusting = linkByEmail ? list.filter((p) => trustsEmail(p.kind, p.settings ?? {})) : [];
  const open = adding ?? (editing ? choiceOf(editing) : null);
  const close = () => {
    setAdding(null);
    setEditing(null);
  };

  return (
    <>
      {trusting.length ? (
        <Notice kind="warning">
          {`Account takeover risk: ${trusting.map((p) => p.display_name).join(', ')} ${trusting.length === 1 ? 'has' : 'have'} trust_email on while linking by verified email is on. ${TRUST_RISK}`}
        </Notice>
      ) : null}
      <div className="table-scroll">
        <table className="t">
          <caption className="sr-only">Identity providers</caption>
          <thead>
            <tr>
              <th scope="col">Name</th>
              <th scope="col">Type</th>
              <th scope="col">From</th>
              <th scope="col">On</th>
              <th scope="col" className="actions">
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {list.map((p) => (
              <tr key={p.id}>
                <td>
                  {p.display_name} <span className="mono dim">{p.slug}</span>
                </td>
                <td>{choiceOf(p).label}</td>
                <td>{p.source === 'config' ? 'Config file' : 'This page'}</td>
                <td>
                  <Switch checked={p.enabled} onCheckedChange={() => toggle.mutate(p)} aria-label={`${p.display_name} on`} />
                </td>
                <td className="actions">
                  <Button size="sm" variant="ghost" aria-label={`${p.source === 'config' ? 'View' : 'Edit'} ${p.display_name}`} onClick={() => setEditing(p)}>
                    {p.source === 'config' ? 'View' : 'Edit'}
                  </Button>
                  {p.source !== 'config' ? (
                    <Button size="sm" variant="ghost" aria-label={`Remove ${p.display_name}`} onClick={() => setRemoving(p)}>
                      Remove
                    </Button>
                  ) : null}
                </td>
              </tr>
            ))}
            {q.data && list.length === 0 ? (
              <tr>
                <td colSpan={5} className="dim">
                  No providers yet.
                </td>
              </tr>
            ) : null}
          </tbody>
        </table>
      </div>
      <div className="row-gap">
        <Select aria-label="Provider to add" value={pick} onChange={(e) => setPick(e.target.value)}>
          {CHOICES.map((c) => (
            <option key={c.id} value={c.id}>
              {c.label}
            </option>
          ))}
        </Select>
        <Button onClick={() => setAdding(CHOICES.find((c) => c.id === pick) ?? null)}>Add provider</Button>
      </div>
      <Notice kind="error">{error ?? (q.error ? errorText(q.error) : null)}</Notice>
      <Dialog
        open={open !== null}
        onClose={close}
        title={editing ? editing.display_name : adding ? `Add ${adding.label}` : 'Provider'}
        description={open ? `Needs the flag ${open.flag}.` : undefined}
        wide
      >
        {open ? <ProviderForm key={editing?.id ?? adding?.id} choice={open} editing={editing} onDone={close} /> : null}
      </Dialog>
      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        title={removing ? `Remove ${removing.display_name}?` : 'Remove'}
        description="People who signed in with it keep their accounts, but can no longer sign in this way."
      >
        <div className="row-gap">
          <Button variant="danger" disabled={remove.isPending} onClick={() => removing && remove.mutate(removing)}>
            Remove
          </Button>
          <Button variant="ghost" onClick={() => setRemoving(null)}>
            Cancel
          </Button>
        </div>
      </Dialog>
    </>
  );
}
