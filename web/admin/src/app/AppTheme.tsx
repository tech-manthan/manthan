// The shared theme (`@manthan/theme`) wired to this app: the server's theme from
// `GET /auth/config`, and the signed-in person's saved choice (`/v1/me/preferences`).
import { useMemo, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { parseChoice, ThemeProvider, type AccountTheme } from '@manthan/theme';
import { ep } from '../lib/api/endpoints';
import { qk } from '../lib/query';
import { useSession } from '../lib/session';

export function AppTheme({ children }: { children: ReactNode }) {
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const user = useSession().user?.id ?? null;
  const account = useMemo<AccountTheme>(
    () => ({
      user,
      load: async () => parseChoice((await ep.preferences()).theme),
      save: (theme) => ep.updatePreferences({ theme }),
    }),
    [user],
  );
  return (
    <ThemeProvider server={cfg.data?.theme} account={account}>
      {children}
    </ThemeProvider>
  );
}
