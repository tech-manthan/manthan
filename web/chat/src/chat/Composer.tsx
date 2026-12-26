// The composer: text, attachments (Files API), web search and tools, slash commands, voice
// input, the context meter, and Send or Stop.
import { useEffect, useRef, useState } from 'react';
import { ArrowUp, Globe, Mic, Paperclip, Square, Wrench, X, FileText, Loader2 } from 'lucide-react';
import { upload, transcribe } from '../lib/api/endpoints';
import { ApiError } from '../lib/api/client';
import { compact } from '../app/data';
import { COMMANDS, expand, matching } from './commands';

export interface Outgoing {
  text: string;
  file_ids: string[];
  tools: string[];
}

interface Upload {
  key: string;
  name: string;
  size: number;
  state: 'uploading' | 'ready' | 'error';
  id?: string;
  error?: string;
}

export interface ComposerProps {
  onSend: (m: Outgoing) => void;
  onStop?: () => void;
  onAction?: (a: 'clear' | 'project') => void;
  busy: boolean;
  placeholder: string;
  context?: { used: number; max: number };
  tools: string[];
  /** Titles of the MCP connectors among `tools` (`mcp:<name>`). */
  connectors?: { name: string; title: string; tools: number }[];
  uploads: boolean;
  slash: boolean;
  voice: 'off' | 'server' | 'browser';
  transcriptionModel?: string;
  initial?: string;
}

interface SpeechResultEvent {
  results: ArrayLike<ArrayLike<{ transcript: string }>>;
}
interface Recognition {
  lang: string;
  interimResults: boolean;
  onresult: ((e: SpeechResultEvent) => void) | null;
  onend: (() => void) | null;
  start: () => void;
  stop: () => void;
}

function speechApi(): (new () => Recognition) | undefined {
  const w = window as unknown as { SpeechRecognition?: new () => Recognition; webkitSpeechRecognition?: new () => Recognition };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition;
}

export function Composer(p: ComposerProps) {
  const [text, setText] = useState(p.initial ?? '');
  const [ups, setUps] = useState<Upload[]>([]);
  const [search, setSearch] = useState(false);
  const [fetchPage, setFetchPage] = useState(false);
  // Run code and MCP connectors, by tool name.
  const [more, setMore] = useState<string[]>([]);
  const toggle = (name: string) => (on: boolean) => setMore((m) => (on ? [...m.filter((x) => x !== name), name] : m.filter((x) => x !== name)));
  const [toolsOpen, setToolsOpen] = useState(false);
  const [listening, setListening] = useState(false);
  const [voiceError, setVoiceError] = useState<string | null>(null);
  const [pick, setPick] = useState(0);
  const area = useRef<HTMLTextAreaElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const stopVoice = useRef<(() => void) | null>(null);

  useEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = 'auto';
    el.style.height = `${Math.min(240, el.scrollHeight)}px`;
  }, [text]);

  const cmds = p.slash ? matching(text) : [];
  const uploading = ups.some((u) => u.state === 'uploading');
  const canSend = !p.busy && !uploading && (text.trim().length > 0);

  const send = (): void => {
    if (!canSend) return;
    const out = p.slash ? expand(text) : { text };
    if ('action' in out) {
      setText('');
      p.onAction?.(out.action);
      return;
    }
    const tools: string[] = [];
    if (search && p.tools.includes('web_search')) tools.push('web_search');
    if (fetchPage && p.tools.includes('fetch_page')) tools.push('fetch_page');
    for (const name of more) if (p.tools.includes(name)) tools.push(name);
    p.onSend({ text: out.text, file_ids: ups.filter((u) => u.state === 'ready' && u.id).map((u) => u.id as string), tools });
    setText('');
    setUps([]);
  };

  const addFiles = (files: FileList | null): void => {
    for (const f of Array.from(files ?? [])) {
      const key = `${f.name}-${f.size}-${Math.random()}`;
      setUps((list) => [...list, { key, name: f.name, size: f.size, state: 'uploading' }]);
      upload(f).then(
        (obj) => setUps((list) => list.map((u) => (u.key === key ? { ...u, state: 'ready', id: obj.id } : u))),
        (e: unknown) => {
          const error = e instanceof ApiError && e.status === 413 ? 'Too large for your plan' : e instanceof ApiError ? e.message : 'Upload failed';
          setUps((list) => list.map((u) => (u.key === key ? { ...u, state: 'error', error } : u)));
        },
      );
    }
  };

  const toggleVoice = async (): Promise<void> => {
    setVoiceError(null);
    if (listening) {
      stopVoice.current?.();
      return;
    }
    if (p.voice === 'browser') {
      const Api = speechApi();
      if (!Api) {
        setVoiceError('This browser cannot turn speech into text.');
        return;
      }
      const rec = new Api();
      rec.lang = navigator.language || 'en';
      rec.interimResults = false;
      rec.onresult = (e) => {
        const said = Array.from(e.results)
          .map((r) => r[0]?.transcript ?? '')
          .join(' ');
        setText((t) => (t ? `${t} ${said}` : said));
      };
      rec.onend = () => setListening(false);
      stopVoice.current = () => rec.stop();
      rec.start();
      setListening(true);
      return;
    }
    if (p.voice === 'server') {
      if (!p.transcriptionModel) {
        setVoiceError('No speech model is available on this server.');
        return;
      }
      try {
        const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
        const rec = new MediaRecorder(stream);
        const chunks: Blob[] = [];
        rec.ondataavailable = (e) => chunks.push(e.data);
        rec.onstop = () => {
          stream.getTracks().forEach((t) => t.stop());
          setListening(false);
          transcribe(new Blob(chunks, { type: rec.mimeType }), p.transcriptionModel ?? '').then(
            (said) => setText((t) => (t ? `${t} ${said}` : said)),
            () => setVoiceError('The recording could not be turned into text.'),
          );
        };
        stopVoice.current = () => rec.stop();
        rec.start();
        setListening(true);
      } catch {
        setVoiceError('The microphone is not available.');
      }
    }
  };

  const ctxPct = p.context && p.context.max > 0 ? Math.min(100, Math.round((p.context.used / p.context.max) * 100)) : 0;

  return (
    <div className="col760">
      <div className="ccomp">
        {cmds.length ? (
          <div className="pop slash" role="listbox" aria-label="Commands">
            {cmds.map((c, i) => (
              <button
                type="button"
                role="option"
                aria-selected={i === pick}
                key={c.name}
                className={i === pick ? 'pi sel' : 'pi'}
                onMouseDown={(e) => {
                  e.preventDefault();
                  setText(`/${c.name} `);
                  area.current?.focus();
                }}
              >
                <span className="mono">/{c.name}</span>
                <span className="mu">{c.hint}</span>
              </button>
            ))}
          </div>
        ) : null}
        {ups.length ? (
          <div className="ups">
            {ups.map((u) => (
              <span key={u.key} className={u.state === 'error' ? 'up err' : 'up'}>
                {u.state === 'uploading' ? <Loader2 size={14} className="spin" /> : <FileText size={14} />}
                <span className="col grow">
                  <span className="ellipsis">{u.name}</span>
                  <span className="mu" style={{ fontSize: 11.5 }}>
                    {u.state === 'uploading' ? 'Uploading…' : u.state === 'error' ? u.error : 'Ready'}
                  </span>
                </span>
                <button type="button" className="ib sm" aria-label={`Remove ${u.name}`} onClick={() => setUps((l) => l.filter((x) => x.key !== u.key))}>
                  <X size={13} />
                </button>
              </span>
            ))}
          </div>
        ) : null}
        <textarea
          ref={area}
          rows={1}
          value={text}
          aria-label="Message"
          placeholder={p.placeholder}
          onChange={(e) => {
            setText(e.target.value);
            setPick(0);
          }}
          onKeyDown={(e) => {
            if (cmds.length && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) {
              e.preventDefault();
              setPick((i) => (i + (e.key === 'ArrowDown' ? 1 : cmds.length - 1)) % cmds.length);
              return;
            }
            if (cmds.length && (e.key === 'Tab' || (e.key === 'Enter' && !e.shiftKey && /^\/[\w-]*$/.test(text.trim()) && !COMMANDS.some((c) => `/${c.name}` === text.trim())))) {
              e.preventDefault();
              const c = cmds[pick] ?? cmds[0];
              if (c) setText(`/${c.name} `);
              return;
            }
            if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              send();
            }
          }}
        />
        <div className="row">
          {p.uploads ? (
            <>
              <input ref={fileInput} type="file" multiple hidden onChange={(e) => {
                addFiles(e.target.files);
                e.target.value = '';
              }} />
              <button type="button" className="rb" aria-label="Attach files" title="Attach files" onClick={() => fileInput.current?.click()}>
                <Paperclip size={16} />
              </button>
            </>
          ) : null}
          {p.tools.includes('web_search') ? (
            <button type="button" className={search ? 'tchip on' : 'tchip'} aria-pressed={search} onClick={() => setSearch((s) => !s)}>
              <Globe size={15} />
              Web search
            </button>
          ) : null}
          {p.tools.length ? (
            <div className="menu-wrap">
              <button type="button" className="tchip" aria-haspopup="dialog" aria-expanded={toolsOpen} onClick={() => setToolsOpen((o) => !o)}>
                <Wrench size={15} />
                Tools
              </button>
              {toolsOpen ? (
                <div className="pop" role="dialog" aria-label="Tools" style={{ bottom: 'calc(100% + 6px)', left: 0, width: 280 }}>
                  {p.tools.includes('web_search') ? (
                    <ToolSwitch label="Web search" hint="Search the web for current facts" on={search} set={setSearch} />
                  ) : null}
                  {p.tools.includes('fetch_page') ? (
                    <ToolSwitch label="Read web pages" hint="Open a link and read the page" on={fetchPage} set={setFetchPage} />
                  ) : null}
                  {p.tools.includes('run_code') ? (
                    <ToolSwitch label="Run code" hint="Run Python or JavaScript in a sandbox without network" on={more.includes('run_code')} set={toggle('run_code')} />
                  ) : null}
                  {p.tools
                    .filter((t) => t.startsWith('mcp:'))
                    .map((t) => {
                      const name = t.slice(4);
                      const c = p.connectors?.find((x) => x.name === name);
                      const hint = c ? `Connector with ${c.tools} ${c.tools === 1 ? 'tool' : 'tools'}; asks before changing anything` : 'Connector';
                      return <ToolSwitch key={t} label={c?.title ?? name} hint={hint} on={more.includes(t)} set={toggle(t)} />;
                    })}
                  <div className="note">Tools your admin has not turned on are not listed.</div>
                </div>
              ) : null}
            </div>
          ) : null}
          <span className="grow" />
          {p.context && p.context.max > 0 ? (
            <span className="meter wide-only" title="Context used by this chat">
              <i>
                <b style={{ width: `${ctxPct}%` }} />
              </i>
              {compact(p.context.used)} / {compact(p.context.max)}
            </span>
          ) : null}
          {p.voice !== 'off' ? (
            <button type="button" className={listening ? 'rb live' : 'rb'} aria-pressed={listening} aria-label={listening ? 'Stop listening' : 'Voice input'} title="Voice input" onClick={() => void toggleVoice()}>
              <Mic size={16} />
            </button>
          ) : null}
          {p.busy ? (
            <button type="button" className="rb pri" aria-label="Stop the answer" title="Stop" onClick={p.onStop}>
              <Square size={13} fill="currentColor" />
            </button>
          ) : (
            <button type="button" className="rb pri" aria-label="Send" title="Send" disabled={!canSend} onClick={send}>
              <ArrowUp size={17} />
            </button>
          )}
        </div>
        {listening ? (
          <p className="mu" role="status" style={{ margin: 0, fontSize: 12.5 }}>
            Listening… press the microphone again to stop.
          </p>
        ) : null}
        {voiceError ? (
          <p className="notice err" role="alert" style={{ margin: 0 }}>
            {voiceError}
          </p>
        ) : null}
      </div>
      <div className="foot">Answers can be wrong. Check anything important.</div>
    </div>
  );
}

function ToolSwitch({ label, hint, on, set }: { label: string; hint: string; on: boolean; set: (v: boolean) => void }) {
  return (
    <div className="pi" style={{ cursor: 'default' }}>
      <span className="col grow">
        <span>{label}</span>
        <span className="mu" style={{ fontSize: 12 }}>
          {hint}
        </span>
      </span>
      <button type="button" role="switch" className="sw" aria-checked={on} aria-label={label} onClick={() => set(!on)} />
    </div>
  );
}
