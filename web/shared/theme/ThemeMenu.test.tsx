import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { readChoice, THEME_COOKIE } from './choice';
import { ThemeProvider } from './provider';
import { ThemeMenu } from './ThemeMenu';

function show(server: unknown = undefined) {
  render(
    <ThemeProvider server={server}>
      <p>outside</p>
      <ThemeMenu />
    </ThemeProvider>,
  );
  return screen.getByRole('button', { name: /^Theme:/ });
}

beforeEach(() => {
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener: () => {}, removeEventListener: () => {} }));
});

afterEach(() => {
  vi.unstubAllGlobals();
  document.cookie = `${THEME_COOKIE}=; Path=/; Max-Age=0`;
  delete document.documentElement.dataset.theme;
});

describe('ThemeMenu', () => {
  it('opens on a click, marks the current choice and applies a new one', async () => {
    const button = show();
    expect(button.getAttribute('aria-label')).toBe('Theme: System');
    expect(button.getAttribute('aria-expanded')).toBe('false');
    await userEvent.click(button);
    expect(button.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByRole('menu', { name: 'Theme' })).toBeTruthy();
    expect(screen.getByRole('menuitemradio', { name: 'System' }).getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('menuitemradio', { name: 'Dark' }).getAttribute('aria-checked')).toBe('false');
    await userEvent.click(screen.getByRole('menuitemradio', { name: 'Dark' }));
    expect(screen.queryByRole('menu')).toBeNull();
    expect(button.getAttribute('aria-label')).toBe('Theme: Dark');
    await waitFor(() => expect(document.documentElement.dataset.theme).toBe('dark'));
    expect(readChoice()).toBe('dark');
  });

  it('works from the keyboard: arrows, Home, End, Enter and Escape', async () => {
    const button = show();
    button.focus();
    await userEvent.keyboard('{Enter}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'System' }));
    await userEvent.keyboard('{ArrowDown}{ArrowDown}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'Dark' }));
    await userEvent.keyboard('{ArrowDown}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'System' }));
    await userEvent.keyboard('{End}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'Dark' }));
    await userEvent.keyboard('{Home}{ArrowUp}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'Dark' }));
    await userEvent.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    expect(document.activeElement).toBe(button);
    expect(readChoice()).toBeNull();
    // ArrowUp opens at the last item; Enter picks it and focus goes back to the button.
    await userEvent.keyboard('{ArrowUp}');
    expect(document.activeElement).toBe(screen.getByRole('menuitemradio', { name: 'Dark' }));
    await userEvent.keyboard('{ArrowUp}{Enter}');
    expect(readChoice()).toBe('light');
    expect(document.activeElement).toBe(button);
    expect(button.getAttribute('aria-label')).toBe('Theme: Light');
  });

  it('closes on a click outside or Tab, and shows the server mode until a choice', async () => {
    const button = show({ mode: 'dark' });
    await waitFor(() => expect(button.getAttribute('aria-label')).toBe('Theme: Dark'));
    await userEvent.click(button);
    await userEvent.click(screen.getByText('outside'));
    expect(screen.queryByRole('menu')).toBeNull();
    await userEvent.click(button);
    await userEvent.tab();
    expect(screen.queryByRole('menu')).toBeNull();
    expect(readChoice()).toBeNull();
  });
});
