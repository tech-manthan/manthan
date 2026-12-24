// Applies the theme for the whole app: the built-in default at once, then the server's theme
// from `GET /auth/config` (`theme`, request 120) when it has one. In `system` mode it follows
// the device's light/dark setting live.
import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../api/endpoints';
import { qk } from '../query';
import { applyTheme } from './apply';
import { DEFAULT_THEME, parseTheme, type Theme } from './theme';

export interface ThemeInfo {
  theme: Theme;
  /** The mode in effect after resolving `system`. */
  mode: 'light' | 'dark';
  /** True when the server supplied a theme (white-label set up). */
  custom: boolean;
}

const Ctx = createContext<ThemeInfo>({ theme: DEFAULT_THEME, mode: 'light', custom: false });

function prefersDark(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const raw = cfg.data?.theme;
  const theme = useMemo(() => parseTheme(raw), [raw]);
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

  const value = useMemo(() => ({ theme, mode, custom: raw !== undefined && raw !== null }), [theme, mode, raw]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeInfo {
  return useContext(Ctx);
}
