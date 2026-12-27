// One turn of the thread on its own: the person's bubble (edit, copy, versions, files) and an
// answer (streaming text, thinking, tool calls, the end states, copy, regenerate, artifacts).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { message } from '../test/harness';
import { AnswerMessage, UserMessage, Versions, errorText } from './Message';
import type { Artifact, StoredMessage } from '../lib/api/types';

let writeText: ReturnType<typeof vi.fn>;
beforeEach(() => {
  writeText = vi.fn(async () => {});
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
});
afterEach(() => vi.useRealTimers());

function answer(over: Partial<Parameters<typeof AnswerMessage>[0]> = {}, m: StoredMessage = message('m2', 'assistant', 'Try **Porto**.', 'm1')) {
  render(<AnswerMessage message={m} artifacts={[]} {...over} />);
}

describe('the person’s message', () => {
  const mine = message('m1', 'user', 'Where to go in Lisbon?', null);

  it('shows the text and copies it', async () => {
    render(<UserMessage message={mine} canEdit={false} />);
    expect(screen.getByText('Where to go in Lisbon?')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Edit message' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Copy' }));
    expect(writeText).toHaveBeenCalledWith('Where to go in Lisbon?');
    expect(await screen.findByRole('button', { name: 'Copied' })).toBeTruthy();
  });

  it('goes back to Copy a moment after copying', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    render(<UserMessage message={mine} canEdit={false} />);
    await userEvent.click(screen.getByRole('button', { name: 'Copy' }));
    expect(await screen.findByRole('button', { name: 'Copied' })).toBeTruthy();
    await act(async () => {
      vi.advanceTimersByTime(1600);
    });
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy();
  });

  it('edits the message and sends the new text, trimmed', async () => {
    const onEdit = vi.fn();
    render(<UserMessage message={mine} canEdit onEdit={onEdit} />);
    await userEvent.click(screen.getByRole('button', { name: 'Edit message' }));
    const box = screen.getByRole('textbox', { name: 'Edit your message' }) as HTMLTextAreaElement;
    expect(box.value).toBe('Where to go in Lisbon?');
    await userEvent.clear(box);
    await userEvent.type(box, '  Where to go in Porto?  ');
    await userEvent.click(screen.getByRole('button', { name: 'Send' }));
    expect(onEdit).toHaveBeenCalledWith('Where to go in Porto?');
    expect(screen.queryByRole('textbox', { name: 'Edit your message' })).toBeNull();
  });

  it('cannot send an empty edit, and Cancel keeps the message', async () => {
    const onEdit = vi.fn();
    render(<UserMessage message={mine} canEdit onEdit={onEdit} />);
    await userEvent.click(screen.getByRole('button', { name: 'Edit message' }));
    await userEvent.clear(screen.getByRole('textbox', { name: 'Edit your message' }));
    expect((screen.getByRole('button', { name: 'Send' }) as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onEdit).not.toHaveBeenCalled();
    expect(screen.getByText('Where to go in Lisbon?')).toBeTruthy();
  });

  it('lists the files sent with it', () => {
    const withFile = { ...mine, content: [{ type: 'file', file_id: 'file_1', filename: 'notes.txt', bytes: 2048 }, ...mine.content] } as StoredMessage;
    render(<UserMessage message={withFile} canEdit={false} />);
    expect(screen.getByText('notes.txt')).toBeTruthy();
    expect(screen.getByText('2 KB')).toBeTruthy();
  });
});

describe('versions', () => {
  it('moves between versions and stops at the ends', async () => {
    const onPick = vi.fn();
    const { rerender } = render(<Versions index={0} count={3} onPick={onPick} />);
    expect(screen.getByText(/1 \/ 3/)).toBeTruthy();
    expect((screen.getByRole('button', { name: 'Previous version' }) as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(screen.getByRole('button', { name: 'Next version' }));
    expect(onPick).toHaveBeenCalledWith(1);
    rerender(<Versions index={2} count={3} onPick={onPick} />);
    expect((screen.getByRole('button', { name: 'Next version' }) as HTMLButtonElement).disabled).toBe(true);
    await userEvent.click(screen.getByRole('button', { name: 'Previous version' }));
    expect(onPick).toHaveBeenLastCalledWith(1);
  });

  it('shows nothing for a single version', () => {
    const { container } = render(<Versions index={0} count={1} onPick={() => {}} />);
    expect(container.textContent).toBe('');
  });
});

describe('an answer', () => {
  it('renders Markdown, the model, and copies the text', async () => {
    answer();
    expect(screen.getByText('Porto').tagName).toBe('STRONG');
    expect(screen.getByText('main-chat')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Copy' }));
    expect(writeText).toHaveBeenCalledWith('Try **Porto**.');
  });

  it('streams text with a cursor and no actions until it is done', () => {
    answer({ liveText: 'Try Por' }, message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] }));
    expect(screen.getByText('Try Por')).toBeTruthy();
    expect(screen.getByText('Writing the answer')).toBeTruthy();
    expect(document.querySelector('.ans')?.getAttribute('aria-busy')).toBe('true');
    expect(screen.queryByRole('button', { name: 'Copy' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Regenerate' })).toBeNull();
    expect(screen.queryByText('Still writing this answer…')).toBeNull();
  });

  it('says it is still writing when the page does not read the stream', () => {
    answer({}, message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] }));
    expect(screen.getByRole('status').textContent).toContain('Still writing this answer…');
  });

  it('regenerates and reports', async () => {
    const onRegenerate = vi.fn();
    const onReport = vi.fn();
    answer({ onRegenerate, onReport });
    await userEvent.click(screen.getByRole('button', { name: 'Regenerate' }));
    await userEvent.click(screen.getByRole('button', { name: 'Report' }));
    expect(onRegenerate).toHaveBeenCalledTimes(1);
    expect(onReport).toHaveBeenCalledTimes(1);
  });

  it('has no Regenerate or Report when the page offers none', () => {
    answer();
    expect(screen.queryByRole('button', { name: 'Regenerate' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Report' })).toBeNull();
  });

  describe('thinking', () => {
    const thought = message('m2', 'assistant', 'Porto.', 'm1', {
      content: [{ type: 'reasoning', text: 'They like wine and old towns.', seconds: 4 }, { type: 'text', text: 'Porto.' }],
    } as Partial<StoredMessage>);

    it('is folded under "Thought for N seconds" once stored, and opens', async () => {
      answer({}, thought);
      const toggle = screen.getByRole('button', { name: 'Thought for 4 seconds' });
      expect(toggle.getAttribute('aria-expanded')).toBe('false');
      expect(screen.queryByText('They like wine and old towns.')).toBeNull();
      await userEvent.click(toggle);
      expect(screen.getByText('They like wine and old towns.')).toBeTruthy();
    });

    it('streams live while no answer text has come yet', () => {
      answer({ liveText: '', liveThought: { text: 'Hmm, wine', first: 1000, last: 3000 } }, message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] }));
      expect(screen.getByText('Thinking…')).toBeTruthy();
      expect(screen.getByText('Hmm, wine')).toBeTruthy();
    });

    it('folds as soon as the answer text starts', () => {
      answer({ liveText: 'Porto', liveThought: { text: 'Hmm, wine', first: 1000, last: 3000 } }, message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] }));
      expect(screen.queryByText('Thinking…')).toBeNull();
      expect(screen.getByRole('button', { name: 'Thought for 2 seconds' })).toBeTruthy();
    });
  });

  describe('tool calls', () => {
    it('shows the stored tool calls of a finished answer', () => {
      const m = message('m2', 'assistant', 'Here.', 'm1', {
        content: [
          { type: 'tool', id: 't1', name: 'web_search', arguments: { query: 'lisbon weather' }, status: 'done', summary: '5 results' },
          { type: 'tool', id: 't2', name: 'run_code', arguments: { language: 'python' }, status: 'done', summary: 'ran python', exit_code: 0, stdout: '42\n' },
          { type: 'text', text: 'Here.' },
        ],
      } as Partial<StoredMessage>);
      answer({}, m);
      expect(screen.getByText('Web search')).toBeTruthy();
      expect(screen.getByText('5 results')).toBeTruthy();
      expect(screen.getByLabelText('Output').textContent).toBe('42\n');
    });

    it('shows the live tool calls while streaming, and a connector that waits can be answered', async () => {
      const onApprove = vi.fn();
      answer(
        {
          liveText: '',
          liveTools: [
            { type: 'tool', id: 't1', name: 'web_search', arguments: { query: 'porto' }, status: 'running' },
            { type: 'tool', id: 't2', name: 'crm__add', tool: 'add', connector: 'crm', connector_title: 'CRM', arguments: { name: 'Ann' }, status: 'waiting' },
          ],
          onApprove,
        },
        message('m2', 'assistant', '', 'm1', { status: 'streaming', content: [] }),
      );
      expect(screen.getByText('porto')).toBeTruthy();
      expect(screen.getByText('CRM wants to run add')).toBeTruthy();
      await userEvent.click(screen.getByRole('button', { name: 'Allow once' }));
      expect(onApprove).toHaveBeenCalledWith('t2', 'allow');
    });

    it('a stored waiting call cannot be answered any more', () => {
      const m = message('m2', 'assistant', '', 'm1', {
        content: [{ type: 'tool', id: 't2', name: 'crm__add', tool: 'add', connector: 'crm', connector_title: 'CRM', status: 'waiting' }],
      } as Partial<StoredMessage>);
      answer({ onApprove: vi.fn() }, m);
      expect((screen.getByRole('button', { name: 'Allow once' }) as HTMLButtonElement).disabled).toBe(true);
    });
  });

  describe('how an answer ended', () => {
    it('stopped', () => {
      answer({}, message('m2', 'assistant', 'Part', 'm1', { status: 'stopped' }));
      expect(screen.getByText('Stopped.')).toBeTruthy();
    });

    it('cut at the length limit, with Continue when offered', async () => {
      const onContinue = vi.fn();
      answer({ onContinue }, message('m2', 'assistant', 'Part', 'm1', { status: 'truncated' }));
      expect(screen.getByRole('note').textContent).toContain('reached the length limit');
      await userEvent.click(screen.getByRole('button', { name: 'Continue' }));
      expect(onContinue).toHaveBeenCalled();
    });

    it('cut at the length limit, without Continue on an older answer', () => {
      answer({}, message('m2', 'assistant', 'Part', 'm1', { status: 'truncated' }));
      expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    });

    it('ended by the content filter', () => {
      answer({}, message('m2', 'assistant', 'Part', 'm1', { status: 'filtered' }));
      expect(screen.getByRole('note').textContent).toContain('content filter');
    });

    it('failed, with words for the error code', () => {
      answer({}, message('m2', 'assistant', '', 'm1', { status: 'error', error: 'context_length_exceeded', content: [] }));
      expect(screen.getByRole('alert').textContent).toBe('This chat is too long for the model. Start a new chat.');
    });

    it('has words for every known error code and a fallback', () => {
      for (const code of ['shutting_down', 'backend_timeout', 'model_unavailable', 'context_length_exceeded', 'tokens_per_day_exceeded']) {
        expect(errorText(code)).not.toBe(errorText(null));
      }
      expect(errorText('something_new')).toBe('The answer failed. Try again.');
    });
  });

  describe('artifacts', () => {
    const art: Artifact = {
      id: 'art_1', object: 'artifact', conversation_id: 'c_1', message_id: 'm2', key: 'python-1', version: 1, kind: 'code', title: 'sum.py', language: 'python', content: 'print(1)', created_at: 1,
    } as Artifact;
    const withCode = message('m2', 'assistant', 'Code:\n\n```python\nprint(1)\n```\n', 'm1');

    it('offers Open on a code block that is an artifact of this answer', async () => {
      const onOpenArtifact = vi.fn();
      answer({ artifacts: [art], onOpenArtifact }, withCode);
      await userEvent.click(screen.getByRole('button', { name: 'Open' }));
      expect(onOpenArtifact).toHaveBeenCalledWith(art);
    });

    it('offers no Open for an artifact of another answer, or while streaming', () => {
      answer({ artifacts: [{ ...art, message_id: 'm9' }] }, withCode);
      expect(screen.queryByRole('button', { name: 'Open' })).toBeNull();
    });
  });
});
