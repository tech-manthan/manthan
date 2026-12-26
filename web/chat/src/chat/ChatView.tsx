// A chat: top bar (menu, model, share, more), the thread, the composer, and the artifact panel.
// The new-chat page is the same frame with the empty state.
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useNavigate, useParams, useSearch } from '@tanstack/react-router';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Archive, Download, Menu as MenuIcon, MoreHorizontal, Share2, SquarePen, Trash2 } from 'lucide-react';
import { ep, download } from '../lib/api/endpoints';
import { streamEvents } from '../lib/api/stream';
import { ApiError } from '../lib/api/client';
import { qk } from '../lib/query';
import { newestLeaf, pathTo, siblings, textOf } from '../lib/tree';
import { useFlags, useMe, useModels, useSettings } from '../app/data';
import { useShell } from '../app/Shell';
import { Menu } from '../components/Menu';
import { AnswerMessage, UserMessage, errorText } from './Message';
import { Composer, type Outgoing } from './Composer';
import { ModelPicker } from './ModelPicker';
import { ShareDialog } from './ShareDialog';
import { ReportDialog } from './ReportDialog';
import { Canvas } from './Canvas';
import type { Artifact, ConversationDetail, ConversationEvent, Part, StoredMessage } from '../lib/api/types';
import { LEVELS, effortOf, sawThinking, thinks, type Level } from '../lib/thinking';

/** A first message waiting for its new chat to open. */
let pending: { chatId: string; out: Outgoing; effort?: string } | null = null;

function greeting(d: Date = new Date()): string {
  const h = d.getHours();
  return h < 12 ? 'Good morning' : h < 18 ? 'Good afternoon' : 'Good evening';
}

const SUGGESTIONS = [
  { title: 'Explain a concept', text: 'Explain how HTTPS keeps a connection private, in plain words.' },
  { title: 'Write code', text: 'Write a TypeScript function that retries a fetch on 5xx answers, with a test.' },
  { title: 'Summarise', text: '/summarise ' },
  { title: 'Draft a reply', text: 'Draft a short, friendly reply to a customer who asks for a refund.' },
];

function useComposerConfig() {
  const flags = useFlags();
  const settings = useSettings();
  const models = useQuery({ queryKey: ['models-all'], queryFn: () => ep.models(), staleTime: 60_000 });
  const voice = flags.value('chat.voice.mode');
  const transcription = models.data?.data.find((m) => m.manthan?.capabilities?.includes('transcription'))?.id;
  return {
    tools: settings.data?.available_tools ?? [],
    connectors: settings.data?.connectors ?? [],
    uploads: flags.on('chat.uploads.enabled'),
    slash: flags.on('chat.slash_commands.enabled'),
    voice: (voice === 'server' || voice === 'browser' ? voice : 'off') as 'off' | 'server' | 'browser',
    transcriptionModel: transcription,
  };
}

function TopBar({ children }: { children: ReactNode }) {
  const shell = useShell();
  return (
    <div className="ctop">
      <button type="button" className="ib phone-only" aria-label="Open the menu" onClick={shell.openMenu}>
        <MenuIcon size={18} />
      </button>
      {children}
    </div>
  );
}

export function NewChatPage() {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const models = useModels();
  const settings = useSettings();
  const me = useMe();
  const cfg = useComposerConfig();
  const search = useSearch({ strict: false }) as { project?: string };
  const [model, setModel] = useState('');
  const [level, setLevel] = useState<Level>('normal');
  const flags = useFlags();
  const showThinking = flags.on('features.reasoning_content');
  const [error, setError] = useState<string | null>(null);
  const [initial, setInitial] = useState<string | undefined>(undefined);
  const [composerKey, setComposerKey] = useState(0);
  useEffect(() => {
    if (model) return;
    const list = models.data ?? [];
    const preferred = settings.data?.default_model;
    const pick = list.find((m) => m.id === preferred)?.id ?? list[0]?.id;
    if (pick) setModel(pick);
  }, [models.data, settings.data, model]);
  const create = useMutation({
    mutationFn: (out: Outgoing) => ep.createChat({ model: model || undefined, project_id: search.project }).then((c) => ({ c, out })),
    onSuccess: ({ c, out }) => {
      pending = { chatId: c.id, out, effort: showThinking && thinks(models.data?.find((m) => m.id === model)) ? effortOf(level) : undefined };
      void qc.invalidateQueries({ queryKey: qk.chatsAll });
      void navigate({ to: '/c/$chatId', params: { chatId: c.id } });
    },
    onError: (e) => setError(e instanceof ApiError ? e.message : 'The chat could not be started.'),
  });
  const name = me.data?.display_name?.split(' ')[0];
  return (
    <>
      <TopBar>
        <ModelPicker value={model} onChange={setModel} />
        {showThinking && thinks(models.data?.find((m) => m.id === model)) ? <LevelPicker value={level} onChange={setLevel} /> : null}
      </TopBar>
      <div className="scroll">
        <div className="col760 hello">
          <h1 className="h1c">
            {greeting()}
            {name ? `, ${name}` : ''}. What can we help with?
          </h1>
          <div className="sugg">
            {SUGGESTIONS.map((s) => (
              <button
                type="button"
                key={s.title}
                onClick={() => {
                  setInitial(s.text);
                  setComposerKey((k) => k + 1);
                }}
              >
                <span style={{ fontWeight: 500 }}>{s.title}</span>
                <span className="mu" style={{ fontSize: 13 }}>
                  {s.text.startsWith('/') ? 'Paste text after /summarise' : s.text}
                </span>
              </button>
            ))}
          </div>
          {(models.data?.length ?? 0) > 0 ? (
            <div className="col" style={{ gap: 8, alignItems: 'center' }}>
              <span className="mu" style={{ fontSize: 12.5 }}>
                Models you can use
              </span>
              <div className="chips">
                {(models.data ?? []).map((m) => (
                  <button type="button" key={m.id} className="chip" aria-pressed={m.id === model} onClick={() => setModel(m.id)}>
                    {m.id}
                  </button>
                ))}
              </div>
            </div>
          ) : null}
          {error ? <p className="notice err" role="alert">{error}</p> : null}
        </div>
      </div>
      <div className="dock">
        <Composer
          key={composerKey}
          initial={initial}
          {...cfg}
          busy={create.isPending}
          placeholder="Message the assistant"
          onSend={(out) => {
            setError(null);
            create.mutate(out);
          }}
          onAction={(a) => a === 'clear' && setComposerKey((k) => k + 1)}
        />
      </div>
    </>
  );
}

interface Live {
  id: string;
  text: string;
  tools: Part[];
  thought: { text: string; first: number | null; last: number | null };
}

/** What "Continue" sends after an answer cut at the length limit (a new turn of the chat). */
export const CONTINUE_PROMPT = 'Continue exactly where you stopped. Do not repeat anything you already wrote.';

/** The thinking level picker, for models that think while thinking is shown. */
function LevelPicker({ value, onChange }: { value: Level; onChange: (l: Level) => void }) {
  return (
    <div className="seg levels" role="group" aria-label="Thinking">
      {LEVELS.map((l) => (
        <button key={l.id} type="button" aria-pressed={value === l.id} onClick={() => onChange(l.id)}>
          {l.label}
        </button>
      ))}
    </div>
  );
}

export function ChatPage() {
  const { chatId } = useParams({ from: '/shell/c/$chatId' });
  const qc = useQueryClient();
  const navigate = useNavigate();
  const flags = useFlags();
  const cfg = useComposerConfig();
  const models = useModels();
  // An answer can still be writing when this page opens (the person left and came back, or another
  // tab sent it). This page is not reading that stream, so it checks again until the answer is done.
  const busyRef = useRef(false);
  const detail = useQuery({
    queryKey: qk.chat(chatId),
    queryFn: () => ep.chat(chatId),
    refetchInterval: (q) =>
      !busyRef.current && q.state.data?.messages.some((m) => m.role === 'assistant' && m.status === 'streaming') ? 2000 : false,
  });
  const artifactsOn = flags.on('chat.artifacts.enabled');
  const artifacts = useQuery({ queryKey: qk.artifacts(chatId), queryFn: () => ep.artifacts(chatId), enabled: artifactsOn });
  const [live, setLive] = useState<Live | null>(null);
  const [busy, setBusy] = useState(false);
  busyRef.current = busy;
  const [error, setError] = useState<string | null>(null);
  const [sharing, setSharing] = useState(false);
  const [reporting, setReporting] = useState<string | null>(null);
  const [canvas, setCanvas] = useState<{ key: string; version: number } | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const stick = useRef(true);

  const setDetail = useCallback(
    (f: (d: ConversationDetail) => ConversationDetail) => qc.setQueryData<ConversationDetail>(qk.chat(chatId), (d) => (d ? f(d) : d)),
    [qc, chatId],
  );

  const onEvent = useCallback(
    (e: ConversationEvent) => {
      if (e.type === 'message' && e.message) {
        const m = e.message;
        setDetail((d) => ({
          conversation: { ...d.conversation, current_leaf_id: m.id },
          messages: d.messages.some((x) => x.id === m.id) ? d.messages : [...d.messages, m],
        }));
        if (m.role === 'assistant' && m.status === 'streaming') setLive({ id: m.id, text: '', tools: [], thought: { text: '', first: null, last: null } });
      } else if (e.type === 'delta' && e.delta) {
        const delta = e.delta;
        setLive((l) => (l ? { ...l, text: l.text + delta } : l));
      } else if (e.type === 'reasoning' && e.delta) {
        const piece = e.delta;
        const now = Date.now();
        setLive((l) => (l ? { ...l, thought: { text: l.thought.text + piece, first: l.thought.first ?? now, last: now } } : l));
      } else if (e.type === 'tool' && e.tool) {
        const t = e.tool;
        setLive((l) => (l ? { ...l, tools: [...l.tools.filter((x) => x.id !== t.id), t] } : l));
      } else if (e.type === 'artifact') {
        void qc.invalidateQueries({ queryKey: qk.artifacts(chatId) });
      } else if (e.type === 'error' && e.error) {
        setError(errorText(e.error));
      } else if (e.type === 'done' && e.message) {
        const m = e.message;
        if (m.content.some((p) => p.type === 'reasoning')) sawThinking(m.model);
        setDetail((d) => ({ ...d, messages: d.messages.map((x) => (x.id === m.id ? m : x)) }));
        setLive(null);
      }
    },
    [setDetail, qc, chatId],
  );

  const run = useCallback(
    async (path: string, body: unknown) => {
      setBusy(true);
      setError(null);
      stick.current = true;
      try {
        await streamEvents(path, body, onEvent);
      } catch (e) {
        setError(e instanceof ApiError ? e.message : 'The connection was lost. The answer may still finish; reload to see it.');
      } finally {
        setBusy(false);
        setLive(null);
        void qc.invalidateQueries({ queryKey: qk.chat(chatId) });
        void qc.invalidateQueries({ queryKey: qk.chatsAll });
        void qc.invalidateQueries({ queryKey: qk.me });
      }
    },
    [onEvent, qc, chatId],
  );

  const [level, setLevel] = useState<Level>('normal');
  const effortRef = useRef<string | undefined>(undefined);
  const send = useCallback(
    (out: Outgoing, parent?: string | null, effort: string | undefined = effortRef.current) => {
      const body: Record<string, unknown> = { content: out.text, file_ids: out.file_ids, tools: out.tools };
      if (parent !== undefined) body.parent_id = parent;
      if (effort) body.reasoning_effort = effort;
      void run(`/v1/conversations/${encodeURIComponent(chatId)}/messages`, body);
    },
    [run, chatId],
  );

  useEffect(() => {
    if (pending && pending.chatId === chatId) {
      const { out, effort } = pending;
      pending = null;
      send(out, undefined, effort);
    }
  }, [chatId, send]);

  const messages = detail.data?.messages ?? [];
  const conv = detail.data?.conversation;
  const path = useMemo(() => pathTo(messages, conv?.current_leaf_id ?? null), [messages, conv?.current_leaf_id]);
  const branches = flags.on('chat.branches.enabled');
  const reports = flags.on('abuse.reports.enabled');
  const showThinking = flags.on('features.reasoning_content');
  const chatModel = models.data?.find((m) => m.id === conv?.model);
  const levelShown = showThinking && thinks(chatModel, messages);
  effortRef.current = levelShown ? effortOf(level) : undefined;

  useEffect(() => {
    const el = scroller.current;
    if (el && stick.current) el.scrollTop = el.scrollHeight;
  }, [path.length, live?.text, live?.tools.length]);

  const switchTo = (m: StoredMessage): void => {
    const leaf = newestLeaf(messages, m.id);
    setDetail((d) => ({ ...d, conversation: { ...d.conversation, current_leaf_id: leaf } }));
    void ep.updateChat(chatId, { current_leaf_id: leaf });
  };

  const versionsOf = (m: StoredMessage) => {
    if (!branches) return undefined;
    const sib = siblings(messages, m);
    if (sib.length < 2) return undefined;
    const index = sib.findIndex((x) => x.id === m.id);
    return { index, count: sib.length, onPick: (i: number) => sib[i] && switchTo(sib[i] as StoredMessage) };
  };

  const changeModel = useMutation({
    mutationFn: (model: string) => ep.updateChat(chatId, { model }),
    onSuccess: (c) => setDetail((d) => ({ ...d, conversation: c })),
  });
  const archive = useMutation({
    mutationFn: () => ep.updateChat(chatId, { archived: true }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.chatsAll });
      void navigate({ to: '/' });
    },
  });
  const remove = useMutation({
    mutationFn: () => ep.deleteChat(chatId),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: qk.chatsAll });
      void navigate({ to: '/' });
    },
  });

  const allArtifacts: Artifact[] = artifacts.data?.data ?? [];
  const openVersions = canvas ? allArtifacts.filter((a) => a.key === canvas.key).sort((a, b) => a.version - b.version) : [];
  const shareOrg = flags.on('chat.share.org.enabled');
  const sharePublic = flags.on('chat.share.public.enabled');
  const maxContext = models.data?.find((m) => m.id === conv?.model)?.manthan?.max_context ?? 0;
  const used = Math.round(path.reduce((n, m) => n + textOf(m).length, 0) / 4);

  if (detail.isError) {
    return (
      <>
        <TopBar>
          <span className="title">Chat</span>
        </TopBar>
        <div className="scroll">
          <div className="col760 page">
            <p className="notice err" role="alert">
              {detail.error instanceof ApiError && detail.error.status === 404 ? 'This chat does not exist, or you can no longer open it.' : 'The chat could not be loaded.'}
            </p>
          </div>
        </div>
      </>
    );
  }

  const moreItems = [
    ...(flags.on('chat.export.enabled')
      ? [
          { label: 'Export as Markdown', icon: <Download size={14} />, onSelect: () => void download(ep.exportUrl(chatId, 'markdown'), `${conv?.title || 'chat'}.md`) },
          { label: 'Export as JSON', icon: <Download size={14} />, onSelect: () => void download(ep.exportUrl(chatId, 'json'), `${conv?.title || 'chat'}.json`) },
        ]
      : []),
    { label: 'Archive', icon: <Archive size={14} />, onSelect: () => archive.mutate() },
    {
      label: 'Delete',
      icon: <Trash2 size={14} />,
      danger: true,
      onSelect: () => {
        if (window.confirm('Delete this chat? This cannot be undone.')) remove.mutate();
      },
    },
  ];

  return (
    <div className="row" style={{ flex: 1, minHeight: 0, alignItems: 'stretch', gap: 0 }}>
      <div className="col" style={{ flex: 1, minHeight: 0 }}>
        <TopBar>
          <ModelPicker value={conv?.model ?? ''} onChange={(m) => changeModel.mutate(m)} />
          {levelShown ? <LevelPicker value={level} onChange={setLevel} /> : null}
          <span className="title mu wide-only" style={{ marginLeft: 8 }}>
            {conv?.title}
          </span>
          <span className="grow" />
          {shareOrg || sharePublic ? (
            <button type="button" className="btn" onClick={() => setSharing(true)} disabled={!conv?.current_leaf_id}>
              <Share2 size={15} />
              <span className="wide-only">Share</span>
            </button>
          ) : null}
          <button type="button" className="ib phone-only" aria-label="New chat" onClick={() => void navigate({ to: '/' })}>
            <SquarePen size={17} />
          </button>
          <Menu label="More" trigger={<MoreHorizontal size={16} />} iconButton items={moreItems} />
        </TopBar>
        <div
          className="scroll"
          ref={scroller}
          onScroll={(e) => {
            const el = e.currentTarget;
            stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
          }}
        >
          <div className="col760 thread-inner" aria-live="polite">
            {detail.isLoading ? <p className="mu">Loading…</p> : null}
            {path.map((m, i) =>
              m.role === 'user' ? (
                <UserMessage
                  key={m.id}
                  message={m}
                  canEdit={branches && !busy}
                  versions={versionsOf(m)}
                  onEdit={(text) => send({ text, file_ids: [], tools: [] }, m.parent_id)}
                />
              ) : m.role === 'assistant' ? (
                <AnswerMessage
                  key={m.id}
                  message={m}
                  liveText={live?.id === m.id ? live.text : undefined}
                  liveTools={live?.id === m.id ? live.tools : undefined}
                  liveThought={live?.id === m.id ? live.thought : undefined}
                  onApprove={(callId, decision) => {
                    setLive((l) => (l ? { ...l, tools: l.tools.map((t) => (t.id === callId ? { ...t, status: decision === 'allow' ? 'running' : 'denied' } : t)) } : l));
                    ep.approveTool(chatId, callId, decision).catch(() => setError('Your answer did not reach the server. Try again.'));
                  }}
                  onContinue={!busy && i === path.length - 1 ? () => send({ text: CONTINUE_PROMPT, file_ids: [], tools: [] }) : undefined}
                  artifacts={allArtifacts}
                  onOpenArtifact={(a) => setCanvas({ key: a.key, version: a.version })}
                  versions={versionsOf(m)}
                  onReport={reports && m.status !== 'streaming' && live?.id !== m.id ? () => setReporting(m.id) : undefined}
                  onRegenerate={
                    branches && !busy && i === path.length - 1
                      ? () => void run(`/v1/conversations/${encodeURIComponent(chatId)}/messages/${encodeURIComponent(m.id)}/regenerate`, effortRef.current ? { reasoning_effort: effortRef.current } : {})
                      : undefined
                  }
                />
              ) : null,
            )}
            {error ? (
              <p className="notice err" role="alert">
                {error}
              </p>
            ) : null}
          </div>
        </div>
        <div className="dock">
          <Composer
            {...cfg}
            busy={busy}
            placeholder="Message the assistant"
            context={maxContext ? { used, max: maxContext } : undefined}
            onSend={(out) => send(out)}
            onStop={() => void ep.stop(chatId)}
            onAction={(a) => {
              if (a === 'clear') void navigate({ to: '/' });
            }}
          />
        </div>
      </div>
      {canvas && openVersions.length ? <Canvas key={canvas.key} versions={openVersions} initial={canvas.version} onClose={() => setCanvas(null)} /> : null}
      {reporting ? <ReportDialog kind="message" id={reporting} onClose={() => setReporting(null)} /> : null}
      {sharing && conv ? <ShareDialog chat={conv} orgOn={shareOrg} publicOn={sharePublic} onClose={() => setSharing(false)} /> : null}
    </div>
  );
}
