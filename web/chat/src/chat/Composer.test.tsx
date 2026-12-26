// The composer on its own: sending, stopping, attachments through the Files API, tools, slash
// commands, and voice input in each mode with the browser's speech and recording APIs faked.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { api } from '../lib/api/client';
import { apiError, fakeApi, makeUser, type Call } from '../test/harness';
import { Composer, type ComposerProps } from './Composer';

function show(over: Partial<ComposerProps> = {}) {
  const props: ComposerProps = {
    onSend: vi.fn(),
    onStop: vi.fn(),
    onAction: vi.fn(),
    busy: false,
    placeholder: 'Message the assistant',
    tools: [],
    uploads: false,
    slash: false,
    voice: 'off',
    ...over,
  };
  render(<Composer {...props} />);
  return props;
}

const box = () => screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;

beforeEach(() => {
  act(() => api.acceptTokens({ token_type: 'Bearer', access_token: 'acc', expires_in: 900, user: makeUser() }));
});
afterEach(() => {
  act(() => api.clear());
  vi.unstubAllGlobals();
});

describe('sending and stopping', () => {
  it('sends with Enter, keeps Shift+Enter as a new line, and clears the box', async () => {
    const p = show();
    const send = screen.getByRole('button', { name: 'Send' }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    await userEvent.type(box(), 'Hello{Shift>}{Enter}{/Shift}there');
    expect(box().value).toBe('Hello\nthere');
    expect(send.disabled).toBe(false);
    await userEvent.type(box(), '{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Hello\nthere', file_ids: [], tools: [] });
    expect(box().value).toBe('');
  });

  it('does not send blank text', async () => {
    const p = show();
    await userEvent.type(box(), '   {Enter}');
    expect(p.onSend).not.toHaveBeenCalled();
  });

  it('shows Stop instead of Send while an answer runs, and Stop calls back', async () => {
    const p = show({ busy: true });
    expect(screen.queryByRole('button', { name: 'Send' })).toBeNull();
    await userEvent.type(box(), 'Next{Enter}');
    expect(p.onSend).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Stop the answer' }));
    expect(p.onStop).toHaveBeenCalledTimes(1);
  });

  it('starts with a suggested text', () => {
    show({ initial: '/summarise ' });
    expect(box().value).toBe('/summarise ');
  });

  it('shows how much of the context this chat uses', () => {
    show({ context: { used: 2048, max: 8192 } });
    expect(screen.getByTitle('Context used by this chat').textContent).toContain('2.0k / 8.2k');
  });
});

describe('attachments', () => {
  let calls: Call[];
  let answer: (c: Call) => [number, unknown] | undefined;
  beforeEach(() => {
    answer = () => [200, { id: 'file_1', object: 'file', bytes: 4, filename: 'notes.txt', purpose: 'user_data', created_at: 1 }];
    calls = fakeApi((c) => (c.path === '/v1/files' ? answer(c) : undefined));
  });

  it('has no attach button while uploads are off', () => {
    show();
    expect(screen.queryByRole('button', { name: 'Attach files' })).toBeNull();
  });

  it('uploads a file through the Files API and sends its id with the message', async () => {
    const p = show({ uploads: true });
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    await userEvent.upload(input, new File(['abcd'], 'notes.txt', { type: 'text/plain' }));
    expect(await screen.findByText('Ready')).toBeTruthy();
    const up = calls.find((c) => c.path === '/v1/files');
    expect(up?.method).toBe('POST');
    expect((up?.body as FormData).get('purpose')).toBe('user_data');
    expect(((up?.body as FormData).get('file') as File).name).toBe('notes.txt');
    await userEvent.type(box(), 'Read this{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Read this', file_ids: ['file_1'], tools: [] });
    expect(screen.queryByText('notes.txt')).toBeNull();
  });

  it('says when a file is too large for the plan, and sends without it', async () => {
    answer = () => apiError(413, 'file_too_large', 'Too big.');
    const p = show({ uploads: true });
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['x'], 'huge.bin'));
    expect(await screen.findByText('Too large for your plan')).toBeTruthy();
    await userEvent.type(box(), 'Anyway{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Anyway', file_ids: [], tools: [] });
  });

  it('waits for uploads before sending, and a removed file is not sent', async () => {
    let release!: () => void;
    const gate = new Promise<void>((r) => (release = r));
    vi.stubGlobal(
      'fetch',
      vi.fn(async () => {
        await gate;
        return new Response(JSON.stringify({ id: 'file_9', object: 'file', bytes: 1, filename: 'a.txt', purpose: 'user_data', created_at: 1 }), { status: 200 });
      }),
    );
    const p = show({ uploads: true });
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['a'], 'a.txt'));
    expect(screen.getByText('Uploading…')).toBeTruthy();
    await userEvent.type(box(), 'Hi');
    expect((screen.getByRole('button', { name: 'Send' }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => release());
    expect(await screen.findByText('Ready')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Remove a.txt' }));
    await userEvent.click(screen.getByRole('button', { name: 'Send' }));
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Hi', file_ids: [], tools: [] });
  });
});

describe('tools', () => {
  it('sends only the tools that are on and allowed', async () => {
    const p = show({ tools: ['web_search', 'fetch_page'] });
    await userEvent.click(screen.getByRole('button', { name: 'Web search' }));
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    await userEvent.click(screen.getByRole('switch', { name: 'Read web pages' }));
    await userEvent.type(box(), 'News?{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'News?', file_ids: [], tools: ['web_search', 'fetch_page'] });
  });

  it('shows no tool buttons when none are allowed', () => {
    show();
    expect(screen.queryByRole('button', { name: 'Tools' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Web search' })).toBeNull();
  });
});

describe('slash commands', () => {
  it('lists matching commands, completes with Tab, and expands the prompt', async () => {
    const p = show({ slash: true });
    await userEvent.type(box(), '/tr');
    const options = screen.getAllByRole('option');
    expect(options.map((o) => o.textContent)).toEqual(['/translateTranslate: /translate <language> <text>']);
    await userEvent.keyboard('{Tab}');
    expect(box().value).toBe('/translate ');
    await userEvent.type(box(), 'French good morning{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Translate the following into French. Answer with the translation only.\n\ngood morning', file_ids: [], tools: [] });
  });

  it('moves through the list with the arrow keys and picks with Enter', async () => {
    show({ slash: true });
    await userEvent.type(box(), '/sum');
    expect(screen.getAllByRole('option')).toHaveLength(2);
    await userEvent.keyboard('{ArrowDown}');
    expect(screen.getAllByRole('option')[1]?.getAttribute('aria-selected')).toBe('true');
    await userEvent.keyboard('{Enter}');
    expect(box().value).toBe('/summarise-thread ');
  });

  it('runs an action command instead of sending it', async () => {
    const p = show({ slash: true });
    await userEvent.type(box(), '/clear');
    expect(screen.getAllByRole('option')).toHaveLength(1);
    // A complete command name is sent, not completed.
    await userEvent.type(box(), '{Enter}');
    expect(p.onAction).toHaveBeenCalledWith('clear');
    expect(p.onSend).not.toHaveBeenCalled();
    expect(box().value).toBe('');
  });

  it('sends a slash as plain text while commands are off', async () => {
    const p = show({ slash: false });
    await userEvent.type(box(), '/clear{Enter}');
    expect(screen.queryByRole('listbox')).toBeNull();
    expect(p.onSend).toHaveBeenCalledWith({ text: '/clear', file_ids: [], tools: [] });
  });
});

describe('voice input', () => {
  it('has no microphone while voice is off', () => {
    show({ voice: 'off' });
    expect(screen.queryByRole('button', { name: 'Voice input' })).toBeNull();
  });

  describe('in the browser', () => {
    class FakeRecognition {
      static last: FakeRecognition | null = null;
      lang = '';
      interimResults = true;
      onresult: ((e: { results: { transcript: string }[][] }) => void) | null = null;
      onend: (() => void) | null = null;
      started = false;
      constructor() {
        FakeRecognition.last = this;
      }
      start(): void {
        this.started = true;
      }
      stop(): void {
        this.onend?.();
      }
    }

    it('uses the browser’s speech service and adds what was said to the text', async () => {
      vi.stubGlobal('SpeechRecognition', FakeRecognition);
      show({ voice: 'browser' });
      await userEvent.type(box(), 'Note:');
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      const rec = FakeRecognition.last!;
      expect(rec.started).toBe(true);
      expect(rec.interimResults).toBe(false);
      expect(screen.getByRole('status').textContent).toContain('Listening');
      act(() => rec.onresult?.({ results: [[{ transcript: 'buy milk' }]] }));
      expect(box().value).toBe('Note: buy milk');
      await userEvent.click(screen.getByRole('button', { name: 'Stop listening' }));
      expect(screen.getByRole('button', { name: 'Voice input' }).getAttribute('aria-pressed')).toBe('false');
    });

    it('says when the browser cannot do speech to text', async () => {
      show({ voice: 'browser' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.getByRole('alert').textContent).toBe('This browser cannot turn speech into text.');
    });
  });

  describe('on the server', () => {
    class FakeRecorder {
      static last: FakeRecorder | null = null;
      mimeType = 'audio/webm';
      ondataavailable: ((e: { data: Blob }) => void) | null = null;
      onstop: (() => void) | null = null;
      constructor(public stream: unknown) {
        FakeRecorder.last = this;
      }
      start(): void {}
      stop(): void {
        this.ondataavailable?.({ data: new Blob(['sound'], { type: 'audio/webm' }) });
        this.onstop?.();
      }
    }
    const track = { stop: vi.fn() };

    beforeEach(() => {
      track.stop.mockClear();
      vi.stubGlobal('MediaRecorder', FakeRecorder);
      Object.defineProperty(navigator, 'mediaDevices', { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getTracks: () => [track] })) } });
    });

    it('records, sends the audio to the transcription model and adds the text', async () => {
      const calls = fakeApi((c) => (c.path === '/v1/audio/transcriptions' ? [200, { text: 'hello from the server' }] : undefined));
      show({ voice: 'server', transcriptionModel: 'whisper-small' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(await screen.findByRole('button', { name: 'Stop listening' })).toBeTruthy();
      await userEvent.click(screen.getByRole('button', { name: 'Stop listening' }));
      await waitFor(() => expect(box().value).toBe('hello from the server'));
      expect(track.stop).toHaveBeenCalled();
      const form = calls.find((c) => c.path === '/v1/audio/transcriptions')?.body as FormData;
      expect(form.get('model')).toBe('whisper-small');
      expect((form.get('file') as Blob).size).toBeGreaterThan(0);
    });

    it('says when there is no speech model', async () => {
      show({ voice: 'server' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.getByRole('alert').textContent).toBe('No speech model is available on this server.');
    });

    it('says when the microphone is refused', async () => {
      (navigator.mediaDevices.getUserMedia as ReturnType<typeof vi.fn>).mockRejectedValueOnce(new Error('denied'));
      show({ voice: 'server', transcriptionModel: 'whisper-small' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect((await screen.findByRole('alert')).textContent).toBe('The microphone is not available.');
    });

    it('says when the recording could not be turned into text', async () => {
      fakeApi((c) => (c.path === '/v1/audio/transcriptions' ? apiError(500, 'internal_error', 'Boom.') : undefined));
      show({ voice: 'server', transcriptionModel: 'whisper-small' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      fireEvent.click(await screen.findByRole('button', { name: 'Stop listening' }));
      expect((await screen.findByRole('alert')).textContent).toBe('The recording could not be turned into text.');
    });
  });
});
