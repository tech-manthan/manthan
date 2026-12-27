// The composer on its own: sending, stopping, attachments through the Files API, tools, slash
// commands, and voice input in each mode with the browser's speech and recording APIs faked.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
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

describe('more of the composer', () => {
  it('types into the box and enables Send only for real text', async () => {
    show();
    const send = screen.getByRole('button', { name: 'Send' }) as HTMLButtonElement;
    await userEvent.type(box(), ' ');
    expect(send.disabled).toBe(true);
    await userEvent.type(box(), 'a');
    expect(send.disabled).toBe(false);
    expect(box().placeholder).toBe('Message the assistant');
  });

  it('sends with the Send button too', async () => {
    const p = show();
    await userEvent.type(box(), 'Hi');
    await userEvent.click(screen.getByRole('button', { name: 'Send' }));
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Hi', file_ids: [], tools: [] });
  });

  it('keeps the text typed while an answer runs, to send afterwards', async () => {
    const p = show({ busy: true });
    await userEvent.type(box(), 'Next one{Enter}');
    expect(box().value).toBe('Next one');
    expect(p.onSend).not.toHaveBeenCalled();
  });

  it('turns web search on and off with its chip', async () => {
    const p = show({ tools: ['web_search'] });
    const chip = screen.getByRole('button', { name: 'Web search' });
    await userEvent.click(chip);
    expect(chip.getAttribute('aria-pressed')).toBe('true');
    await userEvent.click(chip);
    expect(chip.getAttribute('aria-pressed')).toBe('false');
    await userEvent.type(box(), 'Hi{Enter}');
    expect(p.onSend).toHaveBeenCalledWith({ text: 'Hi', file_ids: [], tools: [] });
  });

  it('lists only the tools the admin allows, with a connector named by its id when untitled', async () => {
    show({ tools: ['fetch_page', 'mcp:wiki'] });
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    const menu = screen.getByRole('dialog', { name: 'Tools' });
    expect(within(menu).getByRole('switch', { name: 'Read web pages' })).toBeTruthy();
    expect(within(menu).getByRole('switch', { name: 'wiki' })).toBeTruthy();
    expect(within(menu).queryByRole('switch', { name: 'Run code' })).toBeNull();
    expect(within(menu).queryByRole('switch', { name: 'Web search' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Web search' })).toBeNull();
    await userEvent.click(screen.getByRole('button', { name: 'Tools' }));
    expect(screen.queryByRole('dialog', { name: 'Tools' })).toBeNull();
  });

  it('attaches several files and images at once, each uploaded, and removes one', async () => {
    let n = 0;
    const calls = fakeApi((c) => (c.path === '/v1/files' ? [200, { id: `file_${++n}`, object: 'file', bytes: 1, filename: 'x', purpose: 'user_data', created_at: 1 }] : undefined));
    const p = show({ uploads: true });
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    expect(input.multiple).toBe(true);
    await userEvent.upload(input, [new File(['png'], 'photo.png', { type: 'image/png' }), new File(['txt'], 'notes.txt', { type: 'text/plain' })]);
    await waitFor(() => expect(screen.getAllByText('Ready')).toHaveLength(2));
    expect(calls.filter((c) => c.path === '/v1/files')).toHaveLength(2);
    const ids = calls.map((_, i) => `file_${i + 1}`);
    await userEvent.click(screen.getByRole('button', { name: 'Remove photo.png' }));
    expect(screen.queryByText('photo.png')).toBeNull();
    await userEvent.type(box(), 'Look{Enter}');
    const sent = (p.onSend as ReturnType<typeof vi.fn>).mock.calls[0]?.[0] as { file_ids: string[] };
    expect(sent.file_ids).toHaveLength(1);
    expect(ids).toContain(sent.file_ids[0]);
  });

  it('opens the file picker from the attach button', async () => {
    show({ uploads: true });
    const input = document.querySelector('input[type="file"]') as HTMLInputElement;
    const click = vi.spyOn(input, 'click').mockImplementation(() => {});
    await userEvent.click(screen.getByRole('button', { name: 'Attach files' }));
    expect(click).toHaveBeenCalled();
  });

  it('says why an upload failed, and the failed file can be removed', async () => {
    fakeApi((c) => (c.path === '/v1/files' ? apiError(415, 'unsupported_file', 'This kind of file is not allowed.') : undefined));
    show({ uploads: true });
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['x'], 'tool.exe'));
    expect(await screen.findByText('This kind of file is not allowed.')).toBeTruthy();
    await userEvent.click(screen.getByRole('button', { name: 'Remove tool.exe' }));
    expect(screen.queryByText('tool.exe')).toBeNull();
  });

  it('says Upload failed when the network is down', async () => {
    vi.stubGlobal('fetch', vi.fn(async () => Promise.reject(new TypeError('offline'))));
    show({ uploads: true });
    await userEvent.upload(document.querySelector('input[type="file"]') as HTMLInputElement, new File(['x'], 'a.txt'));
    expect(await screen.findByText('Upload failed')).toBeTruthy();
  });

  describe('voice in the browser', () => {
    class WebkitRecognition {
      static last: WebkitRecognition | null = null;
      lang = '';
      interimResults = true;
      onresult: ((e: { results: { transcript: string }[][] }) => void) | null = null;
      onend: (() => void) | null = null;
      constructor() {
        WebkitRecognition.last = this;
      }
      start(): void {}
      stop(): void {
        this.onend?.();
      }
    }

    it('uses the prefixed speech API of Safari and Chrome', async () => {
      vi.stubGlobal('webkitSpeechRecognition', WebkitRecognition);
      show({ voice: 'browser' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.getByRole('button', { name: 'Stop listening' }).getAttribute('aria-pressed')).toBe('true');
      act(() => WebkitRecognition.last?.onresult?.({ results: [[{ transcript: 'hello' }], [{ transcript: 'there' }]] }));
      expect(box().value).toBe('hello there');
    });

    it('goes back to the microphone when the browser stops listening by itself', async () => {
      vi.stubGlobal('webkitSpeechRecognition', WebkitRecognition);
      show({ voice: 'browser' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.getByRole('status').textContent).toContain('Listening');
      act(() => WebkitRecognition.last?.onend?.());
      expect(screen.getByRole('button', { name: 'Voice input' }).getAttribute('aria-pressed')).toBe('false');
      expect(screen.queryByRole('status')).toBeNull();
    });

    it('clears an old voice error on the next try', async () => {
      show({ voice: 'browser' });
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.getByRole('alert')).toBeTruthy();
      vi.stubGlobal('webkitSpeechRecognition', WebkitRecognition);
      await userEvent.click(screen.getByRole('button', { name: 'Voice input' }));
      expect(screen.queryByRole('alert')).toBeNull();
    });
  });
});
