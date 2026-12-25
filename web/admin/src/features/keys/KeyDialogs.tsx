// Creating a key (dialog), the re-authentication step the server may ask for, and the
// one-time reveal with a copy button and quickstart snippets.
import { useState, type FormEvent } from 'react';
import { LearnMore } from '../../components/DocsLink';
import { DOCS } from '../../lib/docsLinks';
import { useMutation, useQueryClient } from '@tanstack/react-query';
import { ApiError } from '../../lib/api/client';
import { ep } from '../../lib/api/endpoints';
import type { ApiKeyScope, CreatedApiKey, Priority } from '../../lib/api/types';
import { errorText } from '../../lib/format';
import { qk } from '../../lib/query';
import { Button } from '../../components/ui/button';
import { CheckRow } from '../../components/ui/checkbox';
import { CopyButton } from '../../components/ui/copy-button';
import { Dialog } from '../../components/ui/dialog';
import { Field, Input, Select } from '../../components/ui/field';
import { Lamp } from '../../components/ui/lamp';
import { Notice } from '../../components/ui/notice';
import { Tabs, TabsContent, TabsList, TabsTrigger } from '../../components/ui/tabs';
import { EXPIRY_CHOICES, SCOPES, SNIPPETS, defaultSnippet, quickstart, type Snippet } from './keyText';

export interface NewKey {
  name: string;
  scopes: ApiKeyScope[];
  days: number | null;
  priority: Priority;
}

/**
 * Creates a key. When the server answers `reauthentication_required` (the sign-in is older
 * than `auth.session.reauth_window`), `needPassword` turns on and the next call sends
 * `current_password`.
 */
export function useCreateKey(onCreated: (k: CreatedApiKey) => void) {
  const qc = useQueryClient();
  const [needPassword, setNeedPassword] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const m = useMutation({
    mutationFn: ({ key, password }: { key: NewKey; password?: string }) =>
      ep.createKey({
        name: key.name.trim(),
        scopes: key.scopes,
        priority: key.priority,
        expires_in_days: key.days ?? undefined,
        current_password: password || undefined,
      }),
    onSuccess: (k) => {
      setNeedPassword(false);
      setError(null);
      void qc.invalidateQueries({ queryKey: qk.keys });
      onCreated(k);
    },
    onError: (e) => {
      if (e instanceof ApiError && e.code === 'reauthentication_required') {
        setNeedPassword(true);
        setError('For safety, enter your password again to create a key.');
      } else setError(errorText(e));
    },
  });
  return {
    create: (key: NewKey, password?: string) => {
      setError(null);
      m.mutate({ key, password });
    },
    busy: m.isPending,
    needPassword,
    error,
  };
}

const PRIORITIES: { value: Priority; label: string }[] = [
  { value: 'interactive', label: 'Chat apps and editors (answers first)' },
  { value: 'agent', label: 'Coding agents' },
  { value: 'batch', label: 'Batch jobs (when the server is free)' },
];

export function CreateKeyDialog({ open, onClose, onCreated }: { open: boolean; onClose: () => void; onCreated: (k: CreatedApiKey) => void }) {
  const [name, setName] = useState('');
  const [scopes, setScopes] = useState<ApiKeyScope[]>(['inference', 'me:read', 'flags:read']);
  const [days, setDays] = useState<number | null>(90);
  const [priority, setPriority] = useState<Priority>('interactive');
  const [password, setPassword] = useState('');
  const c = useCreateKey((k) => {
    setName('');
    setPassword('');
    onCreated(k);
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    c.create({ name, scopes, days, priority }, c.needPassword ? password : undefined);
  }

  const toggle = (s: ApiKeyScope, on: boolean): void => setScopes((cur) => (on ? [...new Set([...cur, s])] : cur.filter((x) => x !== s)));

  return (
    <Dialog open={open} onClose={onClose} title="Create a key">
      <form className="dlg-body" onSubmit={submit} aria-label="Create a key">
        <Field label="Name" id="key-name" hint="So you can tell your keys apart later">
          {(ids) => <Input {...ids} required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />}
        </Field>
        <fieldset className="choices">
          <legend>What it can do</legend>
          {SCOPES.map((s) => (
            <CheckRow key={s.scope} checked={scopes.includes(s.scope)} onCheckedChange={(on) => toggle(s.scope, on)}>
              <span className="choice-title">{s.title}</span>
              <br />
              <span className="lbl">{s.detail}</span>
            </CheckRow>
          ))}
        </fieldset>
        <div className="grid-3">
          <Field label="Expires" id="key-expires">
            {(ids) => (
              <Select {...ids} value={days === null ? 'default' : String(days)} onChange={(e) => setDays(e.target.value === 'default' ? null : Number(e.target.value))}>
                {EXPIRY_CHOICES.map((o) => (
                  <option key={o.label} value={o.days === null ? 'default' : String(o.days)}>
                    {o.label}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <Field label="Used for" id="key-priority">
            {(ids) => (
              <Select {...ids} value={priority} onChange={(e) => setPriority(e.target.value as Priority)}>
                {PRIORITIES.map((p) => (
                  <option key={p.value} value={p.value}>
                    {p.label}
                  </option>
                ))}
              </Select>
            )}
          </Field>
        </div>
        {c.needPassword ? (
          <Field label="Your password" id="key-password">
            {(ids) => <Input {...ids} type="password" autoComplete="current-password" required value={password} onChange={(e) => setPassword(e.target.value)} />}
          </Field>
        ) : null}
        <Notice kind="error">{scopes.length === 0 ? 'Choose at least one thing the key can do.' : c.error}</Notice>
        <div className="dlg-foot">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={c.busy || scopes.length === 0}>
            {c.busy ? 'Creating…' : 'Create key'}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

/** The new key, shown once. Done stays off until the person says they saved it. */
export function RevealKeyDialog({ created, model, onDone }: { created: CreatedApiKey | null; model: string | null; onDone: () => void }) {
  const [saved, setSaved] = useState(false);
  const [tab, setTab] = useState<Snippet>(() => defaultSnippet(navigator.userAgent));
  const origin = window.location.origin;
  const done = (): void => {
    setSaved(false);
    onDone();
  };
  return (
    <Dialog
      open={created !== null}
      onClose={done}
      locked={!saved}
      title="Copy your new key now"
      description="This is the only time it is shown. If you lose it, revoke it and make another."
    >
      {created ? (
        <>
          <div className="plate secret">
            <Lamp state="live" />
            <code className="mono" data-testid="new-key">
              {created.key}
            </code>
            <CopyButton value={created.key} label="Copy key" variant="onPlate" />
          </div>
          <Tabs value={tab} onValueChange={(v) => setTab(v as Snippet)}>
            <TabsList label="Quickstart">
              {SNIPPETS.map(({ kind, label }) => (
                <TabsTrigger key={kind} value={kind}>
                  {kind === 'cli' ? (
                    <>
                      <span className="mono">manthan</span> CLI
                    </>
                  ) : (
                    label
                  )}
                </TabsTrigger>
              ))}
            </TabsList>
            {SNIPPETS.map(({ kind, label }) => {
              const text = quickstart(kind, origin, created.key, model);
              return (
                <TabsContent key={kind} value={kind}>
                  <pre className="mono snippet">{text}</pre>
                  <div className="snippet-copy">
                    <CopyButton value={text} label={`Copy ${label}`} />
                  </div>
                </TabsContent>
              );
            })}
          </Tabs>
          <p className="hint">
            <LearnMore to={DOCS.newKey}>More ways to send a first request</LearnMore>
          </p>
          <CheckRow checked={saved} onCheckedChange={setSaved}>
            I’ve saved this key somewhere safe
          </CheckRow>
          <div className="dlg-foot">
            <Button variant="primary" disabled={!saved} onClick={done}>
              Done
            </Button>
          </div>
        </>
      ) : null}
    </Dialog>
  );
}
