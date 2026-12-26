// Applies the theme for a whole app (the console with its front page and sign-in pages, or the
// web chat): the built-in default at once, then the server's theme (`GET /auth/config` `theme`,
// from the `ui.theme.*` flags) when the app passes it in. The server's theme is the single source
// of the look: palette, accent, font, logo and default mode. The person's own choice
// (./choice.ts) only picks light, dark or system, and wins over the server's mode. In `system`
// mode the page follows the device's light/dark setting live.
//
// Signed in, the choice is the account's (`/v1/me/preferences`): it is loaded once per sign-in
// and saved on every change. An account without a choice takes this browser's one. Signed out,
// the cookie alone is used.
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { applyTheme } from './apply';
import { readChoice, withChoice, writeChoice } from './choice';
import { DEFAULT_THEME, parseTheme, type Mode, type Theme } from './theme';

/** The account's saved choice, for a signed-in person. */
export interface AccountTheme {
  /** The signed-in person's id, or null when signed out. */
  user: string | null;
  /** The saved choice, or null when the person never chose. */
  load: () => Promise<Mode | null>;
  save: (m: Mode) => Promise<unknown>;
}

export interface ThemeInfo {
  theme: Theme;
  /** The mode in effect after resolving `system`. */
  mode: 'light' | 'dark';
  /** True when the server supplied a theme (white-label set up). */
  custom: boolean;
  /** Appearance editor: show a theme in this tab only (until reload), or null to stop. */
  setPreview: (t: Theme | null) => void;
  previewing: boolean;
  /** The person's own choice, or null when they never chose. */
  choice: Mode | null;
  /** The server's mode (`ui.theme.mode`), used while there is no choice. */
  serverMode: Mode;
  /** Changes the choice at once: in this browser, and with the account when signed in. */
  setChoice: (m: Mode) => void;
}

const Ctx = createContext<ThemeInfo>({
  theme: DEFAULT_THEME, mode: 'light', custom: false, setPreview: () => {}, previewing: false,
  choice: null, serverMode: DEFAULT_THEME.mode, setChoice: () => {},
});

function prefersDark(): boolean {
  return typeof window.matchMedia === 'function' && window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function ThemeProvider({ server: raw, account, children }: {
  /** The server's theme JSON (`/auth/config` `theme`), untrusted; undefined while loading. */
  server: unknown;
  account?: AccountTheme;
  children: ReactNode;
}) {
  const server = useMemo(() => parseTheme(raw), [raw]);
  const [preview, setPreview] = useState<Theme | null>(null);
  const [choice, setChoiceState] = useState<Mode | null>(() => readChoice());
  const user = account?.user ?? null;
  // The latest account callbacks and choice, without restarting the load on every render.
  const acct = useRef(account);
  acct.current = account;
  const current = useRef(choice);
  current.current = choice;
  /** Counts changes made here, so a load that finishes after one does not undo it. */
  const changes = useRef(0);

  const setChoice = useCallback((m: Mode) => {
    changes.current += 1;
    setChoiceState(m);
    writeChoice(m);
    const a = acct.current;
    if (a?.user) void a.save(m).catch(() => undefined);
  }, []);

  useEffect(() => {
    const a = acct.current;
    if (!user || !a) return;
    let live = true;
    const before = changes.current;
    a.load().then(
      (saved) => {
        if (!live || changes.current !== before) return;
        if (saved) {
          if (saved !== current.current) {
            setChoiceState(saved);
            writeChoice(saved);
          }
        } else if (current.current) {
          void a.save(current.current).catch(() => undefined);
        }
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [user]);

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
