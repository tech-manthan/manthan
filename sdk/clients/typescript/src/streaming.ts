// Server-sent events: an incremental decoder and the async-iterable `Stream` that chat and
// completion calls return with `stream: true`.

import { APIConnectionError, APITimeoutError, errorFromEvent } from './errors.ts';

/** Longest line or event we accept (the server's own frames are far smaller). */
const MAX_EVENT_BYTES = 4 * 1024 * 1024;

/** One decoded event: its `event:` name (if any) and its data. */
export interface SseEvent {
  event: string | null;
  data: string;
}

/**
 * Incremental SSE decoder. Lines end at LF, CR LF or CR; comments (keep-alives, queue
 * positions) are dropped; `data:` lines of one event are joined with LF.
 */
export class SseDecoder {
  private line = '';
  private data: string[] | null = null;
  private event: string | null = null;
  private afterCr = false;
  private started = false;

  /** Feeds text and returns the events it completes. */
  push(chunk: string): SseEvent[] {
    const out: SseEvent[] = [];
    let i = 0;
    while (i < chunk.length) {
      if (this.afterCr && chunk[i] === '\n') {
        this.afterCr = false;
        i += 1;
        continue;
      }
      this.afterCr = false;
      let j = i;
      while (j < chunk.length && chunk[j] !== '\n' && chunk[j] !== '\r') j += 1;
      this.line += chunk.slice(i, j);
      if (this.line.length > MAX_EVENT_BYTES) throw new APIConnectionError('stream event too long');
      if (j === chunk.length) break;
      this.afterCr = chunk[j] === '\r';
      i = j + 1;
      const ev = this.endLine();
      if (ev) out.push(ev);
    }
    return out;
  }

  /** The body ended: deliver a last event even without its closing blank line. */
  finish(): SseEvent[] {
    const out: SseEvent[] = [];
    if (this.line) {
      const ev = this.endLine();
      if (ev) out.push(ev);
    }
    const ev = this.endLine();
    if (ev) out.push(ev);
    return out;
  }

  private endLine(): SseEvent | null {
    let line = this.line;
    this.line = '';
    if (!this.started) {
      this.started = true;
      if (line.startsWith('\uFEFF')) line = line.slice(1);
    }
    if (line === '') {
      const data = this.data;
      const event = this.event;
      this.data = null;
      this.event = null;
      return data === null ? null : { event, data: data.join('\n') };
    }
    if (line.startsWith(':')) return null;
    const colon = line.indexOf(':');
    const field = colon < 0 ? line : line.slice(0, colon);
    let value = colon < 0 ? '' : line.slice(colon + 1);
    if (value.startsWith(' ')) value = value.slice(1);
    if (field === 'data') {
      (this.data ??= []).push(value);
      if (this.data.reduce((n, s) => n + s.length, 0) > MAX_EVENT_BYTES) {
        throw new APIConnectionError('stream event too long');
      }
    } else if (field === 'event') {
      this.event = value;
    }
    return null;
  }
}

/**
 * A stream of parsed events. Iterate it with `for await`; `abort()` stops it early (the server
 * then cancels the generation). An `{"error": …}` event throws an `APIError` with
 * `inStream: true`. Each wait for more bytes is bounded by the client's `timeout`.
 */
export class Stream<T> implements AsyncIterable<T> {
  private readonly response: Response;
  private readonly controller: AbortController;
  private readonly idleMs: number;
  private consumed = false;

  constructor(response: Response, controller: AbortController, idleMs: number) {
    this.response = response;
    this.controller = controller;
    this.idleMs = idleMs;
  }

  /** The HTTP response (headers such as `x-request-id` and `x-manthan-model`). */
  get httpResponse(): Response {
    return this.response;
  }

  /** Stops reading and closes the connection. */
  abort(): void {
    this.controller.abort();
  }

  async *[Symbol.asyncIterator](): AsyncIterator<T> {
    if (this.consumed) throw new Error('a stream can be iterated only once');
    this.consumed = true;
    const body = this.response.body;
    if (!body) return;
    const reader = body.getReader();
    const decoder = new TextDecoder();
    const sse = new SseDecoder();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const idle = () =>
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new APITimeoutError(`no data for ${this.idleMs} ms`)), this.idleMs);
      });
    try {
      for (;;) {
        let read: ReadableStreamReadResult<Uint8Array>;
        try {
          // Raced against the idle timer, so a body that ignores the abort signal still ends.
          read = await Promise.race([reader.read(), idle()]);
        } catch (e) {
          if (e instanceof APITimeoutError) {
            this.controller.abort();
            reader.cancel().catch(() => undefined);
            throw e;
          }
          if (this.controller.signal.aborted) return;
          throw new APIConnectionError('the stream broke', { cause: e });
        } finally {
          clearTimeout(timer);
        }
        const events = read.done
          ? [...sse.push(decoder.decode()), ...sse.finish()]
          : sse.push(decoder.decode(read.value, { stream: true }));
        for (const ev of events) {
          if (ev.data === '[DONE]') return;
          let parsed: unknown;
          try {
            parsed = JSON.parse(ev.data);
          } catch (e) {
            throw new APIConnectionError('the stream sent an event that is not JSON', { cause: e });
          }
          if (parsed && typeof parsed === 'object' && 'error' in parsed) throw errorFromEvent(parsed);
          yield parsed as T;
        }
        if (read.done) return;
      }
    } finally {
      clearTimeout(timer);
      try {
        reader.releaseLock();
      } catch {
        // A read is still pending after a timeout: the cancel above ends it.
      }
      if (!this.controller.signal.aborted) this.controller.abort();
    }
  }
}
