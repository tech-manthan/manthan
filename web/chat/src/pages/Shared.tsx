// A shared chat, read only. The token is in the URL fragment, so it never reaches a server log.
import { useQuery } from '@tanstack/react-query';
import { ep } from '../lib/api/endpoints';
import { ApiError } from '../lib/api/client';
import { base, signInUrl } from '../lib/base';
import { useTheme } from '../lib/theme/provider';
import { useSession } from '../lib/session';
import { Mark } from '../components/Mark';
import { Markdown } from '../components/Markdown';
import { textOf } from '../lib/tree';

export function SharedPage() {
  const { theme } = useTheme();
  const session = useSession();
  const token = typeof window === 'undefined' ? '' : window.location.hash.replace(/^#/, '');
  const shared = useQuery({
    queryKey: ['shared', token, session.ready],
    queryFn: () => ep.shared(token),
    enabled: token.length > 0 && session.ready,
    retry: false,
  });
  const s = shared.data;
  return (
    <div className="col" style={{ height: '100dvh' }}>
      <header className="shared-top">
        <span className="otile" aria-hidden="true">
          {theme.productName.slice(0, 1).toUpperCase()}
        </span>
        <span style={{ fontWeight: 600 }}>{theme.productName}</span>
        <span className="tg">Shared chat · read only</span>
        <span className="grow" />
        {session.user ? (
          <a className="btn pri" href={`${base()}/`}>
            Start your own chat
          </a>
        ) : (
          <a className="btn pri" href={signInUrl(`${base()}/`)}>
            Sign in to start your own
          </a>
        )}
      </header>
      <main className="scroll">
        <div className="col760 thread-inner">
          {!token ? <p className="notice err">This link is not complete.</p> : null}
          {shared.isLoading ? <p className="mu">Loading…</p> : null}
          {shared.isError ? (
            <p className="notice err" role="alert">
              {shared.error instanceof ApiError && shared.error.status === 404
                ? session.user
                  ? 'This link does not work: it was deleted, or it is for an organisation you are not in.'
                  : 'This link does not work. If it was shared inside an organisation, sign in first.'
                : 'The chat could not be loaded.'}
            </p>
          ) : null}
          {s ? (
            <>
              <div>
                <h1 className="h1c" style={{ textAlign: 'left', fontSize: 22 }}>
                  {s.title || 'Shared chat'}
                </h1>
                <p className="mu" style={{ margin: '4px 0 0', fontSize: 13 }}>
                  {[s.shared_by ? `Shared by ${s.shared_by}` : null, new Date(s.shared_at * 1000).toLocaleDateString(), s.model, s.visibility === 'org' ? 'Your organisation' : 'Anyone with the link']
                    .filter(Boolean)
                    .join(' · ')}
                </p>
              </div>
              {s.messages.map((m) =>
                m.role === 'user' ? (
                  <div key={m.id} className="umsg">
                    <div className="ub">{textOf(m)}</div>
                  </div>
                ) : (
                  <div key={m.id} className="ans">
                    <Markdown text={textOf(m)} />
                  </div>
                ),
              )}
              <footer className="foot row" style={{ justifyContent: 'center', gap: 12 }}>
                <span>This is a snapshot. Later messages are not shown.</span>
                <span className="rom">
                  <Mark size={14} />
                  Runs on Manthan
                </span>
              </footer>
            </>
          ) : null}
        </div>
      </main>
    </div>
  );
}
