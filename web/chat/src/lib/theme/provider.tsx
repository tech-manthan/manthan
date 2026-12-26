// Applies the server's theme (`GET /auth/config` `theme`, the `ui.theme.*` flags), so the chat
// looks like the console. The person's own choice (Settings, Appearance) wins for light, dark or
// system: it is saved with their chat settings and in a cookie (./choice.ts), so it survives a
// reload with no flash of the other theme.
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../api/endpoints';
import { qk } from '../query';
import { applyTheme } from './apply';
import { readChoice, writeChoice } from './choice';
import { parseTheme, type Mode, type Theme } from './theme';

export interface ThemeInfo {
  theme: Theme;
  mode: 'light' | 'dark';
  choice: Mode | null;
  /** Changes the choice; `save` (default true) also stores it with the person's settings. */
  setChoice: (m: Mode, save?: boolean) => void;
}

const Ctx = createContext<ThemeInfo>({ theme: parseTheme(undefined), mode: 'light', choice: null, setChoice: () => {} });

function prefersDark(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const server = useMemo(() => parseTheme(cfg.data?.theme), [cfg.data]);
  const [choice, setChoiceState] = useState<Mode | null>(() => readChoice());
  const setChoice = useCallback((m: Mode, save = true) => {
    setChoiceState(m);
    writeChoice(m);
    if (save) void ep.updateSettings({ theme: m }).catch(() => undefined);
  }, []);
  const theme = useMemo(() => (choice ? { ...server, mode: choice } : server), [server, choice]);
  const [dark, setDark] = useState(prefersDark);
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const on = (): void => setDark(mq.matches);
    mq.addEventListener?.('change', on);
    return () => mq.removeEventListener?.('change', on);
  }, []);
  const [mode, setMode] = useState<'light' | 'dark'>('light');
  useEffect(() => setMode(applyTheme(theme, { prefersDark: dark })), [theme, dark]);
  const value = useMemo(() => ({ theme, mode, choice, setChoice }), [theme, mode, choice, setChoice]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeInfo {
  return useContext(Ctx);
}
