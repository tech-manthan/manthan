import { describe, expect, it } from 'vitest';
import { expand, matching } from './commands';

describe('slash commands', () => {
  it('lists matches while typing', () => {
    expect(matching('/sum').map((c) => c.name)).toEqual(['summarise', 'summarise-thread']);
    expect(matching('hello')).toEqual([]);
  });
  it('expands into a prompt', () => {
    expect(expand('/translate German good morning')).toEqual({ text: 'Translate the following into German. Answer with the translation only.\n\ngood morning' });
    expect(expand('/clear')).toEqual({ action: 'clear' });
    expect(expand('just text')).toEqual({ text: 'just text' });
    expect(expand('/unknown x')).toEqual({ text: '/unknown x' });
  });
});
