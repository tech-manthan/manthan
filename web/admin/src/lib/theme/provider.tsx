// Applies the theme for the whole app: the built-in default at once, then the server's theme
// from `GET /auth/config` (`theme`, from the `ui.theme.*` flags) when it has one. The person's own
// light, dark or system choice (./choice.ts) wins over the server's mode in this browser; the
// server's palette, accent, font and logo still apply. In `system` mode it follows the device's
// light/dark setting live.
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { useQuery } from '@tanstack/react-query';
import { ep } from '../api/endpoints';
import { qk } from '../query';
import { chatBase } from '../base';
import { session } from '../session';
import { applyTheme } from './apply';
import { readChoice, withChoice, writeChoice } from './choice';
import { DEFAULT_THEME, parseTheme, type Mode, type Theme } from './theme';

export interface ThemeInfo {
  theme: Theme;
  /** The mode in effect after resolving `system`. */
  mode: 'light' | 'dark';
  /** True when the server supplied a theme (white-label set up). */
  custom: boolean;
  /** Appearance editor: show a theme in this tab only (until reload), or null to stop. */
  setPreview: (t: Theme | null) => void;
  previewing: boolean;
  /** The person's own choice in this browser, or null when they never chose. */
  choice: Mode | null;
  /** The server's mode (`ui.theme.mode`), used while there is no choice. */
  serverMode: Mode;
  /** Changes the choice at once, for this browser (and the person's chat settings when signed in). */
  setChoice: (m: Mode) => void;
}

const Ctx = createContext<ThemeInfo>({
  theme: DEFAULT_THEME, mode: 'light', custom: false, setPreview: () => {}, previewing: false,
  choice: null, serverMode: DEFAULT_THEME.mode, setChoice: () => {},
});

function prefersDark(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const cfg = useQuery({ queryKey: qk.authConfig, queryFn: () => ep.authConfig(), staleTime: 60_000 });
  const raw = cfg.data?.theme;
  const server = useMemo(() => parseTheme(raw), [raw]);
  const [preview, setPreview] = useState<Theme | null>(null);
  const [choice, setChoiceState] = useState<Mode | null>(() => readChoice());
  const setChoice = useCallback((m: Mode) => {
    setChoiceState(m);
    const chat = chatBase();
    writeChoice(m, chat);
    // The web chat keeps the choice with the person's settings too; keep it the same there.
    if (chat && session.get().user) void ep.updateChatTheme(m).catch(() => undefined);
  }, []);
  // An appearance preview shows the theme exactly as the admin set it.
  const theme = useMemo(() => preview ?? withChoice(server, choice), [preview, server, choice]);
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

  const value = useMemo(
    () => ({
      theme, mode, custom: raw !== undefined && raw !== null, setPreview, previewing: preview !== null,
      choice, serverMode: server.mode, setChoice,
    }),
    [theme, mode, raw, preview, choice, server.mode, setChoice],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useTheme(): ThemeInfo {
  return useContext(Ctx);
}
