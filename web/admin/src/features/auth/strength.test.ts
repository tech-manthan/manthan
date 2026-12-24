import { describe, expect, it } from 'vitest';
import { passwordStrength } from './strength';

describe('passwordStrength', () => {
  it.each([
    ['', 8, 0, 'Too short'],
    ['abc1234', 8, 0, 'Too short'],
    ['abcdefgh', 8, 1, 'Weak'],
    ['abcdefgh1234', 8, 2, 'Fair'],
    ['tiger lily pancake', 8, 3, 'Good'],
    ['tiger lily pancake orange', 8, 4, 'Strong'],
    ['Abc!1234xyzQ', 12, 2, 'Fair'],
  ])('%j with minimum %i scores %i (%s)', (pw, min, score, label) => {
    expect(passwordStrength(pw, min)).toEqual({ score, label });
  });
});
