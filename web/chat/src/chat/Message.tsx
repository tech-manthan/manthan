// One turn of the thread: the person's bubble (edit, copy, versions) or an answer (Markdown,
// tool calls, artifacts, copy, regenerate, versions).
import { useState } from 'react';
import { ChevronLeft, ChevronRight, Copy, Download, FileText, Flag, Globe, Pencil, Plug, RefreshCw, Check, Terminal } from 'lucide-react';
import { Markdown, type CodeHooks } from '../components/Markdown';
import { Thinking } from './Thinking';
import { reasoningOf, thoughtSeconds } from '../lib/thinking';
import { textOf } from '../lib/tree';
import type { Artifact, Part, StoredMessage } from '../lib/api/types';

function CopyIcon({ text }: { text: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      type="button"
      className="ib sm"
      aria-label={done ? 'Copied' : 'Copy'}
      title="Copy"
      onClick={() => {
        void navigator.clipboard?.writeText(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1500);
        });
      }}
    >
      {done ? <Check size={14} /> : <Copy size={14} />}
    </button>
  );
}

/** The "Report" button of a message. */
export function ReportButton({ onReport }: { onReport: () => void }) {
  return (
    <button type="button" className="ib sm" aria-label="Report" title="Report" onClick={onReport}>
      <Flag size={14} />
    </button>
  );
}

export function Versions({ index, count, onPick }: { index: number; count: number; onPick: (i: number) => void }) {
  if (count < 2) return null;
  return (
    <span className="br">
      <button type="button" className="ib sm" aria-label="Previous version" disabled={index === 0} onClick={() => onPick(index - 1)}>
        <ChevronLeft size={14} />
      </button>
      {index + 1} / {count}
      <button type="button" className="ib sm" aria-label="Next version" disabled={index >= count - 1} onClick={() => onPick(index + 1)}>
        <ChevronRight size={14} />
      </button>
    </span>
  );
}

function toolTitle(tool: Part): string {
  if (tool.name === 'web_search') return 'Web search';
  if (tool.name === 'fetch_page') return 'Read page';
  if (tool.name === 'run_code') return 'Run code';
  if (tool.connector_title) return `${tool.connector_title} · ${tool.tool ?? tool.name ?? ''}`;
  return tool.name ?? 'Tool';
}

function ToolIcon({ tool }: { tool: Part }) {
  if (tool.name === 'web_search') return <Globe size={13} />;
  if (tool.name === 'run_code') return <Terminal size={13} />;
  if (tool.connector) return <Plug size={13} />;
  return <FileText size={13} />;
}

/** A link that saves a file the code wrote (its bytes came with the answer). */
function FileLink({ file }: { file: NonNullable<Part['files']>[number] }) {
  if (!file.data_base64) {
    return (
      <span className="filechip" title="Too large to return">
        <FileText size={14} />
        <span className="ellipsis">{file.name}</span>
        <span className="mu">{fileSize(file.size)} · not returned</span>
      </span>
    );
  }
  const href = `data:${file.media_type};base64,${file.data_base64}`;
  return (
    <a className="filechip" href={href} download={file.name.split('/').pop()}>
      <Download size={14} />
      <span className="ellipsis">{file.name}</span>
      <span className="mu">{fileSize(file.size)}</span>
    </a>
  );
}

/** What a `run_code` call printed and wrote. */
export function CodeOutput({ tool }: { tool: Part }) {
  if (tool.stdout === undefined && tool.stderr === undefined && !tool.files?.length) return null;
  return (
    <div className="code-out">
      {tool.stdout ? (
        <>
          <div className="mu code-out-label">Output{tool.stdout_truncated ? ' (cut at the limit)' : ''}</div>
          <pre aria-label="Output">{tool.stdout}</pre>
        </>
      ) : null}
      {tool.stderr ? (
        <>
          <div className="mu code-out-label">Errors{tool.stderr_truncated ? ' (cut at the limit)' : ''}</div>
          <pre className="err" aria-label="Errors">{tool.stderr}</pre>
        </>
      ) : null}
      {tool.timed_out ? <div className="mu">Stopped at the time limit.</div> : null}
      {tool.exit_code !== undefined && tool.exit_code !== 0 && !tool.timed_out ? (
        <div className="mu">Exit code {tool.exit_code ?? 'none (killed)'}</div>
      ) : null}
      {tool.files?.length ? (
        <div className="ups">
          {tool.files.map((f) => (
            <FileLink key={f.name} file={f} />
          ))}
        </div>
      ) : null}
    </div>
  );
}

/** A connector tool that waits for the person: Allow once or Deny. */
export function ConfirmCard({ tool, onDecide }: { tool: Part; onDecide?: (decision: 'allow' | 'deny') => void }) {
  const [sent, setSent] = useState(false);
  const args = tool.arguments && typeof tool.arguments === 'object' ? JSON.stringify(tool.arguments, null, 2) : '';
  const decide = (d: 'allow' | 'deny') => {
    setSent(true);
    onDecide?.(d);
  };
  return (
    <div className="confirm-card" role="group" aria-label="Allow this tool call?">
      <div className="row" style={{ gap: 6 }}>
        <Plug size={14} />
        <b>
          {tool.connector_title ?? tool.connector} wants to run {tool.tool ?? tool.name}
        </b>
      </div>
      <p className="mu" style={{ margin: '4px 0' }}>
        This tool may change things outside this chat. Check what it will send:
      </p>
      {args ? <pre aria-label="What it will send">{args}</pre> : null}
      <div className="row" style={{ gap: 6 }}>
        <button type="button" className="btn sm pri" disabled={sent || !onDecide} onClick={() => decide('allow')}>
          Allow once
        </button>
        <button type="button" className="btn sm" disabled={sent || !onDecide} onClick={() => decide('deny')}>
          Deny
        </button>
      </div>
    </div>
  );
}

export function ToolLine({ tool, onDecide }: { tool: Part; onDecide?: (decision: 'allow' | 'deny') => void }) {
  const status = tool.status ?? 'done';
  const name = toolTitle(tool);
  const args = tool.arguments && typeof tool.arguments === 'object' ? (tool.arguments as Record<string, unknown>) : {};
  const arg = String(args.query ?? args.url ?? (tool.name === 'run_code' ? (args.language ?? '') : ''));
  if (status === 'waiting') return <ConfirmCard tool={tool} onDecide={onDecide} />;
  const line = status === 'running' ? arg || 'running…' : status === 'denied' ? 'Not allowed' : (tool.summary ?? arg);
  return (
    <>
      <div className={`tool ${status}`} role="status">
        <span className="bul" aria-hidden="true" />
        <ToolIcon tool={tool} />
        <b>{name}</b>
        <span className="ellipsis">{line}</span>
      </div>
      {tool.name === 'run_code' && status !== 'running' ? <CodeOutput tool={tool} /> : null}
    </>
  );
}

const fileSize = (n?: number): string => (n === undefined ? '' : n < 1024 ? `${n} B` : n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`);

export function UserMessage({
  message,
  versions,
  onEdit,
  canEdit,
}: {
  message: StoredMessage;
  versions?: { index: number; count: number; onPick: (i: number) => void };
  onEdit?: (text: string) => void;
  canEdit: boolean;
}) {
  const text = textOf(message);
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(text);
  const files = message.content.filter((p) => p.type === 'file');
  if (editing && onEdit) {
    return (
      <div className="umsg">
        <textarea className="edit-box" aria-label="Edit your message" value={draft} autoFocus onChange={(e) => setDraft(e.target.value)} />
        <div className="row">
          <button type="button" className="btn sm" onClick={() => setEditing(false)}>
            Cancel
          </button>
          <button
            type="button"
            className="btn sm pri"
            disabled={!draft.trim()}
            onClick={() => {
              setEditing(false);
              onEdit(draft.trim());
            }}
          >
            Send
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="umsg">
      {files.length ? (
        <div className="ups" style={{ justifyContent: 'flex-end' }}>
          {files.map((f) => (
            <span key={f.file_id} className="filechip">
              <FileText size={14} />
              <span className="ellipsis">{f.filename}</span>
              <span className="mu">{fileSize(f.bytes)}</span>
            </span>
          ))}
        </div>
      ) : null}
      <div className="ub">{text}</div>
      <div className="row mu" style={{ gap: 2 }}>
        {canEdit && onEdit ? (
          <button type="button" className="ib sm" aria-label="Edit message" title="Edit" onClick={() => setEditing(true)}>
            <Pencil size={14} />
          </button>
        ) : null}
        <CopyIcon text={text} />
        {versions ? <Versions {...versions} /> : null}
      </div>
    </div>
  );
}

export function AnswerMessage({
  message,
  liveText,
  liveTools,
  liveThought,
  artifacts,
  onOpenArtifact,
  onRegenerate,
  onContinue,
  onReport,
  onApprove,
  versions,
}: {
  message: StoredMessage;
  /** The person's answer to a connector tool call that waits. */
  onApprove?: (callId: string, decision: 'allow' | 'deny') => void;
  liveText?: string;
  liveTools?: Part[];
  /** Thinking streamed so far, with the times of its first and last piece. */
  liveThought?: { text: string; first: number | null; last: number | null };
  onContinue?: () => void;
  artifacts: Artifact[];
  onOpenArtifact?: (a: Artifact) => void;
  onRegenerate?: () => void;
  /** Shown while reports are on. */
  onReport?: () => void;
  versions?: { index: number; count: number; onPick: (i: number) => void };
}) {
  const streaming = liveText !== undefined;
  const text = streaming ? liveText : textOf(message);
  const tools = streaming ? (liveTools ?? []) : message.content.filter((p) => p.type === 'tool');
  const mine = artifacts.filter((a) => a.message_id === message.id);
  const hooks: CodeHooks = {
    canOpen: (lang, n) => !streaming && mine.some((a) => a.key === `${lang}-${n}`),
    onOpen: (lang, n) => {
      const a = mine.find((x) => x.key === `${lang}-${n}`);
      if (a && onOpenArtifact) onOpenArtifact(a);
    },
  };
  const stored = reasoningOf(message);
  const thought = streaming ? liveThought : undefined;
  return (
    <div className="ans" aria-busy={streaming}>
      {thought && thought.text ? (
        <Thinking text={thought.text} live={text === ''} seconds={thoughtSeconds(thought.first, thought.last)} />
      ) : !streaming && stored ? (
        <Thinking text={stored.text ?? ''} live={false} seconds={stored.seconds ?? 0} />
      ) : null}
      {tools.map((t, i) => (
        <ToolLine key={t.id ?? i} tool={t} onDecide={streaming && onApprove && t.id ? (d) => onApprove(t.id as string, d) : undefined} />
      ))}
      {text ? <Markdown text={text} hooks={hooks} /> : null}
      {streaming ? (
        <p>
          <span className="cursor" aria-hidden="true" />
          <span className="sr-only">Writing the answer</span>
        </p>
      ) : null}
      {message.status === 'streaming' && !streaming ? (
        <p className="mu" role="status">
          <span className="cursor" aria-hidden="true" />
          Still writing this answer…
        </p>
      ) : null}
      {message.status === 'stopped' && !streaming ? <p className="mu">Stopped.</p> : null}
      {message.status === 'truncated' && !streaming ? (
        <p className="cutline" role="note">
          <span>Stopped: the answer reached the length limit.</span>
          {onContinue ? (
            <button type="button" className="btn sm" onClick={onContinue}>
              Continue
            </button>
          ) : null}
        </p>
      ) : null}
      {message.status === 'filtered' && !streaming ? (
        <p className="cutline" role="note">
          Stopped: the model's content filter ended this answer.
        </p>
      ) : null}
      {message.status === 'error' && !streaming ? (
        <p className="notice err" role="alert">
          {errorText(message.error)}
        </p>
      ) : null}
      {!streaming ? (
        <div className="acts2">
          {text ? <CopyIcon text={text} /> : null}
          {onRegenerate ? (
            <button type="button" className="ib sm" aria-label="Regenerate" title="Regenerate" onClick={onRegenerate}>
              <RefreshCw size={14} />
            </button>
          ) : null}
          {onReport ? <ReportButton onReport={onReport} /> : null}
          {versions ? <Versions {...versions} /> : null}
          {message.model ? <span className="mu mono" style={{ fontSize: 11.5, marginLeft: 6 }}>{message.model}</span> : null}
        </div>
      ) : null}
    </div>
  );
}

/** Words for an error code of errors.md. */
export function errorText(code: string | null | undefined): string {
  switch (code) {
    case 'shutting_down':
      return 'The server restarted while this answer was written. Regenerate it to try again.';
    case 'backend_timeout':
      return 'The model took too long. Try again, or ask for a shorter answer.';
    case 'model_unavailable':
      return 'The model is not available right now. Try again in a moment.';
    case 'context_length_exceeded':
      return 'This chat is too long for the model. Start a new chat.';
    case 'tokens_per_day_exceeded':
      return "You have used today's tokens of your plan.";
    default:
      return 'The answer failed. Try again.';
  }
}
