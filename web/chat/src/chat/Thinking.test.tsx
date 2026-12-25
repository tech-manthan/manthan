import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { Thinking } from './Thinking';

describe('Thinking', () => {
  it('streams live, then folds into a disclosure', () => {
    const { rerender } = render(<Thinking text="Let me see" live seconds={0} />);
    expect(screen.getByText('Thinking…')).toBeTruthy();
    expect(screen.getByText('Let me see')).toBeTruthy();
    rerender(<Thinking text="Let me see. Done." live={false} seconds={3} />);
    const button = screen.getByRole('button', { name: 'Thought for 3 seconds' });
    expect(button.getAttribute('aria-expanded')).toBe('false');
    expect(screen.queryByText('Let me see. Done.')).toBeNull();
    fireEvent.click(button);
    expect(button.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByText('Let me see. Done.')).toBeTruthy();
  });
});
