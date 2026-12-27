// The artifact panel: code with line numbers, the diff from the version before, previews of HTML
// (in a sandboxed frame) and SVG (as an image), versions, copy, download and close.
import { describe, expect, it, vi } from 'vitest';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Canvas } from './Canvas';
import type { Artifact } from '../lib/api/types';

const art = (version: number, content: string, over: Partial<Artifact> = {}): Artifact =>
  ({ id: `art_${version}`, object: 'artifact', conversation_id: 'c_1', message_id: 'm2', key: 'python-1', version, kind: 'code', title: 'sum.py', language: 'python', content, created_at: version, ...over }) as Artifact;

describe('the artifact panel', () => {
  it('shows code with line numbers and the version', () => {
    render(<Canvas versions={[art(1, 'a = 1\nprint(a)')]} initial={1} onClose={() => {}} />);
    const panel = screen.getByRole('complementary', { name: 'Artifact' });
    expect(within(panel).getByText('sum.py')).toBeTruthy();
    expect(within(panel).getByText('print(a)')).toBeTruthy();
    expect(within(panel).getByText('Version 1 of 1')).toBeTruthy();
    expect(within(panel).getByText('2 lines')).toBeTruthy();
    expect(within(panel).queryByRole('combobox', { name: 'Version' })).toBeNull();
    expect(within(panel).queryByRole('button', { name: /Diff/ })).toBeNull();
  });

  it('moves between versions and shows the diff from the one before', async () => {
    render(<Canvas versions={[art(1, 'a = 1'), art(2, 'a = 2')]} initial={2} onClose={() => {}} />);
    await userEvent.click(screen.getByRole('button', { name: 'Diff from v1' }));
    expect(document.querySelector('.r.add')?.textContent).toContain('a = 2');
    expect(document.querySelector('.r.del')?.textContent).toContain('a = 1');
    await userEvent.selectOptions(screen.getByRole('combobox', { name: 'Version' }), '1');
    expect(screen.getAllByText('Version 1 of 2').length).toBeGreaterThan(0);
    expect(screen.queryByRole('button', { name: /Diff/ })).toBeNull();
  });

  it('previews HTML in a sandboxed frame with no scripts', () => {
    render(<Canvas versions={[art(1, '<p>Hi</p>', { kind: 'html', title: 'page', language: 'html' })]} initial={1} onClose={() => {}} />);
    const frame = screen.getByTitle('page') as HTMLIFrameElement;
    expect(frame.getAttribute('sandbox')).toBe('');
    expect(screen.getByRole('button', { name: 'Preview' }).getAttribute('aria-pressed')).toBe('true');
  });

  it('previews SVG as an image, and shows its code on request', async () => {
    render(<Canvas versions={[art(1, '<svg/>', { kind: 'svg', title: 'logo', language: 'svg' })]} initial={1} onClose={() => {}} />);
    expect((screen.getByRole('img', { name: 'logo' }) as HTMLImageElement).src).toMatch(/^data:image\/svg\+xml;base64,/);
    await userEvent.click(screen.getByRole('button', { name: 'Code' }));
    expect(screen.getByText('<svg/>')).toBeTruthy();
  });

  it('copies, downloads and closes', async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    const onClose = vi.fn();
    render(<Canvas versions={[art(3, 'x = 3')]} initial={3} onClose={onClose} />);
    await userEvent.click(screen.getByRole('button', { name: 'Copy' }));
    expect(writeText).toHaveBeenCalledWith('x = 3');
    await userEvent.click(screen.getByRole('button', { name: 'Download' }));
    expect(click).toHaveBeenCalled();
    expect((click.mock.contexts[0] as HTMLAnchorElement).download).toBe('python-1-v3.py');
    await userEvent.click(screen.getByRole('button', { name: 'Close the panel' }));
    expect(onClose).toHaveBeenCalled();
  });
});
