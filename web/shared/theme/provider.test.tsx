import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { readChoice, THEME_COOKIE, writeChoice } from './choice';
import { ThemeProvider, useTheme, type AccountTheme } from './provider';
import type { Mode } from './theme';

function Probe() {
  const t = useTheme();
  return (
    <div>
      <span data-testid="choice">{t.choice ?? 'none'}</span>
      <span data-testid="mode">{t.mode}</span>
      <button type="button" onClick={() => t.setChoice('dark')}>
        dark
      </button>
    </div>
  );
}

/** An account whose saved choice and saves the test controls. */
function account(saved: Mode | null) {
  const saves: Mode[] = [];
  let resolve: (m: Mode | null) => void = () => {};
  const pending = new Promise<Mode | null>((r) => (resolve = r));
  const make = (user: string | null, wait = false): AccountTheme => ({
    user,
    load: () => (wait ? pending : Promise.resolve(saved)),
    save: async (m) => saves.push(m),
  });
  return { saves, make, finish: (m: Mode | null) => resolve(m) };
}

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  delete document.documentElement.dataset.theme;
});

describe('ThemeProvider', () => {
  it("applies the server's mode until the person chooses", async () => {
    render(
      <ThemeProvider server={{ mode: 'dark', accent: '#2E7DFF' }}>
        <Probe />
      </ThemeProvider>,
    );
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(screen.getByTestId('choice').textContent).toBe('none');
    expect(document.documentElement.style.getPropertyValue('--accent')).toBe('#2E7DFF');
  });

  it('signed out, keeps the choice in the cookie only', async () => {
    const a = account('light');
    render(
      <ThemeProvider server={undefined} account={a.make(null)}>
        <Probe />
      </ThemeProvider>,
    );
    act(() => screen.getByText('dark').click());
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(readChoice()).toBe('dark');
    expect(a.saves).toEqual([]);
  });

  it("after sign-in, the account's choice wins and is written to the cookie", async () => {
    writeChoice('light');
    const a = account('dark');
    render(
      <ThemeProvider server={undefined} account={a.make('usr_1')}>
        <Probe />
      </ThemeProvider>,
    );
    await waitFor(() => expect(screen.getByTestId('choice').textContent).toBe('dark'));
    expect(readChoice()).toBe('dark');
    expect(a.saves).toEqual([]);
  });

  it("an account without a choice takes this browser's, and every change is saved", async () => {
    writeChoice('light');
    const a = account(null);
    render(
      <ThemeProvider server={undefined} account={a.make('usr_1')}>
        <Probe />
      </ThemeProvider>,
    );
    await waitFor(() => expect(a.saves).toEqual(['light']));
    act(() => screen.getByText('dark').click());
    expect(a.saves).toEqual(['light', 'dark']);
  });

  it('a change made while the saved choice loads is not undone by it', async () => {
    const a = account(null);
    render(
      <ThemeProvider server={undefined} account={a.make('usr_1', true)}>
        <Probe />
      </ThemeProvider>,
    );
    act(() => screen.getByText('dark').click());
    await act(async () => a.finish('light'));
    expect(screen.getByTestId('choice').textContent).toBe('dark');
    expect(readChoice()).toBe('dark');
  });

  it('loads again when another person signs in', async () => {
    const loads: string[] = [];
    function Switch() {
      const [user, setUser] = useState<string | null>(null);
      const acct: AccountTheme = {
        user,
        load: async () => {
          loads.push(user ?? '');
          return user === 'usr_2' ? 'dark' : null;
        },
        save: async () => undefined,
      };
      return (
        <ThemeProvider server={undefined} account={acct}>
          <Probe />
          <button type="button" onClick={() => setUser((u) => (u ? 'usr_2' : 'usr_1'))}>
            next
          </button>
        </ThemeProvider>
      );
    }
    render(<Switch />);
    expect(loads).toEqual([]);
    act(() => screen.getByText('next').click());
    await waitFor(() => expect(loads).toEqual(['usr_1']));
    act(() => screen.getByText('next').click());
    await waitFor(() => expect(screen.getByTestId('choice').textContent).toBe('dark'));
    expect(loads).toEqual(['usr_1', 'usr_2']);
  });
});
