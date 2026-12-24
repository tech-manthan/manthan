// The last sign-up step: "You're in." Name a first key and create it, or skip to the account.
import { useState, type FormEvent } from 'react';
import { Link } from '@tanstack/react-router';
import { Check } from 'lucide-react';
import type { CreatedApiKey } from '../../lib/api/types';
import { Button } from '../../components/ui/button';
import { Input } from '../../components/ui/field';
import { Notice } from '../../components/ui/notice';
import { RevealKeyDialog, useCreateKey } from '../keys/KeyDialogs';

export function FirstKey({ confirmed }: { confirmed: boolean }) {
  const [name, setName] = useState('My laptop');
  const [password, setPassword] = useState('');
  const [created, setCreated] = useState<CreatedApiKey | null>(null);
  const [made, setMade] = useState(false);
  const c = useCreateKey((k) => {
    setCreated(k);
    setMade(true);
  });

  function submit(e: FormEvent): void {
    e.preventDefault();
    c.create({ name, scopes: ['inference', 'me:read', 'flags:read'], days: null, priority: 'interactive' }, c.needPassword ? password : undefined);
  }

  return (
    <section className="form" aria-labelledby="in-h">
      {confirmed ? (
        <div className="done-mark">
          <Check className="ico" aria-hidden="true" />
          Email confirmed
        </div>
      ) : null}
      <div>
        <h1 id="in-h">You’re in.</h1>
        <p className="sub">Make an API key to use the server from your code or editor.</p>
      </div>
      {made ? (
        <>
          <Notice kind="success">Your first key is ready. You can make more, and revoke them, on the Keys page.</Notice>
          <Link to="/keys" className="btn primary lg">
            Go to your keys
          </Link>
        </>
      ) : (
        <form className="field-row" onSubmit={submit}>
          <label htmlFor="first-key-name">Name your first key</label>
          <div className="row-gap">
            <Input id="first-key-name" className="lg" required maxLength={100} value={name} onChange={(e) => setName(e.target.value)} />
            {c.needPassword ? (
              <Input
                aria-label="Your password"
                className="lg"
                type="password"
                autoComplete="current-password"
                required
                value={password}
                onChange={(e) => setPassword(e.target.value)}
              />
            ) : null}
            <Button type="submit" variant="primary" size="lg" disabled={c.busy}>
              Create key
            </Button>
          </div>
          <Notice kind="error">{c.error}</Notice>
        </form>
      )}
      {made ? null : (
        <Link to="/account" className="link quiet">
          Skip for now and go to your account
        </Link>
      )}
      <RevealKeyDialog created={created} model={null} onDone={() => setCreated(null)} />
    </section>
  );
}
