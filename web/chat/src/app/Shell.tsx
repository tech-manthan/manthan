// The signed-in frame: sidebar and the page. Not signed in: off to the console's sign-in page.
import { createContext, useContext, useEffect, useMemo, useState } from 'react';
import { Outlet, useRouterState } from '@tanstack/react-router';
import { useSession } from '../lib/session';
import { signInUrl } from '../lib/base';
import { Sidebar } from '../chat/Sidebar';

interface ShellCtx {
  openMenu: () => void;
}

const Ctx = createContext<ShellCtx>({ openMenu: () => {} });

export function useShell(): ShellCtx {
  return useContext(Ctx);
}

export function Shell() {
  const session = useSession();
  const [menu, setMenu] = useState(false);
  const path = useRouterState({ select: (s) => s.location.href });
  useEffect(() => setMenu(false), [path]);
  useEffect(() => {
    if (session.ready && !session.user) window.location.assign(signInUrl(window.location.pathname + window.location.search));
  }, [session.ready, session.user]);
  const ctx = useMemo(() => ({ openMenu: () => setMenu(true) }), []);
  if (!session.ready || !session.user) {
    return <Gate ready={session.ready} />;
  }
  return <SignedIn ctx={ctx} menu={menu} setMenu={setMenu} />;
}

function Gate({ ready }: { ready: boolean }) {
  return (
    <div className="app" aria-busy="true">
      <p className="mu col760">{ready ? 'Opening the sign-in page…' : 'Loading…'}</p>
    </div>
  );
}

function SignedIn({ ctx, menu, setMenu }: { ctx: ShellCtx; menu: boolean; setMenu: (v: boolean) => void }) {
  return (
    <Ctx.Provider value={ctx}>
      <div className={menu ? 'app menu' : 'app'}>
        <Sidebar onClose={() => setMenu(false)} />
        <div className="scrim" onClick={() => setMenu(false)} aria-hidden="true" />
        <main className="cmain">
          <Outlet />
        </main>
      </div>
    </Ctx.Provider>
  );
}
