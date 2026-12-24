// Shown when the last sign-out did not reach the server: this browser may still be signed in.
import { useState } from 'react';
import { Button } from '../../components/ui/button';
import { session, signOut, useSession } from '../../lib/session';

export function SignOutNotice() {
  const { signOutFailed } = useSession();
  const [busy, setBusy] = useState(false);
  if (!signOutFailed) return null;
  return (
    <div className="notice error banner" role="alert" data-testid="signout-failed">
      <div className="notice-body">
        <p>Sign-out did not reach the server, so this browser may still be signed in.</p>
        <div className="row-gap">
          <Button
            size="sm"
            disabled={busy}
            onClick={async () => {
              setBusy(true);
              await signOut();
              setBusy(false);
            }}
          >
            {busy ? 'Trying…' : 'Try again'}
          </Button>
          <Button size="sm" variant="ghost" onClick={() => session.set({ signOutFailed: false })}>
            Dismiss
          </Button>
        </div>
      </div>
    </div>
  );
}
